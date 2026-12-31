//! WebSocket text frames, one JSON value each.

use serde::{Deserialize, Serialize};

use crate::{
    Command, CommandId, Envelope, Item, ItemId, Line, NodeDetail, NodeId, Screen, Seq,
    SlashCommand, Snapshot,
};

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
        command: Box<Command>,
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
    /// What is typed or pasted into a terminal. Not answered, not stored.
    Input {
        node: NodeId,
        data: String,
    },
    /// The size the terminal is drawn at. The last client to say so wins.
    Resize {
        node: NodeId,
        rows: u16,
        cols: u16,
    },
    /// Answered by [`ServerFrame::Scrollback`].
    Scrollback {
        node: NodeId,
    },
    /// An image sent with a message, to show it. Answered by
    /// [`ServerFrame::Attachment`].
    Attachment {
        name: String,
    },
    /// The `/` commands of a harness in a directory, either of them empty for
    /// the server's default. Answered by [`ServerFrame::SlashCommands`], and
    /// again whenever they change.
    SlashCommands {
        harness: String,
        cwd: String,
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
    /// Sent to subscribers of a terminal: all of it first, then what changes.
    Screen {
        node: NodeId,
        screen: Box<Screen>,
    },
    /// The lines above the screen, oldest first.
    Scrollback {
        node: NodeId,
        lines: Vec<Line>,
    },
    Attachment {
        name: String,
        /// Base64. `None` if it is not kept.
        data: Option<String>,
    },
    /// Empty until an agent of the harness has been up in the directory.
    SlashCommands {
        /// As they were asked for.
        harness: String,
        cwd: String,
        commands: Vec<SlashCommand>,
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
