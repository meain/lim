//! The typed-node tree.

use serde::{Deserialize, Serialize};

use crate::{AgentInfo, NodeId, TerminalInfo, Timestamp, Widget};

/// A row of the tree. Sibling order is kept by the replica, not by the node.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub title: String,
    pub kind: NodeKind,
    pub created_at: Timestamp,
    /// The agent that made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<NodeId>,
    /// Shown on the dashboard.
    #[serde(default)]
    pub pinned: bool,
    /// Hidden, with everything under it, until restored.
    #[serde(default)]
    pub archived: bool,
    /// What makes its row stand out in the tree.
    #[serde(default, skip_serializing_if = "Mark::is_empty")]
    pub mark: Mark,
}

/// What the user put on a row: a colour and an emoji to find it again, and
/// whether it is done with.
#[derive(Clone, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
pub struct Mark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<MarkColor>,
    /// Stands where the icon of the node's kind would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// Kept in the tree, faded, with everything under it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    /// Out of the tree, with everything under it, for a while. Nothing is
    /// stopped. The server takes it off when its time comes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed: Option<Snooze>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Snooze {
    /// `None` until woken by hand.
    #[serde(default)]
    pub until: Option<Timestamp>,
}

impl Mark {
    pub fn is_empty(&self) -> bool {
        self.color.is_none() && self.emoji.is_none() && !self.done && self.snoozed.is_none()
    }

    /// Whether `text` is short and holds no words, so that it fits an icon's place.
    pub fn is_emoji(text: &str) -> bool {
        !text.is_empty()
            && !text.is_ascii()
            && text.chars().count() <= 8
            && !text
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c.is_alphabetic())
    }
}

/// Without blue and amber, which mean "you are here" and "you are needed".
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkColor {
    Red,
    Green,
    Purple,
    Teal,
    Pink,
}

impl MarkColor {
    pub const ALL: [MarkColor; 5] = [Self::Red, Self::Green, Self::Purple, Self::Teal, Self::Pink];

    /// As it is written on the wire.
    pub fn name(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Green => "green",
            Self::Purple => "purple",
            Self::Teal => "teal",
            Self::Pink => "pink",
        }
    }
}

/// What a node is. The content of notes and transcripts is not here: it comes
/// with a subscription, as a [`crate::NodeDetail`].
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeKind {
    Note,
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
    /// A shell the server runs. A leaf.
    Terminal(TerminalInfo),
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
