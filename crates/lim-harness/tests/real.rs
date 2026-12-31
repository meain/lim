//! Drives a real agent. Costs money, so it only runs when asked:
//!
//! ```sh
//! LIM_HARNESS=claude LIM_MODEL=haiku LIM_MODE=default LIM_DIR=/tmp/throwaway \
//!   LIM_STEPS=prompt,edit cargo test -p lim-harness --test real -- --ignored --nocapture
//! ```
//!
//! Without `LIM_STEPS` it only starts a session and prints what it offers.
//! `LIM_SLASH="/name words"` is what the step `slash` sends.
//! `LIM_DENY=1` refuses every permission instead of allowing it.
//! `LIM_DIR` must be a directory that may be written to. `LIM_FRAMES` appends
//! the raw ACP lines to a file; `LIM_MCP` is a stdio MCP server to register.

use std::io::Write;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use lim_harness::acp::{AcpConfig, AcpHarness, Direction};
use lim_harness::{Harness, HarnessEvent, McpServer, Session, SessionSpec, Sink};
use lim_proto::{Answer, AskKind, Capabilities, ItemBody, Job, JobKind, JobState, put_job};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

struct Run {
    harness: AcpHarness,
    spec: SessionSpec,
    session: Option<Box<dyn Session>>,
    events: mpsc::Receiver<HarnessEvent>,
    id: String,
    jobs: Vec<Job>,
}

impl Run {
    fn start(&mut self) -> Capabilities {
        let (send, events) = mpsc::channel();
        self.events = events;
        let sink: Sink = Arc::new(move |e| {
            let _ = send.send(e);
        });
        self.session = Some(self.harness.start(self.spec.clone(), sink).expect("starts"));
        loop {
            match self.next() {
                HarnessEvent::Ready {
                    session,
                    capabilities,
                    model,
                    mode,
                    effort: _,
                } => {
                    println!("READY model={model:?} mode={mode:?}");
                    self.id = session;
                    return capabilities;
                }
                HarnessEvent::Exited { error } => panic!("exited: {error:?}"),
                other => println!("  {other:?}"),
            }
        }
    }

    fn next(&self) -> HarnessEvent {
        self.events
            .recv_timeout(Duration::from_secs(120))
            .expect("an event within two minutes")
    }

    /// Runs a turn, allowing what is asked for and picking the last option.
    fn turn(&mut self, name: &str, prompt: &str, cancel: bool) {
        println!("=== {name}");
        let began = Instant::now();
        let session = self.session.as_mut().expect("started");
        session.prompt(prompt).expect("accepted");
        let mut cancelled = false;
        loop {
            let event = self.next();
            match &event {
                HarnessEvent::TextDelta { .. } | HarnessEvent::ItemStarted(_) if cancel => {
                    if !cancelled {
                        cancelled = true;
                        self.session.as_mut().unwrap().cancel().expect("cancels");
                        println!("  (cancel sent)");
                    }
                }
                HarnessEvent::TextDelta { .. } => {}
                HarnessEvent::ItemUpdated(item) => match &item.body {
                    ItemBody::Thought { .. } => println!("  thought"),
                    body => println!("  {body:?}"),
                },
                HarnessEvent::ItemStarted(_) => {}
                HarnessEvent::Ask { id, kind } => {
                    println!("  ASK {kind:?}");
                    let answer = match kind {
                        AskKind::Permission { options, .. } => options
                            .iter()
                            .filter(|_| env("LIM_DENY").is_none())
                            .find(|o| o.kind == lim_proto::PermissionKind::AllowOnce)
                            .map(|o| Answer::Option { id: o.id.clone() }),
                        AskKind::Question { options, .. } => {
                            options.last().map(|o| Answer::Option { id: o.id.clone() })
                        }
                    }
                    .unwrap_or(Answer::Cancelled);
                    let session = self.session.as_mut().unwrap();
                    session.respond(id, answer.clone()).expect("answers");
                    assert!(session.respond(id, answer).is_err(), "answered twice");
                }
                HarnessEvent::TurnEnded { reason } => {
                    println!("  ENDED {reason:?} after {:?}", began.elapsed());
                    return;
                }
                HarnessEvent::Exited { error } => panic!("exited: {error:?}"),
                HarnessEvent::Job(job) => {
                    println!("  {job:?}");
                    put_job(&mut self.jobs, job);
                }
                other => println!("  {other:?}"),
            }
        }
    }

    /// A subagent and a background command, then the command stopped.
    fn jobs(&mut self) {
        self.turn(
            "jobs",
            "Do both of these. Run `sleep 300` with your shell tool in the background \
             (run_in_background, or background=true). Then use your agent tool to start one subagent that \
             runs `echo child` and reports the output. Then say done, leaving the \
             background command running.",
            false,
        );
        let subagent = self.jobs.iter().find(|j| j.kind == JobKind::Subagent);
        assert!(subagent.is_some_and(|j| !j.running()), "{:?}", self.jobs);
        let command = self
            .jobs
            .iter()
            .find(|j| j.kind == JobKind::Command && j.running())
            .expect("a running command")
            .id
            .clone();
        let session = self.session.as_mut().unwrap();
        session.stop_job(&command).expect("stops");
        loop {
            match self.next() {
                HarnessEvent::Job(job) => {
                    println!("  {job:?}");
                    if job.id == command && !job.running() {
                        assert_eq!(job.state, JobState::Stopped);
                        return;
                    }
                }
                other => println!("  {other:?}"),
            }
        }
    }
}

#[test]
#[ignore = "drives a real agent"]
fn real() {
    let name = env("LIM_HARNESS").expect("LIM_HARNESS");
    let mut config = match name.as_str() {
        "claude" => AcpConfig::claude(),
        "opencode" => AcpConfig::opencode(),
        other => panic!("unknown harness {other}"),
    };
    if let Some(path) = env("LIM_FRAMES") {
        let file = Mutex::new(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .expect("opens"),
        );
        config.tap = Some(Arc::new(move |direction, line| {
            let arrow = match direction {
                Direction::ToAgent => '>',
                Direction::FromAgent => '<',
            };
            let _ = writeln!(file.lock().unwrap(), "{arrow} {line}");
        }));
    }
    let mut run = Run {
        harness: AcpHarness::new(config),
        spec: SessionSpec {
            cwd: env("LIM_DIR").expect("LIM_DIR").into(),
            resume: env("LIM_RESUME"),
            model: env("LIM_MODEL"),
            mode: env("LIM_MODE"),
            mcp: env("LIM_MCP")
                .map(|script| McpServer {
                    name: "limtest".into(),
                    command: "node".into(),
                    args: vec![script],
                    env: Vec::new(),
                })
                .into_iter()
                .collect(),
            effort: None,
        },
        session: None,
        events: mpsc::channel().1,
        id: String::new(),
        jobs: Vec::new(),
    };
    let capabilities = run.start();
    println!("session {}", run.id);
    println!("resume={}", capabilities.resume);
    println!(
        "modes: {:?}",
        capabilities.modes.iter().map(|c| &c.id).collect::<Vec<_>>()
    );
    println!(
        "models: {:?}",
        capabilities
            .models
            .iter()
            .map(|c| &c.id)
            .collect::<Vec<_>>()
    );

    for step in env("LIM_STEPS").unwrap_or_default().split(',') {
        match step {
            "" => {}
            "prompt" => run.turn(step, "Reply with exactly: ok", false),
            "slash" => run.turn(step, &env("LIM_SLASH").expect("LIM_SLASH"), false),
            "permission" => run.turn(
                step,
                "Run the shell command `touch made.txt && echo hi` with your shell tool, then say done.",
                false,
            ),
            "edit" => run.turn(
                step,
                "Replace the word alpha with beta in a.txt using your file edit tool, then say done.",
                false,
            ),
            "question" => run.turn(
                step,
                "Use your question tool to ask me whether I prefer red or blue. Then reply with just my choice.",
                false,
            ),
            "mcp" => run.turn(step, "Call the lim_ping tool and reply with just its result.", false),
            "switch" => {
                println!("=== switch");
                let other = env("LIM_MODEL2").expect("LIM_MODEL2");
                let mode = env("LIM_MODE2").expect("LIM_MODE2");
                let session = run.session.as_mut().unwrap();
                session.set_model(&other).expect("offered");
                session.set_mode(&mode).expect("offered");
                assert!(session.set_model("no-such-model").is_err());
                loop {
                    if let HarnessEvent::Ready {
                        model, mode: now, ..
                    } = run.next()
                    {
                        println!("  now model={model:?} mode={now:?}");
                        if model.as_deref() == Some(&other) && now.as_deref() == Some(&mode) {
                            break;
                        }
                    }
                }
            }
            "jobs" => run.jobs(),
            "cancel" => run.turn(step, "Count from 1 to 300, one number per line.", true),
            "resume" => {
                println!("=== resume");
                run.session = None;
                run.spec.resume = Some(run.id.clone());
                let before = run.id.clone();
                run.start();
                assert_eq!(run.id, before);
                run.turn(
                    step,
                    "What was the first thing I asked you to reply with? One word.",
                    false,
                );
            }
            other => panic!("unknown step {other}"),
        }
    }
    run.session = None;
    println!("closed");
}
