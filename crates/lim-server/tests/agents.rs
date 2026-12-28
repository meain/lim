//! Agents: prompts, asks, crashes, diffs, reviews, comments and MCP.

mod common;

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::sync::{Arc, Mutex};

use common::*;
use lim_harness::fake::Step;
use lim_harness::{Error, Harness, HarnessEvent, Session, SessionSpec, Sink, StopReason};
use lim_proto::*;
use lim_server::Server;
use serde_json::{Value, json};

#[test]
fn a_prompt_runs_a_turn() {
    let w = world();
    let usage = Usage {
        context_used: Some(5),
        cost_usd: Some(0.5),
        ..Usage::default()
    };
    let (server, _) = w.open(vec![vec![say("hello"), Step::Usage(usage.clone())]]);
    let node = agent(&server, &w.work, Some("hi"));
    let done = turns(&server, &node, 1);
    assert_eq!(done[0].prompt, "hi");
    assert_eq!(done[0].summary.as_deref(), Some("hello"));
    assert!(done[0].files.is_empty());
    assert!(server.replica().asks().is_empty(), "nothing to review");
    assert_eq!(
        messages(&server, &node),
        [(Role::User, "hi".into()), (Role::Agent, "hello".into())]
    );
    assert_eq!(
        server.replica().node(&node).unwrap().agent().unwrap().usage,
        usage
    );
    assert!(
        detail(&server, &node)
            .items
            .iter()
            .all(|i| i.turn.is_some())
    );
}

#[test]
fn prompts_sent_while_busy_wait_their_turn() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission()]]);
    let node = agent(&server, &w.work, Some("one"));
    let open = ask(&server, &node);
    prompt(&server, &node, "two");
    assert_eq!(status(&server, &node), AgentStatus::Waiting);
    run(
        &server,
        Command::Answer {
            ask: open.id,
            answer: Answer::Option { id: "allow".into() },
        },
    );
    let done = turns(&server, &node, 2);
    assert_eq!(
        done.iter().map(|t| t.prompt.as_str()).collect::<Vec<_>>(),
        ["one", "two"]
    );
}

#[test]
fn two_clients_race_for_a_permission() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission(), say("ran")]]);
    let net = server.start_net().unwrap();
    let node = agent(&server, &w.work, Some("go"));
    let open = ask(&server, &node);
    let mut a = Client::connect(&net, None);
    let mut b = Client::connect(&net, None);
    assert_eq!(a.snapshot().asks.len(), 1);
    assert_eq!(b.snapshot().asks.len(), 1);
    let answer = |option: &str| Command::Answer {
        ask: open.id.clone(),
        answer: Answer::Option { id: option.into() },
    };
    assert_eq!(
        fail(&server, answer("maybe")),
        ErrorCode::Invalid,
        "not a choice"
    );
    let first = a.command(answer("allow"));
    assert_eq!(a.outcome(&first), Ok(None));
    let second = b.command(answer("deny"));
    let mut told = false;
    let code = b.find(|f| match f {
        ServerFrame::Event { envelope } => {
            told |= matches!(envelope.event, Event::AskResolved { .. });
            None
        }
        ServerFrame::Failed { command, error } if command == second => Some(error.code),
        _ => None,
    });
    assert_eq!((code, told), (ErrorCode::Conflict, true));
    turns(&server, &node, 1);
    assert_eq!(messages(&server, &node).last().unwrap().1, "ran");
    // Sending the winner again does nothing more.
    a.send(ClientFrame::Command {
        id: first.clone(),
        command: answer("allow"),
    });
    assert_eq!(a.outcome(&first), Ok(None));
}

#[test]
fn an_interrupt_withdraws_the_ask_and_drops_the_queue() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission(), say("no")]]);
    let node = agent(&server, &w.work, Some("go"));
    ask(&server, &node);
    prompt(&server, &node, "queued");
    run(&server, Command::Interrupt { node: node.clone() });
    let done = turns(&server, &node, 1);
    assert!(server.replica().asks().is_empty());
    assert_eq!(done.len(), 1);
}

#[test]
fn a_dead_harness_fails_the_turn_and_resume_brings_it_back() {
    let w = world();
    let (server, harness) = w.open(vec![vec![write("f", "x\n"), Step::Crash("boom".into())]]);
    let node = agent(&server, &w.work, Some("go"));
    wait_status(
        &server,
        &node,
        AgentStatus::Failed {
            error: "boom".into(),
        },
    );
    let turn = &detail(&server, &node).turns[0];
    assert!(turn.ended_at.is_some());
    assert_eq!(turn.files[0].path, "f");
    run(&server, Command::Resume { node: node.clone() });
    wait_status(&server, &node, AgentStatus::Idle);
    let specs = harness.specs.lock().unwrap();
    assert_eq!(specs.len(), 2);
    assert_eq!(specs[1].resume.as_deref(), Some("fake-session"));
}

#[test]
fn a_server_killed_mid_turn_leaves_the_agent_interrupted() {
    let w = world();
    let script = vec![vec![say("working"), write("f", "half\n"), Step::Hang]];
    let asking = vec![vec![permission()]];
    let (server, _) = w.open(script);
    let node = agent(&server, &w.work, Some("go"));
    until("the file", || w.work.join("f").exists().then_some(()));
    server.shutdown();
    let (server, _) = w.open(asking);
    assert_eq!(status(&server, &node), AgentStatus::Interrupted);
    let turn = &detail(&server, &node).turns[0];
    assert!(turn.ended_at.is_some());
    assert_eq!(turn.files.len(), 1, "the end snapshot is taken on recovery");
    assert!(matches!(
        server.replica().asks()[0].kind,
        AskKind::Review { .. }
    ));

    // A prompt resumes it; a second crash, with a permission open.
    prompt(&server, &node, "again");
    until("the permission", || {
        let asks = server.replica().asks().to_vec();
        asks.iter()
            .any(|a| matches!(a.kind, AskKind::Permission { .. }))
            .then_some(())
    });
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert_eq!(status(&server, &node), AgentStatus::Interrupted);
    assert!(
        !server
            .replica()
            .asks()
            .iter()
            .any(|a| matches!(a.kind, AskKind::Permission { .. }))
    );
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Process::new("git")
        .args(["-C", &dir.to_string_lossy()])
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn turn_diffs_see_shell_edits_and_leave_the_repository_alone() {
    let w = world();
    let repo = &w.work;
    git(repo, &["init", "--quiet"]);
    let put = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
    put(".gitignore", "ignored\n");
    put("changed", "a\nb\nc\n");
    put("gone", "bye\n");
    put("old name", "one\ntwo\nthree\nfour\n");
    git(repo, &["add", "."]);
    git(repo, &["commit", "--quiet", "-m", "start"]);
    put("staged", "staged\n");
    git(repo, &["add", "staged"]);
    put("dirty-before", "not from the agent\n");
    let state = || {
        (
            git(repo, &["status", "--porcelain"]),
            git(repo, &["for-each-ref"]),
            std::fs::read(repo.join(".git/index")).unwrap(),
        )
    };

    let (server, _) = w.open(vec![vec![permission()]]);
    let node = agent(&server, repo, Some("go"));
    let open = ask(&server, &node);
    // Edits no tool call reports.
    put("changed", "a\nB\nc\n");
    std::fs::remove_file(repo.join("gone")).unwrap();
    std::fs::rename(repo.join("old name"), repo.join("new name")).unwrap();
    put("ignored", "secret\n");
    put("added é", "new\n");
    std::fs::write(repo.join("binary"), [0, 159, 146, 150]).unwrap();
    let before = state();
    run(
        &server,
        Command::Answer {
            ask: open.id,
            answer: Answer::Option { id: "allow".into() },
        },
    );
    let files = turns(&server, &node, 1).remove(0).files;
    assert_eq!(state(), before);

    let find = |path: &str| files.iter().find(|f| f.path == path);
    assert_eq!(files.len(), 5, "{files:#?}");
    let changed = find("changed").unwrap();
    assert_eq!(changed.change, FileChange::Modified);
    let lines: Vec<_> = changed.hunks[0]
        .lines
        .iter()
        .map(|l| (l.kind, l.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (LineKind::Context, "a"),
            (LineKind::Remove, "b"),
            (LineKind::Add, "B"),
            (LineKind::Context, "c"),
        ]
    );
    assert_eq!(find("gone").unwrap().change, FileChange::Deleted);
    let renamed = find("new name").unwrap();
    assert_eq!(renamed.old_path.as_deref(), Some("old name"));
    assert_eq!(find("added é").unwrap().change, FileChange::Added);
    assert!(find("binary").unwrap().hunks.is_empty());
    assert!(matches!(
        server.replica().ask_of(&node).unwrap().kind,
        AskKind::Review { .. }
    ));
}

#[test]
fn agents_in_one_directory_are_labelled() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission()]]);
    let a = agent(&server, &w.work, Some("a"));
    ask(&server, &a);
    let b = agent(&server, &w.work, Some("b"));
    ask(&server, &b);
    assert_eq!(
        detail(&server, &a).turns[0].shared_with,
        std::slice::from_ref(&b)
    );
    assert_eq!(detail(&server, &b).turns[0].shared_with, [a]);
}

/// Submits the review it was given, through the same port a real shim uses.
struct Reviewer {
    submit: Mutex<Vec<Value>>,
    replies: Arc<Mutex<Vec<Value>>>,
    prompts: Arc<Mutex<Vec<String>>>,
}

struct ReviewerSession {
    spec: SessionSpec,
    sink: Sink,
    submit: Option<Value>,
    replies: Arc<Mutex<Vec<Value>>>,
    prompts: Arc<Mutex<Vec<String>>>,
}

impl Harness for Reviewer {
    fn info(&self) -> HarnessRef {
        HarnessRef {
            id: "reviewer".into(),
            label: "Reviewer".into(),
        }
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error> {
        let mut queued = self.submit.lock().unwrap();
        let submit = (!queued.is_empty()).then(|| queued.remove(0));
        Ok(Box::new(ReviewerSession {
            spec,
            sink,
            submit,
            replies: self.replies.clone(),
            prompts: self.prompts.clone(),
        }))
    }
}

/// One request to the server's MCP port, as the shim makes it.
fn mcp(spec: &SessionSpec, tool: Option<&str>, arguments: Value) -> Result<Value, String> {
    let env = |name: &str| {
        let env = &spec.mcp[0].env;
        env.iter().find(|(k, _)| k == name).unwrap().1.clone()
    };
    let mut stream = std::net::TcpStream::connect(env("LIM_MCP_ADDR")).unwrap();
    let request = json!({"token": env("LIM_MCP_TOKEN"), "tool": tool, "arguments": arguments});
    writeln!(stream, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    match reply.get("error") {
        Some(e) => Err(e.as_str().unwrap().into()),
        None => Ok(reply["ok"].clone()),
    }
}

impl Session for ReviewerSession {
    fn prompt(&mut self, text: &str) -> Result<(), Error> {
        self.prompts.lock().unwrap().push(text.into());
        if let Some(mut review) = self.submit.take() {
            // `$cmd` stands for the recorded command the prompt lists.
            let cmd = text
                .split("- id `")
                .nth(1)
                .and_then(|s| s.split('`').next());
            if let Some(cmd) = cmd {
                review = serde_json::from_str(&review.to_string().replace("$cmd", cmd)).unwrap();
            }
            let reply = mcp(&self.spec, Some("submit_review"), review);
            self.replies
                .lock()
                .unwrap()
                .push(reply.unwrap_or_else(Value::String));
        }
        (self.sink)(HarnessEvent::TurnEnded {
            reason: StopReason::Done,
        });
        Ok(())
    }
    fn respond(&mut self, _: &AskId, _: Answer) -> Result<(), Error> {
        Ok(())
    }
    fn cancel(&mut self) -> Result<(), Error> {
        Ok(())
    }
}

fn submission() -> Value {
    let example = |input: &str, evidence: Value| {
        json!({"input": input, "evidence": evidence,
            "before": {"prefix": "", "mark": "a", "suffix": ""},
            "after": {"prefix": "", "mark": "b", "suffix": ""},
            "code": ["+x", " y"]})
    };
    json!({"title": "t", "lead": "l", "unchanged": [], "unsure": [],
        "examples": [
            example("ran", json!({"type": "tested", "command": "$cmd"})),
            example("made up", json!({"type": "tested", "command": "nope"})),
            example("guess", json!({"type": "inferred"})),
        ],
        "steps": [{"title": "s", "reason": "r", "files": ["f"]}]})
}

fn test_run() -> Step {
    Step::Tool(ToolCall {
        title: "test".into(),
        kind: ToolKind::Execute,
        status: ToolStatus::Done,
        content: vec![ToolContent::Command {
            command: "go test".into(),
            exit_code: Some(0),
            output: "ok".into(),
        }],
    })
}

fn progress(server: &Server, node: &NodeId) -> ReviewProgress {
    until("the review", || {
        let review = detail(server, node).review?;
        (review.progress != ReviewProgress::Generating).then_some(review.progress)
    })
}

#[test]
fn a_review_is_generated_cached_and_decided() {
    let w = world();
    let script = vec![vec![
        write("f", "1\n"),
        write("g", "2\n"),
        test_run(),
        say("did it"),
    ]];
    let reviewer = Arc::new(Reviewer {
        submit: Mutex::new(vec![submission()]),
        replies: Arc::default(),
        prompts: Arc::default(),
    });
    let fake = Arc::new(lim_harness::fake::FakeHarness::new(script));
    let mut config = w.config();
    config.settings.review_harness = Some("reviewer".into());
    let server = Server::open(config, vec![fake, reviewer.clone()]).unwrap();
    let task = add(
        &server,
        None,
        "The task",
        NewNode::Task {
            markdown: "Make two files".into(),
        },
    );
    let node = add(
        &server,
        Some(&task),
        "a",
        NewNode::Agent(StartAgent {
            harness: "fake".into(),
            cwd: w.work.to_string_lossy().into_owned(),
            prompt: Some("go".into()),
            model: None,
            mode: None,
        }),
    );
    turns(&server, &node, 1);
    assert_eq!(
        server.replica().ask_of(&node).unwrap().kind.title(),
        "Review: a"
    );
    let open = || Command::OpenReview { node: node.clone() };
    run(&server, open());
    let ReviewProgress::Ready { doc } = progress(&server, &node) else {
        panic!("{:?}", progress(&server, &node));
    };
    let prompts = reviewer.prompts.lock().unwrap().clone();
    assert!(prompts[0].contains("Make two files") && prompts[0].contains("+1"));
    assert!(matches!(doc.examples[0].evidence, Evidence::Tested { .. }));
    assert_eq!(
        doc.examples[1].evidence,
        Evidence::Inferred,
        "cites nothing real"
    );
    assert_eq!(doc.examples[2].evidence, Evidence::Inferred);
    assert_eq!(doc.steps[0].files[0].hunks[0].lines[0].text, "1");
    assert_eq!(doc.steps[1].title, "Other changes");
    assert_eq!(doc.steps[1].files[0].path, "g");

    let inbox = || {
        server
            .replica()
            .ask_of(&node)
            .map(|a| a.kind.title().to_owned())
    };
    assert_eq!(inbox().as_deref(), Some("l"), "the review's own summary");

    run(&server, open());
    assert_eq!(reviewer.prompts.lock().unwrap().len(), 1, "cached");

    // A line comment waits for the send back.
    run(
        &server,
        Command::AddComment {
            node: node.clone(),
            anchor: Anchor::Line {
                path: "f".into(),
                line: 1,
                quote: "1".into(),
            },
            text: "why one?".into(),
            to: None,
        },
    );
    assert_eq!(messages(&server, &node).len(), 2);
    let send_back = Command::DecideReview {
        node: node.clone(),
        verdict: Verdict::SentBack,
        note: Some("try again".into()),
    };
    run(&server, send_back.clone());
    turns(&server, &node, 2);
    let sent = &messages(&server, &node)[2].1;
    assert!(sent.contains("try again") && sent.contains("f:1") && sent.contains("why one?"));
    assert_eq!(
        detail(&server, &node).review.unwrap().verdict,
        Some(Verdict::SentBack)
    );
    // The second turn changed nothing, so these changes are already decided.
    assert_eq!(fail(&server, send_back), ErrorCode::Conflict);
}

#[test]
fn a_reviewer_that_submits_nothing_or_nonsense_leaves_the_plain_diff() {
    let w = world();
    let mut bad = submission();
    bad["extra"] = json!(true);
    let reviewer = Arc::new(Reviewer {
        submit: Mutex::new(vec![bad]),
        replies: Arc::default(),
        prompts: Arc::default(),
    });
    let fake = Arc::new(lim_harness::fake::FakeHarness::new(vec![vec![write(
        "f", "1\n",
    )]]));
    let mut config = w.config();
    config.settings.review_harness = Some("reviewer".into());
    let server = Server::open(config, vec![fake, reviewer.clone()]).unwrap();
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    run(&server, Command::OpenReview { node: node.clone() });
    assert!(matches!(
        progress(&server, &node),
        ReviewProgress::Failed { .. }
    ));
    let refused = reviewer.replies.lock().unwrap()[0].to_string();
    assert!(refused.contains("extra"), "{refused}");
    assert_eq!(detail(&server, &node).turns[0].files.len(), 1);
    run(
        &server,
        Command::DecideReview {
            node: node.clone(),
            verdict: Verdict::Accepted,
            note: None,
        },
    );
    assert!(server.replica().asks().is_empty());
    let open = Command::OpenReview { node };
    assert_eq!(fail(&server, open), ErrorCode::Invalid, "all accepted");
}

#[test]
fn comments_reach_the_agent_and_get_its_answer() {
    let w = world();
    let (server, _) = w.open(vec![vec![say("because")]]);
    let plan = add(
        &server,
        None,
        "Plan",
        NewNode::Note {
            markdown: "per workspace".into(),
        },
    );
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    run(
        &server,
        Command::AddComment {
            node: plan.clone(),
            anchor: Anchor::Text {
                revision: 1,
                start: 0,
                end: 3,
                quote: "per".into(),
            },
            text: "why?".into(),
            to: Some(node.clone()),
        },
    );
    turns(&server, &node, 1);
    assert!(messages(&server, &node)[0].1.contains("why?"));
    let comment = detail(&server, &plan).comments.remove(0);
    assert_eq!(comment.replies[0].text, "because");
    run(
        &server,
        Command::ReplyComment {
            node: plan.clone(),
            comment: comment.id.clone(),
            text: "ok".into(),
        },
    );
    turns(&server, &node, 2);
    assert_eq!(detail(&server, &plan).comments[0].replies.len(), 3);
    run(
        &server,
        Command::ResolveComment {
            node: plan.clone(),
            comment: comment.id,
        },
    );
    assert!(detail(&server, &plan).comments[0].resolved);
}

#[test]
fn agents_write_only_below_their_own_node() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let other = note(&server, None, "private");
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    let spec = harness.specs.lock().unwrap()[0].clone();
    let call = |tool: &str, args: Value| mcp(&spec, Some(tool), args);
    let made = |reply: Value| {
        let text = reply.as_str().unwrap().to_owned();
        NodeId::new(text.split(": ").nth(1).unwrap())
    };

    let tree = call("read_tree", json!({})).unwrap();
    assert!(tree.as_str().unwrap().contains("private"));
    let child = made(
        call(
            "add_node",
            json!({"kind": "task", "title": "mine", "markdown": "m"}),
        )
        .unwrap(),
    );
    assert_eq!(
        server.replica().node(&child).unwrap().parent.as_ref(),
        Some(&node)
    );
    let grand = made(
        call(
            "add_node",
            json!({"kind": "note", "title": "deeper", "parent": child.as_str()}),
        )
        .unwrap(),
    );
    assert!(server.replica().node(&grand).is_some());
    call(
        "edit_node",
        json!({"node": child.as_str(), "done": true, "markdown": "m2", "base_revision": 1}),
    )
    .unwrap();
    assert_eq!(detail(&server, &child).note.unwrap().markdown, "m2");

    let before = server.replica().snapshot([]);
    for (tool, args) in [
        (
            "add_node",
            json!({"kind": "note", "title": "x", "parent": other.as_str()}),
        ),
        ("edit_node", json!({"node": other.as_str(), "title": "x"})),
        ("edit_node", json!({"node": node.as_str(), "title": "x"})),
        (
            "post_widget",
            json!({"node": other.as_str(), "title": "x", "blocks": []}),
        ),
        ("message_agent", json!({"node": node.as_str(), "text": "x"})),
        ("remove_node", json!({"node": other.as_str()})),
        (
            "add_node",
            json!({"kind": "note", "title": "x", "index": 0}),
        ),
    ] {
        assert!(call(tool, args.clone()).is_err(), "{tool} {args}");
    }
    assert_eq!(server.replica().snapshot([]), before);

    // Moved away, a node stops being the agent's.
    run(
        &server,
        Command::MoveNode {
            node: child.clone(),
            parent: None,
            index: None,
        },
    );
    assert!(call("edit_node", json!({"node": child.as_str(), "title": "x"})).is_err());

    let widget = made(
        call(
            "post_widget",
            json!({"title": "w", "pinned": true,
                "blocks": [{"type": "metric", "label": "n", "value": "1"}]}),
        )
        .unwrap(),
    );
    assert!(server.replica().node(&widget).unwrap().pinned);
    call(
        "post_widget",
        json!({"node": widget.as_str(), "title": "w2", "blocks": []}),
    )
    .unwrap();
    assert_eq!(server.replica().node(&widget).unwrap().title, "w2");

    let second = made(call("start_agent", json!({"prompt": "help me"})).unwrap());
    turns(&server, &second, 1);
    assert_eq!(
        server.replica().node(&second).unwrap().parent.as_ref(),
        Some(&node)
    );
    call(
        "message_agent",
        json!({"node": second.as_str(), "text": "more"}),
    )
    .unwrap();
    turns(&server, &second, 2);
    assert!(
        messages(&server, &second)[2]
            .1
            .contains("Message from the agent")
    );

    // A removed agent's token is worthless.
    run(&server, Command::RemoveNode { node });
    until("the token to go", || {
        call("read_tree", json!({})).is_err().then_some(())
    });
}

#[test]
fn the_stdio_shim_speaks_mcp() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    let spec = harness.specs.lock().unwrap()[0].clone();
    let mut child = Process::new(&spec.mcp[0].command)
        .args(&spec.mcp[0].args)
        .envs(spec.mcp[0].env.clone())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut request = |message: Value| {
        writeln!(input, "{message}").unwrap();
        serde_json::from_str::<Value>(&output.next().unwrap().unwrap()).unwrap()
    };
    let init = request(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-03-26"}}));
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    let list = request(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "add_node"));
    let added = request(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": "add_node", "arguments": {"kind": "note", "title": "via stdio"}}}));
    assert_eq!(added["result"]["isError"], false);
    assert_eq!(server.replica().children(Some(&node)).len(), 1);
    drop(input);
    assert!(child.wait().unwrap().success());
}

/// The real binary, killed with SIGKILL while an agent waits.
#[test]
fn the_binary_recovers_from_being_killed() {
    let w = world();
    let data = w.data();
    let start = || {
        let mut child = Process::new(env!("CARGO_BIN_EXE_lim-server"))
            .args(["--fake", "--port", "0", "--data-dir"])
            .arg(&data)
            .args(["--config", "/nonexistent"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let url = until("the address", || {
            let line = lines.next()?.ok()?;
            line.split("ws://").nth(1).map(str::to_owned)
        });
        std::thread::spawn(move || lines.count());
        (child, url)
    };
    let snapshot = |url: &str| {
        let token = std::fs::read_to_string(data.join("token")).unwrap();
        let stream = std::net::TcpStream::connect(url).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::tungstenite::client(format!("ws://{url}"), stream).unwrap();
        let hello = ClientFrame::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            token,
            client: "test".into(),
            last_seq: None,
        });
        let text = serde_json::to_string(&hello).unwrap();
        ws.send(tokio_tungstenite::tungstenite::Message::text(text))
            .unwrap();
        loop {
            let message = ws.read().unwrap().into_text().unwrap();
            if let ServerFrame::Snapshot { snapshot } = serde_json::from_str(&message).unwrap() {
                return snapshot;
            }
        }
    };
    let (mut child, url) = start();
    until("the permission", || {
        (!snapshot(&url).asks.is_empty()).then_some(())
    });
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, url) = start();
    let after = snapshot(&url);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(after.asks.is_empty(), "{:?}", after.asks);
    assert!(
        after
            .nodes
            .iter()
            .filter_map(Node::agent)
            .all(|a| a.status == AgentStatus::Interrupted)
    );
    assert_eq!(after.nodes.len(), 4, "seeded once");
}

#[test]
fn a_subdirectory_of_a_repository_keeps_its_ignores() {
    let w = world();
    git(&w.work, &["init", "--quiet"]);
    std::fs::write(w.work.join(".gitignore"), "node_modules/\n*.log\n").unwrap();
    let sub = w.work.join("web");
    std::fs::create_dir_all(sub.join("node_modules")).unwrap();
    let (server, _) = w.open(vec![vec![
        write("node_modules/dep", "x\n"),
        write("out.log", "x\n"),
        write("app.js", "x\n"),
    ]]);
    let node = agent(&server, &sub, Some("go"));
    let files = turns(&server, &node, 1).remove(0).files;
    let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["app.js"]);
}

#[test]
fn a_wordy_review_is_sent_back_to_be_shortened() {
    let w = world();
    let mut wordy = submission();
    wordy["lead"] = json!("Adds a file. Before there was none. ".repeat(5));
    wordy["unsure"] = json!(["a", "b", "c", "d"]);
    wordy["unchanged"] = json!(["x".repeat(101)]);
    let mut short = submission();
    short["lead"] = json!("Version 1.2 now writes e.g. two files.");
    short["unsure"] = json!([
        "No recorded commands were given.",
        "I did not read the file."
    ]);
    let reviewer = Arc::new(Reviewer {
        submit: Mutex::new(vec![wordy, short]),
        replies: Arc::default(),
        prompts: Arc::default(),
    });
    let fake = Arc::new(lim_harness::fake::FakeHarness::new(vec![vec![write(
        "f", "1\n",
    )]]));
    let mut config = w.config();
    config.settings.review_harness = Some("reviewer".into());
    let server = Server::open(config, vec![fake, reviewer.clone()]).unwrap();
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    run(&server, Command::OpenReview { node: node.clone() });
    assert!(matches!(
        progress(&server, &node),
        ReviewProgress::Failed { .. }
    ));
    let refused = reviewer.replies.lock().unwrap()[0].to_string();
    for reason in ["one sentence", "over 120", "more than 3", "over 100"] {
        assert!(refused.contains(reason), "{reason}: {refused}");
    }
    run(&server, Command::OpenReview { node: node.clone() });
    let ReviewProgress::Ready { doc } = progress(&server, &node) else {
        panic!("{:?}", reviewer.replies.lock().unwrap());
    };
    assert!(doc.unsure.is_empty(), "{:?}", doc.unsure);
}

#[test]
fn an_unnamed_agent_is_named_after_its_first_prompt() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let title = |node: &NodeId| server.replica().node(node).unwrap().title.clone();
    let start = |title: &str, prompt: Option<&str>| {
        add(
            &server,
            None,
            title,
            NewNode::Agent(StartAgent {
                harness: "fake".into(),
                cwd: w.work.to_string_lossy().into_owned(),
                prompt: prompt.map(Into::into),
                model: None,
                mode: None,
            }),
        )
    };
    let long = "Limit invite sends to twenty per workspace in every hour, please.\nMore.";
    let a = start("", Some(long));
    assert_eq!(title(&a), "Limit invite sends to twenty per workspace in…");
    let b = start("", None);
    assert_eq!(title(&b), "New agent");
    prompt(&server, &b, "Fix the flaky test.");
    prompt(&server, &b, "And another thing");
    assert_eq!(title(&b), "Fix the flaky test");
    let c = start("Mine", None);
    prompt(&server, &c, "hello");
    assert_eq!(title(&c), "Mine");
}

#[test]
fn archiving_stops_the_agents_inside_and_restoring_allows_prompts_again() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission()]]);
    let node = agent(&server, &w.work, Some("go"));
    ask(&server, &node);
    let archive = |archived| Command::SetArchived {
        node: node.clone(),
        archived,
    };
    run(&server, archive(true));
    assert!(server.replica().asks().is_empty());
    assert_eq!(status(&server, &node), AgentStatus::Interrupted);
    assert!(server.replica().is_archived(&node));
    assert_eq!(server.replica().live().count(), 0);
    let text = "more".into();
    let prompted = Command::Prompt {
        node: node.clone(),
        text,
    };
    assert_eq!(fail(&server, prompted), ErrorCode::Invalid);
    run(&server, archive(false));
    assert_eq!(server.replica().live().count(), 1);
    prompt(&server, &node, "more");
}
