//! The built program against a server with a scripted agent.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use lim_harness::fake::{FakeHarness, Step};
use lim_proto::{AskKind, PermissionKind, PermissionOption};
use lim_server::{Config, NetHandle, Server, Settings};
use serde_json::Value;

struct World {
    dir: tempfile::TempDir,
    net: NetHandle,
    _server: Server,
}

fn world(script: Vec<Vec<Step>>) -> World {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("token"), "secret").unwrap();
    let config = Config {
        data_dir: data,
        listen: "127.0.0.1:0".parse().unwrap(),
        token: "secret".into(),
        settings: Settings::default(),
        mcp_command: Some(PathBuf::from("true")),
        unavailable: Default::default(),
    };
    let server = Server::open(config, vec![Arc::new(FakeHarness::new(script))]).unwrap();
    let net = server.start_net().unwrap();
    World {
        dir,
        net,
        _server: server,
    }
}

impl World {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lim-cli"));
        command
            .arg("--data-dir")
            .arg(self.dir.path().join("data"))
            .args(["--port", &self.net.addrs()[0].port().to_string()])
            .args(args)
            // The tests themselves may be run by an agent in Lim.
            .env_remove("LIM_AGENT")
            .current_dir(self.dir.path());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        String::from_utf8(output.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.ok(&[args, &["--json"]].concat())).unwrap()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn say(text: &str) -> Step {
    Step::Say(vec![text.into()])
}

fn permission() -> Step {
    let option = |id: &str, label: &str, kind| PermissionOption {
        id: id.into(),
        label: label.into(),
        kind,
    };
    Step::Ask {
        kind: AskKind::Permission {
            title: "Run it?".into(),
            detail: Some("rm -rf build".into()),
            tool: None,
            options: vec![
                option("allow", "Allow", PermissionKind::AllowOnce),
                option("deny", "Deny", PermissionKind::RejectOnce),
            ],
        },
        reject: Some("deny".into()),
    }
}

#[test]
fn notes_are_added_and_read_back() {
    let w = world(vec![]);
    let top = w.ok(&["note", "Plan\nfirst step"]);
    let top = top.trim();
    let mut child = w
        .command(&["note", "-", "--under", "Plan"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"From a pipe")
        .unwrap();
    assert!(child.wait_with_output().unwrap().status.success());

    let tree = w.ok(&["tree", top]);
    let lines: Vec<&str> = tree.lines().collect();
    assert_eq!(lines.len(), 2, "{tree}");
    assert!(lines[1].ends_with("  From a pipe"), "{tree}");
    assert_eq!(w.ok(&["show", "from a pipe"]), "From a pipe\n");
    assert_eq!(w.ok(&["show", &top[..8]]), "Plan\nfirst step\n");
}

#[test]
fn an_agent_is_started_and_talked_to() {
    let w = world(vec![vec![say("first reply")], vec![say("second reply")]]);
    let output = w.run(&["start", "hello", "--wait"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "first reply\n");
    let id = stderr(&output).trim().to_owned();

    assert_eq!(w.ok(&["send", &id, "again", "--wait"]), "second reply\n");
    assert_eq!(w.ok(&["wait", &id]), "second reply\n");
    assert_eq!(
        w.ok(&["show", &id]),
        "> hello\n\nfirst reply\n\n> again\n\nsecond reply\n"
    );
    assert_eq!(w.json(&["tree"])[0]["kind"]["status"]["state"], "idle");
}

#[test]
fn a_permission_is_answered() {
    let w = world(vec![vec![permission(), say("ran it")]]);
    let output = w.run(&["start", "go", "--wait"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let said = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(said.contains("rm -rf build"), "{said}");
    assert!(said.contains("1. Allow"), "{said}");
    let id = stderr(&output).trim().to_owned();

    let asks = w.json(&["inbox"]);
    let ask = asks[0]["id"].as_str().unwrap();
    let refused = w
        .command(&["answer", ask, "1"])
        .env("LIM_AGENT", "1")
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr(&refused).contains("may not answer"));
    assert_eq!(w.json(&["inbox"]).as_array().unwrap().len(), 1);

    assert_eq!(w.json(&["answer", ask, "allow"])["id"], id.as_str());
    assert_eq!(w.ok(&["wait", &id]), "ran it\n");
    assert_eq!(w.ok(&["inbox"]), "");
}

#[test]
fn a_prompt_to_a_busy_agent_waits_for_its_own_turn() {
    let w = world(vec![vec![permission(), say("one")], vec![say("two")]]);
    let id = w.ok(&["start", "first"]);
    let id = id.trim();
    assert_eq!(w.run(&["wait", id]).status.code(), Some(2));
    w.ok(&["send", id, "second"]);
    w.ok(&["answer", id, "1"]);
    assert_eq!(w.ok(&["wait", id]), "two\n");
}

#[test]
fn mistakes_are_reported() {
    let w = world(vec![]);
    w.ok(&["note", "Twin"]);
    w.ok(&["note", "Twin"]);
    for (args, expected) in [
        (&["show", "Twin"][..], "matches several"),
        (&["show", "nothing"], "there is no node"),
        (&["send", "nothing"], "wrong arguments"),
        (&["tree", "--bogus"], "unknown option"),
        (&["note", "  "], "empty"),
        (&["show", "nothing", "--json"], "{\"error\":"),
    ] {
        let output = w.run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(stderr(&output).contains(expected), "{}", stderr(&output));
    }
}
