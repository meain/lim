//! `lim-client` for Kotlin.
//!
//! Updates are typed. State and commands cross as JSON in the shapes of the
//! wire protocol (`lim-proto`), so that new fields need no change here.
//!
//! Bindings:
//! `cargo run -p lim-ffi --features bindgen --bin uniffi-bindgen -- generate
//! --library target/debug/liblim_ffi.so --language kotlin --out-dir <dir>`

use std::sync::{Mutex, MutexGuard, PoisonError};

use lim_client::{Client, Endpoint};
use lim_core::units;
use lim_proto::{Command, CommandId, Error, ItemId, JobId, NodeId};
use serde::Serialize;

uniffi::setup_scaffolding!();

/// Told that [`LimClient::poll`] has something. Called from another thread:
/// it must not block or throw, so hand over to the main thread.
#[uniffi::export(callback_interface)]
pub trait Wake: Send + Sync {
    fn wake(&self);
}

#[derive(Debug, uniffi::Error)]
pub enum LimError {
    /// `code` is an `ErrorCode` of the protocol, such as "invalid".
    Failed { code: String, reason: String },
}

impl std::fmt::Display for LimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::Failed { code, reason } = self;
        write!(f, "{code}: {reason}")
    }
}

impl std::error::Error for LimError {}

impl From<Error> for LimError {
    fn from(error: Error) -> Self {
        Self::Failed {
            code: code(&error),
            reason: error.message,
        }
    }
}

/// See [`lim_client::Update`].
#[derive(Clone, PartialEq, Debug, uniffi::Enum)]
pub enum Update {
    Connected,
    Disconnected,
    Refused {
        code: String,
        reason: String,
    },
    Reset,
    Tree,
    Inbox,
    Schedules,
    StartOptions,
    Content {
        node: String,
    },
    ItemAdded {
        node: String,
        item: String,
    },
    ItemChanged {
        node: String,
        item: String,
    },
    TextAppended {
        node: String,
        item: String,
        text: String,
    },
    Paged {
        node: String,
        added: u32,
    },
    Screen {
        node: String,
    },
    Scrollback {
        node: String,
    },
    Done {
        command: String,
        created: Option<String>,
    },
    Failed {
        command: String,
        code: String,
        reason: String,
    },
}

impl From<lim_client::Update> for Update {
    fn from(update: lim_client::Update) -> Self {
        use lim_client::Update as U;
        let s = |id: &dyn std::fmt::Display| id.to_string();
        match update {
            U::Connected => Self::Connected,
            U::Disconnected => Self::Disconnected,
            U::Refused { error } => Self::Refused {
                code: code(&error),
                reason: error.message,
            },
            U::Reset => Self::Reset,
            U::Tree | U::Usage { .. } | U::Step { .. } => Self::Tree,
            U::Inbox => Self::Inbox,
            U::Schedules => Self::Schedules,
            U::StartOptions => Self::StartOptions,
            U::Content { node } => Self::Content { node: s(&node) },
            U::Screen { node } => Self::Screen { node: s(&node) },
            U::Scrollback { node } => Self::Scrollback { node: s(&node) },
            U::ItemAdded { node, item } => Self::ItemAdded {
                node: s(&node),
                item: s(&item),
            },
            U::ItemChanged { node, item } => Self::ItemChanged {
                node: s(&node),
                item: s(&item),
            },
            U::TextAppended { node, item, text } => Self::TextAppended {
                node: s(&node),
                item: s(&item),
                text,
            },
            U::Paged { node, added } => Self::Paged {
                node: s(&node),
                added: added as u32,
            },
            U::Done { command, created } => Self::Done {
                command: s(&command),
                created: created.map(|n| s(&n)),
            },
            U::Failed { command, error } => Self::Failed {
                command: s(&command),
                code: code(&error),
                reason: error.message,
            },
        }
    }
}

/// See [`lim_core::units::Kind`].
#[derive(Clone, Copy, PartialEq, Debug, uniffi::Enum)]
pub enum UnitKind {
    Heading { level: u8 },
    Paragraph,
    Item,
    Quote,
    Table,
    Fence,
    Code,
}

/// A piece of a note that is commented on or edited by itself.
#[derive(Clone, PartialEq, Debug, uniffi::Record)]
pub struct NoteUnit {
    pub kind: UnitKind,
    /// How many list items it is inside.
    pub depth: u32,
    /// Byte offsets in the UTF-8 source, which anchors use.
    pub start: u64,
    pub end: u64,
    pub source: String,
    /// Whether its checkbox is ticked; `None` without one.
    pub done: Option<bool>,
}

/// Splits a note.
#[uniffi::export]
pub fn note_units(markdown: String) -> Vec<NoteUnit> {
    use units::Kind;
    let all = units::units(&markdown).into_iter();
    all.map(|u| NoteUnit {
        kind: match u.kind {
            Kind::Heading(level) => UnitKind::Heading { level },
            Kind::Paragraph => UnitKind::Paragraph,
            Kind::Item => UnitKind::Item,
            Kind::Quote => UnitKind::Quote,
            Kind::Table => UnitKind::Table,
            Kind::Fence => UnitKind::Fence,
            Kind::Code => UnitKind::Code,
        },
        depth: u.depth as u32,
        start: u.range.start as u64,
        end: u.range.end as u64,
        source: markdown[u.range].into(),
        done: u.task.map(|t| t.done),
    })
    .collect()
}

/// The unit a comment on `quote`, first made at byte `start`, is about now.
#[uniffi::export]
pub fn place_comment(markdown: String, quote: String, start: u64) -> Option<u32> {
    let all = units::units(&markdown);
    units::place(&markdown, &all, &quote, start as usize).map(|i| i as u32)
}

/// The note with the checkbox of the unit at byte `start` turned over.
#[uniffi::export]
pub fn tick_unit(markdown: String, start: u64) -> Option<String> {
    let mut all = units::units(&markdown).into_iter();
    let unit = all.find(|u| u.range.start as u64 == start)?;
    Some(units::tick(&markdown, unit.task?))
}

#[derive(uniffi::Object)]
pub struct LimClient {
    inner: Mutex<Client>,
}

#[uniffi::export]
impl LimClient {
    /// Starts connecting and keeps reconnecting.
    #[uniffi::constructor]
    pub fn connect(
        url: String,
        token: String,
        client: String,
        wake: Box<dyn Wake>,
    ) -> Result<Self, LimError> {
        let endpoint = Endpoint { url, token, client };
        let inner = Client::connect(endpoint, Box::new(move || wake.wake()))?;
        Ok(Self {
            inner: Mutex::new(inner),
        })
    }

    /// Applies what has arrived; reread what the updates name.
    pub fn poll(&self) -> Vec<Update> {
        self.lock().poll().into_iter().map(Update::from).collect()
    }

    pub fn connected(&self) -> bool {
        self.lock().connected()
    }

    pub fn retry_now(&self) {
        self.lock().retry_now();
    }

    /// Takes a `Command` as JSON and returns its id.
    pub fn send(&self, command_json: String) -> Result<String, LimError> {
        let command: Command =
            serde_json::from_str(&command_json).map_err(|e| LimError::Failed {
                code: "invalid".into(),
                reason: e.to_string(),
            })?;
        Ok(self.lock().send(command).to_string())
    }

    pub fn is_pending(&self, command: String) -> bool {
        self.lock().is_pending(&CommandId::new(command))
    }

    pub fn subscribe(&self, node: String) {
        self.lock().subscribe(NodeId::new(node));
    }

    pub fn unsubscribe(&self, node: String) {
        self.lock().unsubscribe(&NodeId::new(node));
    }

    pub fn page(&self, node: String) {
        self.lock().page(&NodeId::new(node));
    }

    /// `[{"depth": 0, "node": Node}]`, in the order the tree shows them.
    pub fn tree_json(&self) -> String {
        #[derive(Serialize)]
        struct Row<'a> {
            depth: usize,
            node: &'a lim_proto::Node,
        }
        let client = self.lock();
        let rows: Vec<_> = client
            .replica()
            .live()
            .map(|(depth, node)| Row { depth, node })
            .collect();
        json(&rows)
    }

    /// `[Ask]`, oldest first.
    pub fn asks_json(&self) -> String {
        json(self.lock().replica().asks())
    }

    /// `[Schedule]`.
    pub fn schedules_json(&self) -> String {
        json(self.lock().replica().schedules())
    }

    /// `[HarnessRef]`: what agents can be started with, the default first.
    pub fn harnesses_json(&self) -> String {
        json(self.lock().replica().harnesses())
    }

    /// `StartOptions`: harnesses, their models and modes, and directories.
    pub fn start_options_json(&self) -> String {
        json(self.lock().replica().start_options())
    }

    /// Types into a terminal.
    pub fn input(&self, node: String, data: String) {
        self.lock().input(&NodeId::new(node), data);
    }

    pub fn scrollback(&self, node: String) {
        self.lock().scrollback(&NodeId::new(node));
    }

    pub fn drop_scrollback(&self, node: String) {
        self.lock().drop_scrollback(&NodeId::new(node));
    }

    /// `{"cols", "lines": [Line], "cursor", "modes", "history"}`, for a
    /// subscribed terminal.
    pub fn screen_json(&self, node: String) -> Option<String> {
        #[derive(Serialize)]
        struct Shown<'a> {
            cols: u16,
            lines: &'a [lim_proto::Line],
            cursor: Option<lim_proto::Cursor>,
            modes: lim_proto::Modes,
            history: u32,
        }
        let client = self.lock();
        let grid = client.replica().content(&NodeId::new(node))?.grid()?;
        Some(json(&Shown {
            cols: grid.cols,
            lines: &grid.lines,
            cursor: grid.cursor,
            modes: grid.modes,
            history: grid.history,
        }))
    }

    /// `[Line]`, once [`LimClient::scrollback`] has been answered.
    pub fn scrollback_json(&self, node: String) -> Option<String> {
        let client = self.lock();
        let content = client.replica().content(&NodeId::new(node))?;
        content.scrollback().map(|l| json(l.as_slice()))
    }

    /// `Node`.
    pub fn node_json(&self, node: String) -> Option<String> {
        let client = self.lock();
        client.replica().node(&NodeId::new(node)).map(json)
    }

    /// `NodeDetail`, for a subscribed node.
    pub fn detail_json(&self, node: String) -> Option<String> {
        let client = self.lock();
        let detail = client.replica().detail(&NodeId::new(node));
        detail.map(|d| json(&d))
    }

    /// `[Item]`: a subagent's transcript, as far as it is loaded.
    pub fn job_items_json(&self, node: String, job: String) -> Option<String> {
        let client = self.lock();
        let content = client.replica().content(&NodeId::new(node))?;
        Some(json(content.job_items(&JobId::new(job))))
    }

    /// One transcript `Item`, the agent's own or a subagent's.
    pub fn item_json(&self, node: String, item: String) -> Option<String> {
        let client = self.lock();
        let content = client.replica().content(&NodeId::new(node))?;
        content.item(&ItemId::new(item)).map(json)
    }
}

impl LimClient {
    fn lock(&self) -> MutexGuard<'_, Client> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn json<T: Serialize + ?Sized>(value: &T) -> String {
    // The protocol types have no keys or values that JSON cannot hold.
    serde_json::to_string(value).unwrap_or_default()
}

fn code(error: &Error) -> String {
    let code = serde_json::to_value(error.code).unwrap_or_default();
    code.as_str().unwrap_or("internal").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;

    impl Wake for Quiet {
        fn wake(&self) {}
    }

    #[test]
    fn splits_and_ticks_notes() {
        let md = "é\n\n- [ ] do it\n";
        let all = note_units(md.into());
        assert_eq!((all[1].start, all[1].end), (4, 15));
        assert_eq!(all[1].done, Some(false));
        assert_eq!(tick_unit(md.into(), 4).unwrap(), "é\n\n- [x] do it\n");
        assert_eq!(tick_unit(md.into(), 0), None);
        assert_eq!(place_comment(md.into(), "- [x] do it".into(), 0), Some(1));
    }

    #[test]
    fn speaks_json() {
        let client = LimClient::connect(
            "ws://127.0.0.1:1".into(),
            "t".into(),
            "test".into(),
            Box::new(Quiet),
        )
        .unwrap();
        assert!(client.send("{}".into()).is_err());
        let id = client
            .send(r#"{"type":"quick_note","text":"hi"}"#.into())
            .unwrap();
        assert!(client.is_pending(id));
        assert_eq!(client.tree_json(), "[]");
        assert_eq!(client.detail_json("a".into()), None);
    }
}
