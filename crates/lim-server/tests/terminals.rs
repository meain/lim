//! Terminals: a real shell behind a real socket.

mod common;

use common::*;
use lim_core::Replica;
use lim_proto::*;
use lim_server::Server;

fn terminal(server: &Server, w: &World, command: Option<&str>) -> NodeId {
    add(
        server,
        None,
        "",
        NewNode::Terminal {
            cwd: w.work.to_string_lossy().into_owned(),
            command: command.map(Into::into),
        },
    )
}

fn state_of(server: &Server, node: &NodeId) -> TerminalStatus {
    match &server.replica().node(node).unwrap().kind {
        NodeKind::Terminal(info) => info.status,
        other => panic!("{other:?}"),
    }
}

/// A subscribed client, keeping the screen as a real one would.
struct Watch {
    client: Client,
    replica: Replica,
    node: NodeId,
}

impl Watch {
    fn new(server: &Server, node: &NodeId) -> Self {
        let net = server.start_net().unwrap();
        let mut client = Client::connect(&net, None);
        let mut replica = Replica::from_snapshot(client.snapshot());
        client.send(ClientFrame::Subscribe { node: node.clone() });
        replica.load(client.find(|f| match f {
            ServerFrame::Detail { detail } => Some(*detail),
            _ => None,
        }));
        // The listener lives as long as the test's process needs it.
        std::mem::forget(net);
        Self {
            client,
            replica,
            node: node.clone(),
        }
    }

    fn text(&self) -> String {
        let grid = self.replica.content(&self.node).and_then(|c| c.grid());
        grid.map(|g| {
            g.lines
                .iter()
                .map(Line::text)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
    }

    fn take(&mut self) {
        match self.client.next() {
            ServerFrame::Screen { node, screen } => self.replica.put_screen(&node, *screen),
            ServerFrame::Scrollback { node, lines } => {
                self.replica.put_scrollback(&node, Some(lines))
            }
            ServerFrame::Event { envelope } => self.replica.apply(&envelope),
            _ => {}
        }
    }

    fn until(&mut self, text: &str) {
        while !self.text().contains(text) {
            self.take();
        }
    }

    fn input(&mut self, data: &str) {
        self.client.send(ClientFrame::Input {
            node: self.node.clone(),
            data: data.into(),
        });
    }
}

#[test]
fn typing_reaches_the_shell_and_its_output_comes_back() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let node = terminal(&server, &w, None);
    assert_eq!(state_of(&server, &node), TerminalStatus::Running);
    let mut watch = Watch::new(&server, &node);
    watch.input("echo $((6*7)) in $(basename \"$PWD\")\r");
    watch.until("42 in work");

    watch.client.send(ClientFrame::Resize {
        node: node.clone(),
        rows: 10,
        cols: 100,
    });
    watch.input("stty size\r");
    watch.until("10 100");
    let grid = watch.replica.content(&node).unwrap().grid().unwrap();
    assert_eq!((grid.lines.len(), grid.cols), (10, 100));

    watch.input("seq 1 50\r");
    watch.until("\n50");
    watch
        .client
        .send(ClientFrame::Scrollback { node: node.clone() });
    while watch.replica.content(&node).unwrap().scrollback().is_none() {
        watch.take();
    }
    let above = watch.replica.content(&node).unwrap().scrollback().unwrap();
    assert!(above.iter().any(|l| l.text() == "17"), "{above:?}");

    // A client that comes late sees the same screen.
    let late = {
        let mut late = Watch::new(&server, &node);
        late.until("\n50");
        late.text()
    };
    assert!(late.contains("\n49\n50"), "{late}");

    watch.input("exit 3\r");
    until("exit", || {
        (state_of(&server, &node) == TerminalStatus::Exited { code: Some(3) }).then_some(())
    });
    // What it showed is still there.
    Watch::new(&server, &node).until("\n50");
}

#[test]
fn colours_and_wide_characters_are_kept() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let node = terminal(
        &server,
        &w,
        Some("printf '\\033[1;31mred\\033[0m 世界\\n'; sleep 30"),
    );
    let mut watch = Watch::new(&server, &node);
    watch.until("red");
    watch.until("世界");
    let grid = watch.replica.content(&node).unwrap().grid().unwrap();
    let runs: Vec<_> = grid.lines.iter().flat_map(|l| &l.runs).collect();
    let red = runs.iter().find(|r| r.text == "red").unwrap();
    assert_eq!(red.fg, Some(Color::Indexed(1)));
    assert_ne!(red.flags & style::BOLD, 0);
    let wide = runs.iter().find(|r| r.text == "界").unwrap();
    assert_eq!(wide.col, 6);
    assert_ne!(wide.flags & style::WIDE, 0);
    run(&server, Command::RemoveNode { node });
}

#[test]
fn a_terminal_is_killed_with_its_node_and_can_start_again() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let beat = w.work.join("beat");
    let command = format!("while :; do echo . >> {}; sleep 0.05; done", beat.display());
    let size = || std::fs::metadata(&beat).map_or(0, |m| m.len());
    let still = |what: &str| {
        until(what, || {
            let before = size();
            std::thread::sleep(std::time::Duration::from_millis(200));
            (size() == before).then_some(())
        })
    };

    let node = terminal(&server, &w, Some(&command));
    assert_eq!(
        fail(&server, Command::RestartTerminal { node: node.clone() }),
        ErrorCode::Conflict
    );
    until("output", || (size() > 0).then_some(()));
    run(
        &server,
        Command::SetArchived {
            node: node.clone(),
            archived: true,
        },
    );
    assert_eq!(
        state_of(&server, &node),
        TerminalStatus::Exited { code: None }
    );
    still("the archived shell to stop");

    let before = size();
    run(&server, Command::RestartTerminal { node: node.clone() });
    until("more output", || (size() > before).then_some(()));
    run(&server, Command::RemoveNode { node });
    still("the removed shell to stop");
}

#[test]
fn a_terminal_outlived_by_the_server_is_lost_but_readable() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let node = terminal(&server, &w, Some("echo remember me; sleep 30"));
    Watch::new(&server, &node).until("remember me");
    server.shutdown();

    let server = until("the data to be free", || {
        Server::open(w.config(), Vec::new()).ok()
    });
    assert_eq!(state_of(&server, &node), TerminalStatus::Lost);
    Watch::new(&server, &node).until("remember me");
}
