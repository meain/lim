//! What is known about an agent. Capabilities are data: nothing checks harness names.

use serde::{Deserialize, Serialize};

use crate::{Job, Timestamp};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct AgentInfo {
    pub harness: HarnessRef,
    /// Working directory.
    pub cwd: String,
    pub status: AgentStatus,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    /// How hard it is told to think.
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub usage: Usage,
    /// Subagents and background commands, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<Job>,
    /// How many turns have ended, so that a client can tell that one has since
    /// it last looked.
    #[serde(default)]
    pub turns_ended: u64,
    /// How many of them the user has seen, on any device. `None` is all: a turn
    /// that ends after that sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_turns: Option<u64>,
    /// What it is doing now, in one line; `None` when it is not running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// When it worked, waited or failed over [`HISTORY`], oldest first. Each
    /// lasts until the next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Stint>,
}

impl AgentInfo {
    /// Whether a turn has ended that the user has not seen.
    pub fn unread(&self) -> bool {
        self.seen_turns.is_some_and(|seen| self.turns_ended > seen)
    }
}

/// How far back [`AgentInfo::history`] goes, in milliseconds.
pub const HISTORY: i64 = 60 * 60 * 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Stint {
    pub from: Timestamp,
    pub phase: Phase,
}

/// An [`AgentStatus`] as far as its history tells them apart. In the order in
/// which one hides another when they share a mark: waiting shows over all.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Working,
    Failed,
    Waiting,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HarnessRef {
    /// Key of the driver on the server.
    pub id: String,
    /// What a person reads.
    pub label: String,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AgentStatus {
    Starting,
    #[default]
    Idle,
    Running,
    /// Blocked on an [`crate::Ask`].
    Waiting,
    Failed {
        error: String,
    },
    /// Was running when the server stopped; can be resumed.
    Interrupted,
}

impl AgentStatus {
    pub fn phase(&self) -> Phase {
        match self {
            Self::Idle => Phase::Idle,
            Self::Starting | Self::Running => Phase::Working,
            Self::Waiting => Phase::Waiting,
            Self::Failed { .. } | Self::Interrupted => Phase::Failed,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub resume: bool,
    pub interrupt: bool,
    pub permissions: bool,
    pub questions: bool,
    pub images: bool,
    /// Accepts MCP servers, so it can reach the tree.
    pub mcp: bool,
    /// Reports context and cost.
    pub usage: bool,
    pub models: Vec<Choice>,
    pub modes: Vec<Choice>,
    pub efforts: Vec<Choice>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

/// Something the agent runs when a message starts with `/` and its name.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    /// What goes after the name, if the harness says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Context and cost meters. `None` means the harness does not say.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub context_used: Option<u64>,
    pub context_window: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
}
