//! The only way state changes.

use serde::{Deserialize, Serialize};

use crate::{
    Actor, AgentStatus, Answer, Ask, AskId, Capabilities, Changes, CommandId, Comment, CommentId,
    EVENT_VERSION, FileDiff, Item, ItemId, Job, Mark, Node, NodeId, NoteDoc, Reply, ReviewProgress,
    Schedule, ScheduleId, Seq, StartOptions, TerminalStatus, Timestamp, Turn, TurnId, Usage,
    Verdict, Widget,
};

/// Who resolved a comment, before that was recorded.
fn user() -> Actor {
    Actor::User
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u16,
    /// `None` for transient events, which are broadcast but never stored:
    /// only [`Event::TextAppended`], whose text a later `ItemUpdated` repeats.
    pub seq: Option<Seq>,
    pub at: Timestamp,
    /// The command that caused it, if a client did.
    pub command: Option<CommandId>,
    pub event: Event,
}

impl Envelope {
    pub fn new(seq: Option<Seq>, at: Timestamp, event: Event) -> Self {
        Self {
            v: EVENT_VERSION,
            seq,
            at,
            command: None,
            event,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    // The tree, always synced.
    /// `index` is the position among its siblings; `None` is last.
    NodeAdded {
        node: Node,
        index: Option<usize>,
    },
    NodeRenamed {
        node: NodeId,
        title: String,
    },
    NodeMoved {
        node: NodeId,
        parent: Option<NodeId>,
        index: Option<usize>,
    },
    /// Removes the whole subtree.
    NodeRemoved {
        node: NodeId,
    },
    NodePinned {
        node: NodeId,
        pinned: bool,
    },
    NodeMarked {
        node: NodeId,
        mark: Mark,
    },
    NodeArchived {
        node: NodeId,
        archived: bool,
    },
    WidgetUpdated {
        node: NodeId,
        widget: Widget,
    },
    TerminalStatusChanged {
        node: NodeId,
        status: TerminalStatus,
    },

    // Agents, always synced.
    AgentStatusChanged {
        node: NodeId,
        status: AgentStatus,
    },
    /// It moved on to something else: [`crate::AgentInfo::step`].
    AgentStepped {
        node: NodeId,
        step: String,
    },
    /// The user has seen what came of its first `turns` turns.
    AgentSeen {
        node: NodeId,
        turns: u64,
    },
    /// What the harness reported about itself once its session was up.
    AgentConfigured {
        node: NodeId,
        capabilities: Capabilities,
        model: Option<String>,
        mode: Option<String>,
        #[serde(default)]
        effort: Option<String>,
    },
    UsageUpdated {
        node: NodeId,
        usage: Usage,
    },
    /// A subagent or background command started or moved on.
    JobChanged {
        node: NodeId,
        job: Job,
    },

    // The inbox and schedules, always synced.
    AskOpened {
        ask: Ask,
    },
    /// `answer` is `None` when it was withdrawn or was a review.
    AskResolved {
        ask: AskId,
        answer: Option<Answer>,
        by: Actor,
    },
    ScheduleSaved {
        schedule: Schedule,
    },
    ScheduleRemoved {
        schedule: ScheduleId,
    },

    /// Replaces [`crate::Snapshot::start_options`]; always synced.
    StartOptionsChanged {
        options: StartOptions,
    },

    // Node content, sent to subscribers.
    ItemAdded {
        node: NodeId,
        item: Item,
    },
    /// Replaces the item with the same id.
    ItemUpdated {
        node: NodeId,
        item: Item,
    },
    TextAppended {
        node: NodeId,
        item: ItemId,
        text: String,
    },
    NoteRevised {
        node: NodeId,
        note: NoteDoc,
        by: Actor,
    },
    CommentAdded {
        comment: Comment,
    },
    CommentReplied {
        node: NodeId,
        comment: CommentId,
        reply: Reply,
    },
    CommentResolved {
        node: NodeId,
        comment: CommentId,
        #[serde(default = "user")]
        by: Actor,
    },
    CommentReopened {
        node: NodeId,
        comment: CommentId,
    },
    TurnStarted {
        node: NodeId,
        turn: Turn,
    },
    TurnFinished {
        node: NodeId,
        turn: TurnId,
        summary: Option<String>,
        files: Vec<FileDiff>,
    },
    ReviewChanged {
        node: NodeId,
        progress: ReviewProgress,
    },
    ReviewDecided {
        node: NodeId,
        verdict: Verdict,
    },
    ChangesChanged {
        node: NodeId,
        changes: Changes,
    },
    /// `hash` is `None` when the mark was taken off.
    FileViewed {
        node: NodeId,
        path: String,
        hash: Option<String>,
    },
    /// The turn with the comment in its prompt has started.
    CommentDelivered {
        node: NodeId,
        comment: CommentId,
    },
    /// The comment is in a prompt for `to`, which has not started on it.
    CommentQueued {
        node: NodeId,
        comment: CommentId,
        to: NodeId,
    },
    /// That prompt was dropped: the comment is a draft again.
    CommentReturned {
        node: NodeId,
        comment: CommentId,
    },

    /// From a newer server; ignored.
    #[serde(other)]
    Unknown,
}
