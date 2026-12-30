//! What is known about an agent. Capabilities are data: nothing checks harness names.

use serde::{Deserialize, Serialize};

use crate::Job;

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
    #[serde(default)]
    pub usage: Usage,
    /// Subagents and background commands, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<Job>,
    /// How many turns have ended, so that a client can tell that one has since
    /// it last looked.
    #[serde(default)]
    pub turns_ended: u64,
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
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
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
