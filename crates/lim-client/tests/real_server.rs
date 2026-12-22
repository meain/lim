//! Against a built `lim-server` with its fake agent:
//! `LIM_SERVER_BIN=target/debug/lim-server cargo test -p lim-client -- --ignored`

use std::path::PathBuf;
use std::process::{Command as Process, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

use lim_client::{Client, Endpoint, Update, read_token};
use lim_proto::{Command, NewNode, NodeId};

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "needs a built server"]
fn adds_and_loads_a_note() {
    let binary = std::env::var_os("LIM_SERVER_BIN").expect("LIM_SERVER_BIN");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{}", std::process::id()));
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap()
        .port();
    let child = Process::new(binary)
        .args(["serve", "--fake", "--port", &port.to_string(), "--data-dir"])
        .arg(&dir)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let _server = Kill(child);
    let token = std::iter::repeat_with(|| {
        std::thread::sleep(Duration::from_millis(50));
        read_token(&dir)
    })
    .take(100)
    .find_map(Result::ok)
    .expect("no token");

    let (tx, wake) = channel();
    let endpoint = Endpoint {
        url: format!("ws://127.0.0.1:{port}"),
        token,
        client: "test".into(),
    };
    let mut client = Client::connect(
        endpoint,
        Box::new(move || {
            let _ = tx.send(());
        }),
    )
    .unwrap();
    let until = |client: &mut Client, f: &dyn Fn(&Update) -> Option<NodeId>| loop {
        if let Some(found) = client.poll().iter().find_map(f) {
            return found;
        }
        wake.recv_timeout(Duration::from_secs(10))
            .expect("timed out");
    };
    client.send(Command::AddNode {
        parent: None,
        index: None,
        title: "smoke".into(),
        node: NewNode::Note {
            markdown: "hello".into(),
        },
    });
    let node = until(&mut client, &|u| match u {
        Update::Done { created, .. } => created.clone(),
        Update::Failed { error, .. } => panic!("{error:?}"),
        _ => None,
    });
    client.subscribe(node.clone());
    until(&mut client, &|u| match u {
        Update::Content { node } => Some(node.clone()),
        _ => None,
    });
    assert_eq!(client.replica().note(&node).unwrap().markdown, "hello");
    assert!(client.replica().node(&node).is_some());
}
