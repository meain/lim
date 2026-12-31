#![allow(dead_code)]

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lim_harness::fake::{FakeHarness, Step};
use lim_harness::{Error, Harness, Session, SessionSpec, Sink};
use lim_proto::*;
use lim_server::{Config, NetHandle, Server, Settings};
use tokio_tungstenite::tungstenite::{Message, WebSocket};

pub const TOKEN: &str = "secret";

/// A fake harness that remembers what it was asked to start.
pub struct Recording {
    fake: FakeHarness,
    pub specs: Mutex<Vec<SessionSpec>>,
}

impl Harness for Recording {
    fn info(&self) -> HarnessRef {
        self.fake.info()
    }
    fn capabilities(&self) -> Capabilities {
        self.fake.capabilities()
    }
    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error> {
        self.specs.lock().unwrap().push(spec.clone());
        self.fake.start(spec, sink)
    }
}

pub struct World {
    pub dir: tempfile::TempDir,
    pub work: PathBuf,
}

pub fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let work = work.canonicalize().unwrap();
    World { dir, work }
}

impl World {
    pub fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub fn config(&self) -> Config {
        Config {
            data_dir: self.data(),
            listen: "127.0.0.1:0".parse().unwrap(),
            token: TOKEN.into(),
            settings: Settings::default(),
            mcp_command: Some(env!("CARGO_BIN_EXE_lim-server").into()),
            unavailable: Default::default(),
        }
    }

    pub fn open(&self, script: Vec<Vec<Step>>) -> (Server, Arc<Recording>) {
        let harness = Arc::new(Recording {
            fake: FakeHarness::new(script),
            specs: Mutex::default(),
        });
        let server = Server::open(self.config(), vec![harness.clone()]).unwrap();
        (server, harness)
    }
}

pub fn id() -> CommandId {
    CommandId::new(uuid::Uuid::new_v4().to_string())
}

pub fn run(server: &Server, command: Command) -> Option<NodeId> {
    server.execute(id(), command, Actor::User).unwrap()
}

pub fn fail(server: &Server, command: Command) -> ErrorCode {
    server.execute(id(), command, Actor::User).unwrap_err().code
}

pub fn add(server: &Server, parent: Option<&NodeId>, title: &str, node: NewNode) -> NodeId {
    run(
        server,
        Command::AddNode {
            parent: parent.cloned(),
            index: None,
            title: title.into(),
            node,
        },
    )
    .unwrap()
}

pub fn note(server: &Server, parent: Option<&NodeId>, title: &str) -> NodeId {
    add(
        server,
        parent,
        title,
        NewNode::Note {
            markdown: String::new(),
        },
    )
}

pub fn agent(server: &Server, cwd: &Path, prompt: Option<&str>) -> NodeId {
    add(
        server,
        None,
        "Agent",
        NewNode::Agent(StartAgent {
            harness: "fake".into(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: prompt.map(Into::into),
            model: None,
            mode: None,
            effort: None,
        }),
    )
}

pub fn prompt(server: &Server, node: &NodeId, text: &str) {
    run(
        server,
        Command::Prompt {
            node: node.clone(),
            text: text.into(),
        },
    );
}

pub fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn status(server: &Server, node: &NodeId) -> AgentStatus {
    server
        .replica()
        .node(node)
        .unwrap()
        .agent()
        .unwrap()
        .status
        .clone()
}

pub fn wait_status(server: &Server, node: &NodeId, wanted: AgentStatus) {
    until(&format!("{wanted:?}"), || {
        (status(server, node) == wanted).then_some(())
    });
}

pub fn detail(server: &Server, node: &NodeId) -> NodeDetail {
    server.detail(node).unwrap().unwrap()
}

/// Waits for `count` finished turns and an idle agent.
pub fn turns(server: &Server, node: &NodeId, count: usize) -> Vec<Turn> {
    until("turns", || {
        let turns = detail(server, node).turns;
        (turns.iter().filter(|t| t.ended_at.is_some()).count() >= count
            && status(server, node) == AgentStatus::Idle)
            .then_some(turns)
    })
}

pub fn ask(server: &Server, node: &NodeId) -> Ask {
    until("an ask", || server.replica().ask_of(node).cloned())
}

pub fn messages(server: &Server, node: &NodeId) -> Vec<(Role, String)> {
    detail(server, node)
        .items
        .into_iter()
        .filter_map(|i| match i.body {
            ItemBody::Message { role, text } => Some((role, text)),
            _ => None,
        })
        .collect()
}

pub fn permission() -> Step {
    let option = |id: &str, kind| PermissionOption {
        id: id.into(),
        label: id.into(),
        kind,
    };
    Step::Ask {
        kind: AskKind::Permission {
            title: "Run it?".into(),
            detail: None,
            tool: None,
            options: vec![
                option("allow", PermissionKind::AllowOnce),
                option("deny", PermissionKind::RejectOnce),
            ],
        },
        reject: Some("deny".into()),
    }
}

pub fn say(text: &str) -> Step {
    Step::Say(vec![text.into()])
}

pub fn write(path: &str, contents: &str) -> Step {
    Step::Write {
        path: path.into(),
        contents: contents.into(),
    }
}

pub struct Client {
    ws: WebSocket<TcpStream>,
}

impl Client {
    pub fn raw(net: &NetHandle, hello: Hello) -> Self {
        let addr = net.addrs()[0];
        let stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let (ws, _) =
            tokio_tungstenite::tungstenite::client(format!("ws://{addr}"), stream).unwrap();
        let mut client = Self { ws };
        client.send(ClientFrame::Hello(hello));
        client
    }

    pub fn connect(net: &NetHandle, last_seq: Option<Seq>) -> Self {
        Self::raw(
            net,
            Hello {
                protocol: PROTOCOL_VERSION,
                token: TOKEN.into(),
                client: "test".into(),
                last_seq,
            },
        )
    }

    pub fn send(&mut self, frame: ClientFrame) {
        let text = serde_json::to_string(&frame).unwrap();
        self.ws.send(Message::text(text)).unwrap();
    }

    pub fn next(&mut self) -> ServerFrame {
        loop {
            if let Message::Text(text) = self.ws.read().unwrap() {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// Reads until `pick` takes a frame.
    pub fn find<T>(&mut self, mut pick: impl FnMut(ServerFrame) -> Option<T>) -> T {
        loop {
            if let Some(found) = pick(self.next()) {
                return found;
            }
        }
    }

    pub fn snapshot(&mut self) -> Snapshot {
        self.find(|f| match f {
            ServerFrame::Snapshot { snapshot } => Some(*snapshot),
            _ => None,
        })
    }

    pub fn command(&mut self, command: Command) -> CommandId {
        let id = id();
        self.send(ClientFrame::Command {
            id: id.clone(),
            command: command.into(),
        });
        id
    }

    /// `Done` or `Failed` for `id`.
    pub fn outcome(&mut self, id: &CommandId) -> Result<Option<NodeId>, ErrorCode> {
        self.find(|f| match f {
            ServerFrame::Done { command, created } if command == *id => Some(Ok(created)),
            ServerFrame::Failed { command, error } if command == *id => Some(Err(error.code)),
            _ => None,
        })
    }
}
