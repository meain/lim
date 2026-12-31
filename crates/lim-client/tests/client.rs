//! Against a fake server that the test scripts frame by frame.

use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use lim_client::{Client, Endpoint, LocalServer, Update, ensure_server};
use lim_proto::*;
use tokio_tungstenite::tungstenite::{Message, WebSocket, accept};

const WAIT: Duration = Duration::from_secs(5);

struct Server(TcpListener);
struct Conn(WebSocket<TcpStream>);

impl Server {
    fn new() -> (Self, Client, Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (tx, rx) = channel();
        let endpoint = Endpoint {
            url,
            token: "secret".into(),
            client: "test".into(),
        };
        let wake = Box::new(move || {
            let _ = tx.send(());
        });
        let client = Client::connect(endpoint, wake).unwrap();
        (Self(listener), client, rx)
    }

    fn accept(&self) -> (Conn, Hello) {
        let (stream, _) = self.0.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut conn = Conn(accept(stream).unwrap());
        let ClientFrame::Hello(hello) = conn.recv() else {
            panic!("expected hello")
        };
        (conn, hello)
    }
}

impl Conn {
    fn recv(&mut self) -> ClientFrame {
        loop {
            if let Message::Text(text) = self.0.read().expect("frame") {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    fn send(&mut self, frame: ServerFrame) {
        let text = serde_json::to_string(&frame).unwrap();
        self.0.send(Message::text(text)).unwrap();
    }

    fn welcome(&mut self, resumed: bool) {
        self.send(ServerFrame::Welcome {
            protocol: PROTOCOL_VERSION,
            server: "fake".into(),
            resumed,
        });
    }

    fn snapshot(&mut self, seq: u64, ids: &[&str]) {
        self.send(ServerFrame::Snapshot {
            snapshot: Box::new(Snapshot {
                seq: Seq(seq),
                nodes: ids.iter().map(|id| node(id)).collect(),
                ..Snapshot::default()
            }),
        });
    }

    fn event(&mut self, seq: Option<u64>, event: Event) {
        let envelope = Envelope::new(seq.map(Seq), Timestamp(1), event);
        self.send(ServerFrame::Event {
            envelope: Box::new(envelope),
        });
    }

    fn detail(&mut self, id: &str, items: Vec<Item>, more_before: bool) {
        self.send(ServerFrame::Detail {
            detail: Box::new(NodeDetail {
                node: id.into(),
                items,
                more_before,
                note: None,
                comments: Vec::new(),
                turns: Vec::new(),
                review: None,
                changes: None,
                viewed: Vec::new(),
            }),
        });
    }
}

/// Polls until an update matches, and returns all seen.
fn until(client: &mut Client, wake: &Receiver<()>, f: impl Fn(&Update) -> bool) -> Vec<Update> {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        let updates = client.poll();
        let hit = updates.iter().any(&f);
        seen.extend(updates);
        if hit {
            return seen;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        wake.recv_timeout(left)
            .unwrap_or_else(|_| panic!("timed out; saw {seen:?}"));
    }
}

fn node(id: &str) -> Node {
    Node {
        id: id.into(),
        parent: None,
        title: id.into(),
        kind: NodeKind::Note,
        created_at: Timestamp(0),
        author: None,
        pinned: false,
        archived: false,
        mark: Default::default(),
    }
}

fn item(id: &str, text: &str) -> Item {
    Item {
        id: id.into(),
        turn: None,
        at: Timestamp(0),
        body: ItemBody::Message {
            role: Role::Agent,
            text: text.into(),
        },
        job: None,
    }
}

fn added(id: &str) -> Event {
    Event::NodeAdded {
        node: node(id),
        index: None,
    }
}

fn item_added(node: &str, id: &str, text: &str) -> Event {
    Event::ItemAdded {
        node: node.into(),
        item: item(id, text),
    }
}

fn texts(client: &Client, node: &str) -> Vec<String> {
    let items = client.replica().items(&node.into()).iter();
    items.map(|i| i.body.text().to_string()).collect()
}

fn content(u: &Update) -> bool {
    matches!(u, Update::Content { .. })
}

/// A connected client with node "a" subscribed and loaded.
fn subscribed(more_before: bool) -> (Server, Client, Receiver<()>, Conn) {
    let (server, mut client, wake) = Server::new();
    let (mut conn, hello) = server.accept();
    assert_eq!(hello.token, "secret");
    assert_eq!(hello.last_seq, None);
    conn.welcome(false);
    conn.snapshot(5, &["a"]);
    until(&mut client, &wake, |u| *u == Update::Reset);
    client.subscribe("a".into());
    assert_eq!(conn.recv(), ClientFrame::Subscribe { node: "a".into() });
    conn.detail("a", vec![item("i2", "two")], more_before);
    until(&mut client, &wake, content);
    (server, client, wake, conn)
}

#[test]
fn reconnects_and_catches_up() {
    let (server, mut client, wake, mut conn) = subscribed(false);
    conn.event(Some(6), added("b"));
    until(&mut client, &wake, |u| *u == Update::Tree);
    drop(conn);
    until(&mut client, &wake, |u| *u == Update::Disconnected);

    let (mut conn, hello) = server.accept();
    assert_eq!(hello.last_seq, Some(Seq(6)));
    conn.welcome(true);
    assert_eq!(conn.recv(), ClientFrame::Subscribe { node: "a".into() });
    conn.event(Some(7), added("c"));
    conn.event(Some(9), added("d"));
    conn.detail("a", vec![item("i2", "two"), item("i3", "three")], false);
    until(&mut client, &wake, content);
    assert_eq!(client.replica().seq(), Seq(9));
    assert_eq!(client.replica().children(None).len(), 4);
    assert_eq!(texts(&client, "a"), ["two", "three"]);
}

#[test]
fn skips_duplicates_and_unsubscribed_content() {
    let (_server, mut client, wake, mut conn) = subscribed(false);
    conn.event(Some(6), added("b"));
    conn.event(Some(6), added("x"));
    conn.event(Some(4), added("y"));
    conn.event(Some(7), item_added("b", "j", "not asked for"));
    conn.event(Some(8), item_added("a", "i3", "three"));
    let seen = until(&mut client, &wake, |u| {
        matches!(u, Update::ItemAdded { .. })
    });
    assert_eq!(seen.iter().filter(|u| **u == Update::Tree).count(), 1);
    assert_eq!(client.replica().children(None).len(), 2);
    assert!(client.replica().content(&"b".into()).is_none());
}

#[test]
fn says_when_an_agent_starts_a_thread_on_a_node_that_is_not_open() {
    let (_server, mut client, wake, mut conn) = subscribed(false);
    conn.event(Some(6), added("b"));
    let comment = Comment {
        id: CommentId::new("c"),
        node: "b".into(),
        anchor: Anchor::Text {
            revision: 0,
            start: 0,
            end: 1,
            quote: "x".into(),
        },
        author: Actor::Agent { node: "a".into() },
        text: "Is this right?".into(),
        at: Timestamp(0),
        replies: Vec::new(),
        resolved: false,
        sent: true,
        delivery: Delivery::Delivered,
        to: Some("a".into()),
        resolved_by: None,
    };
    conn.event(Some(7), Event::CommentAdded { comment });
    let commented = Update::Commented { node: "b".into() };
    until(&mut client, &wake, |u| *u == commented);
    assert!(client.replica().content(&"b".into()).is_none());
}

#[test]
fn announces_new_start_options() {
    let (_server, mut client, wake, mut conn) = subscribed(false);
    let options = StartOptions {
        default_cwd: Some("/work".into()),
        ..StartOptions::default()
    };
    conn.event(Some(6), Event::StartOptionsChanged { options });
    until(&mut client, &wake, |u| *u == Update::StartOptions);
    let start = client.replica().start_options();
    assert_eq!(start.default_cwd.as_deref(), Some("/work"));
}

#[test]
fn streams_text() {
    let (_server, mut client, wake, mut conn) = subscribed(false);
    conn.event(Some(6), item_added("a", "m", "He"));
    for text in ["ll", "o"] {
        conn.event(
            None,
            Event::TextAppended {
                node: "a".into(),
                item: "m".into(),
                text: text.into(),
            },
        );
    }
    until(
        &mut client,
        &wake,
        |u| matches!(u, Update::TextAppended { text, .. } if text == "o"),
    );
    assert_eq!(texts(&client, "a"), ["two", "Hello"]);
    conn.event(
        Some(7),
        Event::ItemUpdated {
            node: "a".into(),
            item: item("m", "Hello."),
        },
    );
    until(&mut client, &wake, |u| {
        matches!(u, Update::ItemChanged { .. })
    });
    assert_eq!(texts(&client, "a"), ["two", "Hello."]);
}

#[test]
fn pages_and_keeps_pages_across_a_reconnect() {
    let (server, mut client, wake, mut conn) = subscribed(true);
    let a = NodeId::from("a");
    client.page(&a);
    client.page(&a);
    let ClientFrame::Page { before, .. } = conn.recv() else {
        panic!("expected a page request")
    };
    assert_eq!(before, "i2".into());
    conn.send(ServerFrame::Page {
        node: a.clone(),
        items: vec![item("i1", "one")],
        more_before: false,
    });
    until(&mut client, &wake, |u| {
        matches!(u, Update::Paged { added: 1, .. })
    });
    assert_eq!(texts(&client, "a"), ["one", "two"]);
    // Nothing older: no request.
    client.page(&a);
    drop(conn);

    let (mut conn, _) = server.accept();
    conn.welcome(false);
    // Only the resubscription, not the second page.
    assert_eq!(conn.recv(), ClientFrame::Subscribe { node: a.clone() });
    conn.snapshot(9, &["a"]);
    until(&mut client, &wake, |u| *u == Update::Reset);
    assert_eq!(texts(&client, "a"), ["one", "two"]);
    conn.detail("a", vec![item("i2", "two"), item("i3", "three")], true);
    until(&mut client, &wake, content);
    assert_eq!(texts(&client, "a"), ["one", "two", "three"]);
    assert!(!client.replica().content(&a).unwrap().more_before());
}

#[test]
fn resends_commands_until_answered() {
    let (server, mut client, wake) = Server::new();
    let command = Command::QuickNote { text: "hi".into() };
    let id = client.send(command.clone());
    assert!(client.is_pending(&id));
    let sent = ClientFrame::Command {
        id: id.clone(),
        command: command.into(),
    };

    let (mut conn, _) = server.accept();
    conn.welcome(false);
    conn.snapshot(0, &[]);
    assert_eq!(conn.recv(), sent);
    drop(conn);

    let (mut conn, _) = server.accept();
    conn.welcome(true);
    assert_eq!(conn.recv(), sent);
    conn.send(ServerFrame::Done {
        command: id.clone(),
        created: Some("n".into()),
    });
    until(&mut client, &wake, |u| matches!(u, Update::Done { .. }));
    assert!(!client.is_pending(&id));
    drop(conn);

    let (mut conn, _) = server.accept();
    conn.welcome(true);
    let second = client.send(Command::QuickNote {
        text: "again".into(),
    });
    let ClientFrame::Command { id, .. } = conn.recv() else {
        panic!("expected a command")
    };
    assert_eq!(id, second);
}

#[test]
fn counts_views_of_a_node() {
    let (_server, mut client, wake, mut conn) = subscribed(false);
    let a = NodeId::from("a");
    client.subscribe(a.clone());
    client.unsubscribe(&a);
    assert_eq!(texts(&client, "a"), ["two"]);
    client.unsubscribe(&a);
    assert!(client.replica().content(&a).is_none());
    assert_eq!(conn.recv(), ClientFrame::Unsubscribe { node: a });
    conn.detail("a", vec![item("i2", "late")], false);
    conn.event(Some(6), added("b"));
    until(&mut client, &wake, |u| *u == Update::Tree);
    assert!(client.replica().content(&"a".into()).is_none());
}

#[test]
fn stops_when_refused() {
    let (server, mut client, wake) = Server::new();
    let id = client.send(Command::QuickNote { text: "hi".into() });
    let (mut conn, _) = server.accept();
    conn.send(ServerFrame::Refused {
        error: Error {
            code: ErrorCode::Unauthorized,
            message: "bad token".into(),
        },
    });
    let failed = |u: &Update| matches!(u, Update::Failed { command, .. } if *command == id);
    let seen = until(&mut client, &wake, failed);
    assert!(matches!(seen[0], Update::Refused { .. }));
    let later = client.send(Command::QuickNote { text: "no".into() });
    until(
        &mut client,
        &wake,
        |u| matches!(u, Update::Failed { command, .. } if *command == later),
    );
    server.0.set_nonblocking(true).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(server.0.accept().is_err());
}

#[test]
fn starts_a_server_only_if_none_listens() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut server = LocalServer {
        binary: "/nonexistent/lim-server".into(),
        args: Vec::new(),
        env: Vec::new(),
        address: listener.local_addr().unwrap(),
    };
    assert_eq!(ensure_server(&server), Ok(false));
    drop(listener);
    assert!(ensure_server(&server).is_err());
    server.binary = "false".into();
    assert!(
        ensure_server(&server)
            .unwrap_err()
            .message
            .contains("exited")
    );
}

#[test]
fn slash_commands_are_asked_for_once_and_again_after_a_reconnect() {
    let (server, mut client, wake) = Server::new();
    client.follow_slash_commands("claude-code", "/work");
    client.follow_slash_commands("claude-code", "/work");
    let asked = ClientFrame::SlashCommands {
        harness: "claude-code".into(),
        cwd: "/work".into(),
    };
    let (mut conn, _) = server.accept();
    conn.welcome(false);
    conn.snapshot(0, &[]);
    assert_eq!(conn.recv(), asked);
    conn.send(ServerFrame::SlashCommands {
        harness: "claude-code".into(),
        cwd: "/work".into(),
        commands: vec![SlashCommand {
            name: "review".into(),
            ..SlashCommand::default()
        }],
    });
    until(&mut client, &wake, |u| *u == Update::SlashCommands);
    assert_eq!(client.slash_commands("claude-code", "/work").len(), 1);
    assert!(client.slash_commands("opencode", "/work").is_empty());
    drop(conn);

    let (mut conn, _) = server.accept();
    conn.welcome(true);
    assert_eq!(conn.recv(), asked);
    // Kept meanwhile, and not asked for a third time.
    assert_eq!(client.slash_commands("claude-code", "/work").len(), 1);
    client.send(Command::QuickNote { text: "hi".into() });
    assert!(matches!(conn.recv(), ClientFrame::Command { .. }));
}

#[test]
fn a_dead_connection_is_noticed_when_asked() {
    let (server, mut client, wake) = Server::new();
    let (mut conn, _) = server.accept();
    conn.welcome(false);
    conn.snapshot(0, &[]);
    until(&mut client, &wake, |u| *u == Update::Reset);
    // This end answers nothing, as one behind a sleeping phone's old route.
    let asked = Instant::now();
    client.retry_now();
    let (mut next, _) = server.accept();
    assert!(asked.elapsed() < Duration::from_secs(8));
    next.welcome(true);
    until(&mut client, &wake, |u| *u == Update::Connected);
    // One that answers stays.
    client.retry_now();
    client.send(Command::QuickNote { text: "hi".into() });
    assert!(matches!(next.recv(), ClientFrame::Command { .. }));
    next.event(Some(1), added("b"));
    until(&mut client, &wake, |u| *u == Update::Tree);
    assert!(client.connected());
}
