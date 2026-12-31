//! A scripted agent for tests. It runs inside the caller, with no threads or
//! timers: `prompt` and `respond` emit every event up to the next wait.

use std::collections::VecDeque;
use std::sync::Mutex;

use lim_proto::{
    Answer, AskId, AskKind, Capabilities, HarnessRef, Item, ItemBody, ItemId, Job, JobId, JobState,
    Role, SlashCommand, Timestamp, ToolCall, Usage,
};

use crate::{Error, Harness, HarnessEvent, Session, SessionSpec, Sink, StopReason};

#[derive(Clone, Debug)]
pub enum Step {
    /// A message, streamed in these chunks.
    Say(Vec<String>),
    /// A tool call, reported once.
    Tool(ToolCall),
    /// Blocks the turn until it is answered. If `reject` is the answer, the
    /// rest of the turn is skipped.
    Ask {
        kind: AskKind,
        reject: Option<String>,
    },
    /// Edits a file below the working directory without saying so, as a shell
    /// command would.
    Write {
        path: String,
        contents: String,
    },
    Usage(Usage),
    /// Names the session.
    Title(String),
    /// Says which `/` commands there are.
    SlashCommands(Vec<SlashCommand>),
    /// A subagent or background command starting or moving on.
    Job(Job),
    /// An item of a subagent's transcript, or one a job points at.
    Item(Item),
    /// Stays running until cancelled.
    Hang,
    /// The process dies.
    Crash(String),
}

/// The steps of each turn in order. Past the end, a turn echoes the prompt.
#[derive(Default)]
pub struct FakeHarness {
    script: Mutex<Vec<Vec<Step>>>,
}

impl FakeHarness {
    pub fn new(script: Vec<Vec<Step>>) -> Self {
        Self {
            script: Mutex::new(script),
        }
    }
}

impl Harness for FakeHarness {
    fn info(&self) -> HarnessRef {
        HarnessRef {
            id: "fake".into(),
            label: "Fake agent".into(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            interrupt: true,
            permissions: true,
            questions: true,
            usage: true,
            ..Capabilities::default()
        }
    }

    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error> {
        let session = spec.resume.clone().unwrap_or_else(|| "fake-session".into());
        sink(HarnessEvent::Ready {
            session,
            capabilities: self.capabilities(),
            model: spec.model.clone(),
            mode: spec.mode.clone(),
            effort: spec.effort.clone(),
        });
        Ok(Box::new(FakeSession {
            turns: self.script.lock().expect("not poisoned").clone().into(),
            spec,
            sink,
            state: State::Idle,
            steps: VecDeque::new(),
            next_id: 0,
            jobs: Vec::new(),
        }))
    }
}

enum State {
    Idle,
    Asking { id: AskId, reject: Option<String> },
    Hanging,
    Exited,
}

struct FakeSession {
    turns: VecDeque<Vec<Step>>,
    steps: VecDeque<Step>,
    spec: SessionSpec,
    sink: Sink,
    state: State,
    next_id: u32,
    jobs: Vec<Job>,
}

impl FakeSession {
    fn id(&mut self) -> String {
        self.next_id += 1;
        format!("fake-{}", self.next_id)
    }

    fn item(&mut self, body: ItemBody) -> Item {
        Item {
            id: ItemId::new(self.id()),
            turn: None,
            at: Timestamp(0),
            body,
            job: None,
        }
    }

    fn end(&mut self, reason: StopReason) {
        self.state = State::Idle;
        self.steps.clear();
        (self.sink)(HarnessEvent::TurnEnded { reason });
    }

    fn run(&mut self) -> Result<(), Error> {
        while let Some(step) = self.steps.pop_front() {
            match step {
                Step::Say(chunks) => {
                    let message = |text| ItemBody::Message {
                        role: Role::Agent,
                        text,
                    };
                    let mut item = self.item(message(String::new()));
                    (self.sink)(HarnessEvent::ItemStarted(item.clone()));
                    for chunk in &chunks {
                        (self.sink)(HarnessEvent::TextDelta {
                            item: item.id.clone(),
                            text: chunk.clone(),
                        });
                    }
                    item.body = message(chunks.concat());
                    (self.sink)(HarnessEvent::ItemUpdated(item));
                }
                Step::Tool(call) => {
                    let item = self.item(ItemBody::Tool(call));
                    (self.sink)(HarnessEvent::ItemStarted(item));
                }
                Step::Ask { kind, reject } => {
                    let id = AskId::new(self.id());
                    self.state = State::Asking {
                        id: id.clone(),
                        reject,
                    };
                    (self.sink)(HarnessEvent::Ask { id, kind });
                    return Ok(());
                }
                Step::Write { path, contents } => {
                    std::fs::write(self.spec.cwd.join(path), contents)
                        .map_err(|e| Error::Other(e.to_string()))?;
                }
                Step::Usage(usage) => (self.sink)(HarnessEvent::Usage(usage)),
                Step::Title(title) => (self.sink)(HarnessEvent::Title(title)),
                Step::SlashCommands(all) => (self.sink)(HarnessEvent::SlashCommands(all)),
                Step::Job(job) => {
                    self.jobs.retain(|j| j.id != job.id);
                    self.jobs.push(job.clone());
                    (self.sink)(HarnessEvent::Job(job));
                }
                Step::Item(item) => (self.sink)(HarnessEvent::ItemStarted(item)),
                Step::Hang => {
                    self.state = State::Hanging;
                    return Ok(());
                }
                Step::Crash(error) => {
                    self.state = State::Exited;
                    (self.sink)(HarnessEvent::Exited { error: Some(error) });
                    return Ok(());
                }
            }
        }
        self.end(StopReason::Done);
        Ok(())
    }
}

impl Session for FakeSession {
    /// Ends the job and every one under it.
    fn stop_job(&mut self, job: &JobId) -> Result<(), Error> {
        let mut stop = vec![job.clone()];
        while let Some(id) = stop.pop() {
            for job in &mut self.jobs {
                if job.parent.as_ref() == Some(&id) {
                    stop.push(job.id.clone());
                }
                if job.id == id && job.running() {
                    job.state = JobState::Stopped;
                    (self.sink)(HarnessEvent::Job(job.clone()));
                }
            }
        }
        Ok(())
    }

    fn prompt(&mut self, text: &str) -> Result<(), Error> {
        match self.state {
            State::Idle => {}
            State::Exited => return Err(Error::Exited),
            _ => return Err(Error::Busy),
        }
        self.steps = self
            .turns
            .pop_front()
            .unwrap_or_else(|| vec![Step::Say(vec!["You said: ".into(), text.into()])])
            .into();
        self.run()
    }

    fn respond(&mut self, ask: &AskId, answer: Answer) -> Result<(), Error> {
        let State::Asking { id, reject } = &self.state else {
            return Err(Error::NoSuchAsk);
        };
        if id != ask {
            return Err(Error::NoSuchAsk);
        }
        let rejected = match &answer {
            Answer::Cancelled => true,
            Answer::Option { id } => Some(id) == reject.as_ref(),
            Answer::Text { .. } => false,
        };
        self.state = State::Idle;
        if rejected {
            self.end(StopReason::Done);
            return Ok(());
        }
        self.run()
    }

    fn cancel(&mut self) -> Result<(), Error> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Exited => {
                self.state = State::Exited;
                return Err(Error::Exited);
            }
            State::Idle => return Ok(()),
            State::Asking { id, .. } => (self.sink)(HarnessEvent::AskWithdrawn { id }),
            State::Hanging => {}
        }
        self.end(StopReason::Cancelled);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn start(script: Vec<Vec<Step>>) -> (Box<dyn Session>, Arc<Mutex<Vec<HarnessEvent>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let spec = SessionSpec {
            cwd: ".".into(),
            resume: None,
            model: None,
            mode: None,
            mcp: Vec::new(),
            effort: None,
        };
        let sink: Sink = Arc::new(move |e| log.lock().unwrap().push(e));
        let session = FakeHarness::new(script).start(spec, sink).unwrap();
        (session, seen)
    }

    #[test]
    fn an_ask_blocks_the_turn_and_is_answered_once() {
        let ask = Step::Ask {
            kind: AskKind::Question {
                question: "Which?".into(),
                options: Vec::new(),
                free_text: true,
            },
            reject: None,
        };
        let (mut session, seen) = start(vec![vec![ask, Step::Say(vec!["done".into()])]]);
        session.prompt("go").unwrap();
        assert_eq!(session.prompt("again"), Err(Error::Busy));
        let id = match seen.lock().unwrap().last() {
            Some(HarnessEvent::Ask { id, .. }) => id.clone(),
            other => panic!("{other:?}"),
        };
        let answer = Answer::Text { text: "a".into() };
        session.respond(&id, answer.clone()).unwrap();
        assert_eq!(session.respond(&id, answer), Err(Error::NoSuchAsk));
        let ended = HarnessEvent::TurnEnded {
            reason: StopReason::Done,
        };
        assert_eq!(seen.lock().unwrap().last(), Some(&ended));
    }

    #[test]
    fn cancel_and_crash() {
        let (mut session, seen) = start(vec![vec![Step::Hang], vec![Step::Crash("boom".into())]]);
        session.prompt("go").unwrap();
        session.cancel().unwrap();
        session.prompt("go").unwrap();
        assert_eq!(session.prompt("go"), Err(Error::Exited));
        let exited = HarnessEvent::Exited {
            error: Some("boom".into()),
        };
        assert_eq!(seen.lock().unwrap().last(), Some(&exited));
    }
}
