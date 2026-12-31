//! A connection to a Lim server and the replica it feeds.
//!
//! It is synchronous from the outside, so that GPUI and UniFFI can use it
//! without sharing a runtime: a private thread owns the socket, calls `wake`
//! when something has arrived, and [`Client::poll`] applies it to the replica
//! on the caller's thread.

mod io;
mod local;
#[cfg(feature = "remote")]
mod remote;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

pub use lim_core::Replica;
use lim_proto::{
    Actor, Command, CommandId, Envelope, Error, ErrorCode, Event, ItemId, NodeDetail, NodeId,
    ServerFrame, SlashCommand,
};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

pub use local::{
    DEFAULT_ADDRESS, LocalServer, default_data_dir, ensure_server, login_environment, read_token,
    server_listening, stop_server,
};

/// Transcript items asked for by [`Client::page`].
pub const PAGE_SIZE: u32 = 100;

#[cfg(feature = "remote")]
pub use remote::new_device_key;
#[cfg(all(feature = "remote", target_os = "android"))]
pub use remote::set_android_context;

#[derive(Clone, Debug)]
pub struct Endpoint {
    /// Such as `ws://127.0.0.1:7340`.
    pub url: String,
    pub token: String,
    /// Sent in the hello, for logs.
    pub client: String,
}

/// What [`Client::poll`] changed, so that a view knows what to reread.
#[derive(Clone, PartialEq, Debug)]
pub enum Update {
    Connected,
    /// Reconnecting is automatic.
    Disconnected,
    /// The server rejected the token or protocol version. No more attempts.
    Refused {
        error: Error,
    },
    /// The whole replica was replaced by a snapshot.
    Reset,
    /// Nodes, statuses or widgets.
    Tree,
    /// What an agent is doing now.
    Step {
        node: NodeId,
    },
    /// What an agent has used.
    Usage {
        node: NodeId,
    },
    Inbox,
    Schedules,
    /// What a "start agent" form offers.
    StartOptions,
    /// Reread the content of a node: it was loaded, or its note, comments,
    /// turns or review changed.
    Content {
        node: NodeId,
    },
    /// An agent started a thread on a node, which need not be subscribed.
    Commented {
        node: NodeId,
    },
    ItemAdded {
        node: NodeId,
        item: ItemId,
    },
    /// The item was rewritten.
    ItemChanged {
        node: NodeId,
        item: ItemId,
    },
    TextAppended {
        node: NodeId,
        item: ItemId,
        text: String,
    },
    /// A terminal's screen changed.
    Screen {
        node: NodeId,
    },
    /// The lines above a terminal's screen arrived.
    Scrollback {
        node: NodeId,
    },
    /// The `/` commands of a harness in a directory arrived or changed.
    SlashCommands,
    /// An image asked for with [`Client::attachment`], in base64.
    Attachment {
        name: String,
        data: Option<String>,
    },
    /// Older items were put in front of the transcript.
    Paged {
        node: NodeId,
        added: usize,
    },
    Done {
        command: CommandId,
        created: Option<NodeId>,
    },
    Failed {
        command: CommandId,
        error: Error,
    },
}

/// From the caller to the socket thread.
enum Request {
    Command(CommandId, Box<Command>),
    Subscribe(NodeId),
    Unsubscribe(NodeId),
    Page(NodeId, ItemId),
    File(NodeId, String),
    Input(NodeId, String),
    Resize(NodeId, u16, u16),
    Scrollback(NodeId),
    Attachment(String),
    SlashCommands(String, String),
    Retry,
}

/// From the socket thread to the caller.
enum Incoming {
    Connected,
    Disconnected,
    Refused(Error),
    Frame(ServerFrame),
}

pub struct Client {
    replica: Replica,
    requests: UnboundedSender<Request>,
    incoming: mpsc::Receiver<Incoming>,
    /// Set from a wake until the next poll, so that a burst wakes once.
    woken: Arc<AtomicBool>,
    connected: bool,
    /// Open views of each node.
    subscriptions: HashMap<NodeId, usize>,
    /// Subscribed nodes whose first detail has not arrived.
    loading: HashSet<NodeId>,
    /// The item each page in flight was asked before.
    paging: HashMap<NodeId, ItemId>,
    /// Whole files asked for and not yet arrived.
    reading: HashSet<(NodeId, String)>,
    /// The `/` commands asked for, by harness and directory.
    slash: HashMap<(String, String), Vec<SlashCommand>>,
    pending: HashSet<CommandId>,
}

impl Client {
    /// Starts connecting, and keeps reconnecting from the last event seen.
    /// `wake` is called from another thread when [`Client::poll`] has
    /// something; it must not block. Fails only on a malformed endpoint.
    pub fn connect(endpoint: Endpoint, wake: Box<dyn Fn() + Send>) -> Result<Self, Error> {
        if !endpoint.url.starts_with("ws://") {
            return Err(error(ErrorCode::Invalid, "the url must start with ws://"));
        }
        Self::start(endpoint, io::Route::Tcp, wake)
    }

    /// As [`Client::connect`], to a server on another network. The url is
    /// `iroh://…` and `key` is this device's, from [`new_device_key`]. The
    /// token is the secret of the pairing link the first time, and is not
    /// looked at afterwards.
    #[cfg(feature = "remote")]
    pub fn connect_remote(
        endpoint: Endpoint,
        key: [u8; 32],
        wake: Box<dyn Fn() + Send>,
    ) -> Result<Self, Error> {
        let target = remote::parse(&endpoint.url).ok_or_else(|| {
            error(
                ErrorCode::Invalid,
                "the url must be iroh:// and a server's key",
            )
        })?;
        let route = io::Route::Remote(Box::new(remote::Dialer::new(target, key)));
        Self::start(endpoint, route, wake)
    }

    fn start(
        endpoint: Endpoint,
        route: io::Route,
        wake: Box<dyn Fn() + Send>,
    ) -> Result<Self, Error> {
        let (requests, from_client) = unbounded_channel();
        let (to_client, incoming) = mpsc::channel();
        let woken = Arc::new(AtomicBool::new(false));
        let out = io::Out::new(to_client, woken.clone(), wake);
        io::spawn(endpoint, route, from_client, out)
            .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
        Ok(Self {
            replica: Replica::new(),
            requests,
            incoming,
            woken,
            connected: false,
            subscriptions: HashMap::new(),
            loading: HashSet::new(),
            paging: HashMap::new(),
            reading: HashSet::new(),
            slash: HashMap::new(),
            pending: HashSet::new(),
        })
    }

    pub fn replica(&self) -> &Replica {
        &self.replica
    }

    /// As of the last poll.
    pub fn connected(&self) -> bool {
        self.connected
    }

    /// Sent, and neither done nor failed as of the last poll.
    pub fn is_pending(&self, command: &CommandId) -> bool {
        self.pending.contains(command)
    }

    /// Applies what has arrived to the replica.
    pub fn poll(&mut self) -> Vec<Update> {
        // Cleared first: anything that arrives from here on wakes again.
        self.woken.store(false, Ordering::SeqCst);
        let mut updates = Vec::new();
        while let Ok(incoming) = self.incoming.try_recv() {
            match incoming {
                Incoming::Connected => {
                    self.connected = true;
                    updates.push(Update::Connected);
                }
                Incoming::Disconnected => {
                    self.connected = false;
                    self.paging.clear();
                    self.reading.clear();
                    updates.push(Update::Disconnected);
                }
                Incoming::Refused(error) => updates.push(Update::Refused { error }),
                Incoming::Frame(frame) => self.take(frame, &mut updates),
            }
        }
        updates
    }

    /// Sends a command; the outcome comes back as an [`Update`] with this id.
    /// Unacknowledged commands are sent again after a reconnect.
    pub fn send(&mut self, command: Command) -> CommandId {
        let id = CommandId::new(uuid::Uuid::new_v4().to_string());
        self.pending.insert(id.clone());
        self.request(Request::Command(id.clone(), Box::new(command)));
        id
    }

    /// Loads the content of a node and follows it. Counted: each call needs
    /// its own [`Client::unsubscribe`].
    pub fn subscribe(&mut self, node: NodeId) {
        let views = self.subscriptions.entry(node.clone()).or_insert(0);
        *views += 1;
        if *views == 1 {
            self.loading.insert(node.clone());
            self.request(Request::Subscribe(node));
        }
    }

    pub fn unsubscribe(&mut self, node: &NodeId) {
        let Some(views) = self.subscriptions.get_mut(node) else {
            return;
        };
        *views -= 1;
        if *views == 0 {
            self.forget(node);
            self.replica.unload(node);
            self.request(Request::Unsubscribe(node.clone()));
        }
    }

    /// Asks for the transcript items before the oldest one loaded. Does
    /// nothing if there are none, one is on its way, or while disconnected.
    pub fn page(&mut self, node: &NodeId) {
        let Some(content) = self.replica.content(node) else {
            return;
        };
        if !self.connected || !content.more_before() || self.paging.contains_key(node) {
            return;
        }
        let Some(before) = content.oldest().cloned() else {
            return;
        };
        self.paging.insert(node.clone(), before.clone());
        self.request(Request::Page(node.clone(), before));
    }

    /// Asks for a changed file in full, which arrives in the replica. Does
    /// nothing if it is there or on its way, or while disconnected.
    pub fn file(&mut self, node: &NodeId, path: &str) {
        let Some(content) = self.replica.content(node) else {
            return;
        };
        if !self.connected || content.file(path).is_some() {
            return;
        }
        if self.reading.insert((node.clone(), path.to_owned())) {
            self.request(Request::File(node.clone(), path.to_owned()));
        }
    }

    /// Asks for an image sent with a message, which arrives as
    /// [`Update::Attachment`]. `false` while disconnected.
    pub fn attachment(&self, name: &str) -> bool {
        if self.connected {
            self.request(Request::Attachment(name.to_owned()));
        }
        self.connected
    }

    /// Asks for the `/` commands of a harness in a directory, once; they are
    /// then kept up to date. Empty for the server's default of either.
    pub fn follow_slash_commands(&mut self, harness: &str, cwd: &str) {
        let key = (harness.to_owned(), cwd.to_owned());
        if !self.slash.contains_key(&key) {
            self.request(Request::SlashCommands(key.0.clone(), key.1.clone()));
            self.slash.insert(key, Vec::new());
        }
    }

    /// Those that have arrived.
    pub fn slash_commands(&self, harness: &str, cwd: &str) -> &[SlashCommand] {
        let key = (harness.to_owned(), cwd.to_owned());
        self.slash.get(&key).map_or(&[], Vec::as_slice)
    }

    /// Types into a terminal. Dropped while disconnected.
    pub fn input(&self, node: &NodeId, data: String) {
        if self.connected && !data.is_empty() {
            self.request(Request::Input(node.clone(), data));
        }
    }

    pub fn resize(&self, node: &NodeId, rows: u16, cols: u16) {
        if self.connected {
            self.request(Request::Resize(node.clone(), rows, cols));
        }
    }

    /// Asks for the lines above a terminal's screen, which arrive in the
    /// replica and stay as they are until [`Client::drop_scrollback`].
    pub fn scrollback(&self, node: &NodeId) {
        if self.connected {
            self.request(Request::Scrollback(node.clone()));
        }
    }

    pub fn drop_scrollback(&mut self, node: &NodeId) {
        self.replica.put_scrollback(node, None);
    }

    /// Skips the rest of the backoff, such as when a phone app comes forward.
    pub fn retry_now(&self) {
        self.request(Request::Retry);
    }

    fn request(&self, request: Request) {
        // The thread ends only once the client is dropped.
        let _ = self.requests.send(request);
    }

    fn forget(&mut self, node: &NodeId) {
        self.subscriptions.remove(node);
        self.loading.remove(node);
        self.paging.remove(node);
        self.reading.retain(|(n, _)| n != node);
    }

    #[allow(unreachable_patterns)]
    fn take(&mut self, frame: ServerFrame, updates: &mut Vec<Update>) {
        match frame {
            ServerFrame::Snapshot { snapshot } => {
                let old = std::mem::replace(&mut self.replica, Replica::from_snapshot(*snapshot));
                // Keep what is on screen until the new details arrive.
                for node in self.subscriptions.keys() {
                    if self.replica.content(node).is_none()
                        && self.replica.node(node).is_some()
                        && let Some(detail) = old.detail(node)
                    {
                        self.replica.load(detail);
                    }
                }
                updates.push(Update::Reset);
            }
            ServerFrame::Event { envelope } => self.apply(*envelope, updates),
            ServerFrame::Detail { detail } => self.load(*detail, updates),
            ServerFrame::Page {
                node,
                items,
                more_before,
            } => {
                let asked = self.paging.remove(&node);
                // Stale if the transcript has been reloaded since.
                let first = self.replica.content(&node).and_then(|c| c.oldest());
                if asked.is_some() && first == asked.as_ref() {
                    let had = self.replica.items(&node).len();
                    self.replica.prepend(&node, items, more_before);
                    let added = self.replica.items(&node).len() - had;
                    updates.push(Update::Paged { node, added });
                }
            }
            ServerFrame::File {
                node,
                path,
                end,
                lines,
            } => {
                self.reading.remove(&(node.clone(), path.clone()));
                self.replica.put_file(&node, path, &end, lines);
                updates.push(Update::Content { node });
            }
            ServerFrame::Screen { node, screen } => {
                if self.subscriptions.contains_key(&node) {
                    self.replica.put_screen(&node, *screen);
                    updates.push(Update::Screen { node });
                }
            }
            ServerFrame::Scrollback { node, lines } => {
                self.replica.put_scrollback(&node, Some(lines));
                updates.push(Update::Scrollback { node });
            }
            ServerFrame::Attachment { name, data } => {
                updates.push(Update::Attachment { name, data });
            }
            ServerFrame::SlashCommands {
                harness,
                cwd,
                commands,
            } => {
                self.slash.insert((harness, cwd), commands);
                updates.push(Update::SlashCommands);
            }
            ServerFrame::Done { command, created } => {
                self.pending.remove(&command);
                updates.push(Update::Done { command, created });
            }
            ServerFrame::Failed { command, error } => {
                self.pending.remove(&command);
                updates.push(Update::Failed { command, error });
            }
            // Welcome and Refused are the socket thread's business.
            _ => {}
        }
    }

    fn load(&mut self, mut detail: NodeDetail, updates: &mut Vec<Update>) {
        let node = detail.node.clone();
        if !self.subscriptions.contains_key(&node) {
            return;
        }
        self.loading.remove(&node);
        // A reload brings only the newest page: keep the older ones already
        // paged in, if the two still overlap.
        let old = self.replica.content(&node);
        if let (Some(old), Some(first)) = (old, detail.items.first())
            && let mut items = old.before(&first.id)
            && !items.is_empty()
        {
            items.append(&mut detail.items);
            detail.items = items;
            detail.more_before = old.more_before();
        }
        self.replica.load(detail);
        updates.push(Update::Content { node });
    }

    #[allow(unreachable_patterns)]
    fn apply(&mut self, envelope: Envelope, updates: &mut Vec<Update>) {
        if envelope.seq.is_some_and(|seq| seq <= self.replica.seq()) {
            return;
        }
        // Content is kept only for subscribed nodes, and the detail that is on
        // its way includes whatever arrives before it.
        let content = content_of(&envelope.event).cloned();
        let ignored = content.as_ref().is_some_and(|node| {
            !self.subscriptions.contains_key(node)
                || (self.loading.contains(node) && self.replica.content(node).is_none())
        });
        let existed = match &envelope.event {
            Event::ItemAdded { node, item } | Event::ItemUpdated { node, item } => self
                .replica
                .content(node)
                .is_some_and(|c| c.item(&item.id).is_some()),
            _ => false,
        };
        if let Event::CommentAdded { comment } = &envelope.event
            && matches!(comment.author, Actor::Agent { .. })
        {
            updates.push(Update::Commented {
                node: comment.node.clone(),
            });
        }
        self.replica.apply(&envelope);
        // A request that was never answered may be made again of new changes.
        if let Event::ChangesChanged { node, .. } = &envelope.event {
            self.reading.retain(|(n, _)| n != node);
        }
        if ignored {
            if let Some(node) = content {
                self.replica.unload(&node);
            }
            return;
        }
        let update = match envelope.event {
            Event::NodeRemoved { .. } => {
                let gone: Vec<NodeId> = self
                    .subscriptions
                    .keys()
                    .filter(|n| self.replica.node(n).is_none())
                    .cloned()
                    .collect();
                for node in gone {
                    self.forget(&node);
                    self.request(Request::Unsubscribe(node));
                }
                Update::Tree
            }
            Event::NodeAdded { .. }
            | Event::NodeRenamed { .. }
            | Event::NodeMoved { .. }
            | Event::NodePinned { .. }
            | Event::NodeMarked { .. }
            | Event::NodeArchived { .. }
            | Event::WidgetUpdated { .. }
            | Event::TerminalStatusChanged { .. }
            | Event::AgentStatusChanged { .. }
            | Event::AgentSeen { .. }
            | Event::AgentConfigured { .. }
            // An agent's jobs are part of its node.
            | Event::JobChanged { .. } => Update::Tree,
            Event::UsageUpdated { node, .. } => Update::Usage { node },
            Event::AgentStepped { node, .. } => Update::Step { node },
            Event::AskOpened { .. } | Event::AskResolved { .. } => Update::Inbox,
            Event::ScheduleSaved { .. } | Event::ScheduleRemoved { .. } => Update::Schedules,
            Event::StartOptionsChanged { .. } => Update::StartOptions,
            Event::ItemAdded { node, item } | Event::ItemUpdated { node, item } => {
                if existed {
                    Update::ItemChanged {
                        node,
                        item: item.id,
                    }
                } else {
                    Update::ItemAdded {
                        node,
                        item: item.id,
                    }
                }
            }
            Event::TextAppended { node, item, text } => Update::TextAppended { node, item, text },
            _ => match content {
                Some(node) => Update::Content { node },
                None => return,
            },
        };
        updates.push(update);
    }
}

/// The node whose subscribed content an event changes.
fn content_of(event: &Event) -> Option<&NodeId> {
    match event {
        Event::ItemAdded { node, .. }
        | Event::ItemUpdated { node, .. }
        | Event::TextAppended { node, .. }
        | Event::NoteRevised { node, .. }
        | Event::CommentReplied { node, .. }
        | Event::CommentResolved { node, .. }
        | Event::CommentReopened { node, .. }
        | Event::TurnStarted { node, .. }
        | Event::TurnFinished { node, .. }
        | Event::ReviewChanged { node, .. }
        | Event::ReviewDecided { node, .. }
        | Event::ChangesChanged { node, .. }
        | Event::FileViewed { node, .. }
        | Event::CommentDelivered { node, .. }
        | Event::CommentQueued { node, .. }
        | Event::CommentReturned { node, .. } => Some(node),
        Event::CommentAdded { comment } => Some(&comment.node),
        _ => None,
    }
}

fn error(code: ErrorCode, message: impl Into<String>) -> Error {
    Error {
        code,
        message: message.into(),
    }
}
