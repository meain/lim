//! Note revisions and the comments in their margins.

use serde::{Deserialize, Serialize};

use crate::{Actor, CommentId, NodeId, Timestamp};

/// The current text of a note.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct NoteDoc {
    /// Edits carry the revision they were made on.
    pub revision: u64,
    pub markdown: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Comment {
    pub id: CommentId,
    pub node: NodeId,
    pub anchor: Anchor,
    pub author: Actor,
    pub text: String,
    pub at: Timestamp,
    #[serde(default)]
    pub replies: Vec<Reply>,
    #[serde(default)]
    pub resolved: bool,
    /// Not a draft: it is on its way to an agent, or has reached one.
    #[serde(default)]
    pub sent: bool,
    #[serde(default)]
    pub delivery: Delivery,
    /// The agent the thread is with; `None` is nobody.
    #[serde(default)]
    pub to: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<Actor>,
}

impl Comment {
    pub fn state(&self) -> ThreadState {
        let last = self.replies.last().map_or(&self.author, |r| &r.author);
        match self.delivery {
            _ if self.resolved => ThreadState::Resolved,
            Delivery::Draft => ThreadState::Draft,
            Delivery::Queued => ThreadState::Queued,
            Delivery::Delivered if matches!(last, Actor::Agent { .. }) => ThreadState::Answered,
            Delivery::Delivered => ThreadState::Waiting,
        }
    }
}

/// What a thread is waiting for, worked out from the comment.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadState {
    /// To be sent.
    Draft,
    /// For its agent to get to it.
    Queued,
    /// For the agent to answer.
    Waiting,
    /// For the user: an agent spoke last.
    Answered,
    Resolved,
}

/// How far a thread has got towards its agent.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    /// Nothing is on its way: never sent, or given back by an agent that was
    /// stopped before it got to it.
    #[default]
    Draft,
    /// In a prompt that waits its turn.
    Queued,
    /// The turn with it has started.
    Delivered,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Reply {
    pub author: Actor,
    pub text: String,
    pub at: Timestamp,
}

/// Where a comment is. The quote lets it be found again after edits.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Anchor {
    /// Byte range in a revision of a note.
    Text {
        revision: u64,
        start: usize,
        end: usize,
        quote: String,
    },
    /// Lines of a changed file, on an agent node.
    Line {
        path: String,
        /// Of the first line.
        line: u32,
        /// The lines, joined by newlines.
        quote: String,
        /// Which side `line` counts in; `None` in older comments.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        side: Option<DiffSide>,
        /// The number of the last line, when there is more than one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end: Option<u32>,
    },
    /// Text of a rendered HTML page, found again by what is around it.
    Page {
        revision: u64,
        quote: String,
        /// The text just before the quote, and just after.
        prefix: String,
        suffix: String,
    },
}

/// Which file a line number of a diff counts in.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffSide {
    /// Removed lines.
    Old,
    New,
}

impl Anchor {
    pub fn quote(&self) -> &str {
        match self {
            Self::Text { quote, .. } | Self::Line { quote, .. } | Self::Page { quote, .. } => quote,
        }
    }
}
