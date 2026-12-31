//! Agents driven over the Agent Client Protocol on stdio, one process per
//! session.
//!
//! [`Harness::start`] only fails for what can be seen at once (the adapter is
//! not installed, the directory is not there). Everything later, such as not
//! being logged in, arrives as [`HarnessEvent::Exited`]. Calls made before
//! [`HarnessEvent::Ready`] are queued.
//!
//! `Ready` is sent again whenever the model, the mode or their choices change.

mod driver;
mod map;
mod process;
mod profile;

pub use map::Mapper;
pub use profile::{AcpConfig, Direction, FrameTap};

use std::sync::Arc;
use std::time::Duration;

use lim_proto::{Answer, AskId, Capabilities, HarnessRef, JobId};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

use crate::{Error, Harness, Image, Session, SessionSpec, Sink};

use driver::{Command, Shared};

/// The real agents, for the server to offer. One whose adapter is not installed
/// is listed too, and says so when started.
pub fn harnesses() -> Vec<Arc<dyn Harness>> {
    vec![
        Arc::new(AcpHarness::claude()),
        Arc::new(AcpHarness::opencode()),
    ]
}

/// All sessions share one small runtime that lives as long as the process.
fn runtime() -> &'static Runtime {
    static RUNTIME: std::sync::OnceLock<Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("lim-acp")
            .enable_all()
            .build()
            .expect("the runtime starts")
    })
}

pub struct AcpHarness {
    config: AcpConfig,
}

impl AcpHarness {
    pub fn new(config: AcpConfig) -> Self {
        Self { config }
    }

    /// Claude Code through `claude-agent-acp`.
    pub fn claude() -> Self {
        Self::new(AcpConfig::claude())
    }

    /// OpenCode through `opencode acp`.
    pub fn opencode() -> Self {
        Self::new(AcpConfig::opencode())
    }

    pub fn config(&self) -> &AcpConfig {
        &self.config
    }
}

impl Harness for AcpHarness {
    fn info(&self) -> HarnessRef {
        HarnessRef {
            id: self.config.id.clone(),
            label: self.config.label.clone(),
        }
    }

    fn capabilities(&self) -> Capabilities {
        self.config.capabilities()
    }

    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error> {
        if !spec.cwd.is_dir() {
            return Err(Error::Other(format!(
                "{} is not a directory",
                spec.cwd.display()
            )));
        }
        let _guard = runtime().enter();
        let process = driver::spawn(&self.config, &spec)?;
        let shared = Arc::new(Shared::new(sink));
        let (commands, receiver) = mpsc::unbounded_channel();
        let (done, finished) = std::sync::mpsc::channel();
        let task = driver::run(self.config.clone(), spec, process, shared.clone(), receiver);
        runtime().spawn(async move {
            task.await;
            let _ = done.send(());
        });
        Ok(Box::new(AcpSession {
            shared,
            commands,
            finished,
        }))
    }
}

struct AcpSession {
    shared: Arc<Shared>,
    commands: mpsc::UnboundedSender<Command>,
    finished: std::sync::mpsc::Receiver<()>,
}

impl AcpSession {
    fn send(&self, command: Command) -> Result<(), Error> {
        self.commands.send(command).map_err(|_| Error::Exited)
    }
}

impl Session for AcpSession {
    fn prompt(&mut self, text: &str) -> Result<(), Error> {
        self.prompt_with(text, &[])
    }

    fn prompt_with(&mut self, text: &str, images: &[Image]) -> Result<(), Error> {
        let mut state = self.shared.lock();
        if state.exited {
            return Err(Error::Exited);
        }
        if state.busy {
            return Err(Error::Busy);
        }
        self.send(Command::Prompt(text.to_owned(), images.to_vec()))?;
        state.busy = true;
        Ok(())
    }

    fn respond(&mut self, ask: &AskId, answer: Answer) -> Result<(), Error> {
        let mut state = self.shared.lock();
        if state.exited {
            return Err(Error::Exited);
        }
        let reply = state.asks.remove(ask).ok_or(Error::NoSuchAsk)?;
        reply.send(answer).map_err(|_| Error::NoSuchAsk)
    }

    fn cancel(&mut self) -> Result<(), Error> {
        if self.shared.lock().exited {
            return Err(Error::Exited);
        }
        self.send(Command::Cancel)
    }

    fn stop_job(&mut self, job: &JobId) -> Result<(), Error> {
        if self.shared.lock().exited {
            return Err(Error::Exited);
        }
        self.send(Command::StopJob(job.clone()))
    }

    fn set_model(&mut self, model: &str) -> Result<(), Error> {
        self.shared
            .check_choice(model, |c| &c.models)
            .and_then(|()| self.send(Command::SetModel(model.to_owned())))
    }

    fn set_mode(&mut self, mode: &str) -> Result<(), Error> {
        self.shared
            .check_choice(mode, |c| &c.modes)
            .and_then(|()| self.send(Command::SetMode(mode.to_owned())))
    }
}

impl Drop for AcpSession {
    /// Stops the agent's process, and waits for that unless called from async code.
    fn drop(&mut self) {
        if self.commands.send(Command::Shutdown).is_ok()
            && tokio::runtime::Handle::try_current().is_err()
        {
            let _ = self.finished.recv_timeout(Duration::from_secs(5));
        }
    }
}
