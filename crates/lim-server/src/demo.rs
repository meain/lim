//! `--fake`: a scripted agent, a scripted reviewer and a small tree to look at.

use std::sync::Arc;

use lim_harness::fake::{FakeHarness, Step};
use lim_harness::{Error, Harness, HarnessEvent, Session, SessionSpec, Sink, StopReason};
use lim_proto::*;

use crate::{Server, new_id};

/// Lines of the generated file, enough that a review of the demo is long.
const GENERATED: usize = 2_500;

/// The handler the demo agent edits in two places, far enough apart that the
/// diff leaves lines out.
fn handler(changed: bool) -> String {
    let mut text = String::from("package invites\n\n");
    for n in 1..=20 {
        text.push_str(&format!("func helper{n}() int {{ return {n} }}\n"));
    }
    text.push_str("\nfunc Send(w Writer, user User, invite Invite) {\n");
    if changed {
        text.push_str("\tif err := Check(user.Workspace); err != nil {\n");
        text.push_str("\t\tw.Status(429)\n\t\treturn\n\t}\n");
    }
    text.push_str("\tdeliver(invite)\n\tw.Status(200)\n}\n\n");
    for n in 21..=40 {
        text.push_str(&format!("func helper{n}() int {{ return {n} }}\n"));
    }
    text.push_str("\nfunc Window() string {\n");
    text.push_str(if changed {
        "\treturn \"1h\"\n"
    } else {
        "\treturn \"1d\"\n"
    });
    text.push_str("}\n");
    text
}

/// A constant per line, as a code generator would leave.
fn generated() -> String {
    let mut text = String::from("package invites\n\n");
    for n in 0..GENERATED {
        text.push_str(&format!("const Code{n:04} = {n}\n"));
    }
    text
}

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
        Step::Write {
            path: "invites/handler.go".into(),
            contents: handler(true),
        },
        Step::Write {
            path: "invites/limit.go".into(),
            contents: "package invites\n\nconst Limit = 20\n\nfunc Check(workspace string) error {\n\tif window.Count(workspace) >= Limit {\n\t\treturn ErrTooMany\n\t}\n\twindow.Add(workspace)\n\treturn nil\n}\n".into(),
        },
        Step::Write {
            path: "invites/limit_test.go".into(),
            contents: "package invites\n\nfunc TestTwentyFirstIsRejected(t *testing.T) {\n\tfor range 20 {\n\t\trequire.NoError(t, Check(\"w\"))\n\t}\n\trequire.Error(t, Check(\"w\"))\n}\n".into(),
        },
        Step::Write {
            path: "invites/codes.go".into(),
            contents: generated(),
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
    let agent = Commenter(FakeHarness::new(script()));
    vec![Arc::new(agent), Arc::new(Reviewer)]
}

/// The value the server gave the `lim` MCP server of a session.
fn env(spec: &SessionSpec, name: &str) -> Result<String, Error> {
    let found = spec.mcp.iter().flat_map(|m| &m.env);
    let mut found = found.filter(|(k, _)| k == name).map(|(_, v)| v.clone());
    found
        .next_back()
        .ok_or_else(|| Error::Other(format!("no {name}")))
}

fn use_tool(spec: &SessionSpec, tool: &str, args: &serde_json::Value) -> Result<(), Error> {
    let (addr, token) = (env(spec, "LIM_MCP_ADDR")?, env(spec, "LIM_MCP_TOKEN")?);
    crate::mcp::use_tool(&addr, &token, tool, args).map_err(Error::Other)
}

/// The scripted agent, which also answers the comments it is sent.
struct Commenter(FakeHarness);

impl Harness for Commenter {
    fn info(&self) -> HarnessRef {
        self.0.info()
    }

    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }

    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error> {
        let session = self.0.start(spec.clone(), sink)?;
        Ok(Box::new(CommenterSession { spec, session }))
    }
}

struct CommenterSession {
    spec: SessionSpec,
    session: Box<dyn Session>,
}

impl Session for CommenterSession {
    fn prompt(&mut self, text: &str) -> Result<(), Error> {
        for found in text.split("[comment ").skip(1) {
            let Some((id, _)) = found.split_once(']') else {
                continue;
            };
            let reply = serde_json::json!({"comment": id, "text": "Seen, says the script."});
            // Quoted text can look like an id; the server says which are real.
            if let Err(e) = use_tool(&self.spec, "reply_comment", &reply) {
                eprintln!("lim-server: demo: {e}");
            }
        }
        self.session.prompt(text)
    }

    fn respond(&mut self, ask: &AskId, answer: Answer) -> Result<(), Error> {
        self.session.respond(ask, answer)
    }

    fn cancel(&mut self) -> Result<(), Error> {
        self.session.cancel()
    }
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
    fn prompt(&mut self, text: &str) -> Result<(), Error> {
        // Only steps about files that are in this diff.
        let changed = |path: &&str| text.contains(&format!("--- {path}\n"));
        let steps: Vec<_> = [
            (
                "Reject over the limit",
                "The only path that can refuse a real invite.",
                &["invites/limit.go", "invites/handler.go"][..],
            ),
            ("Tests", "New tests only.", &["invites/limit_test.go"][..]),
        ]
        .into_iter()
        .filter_map(|(title, reason, files)| {
            let files: Vec<_> = files.iter().copied().filter(changed).collect();
            (!files.is_empty())
                .then(|| serde_json::json!({"title": title, "reason": reason, "files": files}))
        })
        .collect();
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
            "steps": steps,
        });
        use_tool(&self.spec, "submit_review", &review)?;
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
    std::fs::create_dir_all(work.join("invites")).map_err(crate::internal)?;
    std::fs::write(work.join("invites/handler.go"), handler(false)).map_err(crate::internal)?;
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
    let ship = add(
        None,
        "Ship invite rate limiting",
        NewNode::Note {
            markdown: "Limit how fast a workspace can send invites.".into(),
        },
    )?;
    add(
        ship.clone(),
        "Plan",
        NewNode::Note {
            markdown: "# Invite rate limiting\n\nEach workspace gets **20 invites an hour**."
                .into(),
        },
    )?;
    add(
        ship,
        "Add limiter",
        NewNode::Agent(StartAgent {
            harness: "fake".into(),
            cwd: work.to_string_lossy().into_owned(),
            prompt: Some("Limit invite sends to 20 per workspace per hour.".into()),
            model: None,
            mode: None,
            effort: None,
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
