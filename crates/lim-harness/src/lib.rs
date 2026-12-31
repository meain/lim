//! How the server drives a coding agent.
//!
//! A [`Harness`] starts [`Session`]s. A session takes calls from the server and
//! reports what happens through the [`Sink`] it was started with. Nothing here
//! depends on an async runtime, and nothing outside a driver knows which agent
//! is behind it: what one can do is in [`Capabilities`].

pub mod acp;
pub mod fake;

use std::path::PathBuf;
use std::sync::Arc;

use lim_proto::{
    Answer, AskId, AskKind, Capabilities, HarnessRef, Item, ItemId, Job, JobId, SlashCommand, Usage,
};

/// Takes the events of a session. It may be called from inside a [`Session`]
/// method, so it must only queue: no blocking, no calls back into the session.
pub type Sink = Arc<dyn Fn(HarnessEvent) + Send + Sync>;

pub trait Harness: Send + Sync {
    fn info(&self) -> HarnessRef;

    /// What its sessions can be expected to do; a session may refine it in
    /// [`HarnessEvent::Ready`].
    fn capabilities(&self) -> Capabilities;

    fn start(&self, spec: SessionSpec, sink: Sink) -> Result<Box<dyn Session>, Error>;
}

#[derive(Clone, Debug)]
pub struct SessionSpec {
    pub cwd: PathBuf,
    /// The id from an earlier [`HarnessEvent::Ready`], to continue that session.
    pub resume: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub effort: Option<String>,
    pub mcp: Vec<McpServer>,
}

/// An image sent with a prompt.
#[derive(Clone, Debug)]
pub struct Image {
    pub mime: String,
    /// Base64.
    pub data: String,
}

/// An MCP server to run beside the agent over stdio.
#[derive(Clone, Debug)]
pub struct McpServer {
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub trait Session: Send {
    /// Starts a turn, which ends with [`HarnessEvent::TurnEnded`].
    fn prompt(&mut self, text: &str) -> Result<(), Error>;

    /// [`Session::prompt`] with images. One that cannot take them goes by the
    /// text, which says where each is.
    fn prompt_with(&mut self, text: &str, _images: &[Image]) -> Result<(), Error> {
        self.prompt(text)
    }

    /// Replies to a [`HarnessEvent::Ask`]. Only the first reply counts.
    fn respond(&mut self, ask: &AskId, answer: Answer) -> Result<(), Error>;

    /// Stops the current turn.
    fn cancel(&mut self) -> Result<(), Error>;

    /// Stops a subagent or background command, without ending the turn.
    fn stop_job(&mut self, _job: &JobId) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn set_model(&mut self, _model: &str) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn set_mode(&mut self, _mode: &str) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

/// What a session reports. Item and ask ids are unique within the session; the
/// server makes them unique across Lim.
#[derive(Clone, PartialEq, Debug)]
pub enum HarnessEvent {
    Ready {
        /// Stored to resume with.
        session: String,
        capabilities: Capabilities,
        model: Option<String>,
        mode: Option<String>,
        effort: Option<String>,
    },
    /// A new transcript item; its text may still be empty.
    ItemStarted(Item),
    TextDelta {
        item: ItemId,
        text: String,
    },
    /// The whole item again: finished, or a tool call that moved on.
    ItemUpdated(Item),
    /// The agent is blocked until [`Session::respond`]. Never a review.
    Ask {
        id: AskId,
        kind: AskKind,
    },
    AskWithdrawn {
        id: AskId,
    },
    Usage(Usage),
    /// The agent's own name for the session. It may change.
    Title(String),
    /// Every `/` command there is now.
    SlashCommands(Vec<SlashCommand>),
    TurnEnded {
        reason: StopReason,
    },
    /// A subagent or background command started or moved on. Its `item` is one
    /// this session reports.
    Job(Job),
    /// The session is over.
    Exited {
        error: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StopReason {
    Done,
    Cancelled,
    MaxTokens,
    Refused,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    /// A turn is already running.
    Busy,
    /// The ask was already answered or withdrawn.
    NoSuchAsk,
    Exited,
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("the agent cannot do that"),
            Self::Busy => f.write_str("the agent is busy"),
            Self::NoSuchAsk => f.write_str("that was already answered"),
            Self::Exited => f.write_str("the agent has exited"),
            Self::Other(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Error {}
