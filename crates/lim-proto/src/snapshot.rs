//! State at one point of the log, to start a replica from.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    Ask, Changes, Choice, Comment, HarnessRef, Item, Node, NodeId, NoteDoc, ReviewState, Schedule,
    Seq, Turn, Viewed,
};

/// What every client holds, plus the content of the nodes it subscribes to.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    /// The last event included.
    pub seq: Seq,
    /// Parents come before children, and siblings are in order.
    pub nodes: Vec<Node>,
    /// Oldest first.
    pub asks: Vec<Ask>,
    pub schedules: Vec<Schedule>,
    /// What agents can be started with, the server's default first.
    #[serde(default)]
    pub harnesses: Vec<HarnessRef>,
    /// What a "start agent" form offers.
    #[serde(default)]
    pub start_options: StartOptions,
    pub details: Vec<NodeDetail>,
}

/// What can be started, and where.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct StartOptions {
    /// The server's default first. `StartAgent::harness` may be left empty.
    pub harnesses: Vec<HarnessOption>,
    /// Used when `StartAgent::cwd` is empty.
    pub default_cwd: Option<String>,
    /// Working directories listed in the server's configuration.
    pub directories: Vec<String>,
    /// Working directories agents were started in, newest first.
    pub recent: Vec<String>,
    /// What the user chose for new agents.
    pub defaults: Defaults,
}

/// What a new agent gets when whoever starts it does not say. In
/// [`crate::StartAgent`] an empty model, mode or effort asks for the agent's own.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Defaults {
    /// Unset, the server's configuration decides.
    pub harness: Option<String>,
    /// Unset, the server's configuration decides.
    pub cwd: Option<String>,
    /// Starting asks for every setting, not only the folder and first message.
    pub ask_all: bool,
    /// By harness id.
    pub agents: BTreeMap<String, AgentDefaults>,
    /// Agents started by agents get these defaults, not their parent's settings.
    pub spawned_use_defaults: bool,
    /// Writes behaviour reviews.
    pub review_harness: Option<String>,
    pub review_model: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentDefaults {
    pub model: Option<String>,
    pub mode: Option<String>,
    pub effort: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HarnessOption {
    pub id: String,
    pub label: String,
    /// Why it cannot be started; `None` when it can.
    pub unavailable: Option<String>,
    /// Empty until one of its sessions has been up.
    pub models: Vec<Choice>,
    pub modes: Vec<Choice>,
    pub efforts: Vec<Choice>,
    /// The mode last chosen for one of its agents.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_mode: Option<String>,
}

/// The content of one node.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct NodeDetail {
    pub node: NodeId,
    /// The newest page of the transcript, oldest first.
    pub items: Vec<Item>,
    /// There are older items to page in.
    pub more_before: bool,
    pub note: Option<NoteDoc>,
    pub comments: Vec<Comment>,
    pub turns: Vec<Turn>,
    pub review: Option<ReviewState>,
    #[serde(default)]
    pub changes: Option<Changes>,
    #[serde(default)]
    pub viewed: Vec<Viewed>,
}
