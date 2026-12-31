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
fn a_running_agent_says_what_it_is_doing() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission(), say("done")]]);
    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = steps.clone();
    server
        .listen(Box::new(move |e| {
            if let Event::AgentStepped { step, .. } = &e.event {
                seen.lock().unwrap().push(step.clone());
            }
        }))
        .unwrap();
    let node = agent(&server, &w.work, Some("go"));
    let open = ask(&server, &node);
    run(
        &server,
        Command::Answer {
            ask: open.id,
            answer: Answer::Option { id: "allow".into() },
        },
    );
    turns(&server, &node, 1);
    let replica = server.replica();
    let info = replica.node(&node).unwrap().agent().unwrap();
    assert_eq!(info.step, None);
    assert!(steps.lock().unwrap().contains(&"Replying".to_owned()));
    let phases: Vec<_> = info.history.iter().map(|s| s.phase).collect();
    assert!(
        phases.ends_with(&[Phase::Working, Phase::Waiting, Phase::Working, Phase::Idle]),
        "{phases:?}"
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
        command: answer("allow").into(),
    });
    assert_eq!(a.outcome(&first), Ok(None));
}

/// The fake agent, except that it cannot hear an answer.
struct Deaf(lim_harness::fake::FakeHarness);

struct DeafSession(Box<dyn Session>);

impl Harness for Deaf {
    fn info(&self) -> HarnessRef {
        self.0.info()
    }
    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }
    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error> {
        Ok(Box::new(DeafSession(self.0.start(spec, sink)?)))
    }
}

impl Session for DeafSession {
    fn prompt(&mut self, text: &str) -> Result<(), Error> {
        self.0.prompt(text)
    }
    fn respond(&mut self, _: &AskId, _: Answer) -> Result<(), Error> {
        Err(Error::NoSuchAsk)
    }
    fn cancel(&mut self) -> Result<(), Error> {
        self.0.cancel()
    }
}

#[test]
fn an_answer_that_is_not_taken_fails_the_turn() {
    let w = world();
    let fake = lim_harness::fake::FakeHarness::new(vec![vec![permission(), say("no")]]);
    let server = Server::open(w.config(), vec![Arc::new(Deaf(fake))]).unwrap();
    let node = agent(&server, &w.work, Some("go"));
    let id = ask(&server, &node).id;
    run(
        &server,
        Command::Answer {
            ask: id,
            answer: Answer::Option { id: "allow".into() },
        },
    );
    until("the failure", || {
        matches!(status(&server, &node), AgentStatus::Failed { .. }).then_some(())
    });
    assert!(detail(&server, &node).turns[0].ended_at.is_some());
    assert!(server.replica().asks().is_empty());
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
    assert!(server.replica().asks().is_empty(), "no review to answer");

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
    assert!(server.replica().ask_of(&node).is_none());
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
        NewNode::Note {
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
            effort: None,
        }),
    );
    turns(&server, &node, 1);
    assert!(server.replica().ask_of(&node).is_none());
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

    assert_eq!(doc.lead, "l");
    assert!(server.replica().ask_of(&node).is_none());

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
                side: None,
                end: None,
            },
            text: "why one?".into(),
            to: None,
        },
    );
    assert_eq!(messages(&server, &node).len(), 2);
    let comment = detail(&server, &node).comments[0].id.clone();
    run(
        &server,
        Command::ReplyComment {
            node: node.clone(),
            comment,
            text: "and name it".into(),
            to: None,
        },
    );
    let send_back = Command::DecideReview {
        node: node.clone(),
        verdict: Verdict::SentBack,
        note: Some("try again".into()),
        end: None,
        comments: None,
    };
    run(&server, send_back.clone());
    turns(&server, &node, 2);
    let sent = &messages(&server, &node)[2].1;
    assert!(sent.contains("try again") && sent.contains("f:1") && sent.contains("why one?"));
    assert!(sent.contains("and name it"), "{sent}");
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
            end: None,
            comments: None,
        },
    );
    assert!(server.replica().asks().is_empty());
    let open = Command::OpenReview { node };
    assert_eq!(fail(&server, open), ErrorCode::Invalid, "all accepted");
}

fn reply(spec: &SessionSpec, comment: &CommentId, text: &str) -> Result<Value, String> {
    let args = json!({"comment": comment.as_str(), "text": text});
    mcp(spec, Some("reply_comment"), args)
}

#[test]
fn an_agent_replies_only_to_comments_it_was_sent() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    let other = agent(&server, &w.work, None);
    wait_status(&server, &other, AgentStatus::Idle);
    run(&server, comment(&node, "kept", None));
    run(&server, comment(&node, "sent", Some(other.clone())));
    turns(&server, &other, 1);
    let comments = detail(&server, &node).comments;
    let (kept, sent) = (&comments[0].id, &comments[1].id);
    let specs = harness.specs.lock().unwrap().clone();
    let [mine, theirs] = &specs[..] else {
        panic!("two sessions");
    };
    for (spec, id, text) in [
        (mine, sent, "not mine"),
        (theirs, kept, "not sent"),
        (theirs, &CommentId::new("nothing"), "no such"),
        (theirs, sent, "  "),
    ] {
        assert!(reply(spec, id, text).is_err(), "{text}");
    }
    assert!(
        detail(&server, &node)
            .comments
            .iter()
            .all(|c| c.replies.is_empty())
    );
    reply(theirs, sent, "yes").unwrap();
    assert_eq!(detail(&server, &node).comments[1].replies[0].text, "yes");
    assert_eq!(messages(&server, &other).len(), 2, "a reply starts no turn");
}

#[test]
fn comments_reach_the_agent_and_get_its_answer() {
    let w = world();
    let (server, harness) = w.open(vec![vec![say("done")]]);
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
    let comment = detail(&server, &plan).comments.remove(0);
    let asked = &messages(&server, &node)[0].1;
    assert!(
        asked.contains("why?") && asked.contains("reply_comment"),
        "{asked}"
    );
    // The parameters are named: an agent guesses `id` otherwise.
    assert!(
        asked.contains("`comment`") && asked.contains("`text`"),
        "{asked}"
    );
    assert!(
        asked.contains(&format!("[comment {}]", comment.id)),
        "{asked}"
    );
    assert!(
        comment.replies.is_empty(),
        "chat is not copied into the thread"
    );
    let spec = harness.specs.lock().unwrap()[0].clone();
    reply(&spec, &comment.id, "because").unwrap();
    let answered = detail(&server, &plan).comments.remove(0);
    assert_eq!(answered.replies[0].text, "because");
    assert_eq!(
        answered.replies[0].author,
        Actor::Agent { node: node.clone() }
    );
    run(
        &server,
        Command::ReplyComment {
            node: plan.clone(),
            comment: comment.id.clone(),
            text: "ok".into(),
            to: None,
        },
    );
    turns(&server, &node, 2);
    assert_eq!(detail(&server, &plan).comments[0].replies.len(), 2);
    let said = messages(&server, &node);
    let followed = &said.iter().rfind(|m| m.0 == Role::User).unwrap().1;
    assert!(
        followed.contains(&format!("Reply on [comment {}]", comment.id)),
        "{followed}"
    );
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
fn agents_read_what_a_terminal_printed() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let shell = add(
        &server,
        None,
        "",
        NewNode::Terminal {
            cwd: w.work.to_string_lossy().into_owned(),
            command: Some("echo printed $((6*7)); sleep 30".into()),
        },
    );
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    let spec = harness.specs.lock().unwrap()[0].clone();
    let call = |tool: &str, args: Value| mcp(&spec, Some(tool), args).unwrap();

    let tree = call("read_tree", json!({}));
    assert!(tree.as_str().unwrap().contains("terminal in "), "{tree}");
    until("the output to be readable", || {
        let read = call("read_node", json!({"node": shell.as_str()}));
        read["output"]
            .to_string()
            .contains("printed 42")
            .then_some(())
    });
    run(&server, Command::RemoveNode { node: shell });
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
            json!({"kind": "note", "title": "mine", "markdown": "m"}),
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
        json!({"node": child.as_str(), "markdown": "m2", "base_revision": 1}),
    )
    .unwrap();
    assert_eq!(detail(&server, &child).note.unwrap().markdown, "m2");

    let before = server.replica().snapshot([]);
    for (tool, args) in [
        (
            "add_node",
            json!({"kind": "note", "title": "x", "parent": other.as_str()}),
        ),
        ("edit_node", json!({"node": other.as_str(), "color": "red"})),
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

    // An agent may mark its own row, and change nothing else of it.
    let own = json!(node.as_str());
    call(
        "edit_node",
        json!({"node": own, "emoji": "\u{2753}", "color": "red"}),
    )
    .unwrap();
    let mark = server.replica().node(&node).unwrap().mark.clone();
    assert_eq!(mark.emoji.as_deref(), Some("\u{2753}"));
    assert_eq!(mark.color, Some(MarkColor::Red));
    assert!(
        call(
            "edit_node",
            json!({"node": own, "color": "none", "title": "x"})
        )
        .is_err()
    );
    assert!(call("edit_node", json!({"node": own, "emoji": "urgent"})).is_err());
    assert!(call("edit_node", json!({"node": own, "color": "blue"})).is_err());
    call(
        "edit_node",
        json!({"node": own, "emoji": "", "color": "none"}),
    )
    .unwrap();
    assert!(server.replica().node(&node).unwrap().mark.is_empty());

    // Moved away, a node stops being the agent's to mark.
    run(
        &server,
        Command::MoveNode {
            node: child.clone(),
            parent: None,
            index: None,
        },
    );
    assert!(call("edit_node", json!({"node": child.as_str(), "color": "red"})).is_err());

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

    // Posting again changes the widget it has, and another one has to be meant.
    let post = |args| call("post_widget", args);
    let again = made(post(json!({"title": "w2", "blocks": []})).unwrap());
    assert_eq!(again, widget);
    assert!(server.replica().node(&widget).unwrap().pinned);
    let refused = post(json!({"title": "w3", "blocks": []})).unwrap_err();
    assert!(refused.to_string().contains(widget.as_str()), "{refused}");
    assert!(
        post(json!({"node": widget.as_str(), "new": true, "title": "w3", "blocks": []})).is_err()
    );
    let other_widget = made(post(json!({"new": true, "title": "w3", "blocks": []})).unwrap());
    assert_ne!(other_widget, widget);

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
fn agents_edit_any_note() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let journal = note(&server, None, "Journal");
    let other = note(&server, None, "private");
    let node = add(
        &server,
        Some(&journal),
        "Agent",
        NewNode::Agent(StartAgent {
            harness: "fake".into(),
            cwd: w.work.to_string_lossy().into_owned(),
            prompt: None,
            model: None,
            mode: None,
            effort: None,
        }),
    );
    wait_status(&server, &node, AgentStatus::Idle);
    let spec = harness.specs.lock().unwrap()[0].clone();
    let call = |tool: &str, args: Value| mcp(&spec, Some(tool), args);

    let rev = detail(&server, &journal).note.unwrap().revision;
    call(
        "edit_node",
        json!({"node": journal.as_str(), "markdown": "robot thoughts",
            "base_revision": rev}),
    )
    .unwrap();
    assert_eq!(
        detail(&server, &journal).note.unwrap().markdown,
        "robot thoughts"
    );
    assert_eq!(detail(&server, &other).note.unwrap().markdown, "");
    // Also one that is neither above nor below it.
    call(
        "edit_node",
        json!({"node": other.as_str(), "markdown": "x", "base_revision": 1}),
    )
    .unwrap();
    assert_eq!(detail(&server, &other).note.unwrap().markdown, "x");
}

#[test]
fn agents_publish_pages_under_their_node() {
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
    let kind = |id: &NodeId| server.replica().node(id).unwrap().kind.clone();
    let content = |id: &NodeId| detail(&server, id).note.unwrap();
    let mime = |id: &NodeId| match kind(id) {
        NodeKind::Artifact { mime, .. } => mime,
        other => panic!("{other:?}"),
    };

    // The mime comes from the content, the path or the caller.
    let page = "<!DOCTYPE html><title>t</title>";
    let inline = made(call("add_artifact", json!({"title": "p", "content": page})).unwrap());
    assert_eq!(mime(&inline), "text/html");
    assert!(kind(&inline).is_page());
    let plain = made(call("add_artifact", json!({"title": "n", "content": "# hi"})).unwrap());
    assert_eq!(mime(&plain), "text/markdown");
    assert!(!kind(&plain).is_page());

    std::fs::write(w.work.join("report.html"), "<p>from a file</p>").unwrap();
    let from_file =
        made(call("add_artifact", json!({"title": "r", "path": "report.html"})).unwrap());
    assert_eq!(mime(&from_file), "text/html");
    assert_eq!(content(&from_file).markdown, "<p>from a file</p>");

    // Under a note of its own.
    let group = made(call("add_node", json!({"kind": "note", "title": "Pages"})).unwrap());
    let nested = made(
        call(
            "add_artifact",
            json!({"title": "c", "content": page, "parent": group.as_str()}),
        )
        .unwrap(),
    );
    assert_eq!(
        server.replica().node(&nested).unwrap().parent.as_ref(),
        Some(&group)
    );

    call(
        "update_artifact",
        json!({"node": inline.as_str(), "title": "p2", "content": "<p>two</p>"}),
    )
    .unwrap();
    assert_eq!(content(&inline).markdown, "<p>two</p>");
    assert_eq!(content(&inline).revision, 2);
    assert_eq!(server.replica().node(&inline).unwrap().title, "p2");
    assert_eq!(mime(&inline), "text/html");
    let tree = call("read_tree", json!({})).unwrap();
    assert!(tree.as_str().unwrap().contains("p2 [artifact text/html]"));

    let big = "x".repeat((20 << 20) + 1);
    std::fs::write(w.work.join("big.txt"), &big).unwrap();
    // A large one is taken, inline too, where quotes and newlines grow it.
    let large = "<p class=\"a\">\n".repeat((19 << 20) / 14);
    let sent = made(call("add_artifact", json!({"title": "large", "content": large})).unwrap());
    assert_eq!(content(&sent).markdown.len(), large.len());

    let before = server.replica().snapshot([]);
    for (tool, args) in [
        // Outside the working and temp directories.
        ("add_artifact", json!({"title": "x", "path": "/etc/hosts"})),
        (
            "add_artifact",
            json!({"title": "x", "path": "missing.html"}),
        ),
        ("add_artifact", json!({"title": "x", "path": "big.txt"})),
        ("add_artifact", json!({"title": "x", "content": big})),
        ("add_artifact", json!({"title": "x"})),
        (
            "add_artifact",
            json!({"title": "x", "content": "a", "path": "report.html"}),
        ),
        (
            "add_artifact",
            json!({"title": "x", "content": "a", "parent": other.as_str()}),
        ),
        (
            "add_artifact",
            json!({"title": "x", "content": "a", "parent": inline.as_str()}),
        ),
        (
            "update_artifact",
            json!({"node": group.as_str(), "content": "a"}),
        ),
        (
            "update_artifact",
            json!({"node": other.as_str(), "content": "a"}),
        ),
    ] {
        let said = call(tool, args);
        assert!(said.is_err(), "{tool}: {said:?}");
    }
    assert_eq!(server.replica().snapshot([]), before);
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
                effort: None,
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

/// A line comment on `f`, sent now if `to` is given.
fn comment(node: &NodeId, text: &str, to: Option<NodeId>) -> Command {
    Command::AddComment {
        node: node.clone(),
        anchor: Anchor::Line {
            path: "f".into(),
            line: 1,
            quote: "1".into(),
            side: Some(DiffSide::New),
            end: None,
        },
        text: text.into(),
        to,
    }
}

fn accept(node: &NodeId, end: Option<String>, comments: Option<Vec<CommentId>>) -> Command {
    Command::DecideReview {
        node: node.clone(),
        verdict: Verdict::Accepted,
        note: None,
        end,
        comments,
    }
}

fn changes(server: &Server, node: &NodeId) -> Changes {
    until("the changes", || detail(server, node).changes)
}

#[test]
fn the_changes_are_everything_since_the_last_accept() {
    let w = world();
    std::fs::write(w.work.join("f"), "0\n").unwrap();
    let (server, _) = w.open(vec![
        vec![write("f", "1\n")],
        vec![write("g", "2\n")],
        vec![write("h", "3\n")],
    ]);
    let node = agent(&server, &w.work, Some("one"));
    turns(&server, &node, 1);
    prompt(&server, &node, "two");
    turns(&server, &node, 2);
    let paths = |c: &Changes| c.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
    let both = changes(&server, &node);
    assert_eq!(paths(&both), ["f", "g"]);
    assert!(both.files.iter().all(|f| f.hash.len() == 16));

    let stale = accept(&node, Some("something older".into()), None);
    assert_eq!(fail(&server, stale), ErrorCode::Conflict);
    run(&server, accept(&node, Some(both.end.clone()), None));
    prompt(&server, &node, "three");
    turns(&server, &node, 3);
    assert_eq!(paths(&changes(&server, &node)), ["h"]);
}

#[test]
fn asking_about_a_line_prompts_the_agent_at_once() {
    let w = world();
    let (server, harness) = w.open(vec![vec![write("f", "1\n")], vec![say("done")]]);
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    run(&server, comment(&node, "why?", Some(node.clone())));
    turns(&server, &node, 2);
    wait_status(&server, &node, AgentStatus::Idle);
    let asked = &messages(&server, &node)[1].1;
    assert!(
        asked.contains("do not edit") && asked.contains("f:1"),
        "{asked}"
    );
    let answered = detail(&server, &node).comments.remove(0);
    assert!(answered.sent && answered.replies.is_empty());
    let spec = harness.specs.lock().unwrap()[0].clone();
    reply(&spec, &answered.id, "because").unwrap();
    let replies = detail(&server, &node).comments.remove(0).replies;
    assert_eq!(replies[0].text, "because");
}

#[test]
fn a_question_asked_while_busy_waits_its_turn() {
    let w = world();
    let (server, _) = w.open(vec![vec![write("f", "1\n"), permission()]]);
    let node = agent(&server, &w.work, Some("go"));
    let open = ask(&server, &node);
    run(&server, comment(&node, "why?", Some(node.clone())));
    assert_eq!(status(&server, &node), AgentStatus::Waiting);
    run(
        &server,
        Command::Answer {
            ask: open.id,
            answer: Answer::Option { id: "allow".into() },
        },
    );
    let done = turns(&server, &node, 2);
    assert!(done[1].prompt.contains("why?"));
}

#[test]
fn accepting_sends_or_drops_the_unsent_comments() {
    let w = world();
    let (server, _) = w.open(vec![
        vec![write("f", "1\n")],
        vec![write("f", "1\nmore\n")],
        vec![say("done")],
    ]);
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    run(&server, comment(&node, "drop me", None));
    run(&server, accept(&node, None, Some(Vec::new())));
    let dropped = detail(&server, &node).comments.remove(0);
    assert!(dropped.resolved && !dropped.sent);
    assert_eq!(messages(&server, &node).len(), 1, "nothing was sent");

    prompt(&server, &node, "again");
    turns(&server, &node, 2);
    run(&server, comment(&node, "send me", None));
    let id = detail(&server, &node).comments.remove(1).id;
    run(&server, accept(&node, None, Some(vec![id])));
    turns(&server, &node, 3);
    assert!(detail(&server, &node).comments[1].sent);
    let said = messages(&server, &node);
    let follow_up = &said.iter().rfind(|m| m.0 == Role::User).unwrap().1;
    assert!(follow_up.contains("I accepted") && follow_up.contains("send me"));
    assert!(!follow_up.contains("drop me"));
}

#[test]
fn viewed_marks_and_changes_survive_a_restart() {
    let w = world();
    let (server, _) = w.open(vec![vec![write("f", "1\n")]]);
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    let hash = changes(&server, &node).files[0].hash.clone();
    let mark = |hash: Option<String>| Command::SetViewed {
        node: node.clone(),
        path: "f".into(),
        hash,
    };
    run(&server, mark(Some(hash.clone())));
    run(&server, comment(&node, "sent", Some(node.clone())));
    turns(&server, &node, 2);
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    let after = detail(&server, &node);
    assert_eq!(after.viewed[0].hash, hash);
    assert_eq!(after.changes.unwrap().files[0].path, "f");
    assert!(after.comments[0].sent);
    run(&server, mark(None));
    assert!(detail(&server, &node).viewed.is_empty());
}

#[test]
fn a_changed_file_can_be_read_whole_and_no_other() {
    let w = world();
    std::fs::write(w.work.join("untouched"), "secret\n").unwrap();
    let (server, _) = w.open(vec![vec![write("f", "1\n2\n3\n")]]);
    let net = server.start_net().unwrap();
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    let end = changes(&server, &node).end;
    let mut client = Client::connect(&net, None);
    client.snapshot();
    let ask = |client: &mut Client, path: &str| {
        client.send(ClientFrame::File {
            node: node.clone(),
            path: path.into(),
        })
    };
    // Refused without an answer, so the next one answered is the second.
    ask(&mut client, "untouched");
    ask(&mut client, "f");
    let (path, at, lines) = client.find(|f| match f {
        ServerFrame::File {
            path, end, lines, ..
        } => Some((path, end, lines)),
        _ => None,
    });
    assert_eq!((path.as_str(), at), ("f", end));
    assert_eq!(lines, ["1", "2", "3"]);
}

#[test]
fn a_database_from_before_marks_sent_comments_as_sent() {
    let w = world();
    let (server, _) = w.open(vec![vec![write("f", "1\n")]]);
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    run(&server, comment(&node, "old", Some(node.clone())));
    turns(&server, &node, 2);
    server.shutdown();
    // As an older server left it: delivered, with no `sent` in the JSON.
    let db = rusqlite::Connection::open(w.data().join("lim.db")).unwrap();
    db.execute_batch(
        "UPDATE comments SET json = json_remove(json, '$.sent', '$.delivery');
         DROP TABLE changes; DROP TABLE viewed;",
    )
    .unwrap();
    drop(db);
    let (server, _) = w.open(Vec::new());
    assert!(detail(&server, &node).comments[0].sent);
    // The changes are worked out again when the review is opened.
    assert!(detail(&server, &node).changes.is_none());
    run(&server, Command::OpenReview { node: node.clone() });
    assert_eq!(changes(&server, &node).files[0].path, "f");
}

/// The delivery of the only comment on `node`.
fn delivery(server: &Server, node: &NodeId) -> (Delivery, bool) {
    let comment = detail(server, node).comments.remove(0);
    (comment.delivery, comment.sent)
}

#[test]
fn a_comment_dropped_with_the_queue_is_a_draft_again() {
    let w = world();
    let (server, harness) = w.open(vec![vec![permission()], vec![say("done")]]);
    let node = agent(&server, &w.work, Some("go"));
    ask(&server, &node);
    run(&server, comment(&node, "why?", Some(node.clone())));
    assert_eq!(delivery(&server, &node), (Delivery::Queued, true));
    let id = detail(&server, &node).comments[0].id.clone();
    let spec = harness.specs.lock().unwrap()[0].clone();
    assert!(reply(&spec, &id, "early").is_err(), "it has not arrived");

    run(&server, Command::Interrupt { node: node.clone() });
    until("the draft", || {
        (delivery(&server, &node) == (Delivery::Draft, false)).then_some(())
    });
    assert_eq!(turns(&server, &node, 1).len(), 1);

    // Sent again, with all of it, once there is something to add.
    run(
        &server,
        Command::ReplyComment {
            node: node.clone(),
            comment: id.clone(),
            text: "well?".into(),
            to: None,
        },
    );
    let done = turns(&server, &node, 2);
    assert!(done[1].prompt.contains("why?") && done[1].prompt.contains("well?"));
    until("the delivery", || {
        (delivery(&server, &node) == (Delivery::Delivered, true)).then_some(())
    });
    reply(&spec, &id, "because").unwrap();
}

#[test]
fn a_restart_or_removal_gives_queued_comments_back() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission()]]);
    let note = add(
        &server,
        None,
        "Plan",
        NewNode::Note {
            markdown: "per workspace".into(),
        },
    );
    let comment = |to: &NodeId| Command::AddComment {
        node: note.clone(),
        anchor: Anchor::Text {
            revision: 1,
            start: 0,
            end: 3,
            quote: "per".into(),
        },
        text: "why?".into(),
        to: Some(to.clone()),
    };
    let first = agent(&server, &w.work, Some("go"));
    ask(&server, &first);
    run(&server, comment(&first));
    assert_eq!(delivery(&server, &note), (Delivery::Queued, true));
    server.shutdown();
    let (server, _) = w.open(vec![vec![permission()]]);
    assert_eq!(delivery(&server, &note), (Delivery::Draft, false));

    let second = agent(&server, &w.work, Some("go"));
    ask(&server, &second);
    let id = detail(&server, &note).comments[0].id.clone();
    run(
        &server,
        Command::ReplyComment {
            node: note.clone(),
            comment: id,
            text: "?".into(),
            to: None,
        },
    );
    run(&server, comment(&second));
    run(&server, Command::RemoveNode { node: second });
    until("the draft", || {
        let comments = detail(&server, &note).comments;
        (comments[1].delivery == Delivery::Draft).then_some(())
    });
}

/// A plan note, and a comment on it for `to`.
fn plan(server: &Server) -> NodeId {
    add(
        server,
        None,
        "Plan",
        NewNode::Note {
            markdown: "per workspace".into(),
        },
    )
}

fn on_plan(plan: &NodeId, text: &str, to: Option<&NodeId>) -> Command {
    Command::AddComment {
        node: plan.clone(),
        anchor: Anchor::Text {
            revision: 1,
            start: 0,
            end: 3,
            quote: "per".into(),
        },
        text: text.into(),
        to: to.cloned(),
    }
}

#[test]
fn drafts_go_in_one_prompt_and_can_be_handed_over() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let plan = plan(&server);
    let first = agent(&server, &w.work, None);
    wait_status(&server, &first, AgentStatus::Idle);
    let second = agent(&server, &w.work, None);
    wait_status(&server, &second, AgentStatus::Idle);
    run(&server, on_plan(&plan, "why?", None));
    run(&server, on_plan(&plan, "how?", None));
    let threads = detail(&server, &plan).comments;
    let ids: Vec<_> = threads.iter().map(|c| c.id.clone()).collect();
    assert!(threads.iter().all(|c| c.state() == ThreadState::Draft));
    let send = |comments: Vec<CommentId>, to: &NodeId| Command::SendComments {
        node: plan.clone(),
        comments,
        to: to.clone(),
    };
    assert_eq!(fail(&server, send(Vec::new(), &first)), ErrorCode::NotFound);

    run(&server, send(ids.clone(), &first));
    turns(&server, &first, 1);
    let asked = messages(&server, &first)[0].1.clone();
    assert!(asked.contains("why?") && asked.contains("how?"), "{asked}");
    let threads = detail(&server, &plan).comments;
    assert!(threads.iter().all(|c| c.state() == ThreadState::Waiting));
    assert!(threads.iter().all(|c| c.to.as_ref() == Some(&first)));

    let specs = harness.specs.lock().unwrap().clone();
    let [one, two] = &specs[..] else {
        panic!("two sessions");
    };
    reply(one, &ids[0], "because").unwrap();
    let state = || detail(&server, &plan).comments[0].state();
    assert_eq!(state(), ThreadState::Answered);

    run(
        &server,
        Command::ReplyComment {
            node: plan.clone(),
            comment: ids[0].clone(),
            text: "you try".into(),
            to: Some(second.clone()),
        },
    );
    turns(&server, &second, 1);
    let told = messages(&server, &second)[0].1.clone();
    for part in ["why?", "because", "you try", "replied"] {
        assert!(told.contains(part), "{told}");
    }
    assert!(reply(one, &ids[0], "still me").is_err(), "handed over");
    reply(two, &ids[0], "mine now").unwrap();
    reply(one, &ids[1], "this one stayed").unwrap();

    let resolve = Command::ResolveComment {
        node: plan.clone(),
        comment: ids[0].clone(),
    };
    run(&server, resolve);
    let thread = detail(&server, &plan).comments.remove(0);
    assert_eq!(thread.state(), ThreadState::Resolved);
    assert_eq!(thread.resolved_by, Some(Actor::User));
    assert_eq!(fail(&server, send(ids.clone(), &first)), ErrorCode::Invalid);
    run(
        &server,
        Command::ReopenComment {
            node: plan.clone(),
            comment: ids[0].clone(),
        },
    );
    let thread = detail(&server, &plan).comments.remove(0);
    assert!(!thread.resolved && thread.resolved_by.is_none());
}

#[test]
fn an_agent_comments_resolves_and_edits_outside_its_own_nodes() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let plan = plan(&server);
    let other = agent(&server, &w.work, None);
    wait_status(&server, &other, AgentStatus::Idle);
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    let specs = harness.specs.lock().unwrap().clone();
    let [theirs, mine] = &specs[..] else {
        panic!("two sessions");
    };
    let call = |tool, args| mcp(mine, Some(tool), args);
    run(&server, on_plan(&plan, "why?", None));
    let draft = detail(&server, &plan).comments[0].id.clone();

    let on = plan.as_str();
    let missing = json!({"node": on, "quote": "nowhere", "text": "?"});
    assert!(call("add_comment", missing).is_err());
    let asked = json!({"node": on, "quote": "workspace", "text": "which one?"});
    call("add_comment", asked).unwrap();
    let thread = detail(&server, &plan).comments.remove(1);
    assert_eq!(thread.author, Actor::Agent { node: node.clone() });
    assert_eq!(thread.to.as_ref(), Some(&node));
    assert_eq!(thread.state(), ThreadState::Answered);
    assert!(messages(&server, &node).is_empty(), "it prompts nobody");

    let read = call("read_node", json!({"node": on})).unwrap().to_string();
    assert!(
        read.contains("why?") && read.contains("which one?"),
        "{read}"
    );

    // It resolves any thread, but replies only to those it has.
    assert!(reply(mine, &draft, "I know").is_err());
    call("resolve_comment", json!({"comment": draft.as_str()})).unwrap();
    let resolved = detail(&server, &plan).comments.remove(0);
    let by = Some(Actor::Agent { node: node.clone() });
    assert_eq!(resolved.resolved_by, by);
    let read = call("read_node", json!({"node": on})).unwrap().to_string();
    assert!(!read.contains("why?"), "{read}");
    assert!(reply(theirs, &thread.id, "me").is_err());

    // The user's reply reaches the agent that asked.
    run(
        &server,
        Command::ReplyComment {
            node: plan.clone(),
            comment: thread.id.clone(),
            text: "the first".into(),
            to: None,
        },
    );
    turns(&server, &node, 1);
    let told = &messages(&server, &node)[0].1;
    assert!(told.contains("the first") && told.contains(on), "{told}");

    let edit = json!({"node": on, "title": "Plan 2", "markdown": "per user",
        "base_revision": 1});
    call("edit_node", edit).unwrap();
    assert_eq!(detail(&server, &plan).note.unwrap().markdown, "per user");
    let marked = json!({"node": on, "color": "red"});
    assert!(call("edit_node", marked).is_err(), "marks stay close by");
    let row = json!({"node": other.as_str(), "title": "mine"});
    assert!(call("edit_node", row).is_err(), "not a note");
}

#[test]
fn an_agent_updates_an_artifact_it_was_sent_a_comment_on() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let owner = agent(&server, &w.work, None);
    wait_status(&server, &owner, AgentStatus::Idle);
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    let specs = harness.specs.lock().unwrap().clone();
    let [theirs, mine] = &specs[..] else {
        panic!("two sessions");
    };
    let page = "<html><style>p { x }</style><p>Twenty an <b>hour</b> each</p></html>";
    let added = mcp(
        theirs,
        Some("add_artifact"),
        json!({"title": "Report", "content": page}),
    )
    .unwrap();
    let id = added.as_str().unwrap().rsplit(' ').next().unwrap();
    let report = NodeId::new(id);
    assert_eq!(server.replica().node(&report).unwrap().author, Some(owner));
    let update = |text: &str| {
        let args = json!({"node": id, "content": text});
        mcp(mine, Some("update_artifact"), args)
    };
    assert!(update("<p>no</p>").is_err());
    let asked = json!({"node": id, "quote": "an  hour", "text": "why?"});
    mcp(mine, Some("add_comment"), asked).unwrap();
    assert!(
        update("<p>no</p>").is_err(),
        "starting a thread is not enough"
    );
    let thread = detail(&server, &report).comments.remove(0);
    assert_eq!(
        thread.anchor,
        Anchor::Page {
            revision: 1,
            quote: "an hour".into(),
            prefix: "Twenty ".into(),
            suffix: " each".into(),
        }
    );
    // By its source it would be listed nowhere.
    let source = Anchor::Text {
        revision: 1,
        start: 0,
        end: 6,
        quote: "<html>".into(),
    };
    let refused = fail(
        &server,
        Command::AddComment {
            node: report.clone(),
            anchor: source,
            text: "lost".into(),
            to: None,
        },
    );
    assert_eq!(refused, ErrorCode::Invalid);
    run(
        &server,
        Command::AddComment {
            node: report.clone(),
            anchor: thread.anchor,
            text: "say so".into(),
            to: Some(node.clone()),
        },
    );
    turns(&server, &node, 1);
    update("<p>an hour</p>").unwrap();
}

fn job(id: &str, parent: Option<&str>, kind: JobKind) -> Job {
    Job {
        id: id.into(),
        parent: parent.map(Into::into),
        kind,
        title: id.into(),
        state: JobState::Running,
        step: None,
        started_at: Timestamp(1),
        ended_at: None,
        item: None,
    }
}

fn job_states(server: &Server, node: &NodeId) -> Vec<(String, JobState)> {
    let replica = server.replica();
    let jobs = replica.jobs(node).iter();
    jobs.map(|j| (j.id.to_string(), j.state)).collect()
}

#[test]
fn a_job_is_stopped_with_those_under_it_and_the_turn_goes_on() {
    let w = world();
    let inside = Item {
        id: "i1".into(),
        turn: None,
        at: Timestamp(0),
        job: Some("outer".into()),
        body: ItemBody::Message {
            role: Role::Agent,
            text: "from the subagent".into(),
        },
    };
    let script = vec![vec![
        Step::Job(job("outer", None, JobKind::Subagent)),
        Step::Job(job("inner", Some("outer"), JobKind::Command)),
        Step::Job(job("other", None, JobKind::Command)),
        Step::Item(inside),
        Step::Hang,
    ]];
    let (server, _) = w.open(script);
    let node = agent(&server, &w.work, Some("go"));
    until("the jobs", || {
        (job_states(&server, &node).len() == 3).then_some(())
    });
    let items = until("its item", || {
        let items = detail(&server, &node).items;
        items.iter().any(|i| i.job.is_some()).then_some(items)
    });
    assert_eq!(items.iter().filter(|i| i.job.is_some()).count(), 1);

    let stop = Command::StopJob {
        node: node.clone(),
        job: "outer".into(),
    };
    run(&server, stop);
    let stopped = JobState::Stopped;
    until("the stop", || {
        let states = job_states(&server, &node);
        (states[0].1 == stopped && states[1].1 == stopped).then_some(())
    });
    assert_eq!(job_states(&server, &node)[2].1, JobState::Running);
    assert_eq!(status(&server, &node), AgentStatus::Running);

    // What still ran when the server went is not running when it returns.
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert!(
        job_states(&server, &node)
            .iter()
            .all(|(_, s)| *s == stopped)
    );
}

#[test]
fn slash_commands_are_kept_by_directory_and_followed() {
    let slash = |name: &str| SlashCommand {
        name: name.into(),
        ..SlashCommand::default()
    };
    let w = world();
    let asked = || ClientFrame::SlashCommands {
        harness: "fake".into(),
        cwd: w.work.display().to_string(),
    };
    let heard = |c: &mut Client| {
        c.find(|f| match f {
            ServerFrame::SlashCommands { cwd, commands, .. } => Some((cwd, commands)),
            _ => None,
        })
    };
    let here = w.work.display().to_string();
    {
        let (server, _) = w.open(vec![
            vec![Step::SlashCommands(vec![slash("a")])],
            vec![Step::SlashCommands(vec![slash("a"), slash("b")])],
        ]);
        let net = server.start_net().unwrap();
        let mut client = Client::connect(&net, None);
        client.send(asked());
        assert_eq!(heard(&mut client), (here.clone(), vec![]));
        let node = agent(&server, &w.work, Some("go"));
        assert_eq!(heard(&mut client), (here.clone(), vec![slash("a")]));
        turns(&server, &node, 1);
        prompt(&server, &node, "again");
        assert_eq!(heard(&mut client).1, [slash("a"), slash("b")]);
        drop(net);
        server.shutdown();
    }
    // Known before an agent is up, and only where one has been.
    let (server, _) = w.open(vec![]);
    let net = server.start_net().unwrap();
    let mut client = Client::connect(&net, None);
    client.send(asked());
    assert_eq!(heard(&mut client).1, [slash("a"), slash("b")]);
    client.send(ClientFrame::SlashCommands {
        harness: "fake".into(),
        cwd: "/nowhere at all".into(),
    });
    assert_eq!(heard(&mut client), ("/nowhere at all".into(), vec![]));
}

fn schedule(w: &World, prompt: &str) -> Schedule {
    Schedule {
        id: "flaky".into(),
        parent: None,
        title: "Flaky tests".into(),
        cron: "0 3 * * *".into(),
        agent: StartAgent {
            harness: "fake".into(),
            cwd: w.work.to_string_lossy().into_owned(),
            prompt: Some(prompt.into()),
            model: None,
            mode: None,
            effort: None,
        },
        enabled: true,
        catch_up: true,
        last_run: None,
        next_run: None,
        runs: Vec::new(),
    }
}

fn runs(server: &Server) -> Vec<ScheduleRun> {
    server.replica().schedules()[0].runs.clone()
}

fn run_now(server: &Server) -> NodeId {
    let schedule = "flaky".into();
    run(server, Command::RunSchedule { schedule }).unwrap()
}

fn over(server: &Server, count: usize) -> Vec<ScheduleRun> {
    until("the run to end", || {
        let runs = runs(server);
        (runs.len() == count && runs.iter().all(|r| r.ended_at.is_some())).then_some(runs)
    })
}

/// Holds its turn open with a permission, so that a test can act for it.
fn finish_run(server: &Server, harness: &Recording, node: &NodeId, outcome: &str, summary: &str) {
    let ask = ask(server, node);
    let spec = harness.specs.lock().unwrap().last().unwrap().clone();
    let tools = mcp(&spec, None, Value::Null).unwrap().to_string();
    assert!(tools.contains("finish_run"));
    let args = json!({"outcome": outcome, "summary": summary});
    mcp(&spec, Some("finish_run"), args).unwrap();
    let runs = runs(server);
    let run_of = |r: &&ScheduleRun| r.agent.as_ref() == Some(node);
    assert!(runs.iter().find(run_of).unwrap().ended_at.is_none());
    let answer = Answer::Option { id: "allow".into() };
    run(
        server,
        Command::Answer {
            ask: ask.id,
            answer,
        },
    );
}

#[test]
fn a_schedule_keeps_what_its_runs_found() {
    let w = world();
    let turn = || vec![permission()];
    let (server, harness) = w.open(vec![turn(), turn(), turn()]);
    let saved = schedule(&w, "look at CI");
    run(
        &server,
        Command::SaveSchedule {
            schedule: saved.clone(),
        },
    );

    let first = run_now(&server);
    assert_eq!(
        fail(
            &server,
            Command::RunSchedule {
                schedule: "flaky".into()
            }
        ),
        ErrorCode::Conflict
    );
    // Due again while it is going.
    let due = server.replica().schedules()[0].next_run.unwrap();
    server.tick(due);
    finish_run(&server, &harness, &first, "found", "sync_test failed twice");
    let seen = over(&server, 2);
    assert_eq!(seen[0].outcome, Some(RunOutcome::Found));
    assert_eq!(seen[0].agent.as_ref(), Some(&first));
    assert!(seen[0].by_hand);
    assert_eq!(seen[1].outcome, Some(RunOutcome::Skipped));
    assert!(!server.replica().node(&first).unwrap().archived);

    // A client that saves what it had does not lose them.
    run(&server, Command::SaveSchedule { schedule: saved });
    assert_eq!(runs(&server), seen);

    let second = run_now(&server);
    let asked = &messages(&server, &second)[0].1;
    assert!(asked.starts_with("The last finding was on "), "{asked}");
    assert!(asked.contains("(found): sync_test failed twice"), "{asked}");
    assert!(asked.ends_with("look at CI"), "{asked}");
    finish_run(&server, &harness, &second, "same as before", "still two");
    assert_eq!(over(&server, 3)[2].outcome, Some(RunOutcome::SameAsBefore));
    until("it to be archived", || {
        server.replica().node(&second)?.archived.then_some(())
    });

    // One that says nothing stays, and is no longer offered the tool.
    let third = run_now(&server);
    let ask = ask(&server, &third);
    let answer = Answer::Option { id: "allow".into() };
    run(
        &server,
        Command::Answer {
            ask: ask.id,
            answer,
        },
    );
    assert_eq!(over(&server, 4)[3].outcome, Some(RunOutcome::Unknown));
    assert!(!server.replica().node(&third).unwrap().archived);
    let spec = harness.specs.lock().unwrap().last().unwrap().clone();
    let args = json!({"outcome": "found", "summary": "late"});
    assert!(mcp(&spec, Some("finish_run"), args).is_err());
}

#[test]
fn a_quiet_run_with_a_message_waiting_is_not_archived() {
    let w = world();
    let (server, harness) = w.open(vec![vec![permission()], vec![say("sure")]]);
    run(
        &server,
        Command::SaveSchedule {
            schedule: schedule(&w, "look"),
        },
    );
    let node = run_now(&server);
    ask(&server, &node);
    prompt(&server, &node, "and this?");
    finish_run(&server, &harness, &node, "nothing", "all fine");
    turns(&server, &node, 2);
    assert_eq!(over(&server, 1)[0].outcome, Some(RunOutcome::Nothing));
    assert!(!server.replica().node(&node).unwrap().archived);
}

#[test]
fn a_run_that_cannot_start_or_is_cut_short_is_recorded() {
    let w = world();
    let (server, _) = w.open(vec![vec![permission()], vec![permission()]]);
    run(
        &server,
        Command::SaveSchedule {
            schedule: schedule(&w, "look"),
        },
    );
    std::fs::rename(&w.work, w.dir.path().join("moved")).unwrap();
    let node = run_now(&server);
    let seen = runs(&server);
    assert_eq!(seen[0].outcome, Some(RunOutcome::Failed));
    assert!(
        seen[0]
            .summary
            .as_ref()
            .unwrap()
            .contains("not a directory")
    );
    assert_eq!(seen[0].agent.as_ref(), Some(&node));
    let agent = server
        .replica()
        .node(&node)
        .unwrap()
        .agent()
        .unwrap()
        .clone();
    assert!(matches!(agent.status, AgentStatus::Failed { .. }));
    assert_eq!(agent.turns_ended, 1);
    // It can still be turned off.
    let mut off = schedule(&w, "look");
    off.enabled = false;
    run(&server, Command::SaveSchedule { schedule: off });

    std::fs::rename(w.dir.path().join("moved"), &w.work).unwrap();
    let node = run_now(&server);
    ask(&server, &node);
    run(
        &server,
        Command::SetArchived {
            node,
            archived: true,
        },
    );
    assert_eq!(over(&server, 2)[1].outcome, Some(RunOutcome::Unknown));

    let node = run_now(&server);
    ask(&server, &node);
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    let last = over(&server, 3).remove(2);
    assert_eq!(last.outcome, Some(RunOutcome::Failed));
    assert!(last.summary.unwrap().contains("server stopped"));
}

#[test]
fn a_missed_run_is_skipped_by_a_schedule_that_does_not_catch_up() {
    let w = world();
    let (server, _) = w.open(vec![]);
    let mut saved = schedule(&w, "look at CI");
    saved.catch_up = false;
    run(&server, Command::SaveSchedule { schedule: saved });
    let due = server.replica().schedules()[0].next_run.unwrap();
    server.tick(Timestamp(due.0 + 3_600_000));
    let runs = runs(&server);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].outcome, Some(RunOutcome::Skipped));
    assert_eq!(runs[0].at, due);
    assert!(runs[0].agent.is_none());
}

#[test]
fn an_agent_archives_itself_when_its_turn_ends() {
    let w = world();
    let (server, harness) = w.open(vec![vec![permission()]]);
    let saved = schedule(&w, "look at CI");
    run(&server, Command::SaveSchedule { schedule: saved });
    let node = run_now(&server);
    let ask = ask(&server, &node);
    let spec = harness.specs.lock().unwrap().last().unwrap().clone();
    mcp(&spec, Some("archive_self"), json!({})).unwrap();
    assert!(!server.replica().node(&node).unwrap().archived);
    let answer = Answer::Option { id: "allow".into() };
    run(
        &server,
        Command::Answer {
            ask: ask.id,
            answer,
        },
    );
    until("it to be archived", || {
        server.replica().node(&node)?.archived.then_some(())
    });
}
