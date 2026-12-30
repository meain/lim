//! An agent's transcript.

use serde::{Deserialize, Serialize};

use crate::{FileDiff, ItemId, JobId, Timestamp, TurnId};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: ItemId,
    #[serde(default)]
    pub turn: Option<TurnId>,
    pub at: Timestamp,
    /// The subagent whose transcript it is in; `None` for the agent's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobId>,
    pub body: ItemBody,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemBody {
    /// Markdown.
    Message {
        role: Role,
        text: String,
    },
    Thought {
        text: String,
    },
    Tool(ToolCall),
}

impl ItemBody {
    /// The text that streams into the item and that selection copies.
    pub fn text(&self) -> &str {
        match self {
            Self::Message { text, .. } | Self::Thought { text } => text,
            Self::Tool(call) => &call.title,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Agent,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    /// One line for the collapsed row.
    pub title: String,
    pub kind: ToolKind,
    pub status: ToolStatus,
    #[serde(default)]
    pub content: Vec<ToolContent>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Read,
    Edit,
    Execute,
    Search,
    Fetch,
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    Running,
    Done,
    Failed,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolContent {
    Text {
        text: String,
    },
    /// A command and its recorded result. A review may only claim "tested" by
    /// citing one of these.
    Command {
        command: String,
        exit_code: Option<i32>,
        output: String,
    },
    /// What the harness says it changed. Only a hint: it misses shell edits.
    Diff(FileDiff),
}
