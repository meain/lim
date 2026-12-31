//! The Lim server: the only writer of state.
//!
//! It owns the event log (SQLite), checks commands, applies the resulting events
//! to a [`lim_core::Replica`] and broadcasts them.

mod agent;
mod attachment;
mod commands;
pub mod config;
pub mod demo;
mod git;
mod mcp;
mod net;
mod options;
mod remote;
mod review;
mod schedule;
mod store;
mod terminal;

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lim_core::Replica;
use lim_harness::Harness;
use lim_proto::*;

pub use config::Settings;
pub use mcp::run_shim;
pub use net::NetHandle;
pub use remote::{Device, Invite, Reach, devices, invite, unpair};

#[derive(Clone, Debug)]
pub struct Config {
    /// Holds the database, blobs, snapshots and token.
    pub data_dir: PathBuf,
    /// Loopback unless the user opts in to the network. A loopback listener on
    /// the same port is always added for local clients.
    pub listen: SocketAddr,
    pub token: String,
    pub settings: Settings,
    /// The program agents run as `<program> mcp`; this executable when `None`.
    pub mcp_command: Option<PathBuf>,
    /// Harnesses that cannot be started, with why, by id.
    pub unavailable: std::collections::BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct Server {
    inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub(crate) config: Config,
    pub(crate) harnesses: Vec<Arc<dyn Harness>>,
    state: Mutex<State>,
    /// Where `lim-server mcp` shims connect.
    pub(crate) mcp_addr: SocketAddr,
    stopping: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
    /// One lock per shadow repository.
    pub(crate) git_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>,
    lock: File,
}

pub(crate) struct State {
    pub(crate) store: store::Store,
    /// Tree, inbox and schedules; content stays in the database.
    pub(crate) replica: Replica,
    pub(crate) subscribers: Vec<net::Subscriber>,
    listeners: Vec<Listener>,
    pub(crate) actors: HashMap<NodeId, ActorHandle>,
    /// Items still being streamed, with the text so far.
    pub(crate) live: HashMap<ItemId, (NodeId, Item)>,
    /// Text not yet sent; flushed about every 30 ms and before any other event.
    pending: Vec<(NodeId, ItemId, String)>,
    /// MCP tokens of running sessions.
    pub(crate) grants: HashMap<String, mcp::Grant>,
    /// Reviews being generated, by node, with their diff hash.
    pub(crate) reviewing: HashMap<NodeId, String>,
    /// Agents that asked to be archived when their turn ends.
    pub(crate) leaving: HashSet<NodeId>,
    /// The terminals that are running.
    pub(crate) terminals: HashMap<NodeId, Arc<terminal::Terminal>>,
}

pub(crate) struct ActorHandle {
    pub(crate) tx: Sender<agent::Msg>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) fn now() -> Timestamp {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    Timestamp(since.map_or(0, |d| d.as_millis() as i64))
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub(crate) fn error(code: ErrorCode, message: impl Into<String>) -> Error {
    Error {
        code,
        message: message.into(),
    }
}

pub(crate) fn internal(e: impl std::fmt::Display) -> Error {
    error(ErrorCode::Internal, e.to_string())
}

/// Events every client gets; the rest go to subscribers of their node.
pub(crate) fn content_node(event: &Event) -> Option<&NodeId> {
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
        // A thread an agent starts is news whether or not its note is open.
        Event::CommentAdded { comment } if matches!(comment.author, Actor::Agent { .. }) => None,
        Event::CommentAdded { comment } => Some(&comment.node),
        _ => None,
    }
}

type Listener = Box<dyn Fn(&Envelope) + Send>;
type Side = Box<dyn FnOnce(&rusqlite::Connection) -> rusqlite::Result<()>>;

impl State {
    /// Stores `events` and `side` in one transaction, then applies and
    /// broadcasts them.
    pub(crate) fn commit(
        &mut self,
        events: Vec<Event>,
        command: Option<&CommandId>,
        side: Vec<Side>,
    ) -> Result<(), Error> {
        self.flush();
        if events.is_empty() && side.is_empty() {
            return Ok(());
        }
        let at = now();
        match self
            .store
            .write(&mut self.replica, at, command, events, side)
        {
            Ok(envelopes) => {
                for envelope in &envelopes {
                    self.broadcast(envelope);
                }
                Ok(())
            }
            Err(e) => {
                // The transaction rolled back; drop what the replica took in.
                self.replica = self.store.load().map_err(internal)?;
                Err(internal(e))
            }
        }
    }

    /// Queues a chunk of streamed text.
    pub(crate) fn append_text(&mut self, node: &NodeId, item: &ItemId, text: &str) {
        match self.pending.last_mut() {
            Some((n, i, t)) if n == node && i == item => t.push_str(text),
            _ => self
                .pending
                .push((node.clone(), item.clone(), text.to_owned())),
        }
    }

    pub(crate) fn flush(&mut self) {
        for (node, item, text) in std::mem::take(&mut self.pending) {
            let event = Event::TextAppended { node, item, text };
            self.broadcast(&Envelope::new(None, now(), event));
        }
    }

    fn broadcast(&mut self, envelope: &Envelope) {
        for listener in &self.listeners {
            listener(envelope);
        }
        self.subscribers.retain_mut(|s| s.send_event(envelope));
    }

    /// Keeps the `/` commands an agent reported, and tells who asked for them.
    pub(crate) fn learn_slash_commands(
        &mut self,
        harness: &str,
        cwd: &str,
        commands: &[SlashCommand],
    ) {
        match self.store.slash_commands(harness, cwd) {
            Ok(known) if known == commands => return,
            _ => {}
        }
        if let Err(e) = self.store.save_slash_commands(harness, cwd, commands) {
            eprintln!("lim-server: commands of {harness}: {e}");
        }
        self.subscribers
            .retain(|s| s.send_slash_commands(harness, cwd, commands));
    }

    /// Sends subscribers what changed on a terminal's screen.
    pub(crate) fn send_screen(&mut self, node: &NodeId) {
        let Some(terminal) = self.terminals.get(node) else {
            return;
        };
        let update = terminal.update();
        self.subscribers
            .retain_mut(|s| s.send_screen(node, update.as_ref(), || terminal.full()));
    }

    /// The same for a screen no terminal is behind.
    pub(crate) fn send_saved(&mut self, node: &NodeId, saved: &terminal::Saved) {
        let screen = saved.screen();
        self.subscribers
            .retain_mut(|s| s.send_screen(node, Some(&screen), || Some(screen.clone())));
    }

    fn flush_screens(&mut self) {
        for node in self.terminals.keys().cloned().collect::<Vec<_>>() {
            self.send_screen(&node);
        }
    }

    pub(crate) fn detail(&mut self, node: &NodeId) -> Result<Option<NodeDetail>, Error> {
        self.flush();
        let Some(found) = self.replica.node(node) else {
            return Ok(None);
        };
        let mut detail = self.store.detail(node).map_err(internal)?;
        for item in &mut detail.items {
            if let Some((_, live)) = self.live.get(&item.id) {
                *item = live.clone();
            }
        }
        match &found.kind {
            NodeKind::File { path } => {
                let cwd = self.replica.path(node).iter().rev().find_map(|n| n.agent());
                let cwd = cwd.map(|a| PathBuf::from(&a.cwd));
                detail.note = Some(NoteDoc {
                    revision: 0,
                    markdown: read_file(
                        &config::expand(path),
                        cwd.as_deref(),
                        // A page cut short does not draw as itself.
                        if found.kind.is_page() {
                            mcp::MAX_ARTIFACT
                        } else {
                            1 << 20
                        },
                    ),
                });
            }
            NodeKind::Artifact { mime, .. } if !mime.starts_with("text/") => detail.note = None,
            _ => {}
        }
        Ok(Some(detail))
    }
}

fn read_file(path: &Path, cwd: Option<&Path>, most: u64) -> String {
    let path = match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_owned(),
    };
    let read = || -> std::io::Result<Vec<u8>> {
        use std::io::Read as _;
        if !std::fs::metadata(&path)?.is_file() {
            return Err(std::io::Error::other("not a regular file"));
        }
        let mut bytes = Vec::new();
        File::open(&path)?.take(most).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    match read() {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) => format!("Could not read {}: {e}", path.display()),
    }
}

impl Inner {
    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the database consistent.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    pub(crate) fn harness(&self, id: &str) -> Option<Arc<dyn Harness>> {
        self.harnesses.iter().find(|h| h.info().id == id).cloned()
    }

    /// The harnesses a client may pick from, the default first.
    pub(crate) fn offered(&self) -> Vec<HarnessRef> {
        let settings = &self.config.settings;
        let mut all: Vec<_> = self.harnesses.iter().map(|h| h.info()).collect();
        // The scripted reviewer of `--fake` is not something to start.
        all.retain(|h| h.id != "fake-reviewer");
        all.sort_by_key(|h| settings.default_harness.as_ref() != Some(&h.id));
        all
    }

    pub(crate) fn keep(&self, thread: JoinHandle<()>) {
        let mut threads = self.threads.lock().expect("not poisoned");
        threads.retain(|t| !t.is_finished());
        threads.push(thread);
    }
}

impl Server {
    /// Opens the storage and marks agents that were running as interrupted.
    pub fn open(config: Config, harnesses: Vec<Arc<dyn Harness>>) -> Result<Self, Error> {
        private_dir(&config.data_dir).map_err(internal)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(config.data_dir.join("lock"))
            .map_err(internal)?;
        lock.try_lock().map_err(|_| {
            error(
                ErrorCode::Conflict,
                format!("another lim-server is using {}", config.data_dir.display()),
            )
        })?;
        let mut store = store::Store::open(&config.data_dir).map_err(internal)?;
        let replica = store.load().map_err(internal)?;
        let mcp_listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(internal)?;
        let inner = Arc::new(Inner {
            mcp_addr: mcp_listener.local_addr().map_err(internal)?,
            config,
            harnesses,
            state: Mutex::new(State {
                store,
                replica,
                subscribers: Vec::new(),
                listeners: Vec::new(),
                actors: HashMap::new(),
                live: HashMap::new(),
                pending: Vec::new(),
                grants: HashMap::new(),
                reviewing: HashMap::new(),
                leaving: HashSet::new(),
                terminals: HashMap::new(),
            }),
            stopping: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
            git_locks: Mutex::new(HashMap::new()),
            lock,
        });
        agent::recover(&inner)?;
        terminal::recover(&inner)?;
        {
            let mut state = inner.state();
            let changed = options::refresh(&inner, &state, None, None, None);
            state.commit(changed.into_iter().collect(), None, Vec::new())?;
        }
        inner.keep(mcp::serve(Arc::downgrade(&inner), mcp_listener));
        inner.keep(ticker(Arc::downgrade(&inner)));
        Ok(Self { inner })
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    pub fn harnesses(&self) -> &[Arc<dyn Harness>] {
        &self.inner.harnesses
    }

    /// A copy of the tree, inbox and schedules.
    pub fn replica(&self) -> Replica {
        self.inner.state().replica.clone()
    }

    /// Runs one command once, however often its id is sent. Returns the node it made.
    pub fn execute(
        &self,
        id: CommandId,
        command: Command,
        by: Actor,
    ) -> Result<Option<NodeId>, Error> {
        commands::execute(&self.inner, id, command, by)
    }

    pub fn snapshot(&self, subscribed: &[NodeId]) -> Result<Snapshot, Error> {
        let mut state = self.inner.state();
        let mut snapshot = state.replica.snapshot([]);
        snapshot.harnesses = self.inner.offered();
        for node in subscribed {
            snapshot.details.extend(state.detail(node)?);
        }
        Ok(snapshot)
    }

    /// A node's content, with the newest page of its transcript.
    pub fn detail(&self, node: &NodeId) -> Result<Option<NodeDetail>, Error> {
        self.inner.state().detail(node)
    }

    /// Calls `listener` with every event from now on. It runs under the state
    /// lock, so it must only queue.
    pub fn listen(&self, listener: Box<dyn Fn(&Envelope) + Send>) -> Result<(), Error> {
        self.inner.state().listeners.push(listener);
        Ok(())
    }

    /// Serves WebSocket clients on [`Config::listen`] in the background.
    pub fn start_net(&self) -> Result<NetHandle, Error> {
        self.start_net_reaching(Reach::Anywhere)
    }

    /// As [`Server::start_net`], saying how far paired devices are served.
    pub fn start_net_reaching(&self, reach: Reach) -> Result<NetHandle, Error> {
        net::start(self.inner.clone(), reach)
    }

    /// Serves until the process is stopped.
    pub fn run(&self) -> Result<(), Error> {
        let net = self.start_net()?;
        net.wait();
        Ok(())
    }

    /// Starts the schedules that are due at `at`.
    pub fn tick(&self, at: Timestamp) {
        schedule::tick(&self.inner, at);
        commands::wake(&self.inner, at);
    }

    /// Stops every thread without recording anything, as a killed process
    /// would, and releases the data directory once the last handle is dropped.
    pub fn shutdown(self) {
        self.inner.stopping.store(true, Ordering::SeqCst);
        terminal::shutdown(&self.inner);
        // Wakes the MCP accept loop.
        let _ = std::net::TcpStream::connect(self.inner.mcp_addr);
        let actors: Vec<_> = {
            let mut state = self.inner.state();
            state.subscribers.clear();
            state.listeners.clear();
            state.grants.clear();
            state.actors.drain().map(|(_, a)| a).collect()
        };
        for mut actor in actors {
            let _ = actor.tx.send(agent::Msg::Shutdown);
            if let Some(t) = actor.thread.take() {
                let _ = t.join();
            }
        }
        let threads = std::mem::take(&mut *self.inner.threads.lock().expect("not poisoned"));
        for t in threads {
            let _ = t.join();
        }
        // Not only on close: a child being spawned may hold the descriptor.
        let _ = self.inner.lock.unlock();
    }
}

/// Flushes streamed text and runs the schedules.
fn ticker(inner: Weak<Inner>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut last_schedule = std::time::Instant::now() - Duration::from_secs(1);
        loop {
            std::thread::sleep(Duration::from_millis(30));
            let Some(inner) = inner.upgrade() else { break };
            if inner.stopping() {
                break;
            }
            let mut state = inner.state();
            state.flush();
            state.flush_screens();
            drop(state);
            if last_schedule.elapsed() >= Duration::from_secs(1) {
                last_schedule = std::time::Instant::now();
                let at = now();
                schedule::tick(&inner, at);
                commands::wake(&inner, at);
            }
        }
    })
}

pub(crate) fn private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

/// The token in `<data_dir>/token`, made on first use.
pub fn load_token(data_dir: &Path) -> std::io::Result<String> {
    use std::os::unix::fs::OpenOptionsExt as _;
    private_dir(data_dir)?;
    let path = data_dir.join("token");
    if let Ok(token) = std::fs::read_to_string(&path)
        && !token.trim().is_empty()
    {
        return Ok(token.trim().to_owned());
    }
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(token.as_bytes())?;
    Ok(token)
}

/// Ids of `root` and everything below it.
pub(crate) fn subtree(replica: &Replica, root: &NodeId) -> HashSet<NodeId> {
    let mut all = HashSet::new();
    let mut stack = vec![root.clone()];
    while let Some(id) = stack.pop() {
        stack.extend(replica.children(Some(&id)).iter().cloned());
        all.insert(id);
    }
    all
}
