//! Note revisions and the comments in their margins.

use serde::{Deserialize, Serialize};

use crate::{Actor, CommentId, NodeId, Timestamp};

/// The current text of a note or task.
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
    /// A line of a changed file, on an agent node.
    Line {
        path: String,
        line: u32,
        quote: String,
    },
}

impl Anchor {
    pub fn quote(&self) -> &str {
        match self {
            Self::Text { quote, .. } | Self::Line { quote, .. } => quote,
        }
    }
}
