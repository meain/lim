//! `--fake`: a scripted agent, a scripted reviewer and a small tree to look at.

use std::sync::Arc;

use lim_harness::fake::{FakeHarness, Step};
use lim_harness::{Error, Harness, HarnessEvent, Session, SessionSpec, Sink, StopReason};
use lim_proto::*;

use crate::{Server, new_id};

/// What the demo agent does in its first turn.
fn script() -> Vec<Vec<Step>> {
    let say = |text: &str| {
        let chars: Vec<char> = text.chars().collect();
        Step::Say(chars.chunks(6).map(|c| c.iter().collect()).collect())
    };
    let option = |id: &str, label: &str, kind| PermissionOption {
        id: id.into(),
        label: label.into(),
        kind,
    };
    vec![vec![
        say("I will add a small limiter and run its tests. First I need to write a file."),
        Step::Ask {
            kind: AskKind::Permission {
                title: "Write limiter.txt?".into(),
                detail: Some("limiter.txt".into()),
                tool: None,
                options: vec![
                    option("allow", "Allow", PermissionKind::AllowOnce),
                    option("deny", "Deny", PermissionKind::RejectOnce),
                ],
            },
            reject: Some("deny".into()),
        },
        Step::Write {
            path: "limiter.txt".into(),
            contents: "20 invites per workspace per hour\n".into(),
        },
        Step::Tool(ToolCall {
            title: "Ran the tests".into(),
            kind: ToolKind::Execute,
            status: ToolStatus::Done,
            content: vec![ToolContent::Command {
                command: "go test ./...".into(),
                exit_code: Some(0),
                output: "ok  \tinvites\t0.4s".into(),
            }],
        }),
        Step::Usage(Usage {
            context_used: Some(18_000),
            context_window: Some(200_000),
            cost_usd: Some(0.12),
            ..Usage::default()
        }),
        say("Done. **limiter.txt** holds the limit, and the tests pass."),
    ]]
}

pub fn harnesses() -> Vec<Arc<dyn Harness>> {
    vec![Arc::new(FakeHarness::new(script())), Arc::new(Reviewer)]
}

/// Writes a review without a model, through the same tool a model would use.
struct Reviewer;

impl Harness for Reviewer {
    fn info(&self) -> HarnessRef {
        HarnessRef {
            id: "fake-reviewer".into(),
            label: "Fake reviewer".into(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error> {
        Ok(Box::new(ReviewerSession { spec, sink }))
    }
}

struct ReviewerSession {
    spec: SessionSpec,
    sink: Sink,
}

impl Session for ReviewerSession {
    fn prompt(&mut self, _text: &str) -> Result<(), Error> {
        let env = |name: &str| {
            let found = self.spec.mcp.iter().flat_map(|m| &m.env);
            let mut found = found.filter(|(k, _)| k == name).map(|(_, v)| v.clone());
            found
                .next_back()
                .ok_or_else(|| Error::Other(format!("no {name}")))
        };
        let review = serde_json::json!({
            "title": "Demo review",
            "lead": "Invites are now limited per workspace.",
            "examples": [{
                "input": "A workspace sends its 21st invite within an hour",
                "evidence": {"type": "inferred"},
                "before": {"prefix": "It is ", "mark": "sent", "suffix": ""},
                "after": {"prefix": "It is ", "mark": "rejected", "suffix": ""},
                "code": ["+20 invites per workspace per hour"],
            }],
            "unchanged": ["Everything below the limit behaves as before."],
            "unsure": ["This review comes from a script, not a model."],
            "steps": [],
        });
        crate::mcp::submit(&env("LIM_MCP_ADDR")?, &env("LIM_MCP_TOKEN")?, &review)
            .map_err(Error::Other)?;
        (self.sink)(HarnessEvent::TurnEnded {
            reason: StopReason::Done,
        });
        Ok(())
    }

    fn respond(&mut self, _ask: &AskId, _answer: Answer) -> Result<(), Error> {
        Err(Error::NoSuchAsk)
    }

    fn cancel(&mut self) -> Result<(), Error> {
        Ok(())
    }
}

/// Fills an empty tree through ordinary commands.
pub fn seed(server: &Server) -> Result<(), lim_proto::Error> {
    if !server.replica().children(None).is_empty() {
        return Ok(());
    }
    let work = server.config().data_dir.join("demo-work");
    std::fs::create_dir_all(&work).map_err(crate::internal)?;
    let add = |parent: Option<NodeId>, title: &str, node: NewNode| {
        server.execute(
            CommandId::new(new_id()),
            Command::AddNode {
                parent,
                index: None,
                title: title.into(),
                node,
            },
            Actor::User,
        )
    };
    let task = add(
        None,
        "Ship invite rate limiting",
        NewNode::Task {
            markdown: "Limit how fast a workspace can send invites.".into(),
        },
    )?;
    add(
        task.clone(),
        "Plan",
        NewNode::Note {
            markdown: "# Invite rate limiting\n\nEach workspace gets **20 invites an hour**."
                .into(),
        },
    )?;
    add(
        task,
        "Add limiter",
        NewNode::Agent(StartAgent {
            harness: "fake".into(),
            cwd: work.to_string_lossy().into_owned(),
            prompt: Some("Limit invite sends to 20 per workspace per hour.".into()),
            model: None,
            mode: None,
        }),
    )?;
    let widget = Widget {
        blocks: vec![
            WidgetBlock::Metric {
                label: "Invites today".into(),
                value: "142".into(),
            },
            WidgetBlock::Progress {
                label: "Rollout".into(),
                value: 0.4,
            },
        ],
    };
    if let Some(widget) = add(None, "Rollout", NewNode::Widget(widget))? {
        server.execute(
            CommandId::new(new_id()),
            Command::SetPinned {
                node: widget,
                pinned: true,
            },
            Actor::User,
        )?;
    }
    Ok(())
}
