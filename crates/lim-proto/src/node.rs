//! The typed-node tree.

use serde::{Deserialize, Serialize};

use crate::{AgentInfo, NodeId, Timestamp, Widget};

/// A row of the tree. Sibling order is kept by the replica, not by the node.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub title: String,
    pub kind: NodeKind,
    pub created_at: Timestamp,
    /// Shown on the dashboard.
    #[serde(default)]
    pub pinned: bool,
    /// Hidden, with everything under it, until restored.
    #[serde(default)]
    pub archived: bool,
}

/// What a node is. The content of notes and transcripts is not here: it comes
/// with a subscription, as a [`crate::NodeDetail`].
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeKind {
    Note,
    /// A note with a checkbox.
    Task {
        done: bool,
    },
    /// A leaf.
    Agent(Box<AgentInfo>),
    File {
        path: String,
    },
    /// Something an agent produced, stored as a blob.
    Artifact {
        blob: String,
        mime: String,
    },
    Widget(Widget),
}

impl NodeKind {
    /// Whether this is an HTML page, which the desktop and the phone render.
    pub fn is_page(&self) -> bool {
        match self {
            NodeKind::Artifact { mime, .. } => mime == "text/html",
            NodeKind::File { path } => {
                let path = path.to_ascii_lowercase();
                path.ends_with(".html") || path.ends_with(".htm")
            }
            _ => false,
        }
    }
}

impl Node {
    pub fn agent(&self) -> Option<&AgentInfo> {
        match &self.kind {
            NodeKind::Agent(info) => Some(info),
            _ => None,
        }
    }
}
