//! Offline tests: updates recorded from the real adapters, and the errors that
//! show up before there is anything to talk to.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use agent_client_protocol::v1::schema::SessionNotification;
use lim_harness::acp::{AcpConfig, AcpHarness, Mapper};
use lim_harness::{Harness, HarnessEvent, SessionSpec, Sink};
use lim_proto::{ItemBody, LineKind, ToolContent, ToolStatus};

/// Feeds the recording through, and returns the items as they ended up.
fn replay(recording: &str) -> Vec<ItemBody> {
    let mut mapper = Mapper::new();
    let mut events = Vec::new();
    for line in recording.lines() {
        let notification: SessionNotification = serde_json::from_str(line).expect("parses");
        events.extend(mapper.apply(notification.update));
    }
    events.extend(mapper.end_turn());
    let mut items = Vec::new();
    for event in events {
        match event {
            HarnessEvent::ItemStarted(item) => items.push(item),
            HarnessEvent::ItemUpdated(item) => {
                let known = items.iter_mut().find(|i| i.id == item.id);
                *known.expect("started before it is updated") = item;
            }
            _ => {}
        }
    }
    items.into_iter().map(|i| i.body).collect()
}

fn check(recording: &str) {
    let items = replay(recording);
    let content: Vec<&ToolContent> = items
        .iter()
        .filter_map(|body| match body {
            ItemBody::Tool(call) => Some(call),
            _ => None,
        })
        .inspect(|call| assert!(matches!(call.status, ToolStatus::Done | ToolStatus::Failed)))
        .flat_map(|call| &call.content)
        .collect();
    assert!(
        content.iter().any(|c| matches!(c,
            ToolContent::Command { exit_code: Some(0), output, .. } if output.trim() == "hi")),
        "{content:?}"
    );
    assert!(
        content.iter().any(|c| matches!(c,
            ToolContent::Diff(diff) if diff.hunks[0].lines.iter()
                .any(|l| l.kind == LineKind::Add && l.text == "beta"))),
        "{content:?}"
    );
    assert!(
        items
            .iter()
            .any(|b| matches!(b, ItemBody::Message { text, .. } if text == "pong-7391"))
    );
}

#[test]
fn claude_recording() {
    check(include_str!("fixtures/claude.ndjson"));
}

#[test]
fn opencode_recording() {
    check(include_str!("fixtures/opencode.ndjson"));
}

fn spec() -> SessionSpec {
    SessionSpec {
        cwd: std::env::temp_dir(),
        resume: None,
        model: None,
        mode: None,
        mcp: Vec::new(),
        effort: None,
    }
}

#[test]
fn a_missing_adapter_fails_at_start() {
    let mut config = AcpConfig::claude();
    config.command = "lim-no-such-adapter".into();
    let sink: Sink = Arc::new(|_| {});
    let error = AcpHarness::new(config)
        .start(spec(), sink)
        .err()
        .expect("fails");
    assert!(error.to_string().contains("was not found"), "{error}");
}

#[test]
fn an_adapter_that_dies_is_reported_with_its_stderr() {
    let mut config = AcpConfig::claude();
    config.command = "sh".into();
    config.args = vec!["-c".into(), "echo broken >&2; exit 3".into()];
    let (send, events) = mpsc::channel();
    let sink: Sink = Arc::new(move |e| {
        let _ = send.send(e);
    });
    let mut session = AcpHarness::new(config).start(spec(), sink).expect("starts");
    session.prompt("hello").expect("queued");
    match events.recv_timeout(Duration::from_secs(10)).expect("exits") {
        HarnessEvent::Exited { error } => {
            let error = error.expect("an error");
            assert!(error.contains("broken"), "{error}");
        }
        other => panic!("{other:?}"),
    }
    assert!(session.prompt("again").is_err());
}
