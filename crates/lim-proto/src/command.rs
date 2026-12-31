//! What a client asks the server to do.

use serde::{Deserialize, Serialize};

use crate::{
    Anchor, Answer, AskId, CommentId, Defaults, JobId, Mark, NodeId, Schedule, ScheduleId, Verdict,
    Widget,
};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Keeps an image for a message to link to. See [`crate::attachment_link`].
    Attach {
        name: String,
        /// Base64.
        data: String,
    },
    AddNode {
        parent: Option<NodeId>,
        index: Option<usize>,
        title: String,
        node: NewNode,
    },
    /// A note from anywhere; the server decides where it goes.
    QuickNote {
        text: String,
    },
    RenameNode {
        node: NodeId,
        title: String,
    },
    MoveNode {
        node: NodeId,
        parent: Option<NodeId>,
        index: Option<usize>,
    },
    RemoveNode {
        node: NodeId,
    },
    SetPinned {
        node: NodeId,
        pinned: bool,
    },
    /// An empty mark takes it off.
    SetMark {
        node: NodeId,
        mark: Mark,
    },
    /// Archiving stops the agents inside; nothing is removed.
    SetArchived {
        node: NodeId,
        archived: bool,
    },
    /// Merged three ways if `base_revision` is no longer current.
    EditNote {
        node: NodeId,
        base_revision: u64,
        markdown: String,
    },

    /// Starts a terminal that is no longer running again, in the same place.
    RestartTerminal {
        node: NodeId,
    },

    Prompt {
        node: NodeId,
        text: String,
    },
    /// The user has seen what came of its first `turns` turns
    /// ([`crate::AgentInfo::turns_ended`]).
    MarkSeen {
        node: NodeId,
        turns: u64,
    },
    Interrupt {
        node: NodeId,
    },
    Resume {
        node: NodeId,
    },
    /// Stops a subagent, with those under it, or a background command.
    StopJob {
        node: NodeId,
        job: JobId,
    },
    SetModel {
        node: NodeId,
        model: String,
    },
    SetMode {
        node: NodeId,
        mode: String,
    },
    /// Replaces [`crate::StartOptions::defaults`].
    SetDefaults {
        defaults: Defaults,
    },
    Answer {
        ask: AskId,
        answer: Answer,
    },

    /// `to` is the agent the comment is sent to.
    AddComment {
        node: NodeId,
        anchor: Anchor,
        text: String,
        to: Option<NodeId>,
    },
    ReplyComment {
        node: NodeId,
        comment: CommentId,
        text: String,
        /// Hands the thread to this agent; `None` leaves it where it is.
        #[serde(default)]
        to: Option<NodeId>,
    },
    /// Sends threads of one node, with their replies, in one prompt, and moves
    /// them to `to`.
    SendComments {
        node: NodeId,
        comments: Vec<CommentId>,
        to: NodeId,
    },
    ResolveComment {
        node: NodeId,
        comment: CommentId,
    },
    ReopenComment {
        node: NodeId,
        comment: CommentId,
    },

    /// Generates the behaviour review if there is none for the current diff.
    OpenReview {
        node: NodeId,
    },
    DecideReview {
        node: NodeId,
        verdict: Verdict,
        note: Option<String>,
        /// [`crate::Changes::end`] the user was looking at. Refused if the
        /// changes have moved on since.
        #[serde(default)]
        end: Option<String>,
        /// The unsent line comments to send. With a send back the others stay
        /// unsent; with an accept they are dropped. `None` sends them all with
        /// a send back and leaves them be with an accept.
        #[serde(default)]
        comments: Option<Vec<CommentId>>,
    },
    /// Marks a file of the changes as read; `hash: None` takes the mark off.
    SetViewed {
        node: NodeId,
        path: String,
        hash: Option<String>,
    },

    SaveSchedule {
        schedule: Schedule,
    },
    RemoveSchedule {
        schedule: ScheduleId,
    },
    /// Runs it now, also when it is off.
    RunSchedule {
        schedule: ScheduleId,
    },
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NewNode {
    Note {
        markdown: String,
    },
    Agent(StartAgent),
    File {
        path: String,
    },
    Widget(Widget),
    /// An empty `cwd` is the one of the agent above, or the server's default.
    Terminal {
        cwd: String,
        command: Option<String>,
    },
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct StartAgent {
    /// [`crate::HarnessRef::id`].
    pub harness: String,
    pub cwd: String,
    pub prompt: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}
