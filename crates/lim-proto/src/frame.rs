//! WebSocket text frames, one JSON value each.

use serde::{Deserialize, Serialize};

use crate::{Command, CommandId, Envelope, Item, ItemId, NodeDetail, NodeId, Seq, Snapshot};

/// The first frame of a connection.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub token: String,
    /// For logs, such as "desktop".
    pub client: String,
    /// Set when reconnecting, to get only what was missed.
    pub last_seq: Option<Seq>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    Hello(Hello),
    Command {
        id: CommandId,
        command: Command,
    },
    /// Answered by [`ServerFrame::Detail`], then events for the node follow.
    Subscribe {
        node: NodeId,
    },
    Unsubscribe {
        node: NodeId,
    },
    /// A changed file as it is in the node's [`crate::Changes`], to show the
    /// lines a diff leaves out. Answered by [`ServerFrame::File`].
    File {
        node: NodeId,
        path: String,
    },
    /// Older transcript items.
    Page {
        node: NodeId,
        before: ItemId,
        limit: u32,
    },
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    /// Followed by a snapshot, or, when `resumed`, by the events after
    /// `Hello::last_seq`.
    Welcome {
        protocol: u32,
        server: String,
        resumed: bool,
    },
    /// Also the last frame before closing on a bad version or token.
    Refused {
        error: Error,
    },
    Snapshot {
        snapshot: Box<Snapshot>,
    },
    Event {
        envelope: Box<Envelope>,
    },
    Detail {
        detail: Box<NodeDetail>,
    },
    Page {
        node: NodeId,
        items: Vec<Item>,
        more_before: bool,
    },
    File {
        node: NodeId,
        path: String,
        /// The snapshot the lines are from.
        end: String,
        lines: Vec<String>,
    },
    Done {
        command: CommandId,
        /// The node the command made.
        created: Option<NodeId>,
    },
    Failed {
        command: CommandId,
        error: Error,
    },
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unauthorized,
    Version,
    NotFound,
    /// Lost a race, such as a permission another client answered first.
    Conflict,
    Invalid,
    Unsupported,
    Internal,
}
