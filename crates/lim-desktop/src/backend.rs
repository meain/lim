//! Where the replica comes from: a Lim server through `lim-client`, or the
//! fixture for `--demo` and the tests. Both report changes as the same updates.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use lim_client::{Client, Endpoint, LocalServer, Update};
use lim_core::Replica;
use lim_proto::{
    Command, CommandId, Envelope, Event, HarnessOption, ItemBody, NodeId, NodeKind, Role,
    StartOptions,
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
    pub fn prepare(&self) -> Result<Endpoint, String> {
        if self.url.is_none() {
            let mut args = vec![
                "--data-dir".to_owned(),
                self.data_dir.display().to_string(),
                "--port".to_owned(),
                self.port.to_string(),
            ];
            if self.fake {
                args.push("--fake".to_owned());
            }
            lim_client::ensure_server(&LocalServer {
                binary: self.server_bin.clone(),
                args,
                address: SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)),
            })
            .map_err(|e| e.message)?;
        }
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
        let harnesses = [("claude-code", "Claude Code"), ("opencode", "OpenCode")]
            .map(|(id, label)| HarnessOption {
                id: id.into(),
                label: label.into(),
                ..HarnessOption::default()
            })
            .into();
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
            | Event::ReviewDecided { node, .. }
            | Event::ChangesChanged { node, .. }
            | Event::FileViewed { node, .. }
            | Event::CommentDelivered { node, .. }
            | Event::ReviewChanged { node, .. } => Update::Content { node: node.clone() },
            Event::CommentAdded { comment } => Update::Content {
                node: comment.node.clone(),
            },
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
