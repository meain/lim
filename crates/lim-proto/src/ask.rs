//! What is in the "needs you" inbox.

use serde::{Deserialize, Serialize};

use crate::{AskId, ItemId, NodeId, Timestamp};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Ask {
    pub id: AskId,
    pub agent: NodeId,
    pub at: Timestamp,
    pub kind: AskKind,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AskKind {
    Permission {
        title: String,
        /// The command or path the permission is about.
        detail: Option<String>,
        tool: Option<ItemId>,
        options: Vec<PermissionOption>,
    },
    Question {
        question: String,
        options: Vec<QuestionOption>,
        /// A typed reply is accepted as well.
        free_text: bool,
    },
    /// Changes are ready to be looked at.
    Review { summary: String },
}

impl AskKind {
    /// The line shown in the inbox.
    pub fn title(&self) -> &str {
        match self {
            Self::Permission { title, .. } => title,
            Self::Question { question, .. } => question,
            Self::Review { summary } => summary,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PermissionOption {
    pub id: String,
    pub label: String,
    pub kind: PermissionKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
}

impl PermissionKind {
    pub fn allows(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
}

/// The reply to a permission or a question. Reviews are decided with
/// [`crate::Command::DecideReview`].
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Answer {
    Option { id: String },
    Text { text: String },
    Cancelled,
}
