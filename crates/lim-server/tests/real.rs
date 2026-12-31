//! The server with a real harness. Opt-in, and sends no prompt, so it costs
//! nothing: `cargo test -p lim-server --test real -- --ignored`.

mod common;

use std::sync::Arc;

use common::*;
use lim_harness::Harness as _;
use lim_harness::acp::AcpHarness;
use lim_proto::*;
use lim_server::Server;

#[test]
#[ignore = "needs opencode installed"]
fn an_opencode_session_comes_up_and_down() {
    comes_up(AcpHarness::opencode());
}

#[test]
#[ignore = "needs claude-agent-acp and a login"]
fn a_claude_session_comes_up_and_down() {
    comes_up(AcpHarness::claude());
}

fn comes_up(harness: AcpHarness) {
    let w = world();
    let id = harness.info().id;
    let server = Server::open(w.config(), vec![Arc::new(harness)]).unwrap();
    let node = add(
        &server,
        None,
        "real",
        NewNode::Agent(StartAgent {
            harness: id,
            cwd: w.work.to_string_lossy().into_owned(),
            prompt: None,
            model: None,
            mode: None,
            effort: None,
        }),
    );
    until("the session", || match status(&server, &node) {
        AgentStatus::Idle => Some(()),
        AgentStatus::Failed { error } => panic!("{error}"),
        _ => None,
    });
    let info = server
        .replica()
        .node(&node)
        .unwrap()
        .agent()
        .unwrap()
        .clone();
    println!(
        "model {:?}, {} models, {} modes",
        info.model,
        info.capabilities.models.len(),
        info.capabilities.modes.len()
    );
    let net = server.start_net().unwrap();
    let mut client = Client::connect(&net, None);
    client.send(ClientFrame::SlashCommands {
        harness: info.harness.id.clone(),
        cwd: info.cwd.clone(),
    });
    // They may come a moment after the session.
    let slash = client.find(|f| match f {
        ServerFrame::SlashCommands { commands, .. } if !commands.is_empty() => Some(commands),
        _ => None,
    });
    println!("{} commands, first {:?}", slash.len(), slash[0]);
    drop(net);
    run(&server, Command::RemoveNode { node });
    server.shutdown();
}

/// A whole round with a real model: prompt, approve, diff, review. Costs a few
/// cents. `LIM_E2E_DIR` is where the throwaway repository goes.
fn round(harness: AcpHarness, model: &str, mode: Option<&str>, files: &[(&str, &str)]) {
    let w = world();
    let id = harness.info().id;
    let base = std::env::var("LIM_E2E_DIR").map_or_else(|_| w.dir.path().to_owned(), Into::into);
    let repo = base.join(format!("e2e-{id}-{}", std::process::id()));
    std::fs::create_dir_all(&repo).unwrap();
    for (name, contents) in files {
        std::fs::write(repo.join(name), contents).unwrap();
    }
    let init = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(init.success());
    let server = Server::open(w.config(), vec![Arc::new(harness)]).unwrap();
    let node = add(
        &server,
        None,
        "",
        NewNode::Agent(StartAgent {
            harness: id,
            cwd: repo.to_string_lossy().into_owned(),
            prompt: Some(
                "Create the file hello.txt containing exactly the word hello. Then reply done."
                    .into(),
            ),
            model: Some(model.into()),
            mode: mode.map(Into::into),
            effort: None,
        }),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(240);
    let mut approved = 0;
    let turn = loop {
        assert!(
            std::time::Instant::now() < deadline,
            "stuck: {:?} {:?}",
            status(&server, &node),
            messages(&server, &node)
        );
        if let AgentStatus::Failed { error } = status(&server, &node) {
            panic!("{error}");
        }
        for ask in server.replica().asks() {
            if let AskKind::Permission { title, options, .. } = &ask.kind {
                println!("permission: {title}");
                let allow = options
                    .iter()
                    .find(|o| o.kind == PermissionKind::AllowOnce)
                    .unwrap();
                let answer = Answer::Option {
                    id: allow.id.clone(),
                };
                let command = Command::Answer {
                    ask: ask.id.clone(),
                    answer,
                };
                approved += usize::from(server.execute(common::id(), command, Actor::User).is_ok());
            }
        }
        let turns = server.detail(&node).unwrap().unwrap().turns;
        if let Some(turn) = turns.into_iter().find(|t| t.ended_at.is_some()) {
            break turn;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    println!("approved {approved}");
    println!("messages: {:?}", messages(&server, &node));
    println!(
        "usage: {:?}",
        server.replica().node(&node).unwrap().agent().unwrap().usage
    );
    let paths: Vec<_> = turn.files.iter().map(|f| f.path.as_str()).collect();
    println!("diff: {paths:?}");
    assert!(approved > 0, "no permission was asked");
    assert_eq!(paths, ["hello.txt"]);

    run(&server, Command::OpenReview { node: node.clone() });
    let progress = loop {
        assert!(std::time::Instant::now() < deadline, "the review is stuck");
        let review = server.detail(&node).unwrap().unwrap().review.unwrap();
        if review.progress != ReviewProgress::Generating {
            break review.progress;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    match progress {
        ReviewProgress::Ready { doc } => println!("review: {doc:#?}"),
        other => panic!("{other:?}"),
    }
    for ask in server.replica().asks() {
        println!("inbox: {}", ask.kind.title());
    }
    println!("title: {}", server.replica().node(&node).unwrap().title);
    server.shutdown();
}

#[test]
#[ignore = "spends tokens"]
fn a_round_with_claude() {
    round(AcpHarness::claude(), "haiku", Some("default"), &[]);
}

#[test]
#[ignore = "spends tokens"]
fn a_round_with_opencode() {
    let ask = r#"{"permission": {"edit": "ask", "bash": "ask"}}"#;
    round(
        AcpHarness::opencode(),
        "google/gemini-3.5-flash-lite",
        None,
        &[("opencode.json", ask)],
    );
}

/// The user's default model may belong to a provider they are not logged in to;
/// either way the turn has to end with something said, not hang.
#[test]
#[ignore = "spends tokens on the default model"]
fn opencode_default_model_answers_or_says_why() {
    let w = world();
    let server = Server::open(w.config(), vec![Arc::new(AcpHarness::opencode())]).unwrap();
    let node = add(
        &server,
        None,
        "real",
        NewNode::Agent(StartAgent {
            harness: "opencode".into(),
            cwd: w.work.to_string_lossy().into_owned(),
            prompt: Some("Reply with the word ok.".into()),
            model: None,
            mode: None,
            effort: None,
        }),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while server
        .detail(&node)
        .unwrap()
        .unwrap()
        .turns
        .iter()
        .all(|t| t.ended_at.is_none())
        && !matches!(status(&server, &node), AgentStatus::Failed { .. })
    {
        assert!(std::time::Instant::now() < deadline, "it hangs");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    println!("status: {:?}", status(&server, &node));
    println!("messages: {:?}", messages(&server, &node));
    server.shutdown();
}

/// Whether a real model finds `finish_run` and is told of the last finding.
fn scheduled(harness: AcpHarness, model: &str, mode: Option<&str>) {
    let w = world();
    let agent = StartAgent {
        harness: harness.info().id,
        cwd: w.work.to_string_lossy().into_owned(),
        prompt: Some("Read status.txt and tell me what is broken.".into()),
        model: Some(model.into()),
        mode: mode.map(Into::into),
        effort: None,
    };
    std::fs::write(w.work.join("status.txt"), "The nightly backup failed.\n").unwrap();
    let server = Server::open(w.config(), vec![Arc::new(harness)]).unwrap();
    let id = ScheduleId::new("watch");
    let schedule = Schedule {
        id: id.clone(),
        parent: None,
        title: "Watch".into(),
        cron: "0 3 * * *".into(),
        agent,
        enabled: true,
        catch_up: true,
        last_run: None,
        next_run: None,
        runs: Vec::new(),
    };
    run(&server, Command::SaveSchedule { schedule });
    for (i, wanted) in [RunOutcome::Found, RunOutcome::SameAsBefore]
        .into_iter()
        .enumerate()
    {
        let schedule = id.clone();
        let node = run(&server, Command::RunSchedule { schedule }).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let done = loop {
            let last = server.replica().schedules()[0].runs[i].clone();
            if last.ended_at.is_some() {
                break last;
            }
            let said = messages(&server, &node);
            assert!(std::time::Instant::now() < deadline, "stuck: {said:?}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        println!("{:?}: {:?}", done.outcome, done.summary);
        assert_eq!(done.outcome, Some(wanted), "{:?}", messages(&server, &node));
    }
    server.shutdown();
}

#[test]
#[ignore = "spends tokens"]
fn a_schedule_with_claude() {
    scheduled(AcpHarness::claude(), "haiku", Some("bypassPermissions"));
}

#[test]
#[ignore = "spends tokens"]
fn a_schedule_with_opencode() {
    scheduled(AcpHarness::opencode(), "google/gemini-3.5-flash-lite", None);
}
