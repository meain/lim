//! Where the replica comes from: a Lim server through `lim-client`, or the
//! fixture for `--demo` and the tests. Both report changes as the same updates.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use lim_client::{Client, Endpoint, LocalServer, Update};
use lim_core::Replica;
use lim_proto::{
    Command, CommandId, Envelope, Event, HarnessOption, ItemBody, NodeId, NodeKind, Role,
    SlashCommand, StartOptions,
};

use crate::fixture::Fixture;

/// How to reach, and if need be start, the server.
#[derive(Clone, Debug)]
pub struct Target {
    pub data_dir: PathBuf,
    pub port: u16,
    /// A server elsewhere: it is not started from here.
    pub url: Option<String>,
    pub server_bin: PathBuf,
    /// Start it with its scripted agent.
    pub fake: bool,
}

impl Target {
    /// Starts the server unless it is up, then reads its token. Blocks.
    pub fn prepare(&self) -> Result<Prepared, String> {
        let outdated = match self.url {
            None => !self.start_server(None)? && self.built_differently(),
            Some(_) => false,
        };
        let endpoint = self.endpoint()?;
        Ok(Prepared { endpoint, outdated })
    }

    /// Replaces the running server with this app's own, stopping its agents.
    /// Blocks.
    pub fn restart_server(&self) -> Result<(), String> {
        // Kept, so that a phone let in by `--listen` can still get in.
        let listen = std::fs::read_to_string(self.data_dir.join("listen"))
            .ok()
            .and_then(|s| s.trim().parse::<SocketAddr>().ok())
            .filter(|a| !a.ip().is_loopback());
        lim_client::stop_server(self.address()).map_err(|e| e.message)?;
        self.start_server(listen).map(drop)
    }

    fn address(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.port))
    }

    /// Returns whether it had to be started.
    fn start_server(&self, listen: Option<SocketAddr>) -> Result<bool, String> {
        let mut args = vec![
            "--data-dir".to_owned(),
            self.data_dir.display().to_string(),
            "--port".to_owned(),
            self.port.to_string(),
        ];
        if self.fake {
            args.push("--fake".to_owned());
        }
        if let Some(listen) = listen {
            args.extend(["--listen".to_owned(), listen.to_string()]);
        }
        // Asking the shell takes a while, and only a new server needs it.
        let env = if bundled() && !lim_client::server_listening(self.address()) {
            lim_client::login_environment()
        } else {
            Vec::new()
        };
        lim_client::ensure_server(&LocalServer {
            binary: self.server_bin.clone(),
            args,
            env,
            address: self.address(),
        })
        .map_err(|e| e.message)
    }

    /// Whether the running server is from another build than this packaged app.
    fn built_differently(&self) -> bool {
        lim_proto::BUILD.is_some_and(|mine| {
            std::fs::read_to_string(self.data_dir.join("build"))
                .map_or(true, |theirs| theirs.trim() != mine)
        })
    }

    fn endpoint(&self) -> Result<Endpoint, String> {
        let token = lim_client::read_token(&self.data_dir).map_err(|e| e.message)?;
        Ok(Endpoint {
            url: self
                .url
                .clone()
                .unwrap_or_else(|| format!("ws://127.0.0.1:{}", self.port)),
            token,
            client: "desktop".into(),
        })
    }

    /// What `lim-server pair` says: the URL and token another device uses.
    pub fn pair(&self) -> Result<String, String> {
        let out = std::process::Command::new(&self.server_bin)
            .arg("pair")
            .arg("--data-dir")
            .arg(&self.data_dir)
            .args(["--port", &self.port.to_string()])
            .output()
            .map_err(|e| format!("cannot run {}: {e}", self.server_bin.display()))?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_owned();
        if !out.status.success() {
            return Err(text(&out.stderr));
        }
        Ok(format!("{}\n\n{}", text(&out.stdout), text(&out.stderr)))
    }
}

/// A server to connect to.
pub struct Prepared {
    pub endpoint: Endpoint,
    /// It was already running, from an older build of the app.
    pub outdated: bool,
}

/// Whether this program is inside a macOS app bundle.
pub fn bundled() -> bool {
    cfg!(target_os = "macos")
        && std::env::current_exe()
            .is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"))
}

/// The server binary: beside this one, else whatever `PATH` has.
pub fn find_server() -> PathBuf {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("lim-server")))
        .filter(|p| p.is_file());
    beside.unwrap_or_else(|| "lim-server".into())
}

/// The fixture, answering at once.
pub struct Demo {
    fixture: Fixture,
    replica: Replica,
    updates: Vec<Update>,
    /// A reply being streamed, one event per tick.
    streaming: VecDeque<Event>,
    commands: u64,
    /// What was typed into terminals, for the tests.
    pub(crate) typed: Vec<(NodeId, String)>,
}

impl Demo {
    pub fn new() -> Self {
        let mut fixture = Fixture::default();
        let replica = fixture.replica();
        Self {
            fixture,
            replica,
            updates: vec![Update::Connected, Update::Reset],
            streaming: VecDeque::new(),
            commands: 0,
            typed: Vec::new(),
        }
    }

    pub fn start_options() -> StartOptions {
        let harnesses =
            [("claude-code", "Claude Code"), ("opencode", "OpenCode")].map(|(id, label)| {
                HarnessOption {
                    id: id.into(),
                    label: label.into(),
                    ..HarnessOption::default()
                }
            });
        let mut harnesses = Vec::from(harnesses);
        harnesses[0].modes = [("default", "Ask first"), ("auto", "Auto")]
            .map(|(id, label)| lim_proto::Choice {
                id: id.into(),
                label: label.into(),
            })
            .into();
        harnesses[0].last_mode = Some("auto".into());
        let choices = |all: &[(&str, &str)]| {
            let choice = |(id, label): &(&str, &str)| lim_proto::Choice {
                id: (*id).into(),
                label: (*label).into(),
            };
            all.iter().map(choice).collect::<Vec<_>>()
        };
        harnesses[0].models = choices(&[("opus", "Opus"), ("sonnet", "Sonnet")]);
        harnesses[0].efforts = choices(&[("medium", "Medium"), ("high", "High")]);
        StartOptions {
            harnesses,
            ..StartOptions::default()
        }
    }

    pub fn apply(&mut self, envelope: &Envelope) {
        let existed = match &envelope.event {
            Event::ItemAdded { node, item } | Event::ItemUpdated { node, item } => self
                .replica
                .content(node)
                .is_some_and(|c| c.item(&item.id).is_some()),
            _ => false,
        };
        self.replica.apply(envelope);
        let update = match &envelope.event {
            Event::ItemAdded { node, item } | Event::ItemUpdated { node, item } => {
                let (node, item) = (node.clone(), item.id.clone());
                if existed {
                    Update::ItemChanged { node, item }
                } else {
                    Update::ItemAdded { node, item }
                }
            }
            Event::TextAppended { node, item, text } => Update::TextAppended {
                node: node.clone(),
                item: item.clone(),
                text: text.clone(),
            },
            Event::AskOpened { .. } | Event::AskResolved { .. } => Update::Inbox,
            Event::ScheduleSaved { .. } | Event::ScheduleRemoved { .. } => Update::Schedules,
            Event::NoteRevised { node, .. }
            | Event::CommentReplied { node, .. }
            | Event::CommentResolved { node, .. }
            | Event::CommentReopened { node, .. }
            | Event::ReviewDecided { node, .. }
            | Event::ChangesChanged { node, .. }
            | Event::FileViewed { node, .. }
            | Event::CommentDelivered { node, .. }
            | Event::CommentQueued { node, .. }
            | Event::CommentReturned { node, .. }
            | Event::ReviewChanged { node, .. } => Update::Content { node: node.clone() },
            Event::CommentAdded { comment } => {
                if matches!(comment.author, lim_proto::Actor::Agent { .. }) {
                    let node = comment.node.clone();
                    self.updates.push(Update::Commented { node });
                }
                Update::Content {
                    node: comment.node.clone(),
                }
            }
            Event::UsageUpdated { node, .. } => Update::Usage { node: node.clone() },
            Event::AgentStepped { node, .. } => Update::Step { node: node.clone() },
            _ => Update::Tree,
        };
        self.updates.push(update);
    }

    fn send(&mut self, command: Command) -> CommandId {
        self.commands += 1;
        let id = CommandId::new(format!("demo-{}", self.commands));
        let mut told = None;
        let mut created = None;
        for envelope in self.fixture.execute(&self.replica, command) {
            match &envelope.event {
                Event::ItemAdded { node, item }
                    if matches!(
                        item.body,
                        ItemBody::Message {
                            role: Role::User,
                            ..
                        }
                    ) =>
                {
                    told = Some(node.clone())
                }
                Event::NodeAdded { node, .. } => created = Some(node.id.clone()),
                _ => {}
            }
            self.apply(&envelope);
        }
        if let Some(node) = &created
            && matches!(
                self.replica.node(node).map(|n| &n.kind),
                Some(NodeKind::Terminal(_))
            )
        {
            self.show_shell(node);
        }
        self.updates.push(Update::Done {
            command: id.clone(),
            created,
        });
        if let Some(node) = told {
            self.reply(&node);
        }
        id
    }

    /// A screen for a new terminal, with a little above it.
    fn show_shell(&mut self, node: &NodeId) {
        self.replica.load(Fixture::empty_detail(node));
        self.replica.put_screen(node, Fixture::screen());
    }

    fn scrollback(&mut self, node: &NodeId) {
        self.replica
            .put_scrollback(node, Some(Fixture::scrollback()));
        self.updates.push(Update::Scrollback { node: node.clone() });
    }

    /// Puts an event in, as if the server had made it.
    #[cfg(test)]
    pub(crate) fn apply_event(&mut self, event: Event) {
        let envelope = self.fixture.stamp(event);
        self.apply(&envelope);
    }

    /// Starts streaming a reply in a chat.
    pub fn reply(&mut self, node: &NodeId) {
        self.streaming = self.fixture.reply(node).into();
        self.tick();
    }

    pub fn streaming(&self) -> bool {
        !self.streaming.is_empty()
    }

    pub fn tick(&mut self) {
        if let Some(event) = self.streaming.pop_front() {
            let envelope = self.fixture.stamp(event);
            self.apply(&envelope);
        }
    }
}

pub enum Backend {
    /// The server is being started.
    Starting,
    /// It could not be.
    Failed(String),
    Live(Box<Client>),
    Demo(Box<Demo>),
}

impl Backend {
    pub fn replica(&self) -> Option<&Replica> {
        match self {
            Self::Live(c) => Some(c.replica()),
            Self::Demo(d) => Some(&d.replica),
            _ => None,
        }
    }

    pub fn send(&mut self, command: Command) -> Option<CommandId> {
        match self {
            Self::Live(c) => Some(c.send(command)),
            Self::Demo(d) => Some(d.send(command)),
            _ => None,
        }
    }

    pub fn subscribe(&mut self, node: &NodeId) {
        match self {
            Self::Live(c) => c.subscribe(node.clone()),
            // The fixture holds everything already.
            Self::Demo(d) => d.updates.push(Update::Content { node: node.clone() }),
            _ => {}
        }
    }

    pub fn unsubscribe(&mut self, node: &NodeId) {
        if let Self::Live(c) = self {
            c.unsubscribe(node);
        }
    }

    pub fn page(&mut self, node: &NodeId) {
        if let Self::Live(c) = self {
            c.page(node);
        }
    }

    /// Asks for an image sent with a message; `false` if it cannot be asked
    /// for now. The fixture has none to give.
    pub fn attachment(&mut self, name: &str) -> bool {
        matches!(self, Self::Live(c) if c.attachment(name))
    }

    /// Asks for a changed file in full. The fixture has none to give.
    pub fn file(&mut self, node: &NodeId, path: &str) {
        if let Self::Live(c) = self {
            c.file(node, path);
        }
    }

    pub fn input(&mut self, node: &NodeId, data: String) {
        match self {
            Self::Live(c) => c.input(node, data),
            Self::Demo(d) => d.typed.push((node.clone(), data)),
            _ => {}
        }
    }

    pub fn resize(&mut self, node: &NodeId, rows: u16, cols: u16) {
        if let Self::Live(c) = self {
            c.resize(node, rows, cols);
        }
    }

    pub fn scrollback(&mut self, node: &NodeId) {
        match self {
            Self::Live(c) => c.scrollback(node),
            Self::Demo(d) => d.scrollback(node),
            _ => {}
        }
    }

    /// Asks for the `/` commands of a harness in a directory.
    pub fn follow_slash_commands(&mut self, harness: &str, cwd: &str) {
        if let Self::Live(c) = self {
            c.follow_slash_commands(harness, cwd);
        }
    }

    pub fn slash_commands(&self, harness: &str, cwd: &str) -> &[SlashCommand] {
        match self {
            Self::Live(c) => c.slash_commands(harness, cwd),
            Self::Demo(d) => d.fixture.slash_commands(harness),
            _ => &[],
        }
    }

    pub fn drop_scrollback(&mut self, node: &NodeId) {
        match self {
            Self::Live(c) => c.drop_scrollback(node),
            Self::Demo(d) => d.replica.put_scrollback(node, None),
            _ => {}
        }
    }

    pub fn poll(&mut self) -> Vec<Update> {
        match self {
            Self::Live(c) => c.poll(),
            Self::Demo(d) => std::mem::take(&mut d.updates),
            _ => Vec::new(),
        }
    }
}
