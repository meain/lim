//! `lim-client` for Kotlin.
//!
//! Updates are typed. State and commands cross as JSON in the shapes of the
//! wire protocol (`lim-proto`), so that new fields need no change here.
//!
//! Bindings:
//! `cargo run -p lim-ffi --features bindgen --bin uniffi-bindgen -- generate
//! --library target/debug/liblim_ffi.so --language kotlin --out-dir <dir>`

mod diagram;
mod highlight;
mod markdown;

use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use lim_client::{Client, Endpoint};
use lim_core::draft::{Caret, Draft};
use lim_core::{html, letter, slash, units};
use lim_proto::{
    Command, CommandId, Error, ItemId, JobId, NodeId, attachment_link, split_attachments,
};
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
    SlashCommands,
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
    /// An image asked for with [`LimClient::attachment`]; `None` if the
    /// server has none by that name.
    Attachment {
        name: String,
        data: Option<Vec<u8>>,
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
            U::SlashCommands => Self::SlashCommands,
            U::Attachment { name, data } => Self::Attachment {
                name,
                data: data.and_then(|data| STANDARD.decode(data).ok()),
            },
            U::Content { node } | U::Commented { node } => Self::Content { node: s(&node) },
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
    /// What a numbered item is shown with.
    pub number: Option<u64>,
}

fn shown(markdown: &str, all: Vec<units::Unit>) -> Vec<NoteUnit> {
    use units::Kind;
    all.into_iter()
        .map(|u| NoteUnit {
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
            number: u.number,
        })
        .collect()
}

/// The unit a comment on `quote`, first made at byte `start`, is about now.
#[uniffi::export]
pub fn place_comment(markdown: String, quote: String, start: u64) -> Option<u32> {
    let all = units::units(&markdown);
    units::place(&markdown, &all, &quote, start as usize).map(|i| i as u32)
}

/// Markdown as HTML for the clipboard.
#[uniffi::export]
pub fn markdown_html(markdown: String) -> String {
    html::document(&markdown)
}

/// Where a draft is to be sent, from the first line of its fence; only a link
/// that may be opened.
#[uniffi::export]
pub fn draft_link(info: String) -> Option<String> {
    letter::link(&info).map(str::to_owned)
}

/// A message with a link for each of these images, which were sent under these
/// names with `attach`.
#[uniffi::export]
pub fn message_with_images(text: String, names: Vec<String>) -> String {
    let links: Vec<String> = names.iter().map(|n| attachment_link(n)).collect();
    match (text.trim(), links.is_empty()) {
        (_, true) => text,
        ("", false) => links.join("\n"),
        (said, false) => format!("{said}\n\n{}", links.join("\n")),
    }
}

/// A message without the image links it ends with.
#[uniffi::export]
pub fn message_text(text: String) -> String {
    split_attachments(&text).0.to_owned()
}

/// The units of a note being written in, and which of them is.
#[derive(Clone, PartialEq, Debug, uniffi::Record)]
pub struct DraftView {
    pub units: Vec<NoteUnit>,
    pub at: Option<u32>,
    pub clashes: Vec<DraftClash>,
}

/// Lines that someone else changed too.
#[derive(Clone, PartialEq, Debug, uniffi::Record)]
pub struct DraftClash {
    /// The unit it is shown under.
    pub unit: u32,
    pub theirs: String,
}

#[derive(Clone, PartialEq, Debug, uniffi::Record)]
pub struct DraftSave {
    pub revision: u64,
    pub markdown: String,
}

/// See [`lim_core::draft::Draft`]. Offsets are in UTF-16 units, as in Kotlin.
#[derive(uniffi::Object)]
pub struct NoteDraft {
    inner: Mutex<Draft>,
}

fn utf16(text: &str, byte: usize) -> u32 {
    let units = text.char_indices().take_while(|(i, _)| *i < byte);
    units.map(|(_, c)| c.len_utf16() as u32).sum()
}

fn byte(text: &str, utf16: u32) -> usize {
    let mut left = utf16 as usize;
    for (i, c) in text.char_indices() {
        if left < c.len_utf16() {
            return i;
        }
        left -= c.len_utf16();
    }
    text.len()
}

#[uniffi::export]
impl NoteDraft {
    #[uniffi::constructor]
    pub fn new(revision: u64, markdown: String) -> Self {
        Self {
            inner: Mutex::new(Draft::new(revision, &markdown)),
        }
    }

    pub fn text(&self) -> String {
        self.lock().text().into()
    }

    pub fn view(&self) -> DraftView {
        let draft = self.lock();
        let (units, at) = draft.units();
        let clashes = draft.clashes().iter();
        let clashes = clashes.map(|c| DraftClash {
            unit: units
                .partition_point(|u| u.range.start <= c.mine.start)
                .saturating_sub(1) as u32,
            theirs: c.theirs.clone(),
        });
        DraftView {
            clashes: clashes.collect(),
            units: shown(draft.text(), units),
            at: at.map(|i| i as u32),
        }
    }

    pub fn begin(&self, unit: u32) {
        self.lock().begin(unit as usize, Caret::End);
    }

    pub fn leave(&self) {
        self.lock().leave();
    }

    /// The source of the unit being written in.
    pub fn value(&self) -> String {
        self.lock().value().into()
    }

    pub fn caret(&self) -> u32 {
        let draft = self.lock();
        utf16(draft.value(), draft.selection().end)
    }

    /// `now` is in milliseconds, from any start.
    pub fn typed(&self, value: String, caret: u32, now: u64) {
        let at = byte(&value, caret);
        self.lock().typed(&value, at..at, now);
    }

    /// False if a newline belongs there.
    pub fn enter(&self, caret: u32) -> bool {
        let mut draft = self.lock();
        let at = byte(draft.value(), caret);
        draft.moved(at..at);
        draft.enter()
    }

    pub fn tick(&self, unit: u32) {
        let mut draft = self.lock();
        let task = draft.units().0.get(unit as usize).and_then(|u| u.task);
        if let Some(task) = task {
            draft.tick(task);
        }
    }

    pub fn undo(&self) -> bool {
        self.lock().undo()
    }

    pub fn redo(&self) -> bool {
        self.lock().redo()
    }

    /// Backspace at `caret`: at the start of a unit it joins the one above.
    /// False if it deletes as usual.
    pub fn backspace(&self, caret: u32) -> bool {
        let mut draft = self.lock();
        let at = byte(draft.value(), caret);
        draft.moved(at..at);
        draft.backspace()
    }

    /// Indents a list item with what is in it, or takes it out a level.
    pub fn indent(&self, caret: u32, out: bool) -> bool {
        let mut draft = self.lock();
        let at = byte(draft.value(), caret);
        draft.moved(at..at);
        draft.tab(out)
    }

    pub fn dirty(&self) -> bool {
        self.lock().dirty()
    }

    pub fn saving(&self) -> bool {
        self.lock().saving()
    }

    /// What to send, unless a save is on its way.
    pub fn save(&self) -> Option<DraftSave> {
        let (revision, markdown) = self.lock().save()?;
        Some(DraftSave { revision, markdown })
    }

    pub fn saved(&self, ok: bool) {
        self.lock().saved(ok);
    }

    pub fn arrived(&self, revision: u64, markdown: String) {
        let mut draft = self.lock();
        if draft.revision() != revision {
            draft.arrived(revision, &markdown);
        }
    }

    pub fn resolve(&self, clash: u32, theirs: bool) {
        self.lock().resolve(clash as usize, theirs);
    }
}

impl NoteDraft {
    fn lock(&self) -> MutexGuard<'_, Draft> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A `/` command that can be filled in.
#[derive(Clone, PartialEq, Debug, uniffi::Record)]
pub struct SlashMatch {
    pub name: String,
    pub description: String,
    /// The message with it filled in; the caret goes after the name.
    pub filled: String,
}

/// A key to pair this device by. Keep it.
#[uniffi::export]
pub fn new_device_key() -> Vec<u8> {
    lim_client::new_device_key().to_vec()
}

/// Called once from Kotlin, as `dev.lim.app.Native.init`, before
/// `connect_remote`.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_lim_app_Native_init(
    env: jni::JNIEnv,
    _: jni::objects::JClass,
    context: jni::objects::JObject,
) {
    let (Ok(vm), Ok(context)) = (env.get_java_vm(), env.new_global_ref(context)) else {
        return;
    };
    // SAFETY: the reference is leaked, so both stay valid.
    unsafe {
        lim_client::set_android_context(
            vm.get_java_vm_pointer().cast(),
            context.as_obj().as_raw().cast(),
        );
    }
    std::mem::forget(context);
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

    /// As `connect`, over iroh to an `iroh://` url. `key` is this device's,
    /// from [`new_device_key`]; the token is the pairing link's secret.
    #[uniffi::constructor]
    pub fn connect_remote(
        url: String,
        token: String,
        key: Vec<u8>,
        client: String,
        wake: Box<dyn Wake>,
    ) -> Result<Self, LimError> {
        let key = key.try_into().map_err(|_| LimError::Failed {
            code: "invalid".into(),
            reason: "the device key must be 32 bytes".into(),
        })?;
        let endpoint = Endpoint { url, token, client };
        let inner = Client::connect_remote(endpoint, key, Box::new(move || wake.wake()))?;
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

    /// Asks for a changed file of a subscribed node in full.
    /// [`Update::Content`] says when [`LimClient::file_json`] has it.
    pub fn file(&self, node: String, path: String) {
        self.lock().file(&NodeId::new(node), &path);
    }

    /// `[String]`: the lines of a file as the changes end it.
    pub fn file_json(&self, node: String, path: String) -> Option<String> {
        let client = self.lock();
        let content = client.replica().content(&NodeId::new(node))?;
        content.file(&path).map(|l| json(l.as_slice()))
    }

    /// Asks for an image sent with a message, which arrives as
    /// [`Update::Attachment`]. `false` while disconnected.
    pub fn attachment(&self, name: String) -> bool {
        self.lock().attachment(&name)
    }

    /// `[{"depth": 0, "node": Node, "tint": "teal"}]`, in the order the tree
    /// shows them, archived ones included: `node.archived` says which, and
    /// covers what is under it. `tint` is the project's colour: a mark colour
    /// or `slate`.
    pub fn tree_json(&self) -> String {
        #[derive(Serialize)]
        struct Row<'a> {
            depth: usize,
            node: &'a lim_proto::Node,
            tint: &'static str,
        }
        let client = self.lock();
        let replica = client.replica();
        let tints = replica.tints();
        let mut tint = "slate";
        let rows: Vec<_> = replica
            .walk()
            .map(|(depth, node)| {
                if depth == 0 {
                    let color = tints.get(&node.id).copied().flatten();
                    tint = color.map_or("slate", |c| c.name());
                }
                Row { depth, node, tint }
            })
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

    /// The `/` commands to offer for what is typed before the caret, which
    /// counts UTF-16 units. The first call for a harness and directory asks
    /// for them, and [`Update::SlashCommands`] says when they are there.
    pub fn slash_matches(
        &self,
        harness: String,
        cwd: String,
        text: String,
        caret: u32,
    ) -> Vec<SlashMatch> {
        let mut client = self.lock();
        client.follow_slash_commands(&harness, &cwd);
        let Some(word) = slash::typed(&text, byte(&text, caret)) else {
            return Vec::new();
        };
        let all = client.slash_commands(&harness, &cwd);
        slash::matching(all, word)
            .into_iter()
            .map(|c| SlashMatch {
                name: c.name.clone(),
                description: c.description.clone(),
                filled: slash::fill(&text, &c.name).0,
            })
            .collect()
    }

    /// What the command that was just filled in takes.
    pub fn slash_hint(&self, harness: String, cwd: String, text: String) -> Option<String> {
        let client = self.lock();
        let (_, takes) = slash::hint(client.slash_commands(&harness, &cwd), &text)?;
        Some(takes.to_owned())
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
        let draft = NoteDraft::new(1, md.into());
        let all = draft.view().units;
        assert_eq!((all[1].start, all[1].end), (4, 15));
        assert_eq!(all[1].done, Some(false));
        draft.tick(1);
        assert_eq!(draft.text(), "é\n\n- [x] do it\n");
        assert_eq!(place_comment(md.into(), "- [x] do it".into(), 0), Some(1));
    }

    #[test]
    fn a_draft_counts_as_kotlin_does() {
        let draft = NoteDraft::new(1, "a\n\nend".into());
        draft.begin(0);
        draft.typed("😀é b".into(), 3, 1);
        assert_eq!(draft.caret(), 3);
        assert!(draft.enter(3));
        assert_eq!(draft.text(), "😀é\n\nb\n\nend");
        assert_eq!((draft.value(), draft.caret()), ("b".into(), 0));
        assert_eq!(draft.view().at, Some(1));
        assert_eq!(draft.save().unwrap().revision, 1);
    }

    #[test]
    fn a_draft_indents_joins_and_takes_back() {
        let draft = NoteDraft::new(1, "- a\n- b\n".into());
        draft.begin(1);
        assert!(draft.indent(draft.caret(), false));
        assert_eq!(draft.text(), "- a\n  - b\n");
        assert!(draft.indent(draft.caret(), true));
        assert!(draft.undo());
        assert_eq!(draft.text(), "- a\n  - b\n");
        assert!(draft.redo());
        assert_eq!(draft.text(), "- a\n- b\n");
        assert!(draft.backspace(0));
        assert_eq!(draft.text(), "- ab\n");
    }

    #[test]
    fn a_message_links_its_images() {
        let names = vec!["a.png".to_owned(), "b.jpg".to_owned()];
        let text = message_with_images(" look ".into(), names.clone());
        assert_eq!(
            text,
            "look\n\n[screenshot](lim-attachment:a.png)\n[screenshot](lim-attachment:b.jpg)"
        );
        assert_eq!(message_text(text), "look");
        assert_eq!(message_text(message_with_images(String::new(), names)), "");
        assert_eq!(message_with_images("hi".into(), Vec::new()), "hi");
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
