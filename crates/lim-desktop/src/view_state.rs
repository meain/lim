//! What is open and focused, and what each action does. Local to this window:
//! the data is in the replica. Pure, so it can be tested without a window.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use lim_core::Replica;
use lim_core::units;
use lim_proto::*;

pub mod comments;
pub mod diff;
pub mod find;
pub mod jobs;
pub mod schedules;
pub mod settings;
pub mod snooze;

use crate::keys::{Act, Ctx, Keymap, Match};
use crate::margin::{self, Margin};
use crate::overlay::{AgentFlow, Choice as Item_, DefaultField, Kind, Overlay};
use diff::{At, Doc, Row, Shape};

/// Offered for marking; any other can be typed.
pub const EMOJI: [(&str, &str); 8] = [
    ("\u{2b50}", "star"),
    ("\u{1f525}", "fire"),
    ("\u{1f680}", "rocket"),
    ("\u{1f4a1}", "idea"),
    ("\u{1f41b}", "bug"),
    ("\u{23f8}\u{fe0f}", "paused"),
    ("\u{2753}", "question"),
    ("\u{2705}", "done"),
];

/// How a node is shown: an agent's chat and its review can both be open.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum View {
    Main,
    Review,
    /// A subagent's transcript or a command's output, read only.
    Job(JobId),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Col {
    pub node: NodeId,
    pub view: View,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ColumnKind {
    Chat,
    Note,
    Review,
    Widget,
    /// Files and artifacts: read only.
    File,
    /// Those that are HTML: rendered, or read as source.
    Page,
    Terminal,
    /// One of an agent's subagents or background commands.
    Job,
}

pub fn column_kind(replica: &Replica, col: &Col) -> ColumnKind {
    match col.view {
        View::Review => return ColumnKind::Review,
        View::Job(_) => return ColumnKind::Job,
        View::Main => {}
    }
    match replica.node(&col.node).map(|n| &n.kind) {
        Some(NodeKind::Agent(_)) => ColumnKind::Chat,
        Some(NodeKind::Widget(_)) => ColumnKind::Widget,
        Some(NodeKind::Terminal(_)) => ColumnKind::Terminal,
        Some(kind) if kind.is_page() => ColumnKind::Page,
        // Markdown reads as a note does, and takes comments like one.
        Some(NodeKind::Artifact { mime, .. }) if mime == "text/markdown" => ColumnKind::Note,
        Some(NodeKind::File { .. } | NodeKind::Artifact { .. }) => ColumnKind::File,
        _ => ColumnKind::Note,
    }
}

/// Whether the text of a node is only to be read: that of an artifact or a
/// file is its publisher's.
pub fn read_only(replica: &Replica, node: &NodeId) -> bool {
    let kind = replica.node(node).map(|n| &n.kind);
    matches!(
        kind,
        Some(NodeKind::File { .. } | NodeKind::Artifact { .. })
    )
}

/// The review of a node, once it is written.
pub fn review_doc<'a>(replica: &'a Replica, id: &NodeId) -> Option<&'a ReviewDoc> {
    match &replica.review(id)?.progress {
        ReviewProgress::Ready { doc } => Some(doc),
        _ => None,
    }
}

/// Cursors of one column.
#[derive(Clone, PartialEq, Debug)]
pub struct ColState {
    /// Block of a note, example of a review, or button of a widget.
    pub cursor: usize,
    pub tab: usize,
    /// Where the cursor is in a diff; `None` is its start.
    pub at: Option<At>,
    /// The other end of a selection of lines.
    pub mark: Option<At>,
    /// Files folded or unfolded by hand; the rest fold once viewed.
    pub folded: HashMap<String, bool>,
    /// Gaps opened, by file and number.
    pub unfolded: HashSet<(String, usize)>,
    /// The end of the changes as the cursor last saw them.
    pub seen: Option<String>,
    /// Counts movements in a diff, so that the view knows to scroll.
    pub moved: u64,
    /// The last movement jumped, so the target goes near the top.
    pub jumped: bool,
    pub open: HashSet<usize>,
    pub expanded: HashSet<ItemId>,
    pub expand_all: bool,
    /// An HTML page is read as source.
    pub source: bool,
    /// Resolved threads of a note are shown.
    pub resolved: bool,
}

impl Default for ColState {
    fn default() -> Self {
        Self {
            cursor: 0,
            tab: 1,
            at: None,
            mark: None,
            folded: HashMap::new(),
            unfolded: HashSet::new(),
            seen: None,
            moved: 0,
            jumped: false,
            open: HashSet::new(),
            expanded: HashSet::new(),
            expand_all: false,
            source: false,
            resolved: false,
        }
    }
}

/// Words selected in a unit of a note.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Phrase {
    pub node: NodeId,
    pub unit: usize,
    /// Where they start in the note.
    pub start: usize,
    pub quote: String,
}

/// What a page says is selected in it, which a comment is then about. The
/// page is not trusted: the words are shown before they are sent with one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PageSelection {
    pub node: NodeId,
    pub quote: String,
    /// The text just before it, and just after.
    pub prefix: String,
    pub suffix: String,
}

/// Where the comment being typed goes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Writing {
    /// Under a thread of a note.
    Reply {
        node: NodeId,
        comment: CommentId,
        to: comments::Picker,
    },
    /// On a unit of a note, found by its text as the note changes.
    Block {
        node: NodeId,
        anchor: Anchor,
        to: comments::Picker,
    },
    /// A note to send with output selected in a terminal.
    Output {
        node: NodeId,
        /// What was selected when the box was opened.
        quote: String,
        to: comments::Picker,
    },
    Line {
        node: NodeId,
        /// The line the field is shown under.
        at: At,
        path: String,
        line: u32,
        side: DiffSide,
        /// The number of the last line of a selection.
        end: Option<u32>,
        quote: String,
        /// Enter asks the agent now; otherwise it waits for the verdict.
        ask: bool,
    },
}

/// Work the window has to do after a key, because it needs widgets or the server.
#[derive(Clone, PartialEq, Debug)]
pub enum Effect {
    Scroll(f32),
    /// Jump to the start or the end of the active column.
    ScrollEnd(bool),
    FocusInput,
    FocusComment,
    /// Ask for a note to send with what is selected in a terminal.
    QuoteTerminal(NodeId),
    /// The comment field again, with what was in it.
    RestoreComment(String),
    /// A new agent, which is given `then` once it is there.
    Start {
        command: Box<Command>,
        then: Box<comments::Hand>,
    },
    /// The search field of the tree, emptied.
    FocusFind,
    /// The overlay changed kind: reset its field to its query.
    Overlay,
    /// Write in a unit of a note.
    Write(NodeId, usize),
    /// Turn a checkbox of a note over.
    Tick(NodeId, units::Task),
    ToggleTheme,
    CycleFont,
    Pair,
    Reconnect,
    ReloadPage(Col),
    OpenInBrowser(Col),
    /// A changed file in full, to show the lines its diff leaves out.
    ReadFile {
        node: NodeId,
        path: String,
    },
    /// To the clipboard.
    Copy(String),
    /// The draft in a column, formatted.
    CopyLetter(Col),
    Toast(String),
    /// `open` shows the node the command makes.
    Send {
        command: Box<Command>,
        open: bool,
    },
}

fn send(command: Command) -> Effect {
    Effect::Send {
        command: Box::new(command),
        open: false,
    }
}

fn create(command: Command) -> Effect {
    Effect::Send {
        command: Box::new(command),
        open: true,
    }
}

/// Where a dragged row is dropped, relative to the row under the pointer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Above,
    Inside,
    Below,
}

/// Whether other nodes can be put in this one by hand.
pub fn holds_nodes(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Note | NodeKind::Agent(_))
}

/// How many asks the inbox shows.
pub const INBOX: usize = 4;

#[derive(Clone, Default, PartialEq)]
pub struct ViewState {
    pub cols: Vec<Col>,
    /// Active column; `None` means the tree has the keyboard.
    pub act: Option<usize>,
    /// The column left for the tree, which the next one opens beside.
    left: Option<Col>,
    /// The active column was just opened or moved; the view scrolls it into view.
    pub opened: bool,
    /// Cursor in the inbox followed by the visible tree rows.
    pub cur: usize,
    /// The recipient picked for the drafts of a note, and whether the others
    /// are listed.
    pub bar: Option<(NodeId, comments::Picker)>,
    /// What is selected in a note, which a comment is then about.
    pub phrase: Option<Phrase>,
    pub page_selection: Option<PageSelection>,
    /// The thread picked among those beside one unit of a note.
    pub thread: Option<CommentId>,
    pub closed: HashSet<NodeId>,
    /// The search at the top of the tree, while it is open.
    pub find: Option<find::Find>,
    /// Keys of an unfinished sequence.
    pub pending: Vec<String>,
    pub states: HashMap<Col, ColState>,
    pub overlay: Option<Overlay>,
    pub jobs_menu: Option<jobs::JobsMenu>,
    pub schedules: Option<schedules::Schedules>,
    /// The settings window, and the row it is on.
    pub settings: Option<usize>,
    /// Archived runs that were opened, whose columns stay.
    kept: HashSet<NodeId>,
    /// What was archived from here, the newest last, for undoing.
    archived: Vec<NodeId>,
    pub writing: Option<Writing>,
    /// The note being written in.
    pub editing: Option<NodeId>,
    pub wide: Option<Col>,
    pub details: bool,
    /// Archived rows are in the tree, greyed, where they were.
    pub show_archived: bool,
    /// What is snoozed is listed under the tree.
    pub show_snoozed: bool,
    /// Snoozed as of the last [`ViewState::notice`], to tell what has woken.
    pub asleep: HashSet<NodeId>,
    /// Woken and not opened since.
    pub woken: HashSet<NodeId>,
    /// The tree's width in points, once dragged.
    pub tree_width: Option<u32>,
    pub dashboard: bool,
    /// Widget under the cursor on the dashboard.
    pub dash: usize,
    /// Every node as of the last [`ViewState::notice`], with how many turns an
    /// agent has ended. `None` before the first, when nothing counts as new.
    pub known: Option<HashMap<NodeId, u64>>,
    /// New, or an agent that finished a turn, and not opened since.
    pub unseen: HashSet<NodeId>,
    /// How many turns of an agent the server was last told were seen.
    told: HashMap<NodeId, u64>,
    /// The reader's changes to drafts agents wrote.
    pub letters: crate::ui::letters::Edits,
    /// The node of the column the tree last followed.
    followed: Option<NodeId>,
    /// Agents visited, most recent last.
    pub recent: Vec<NodeId>,
    /// What the server can start.
    pub start: StartOptions,
    /// While a menu's action runs, the node it is about in place of the one the
    /// keyboard is on; `Some(None)` is no node at all.
    on: Option<Option<NodeId>>,
    docs: Docs,
}

/// The document of each review column, and all it was built from. Building one
/// goes through every line of the diff, and each key and frame asks for it.
#[derive(Clone, Default)]
struct Docs(RefCell<HashMap<Col, Built>>);

#[derive(Clone)]
struct Built {
    version: u64,
    tab: usize,
    folded: HashMap<String, bool>,
    unfolded: HashSet<(String, usize)>,
    doc: Rc<Doc>,
}

/// It follows from the rest.
impl PartialEq for Docs {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// What has to be drawn again after the view state changed.
#[derive(PartialEq, Debug)]
pub enum Changed {
    All,
    /// These columns, and the tree if its cursor or whether it is active did.
    Some {
        tree: bool,
        columns: Vec<Col>,
    },
}

impl ViewState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Compares with an earlier copy. A column shows its own state and whether
    /// it is the active one; whatever else changed may show anywhere.
    pub fn changed_since(&self, before: &Self) -> Changed {
        let moved = Self {
            act: self.act,
            left: self.left.clone(),
            cur: self.cur,
            states: self.states.clone(),
            ..before.clone()
        };
        if moved != *self {
            return Changed::All;
        }
        let columns = self.cols.iter().enumerate().filter(|(i, col)| {
            let active = |v: &Self| v.act == Some(*i);
            active(self) != active(before) || self.states.get(col) != before.states.get(col)
        });
        Changed::Some {
            // The cursor follows the active column.
            tree: self.act != before.act || self.cur != before.cur,
            columns: columns.map(|(_, col)| col.clone()).collect(),
        }
    }

    /// The rows that are not inside a collapsed node: depth and node.
    pub fn visible<'a>(&self, replica: &'a Replica) -> Vec<(usize, &'a Node)> {
        let mut skip = usize::MAX;
        // What is archived, and all under it, is left out unless asked for.
        let mut hidden = usize::MAX;
        let mut out = Vec::new();
        for (depth, n) in replica.walk() {
            if depth > hidden {
                continue;
            }
            hidden = if (n.archived && !self.show_archived) || n.mark.snoozed.is_some() {
                depth
            } else {
                usize::MAX
            };
            if hidden != usize::MAX || depth > skip {
                continue;
            }
            skip = usize::MAX;
            out.push((depth, n));
            if self.closed.contains(&n.id) {
                skip = depth;
            }
        }
        out
    }

    pub fn inbox_len(replica: &Replica) -> usize {
        replica.asks().len().min(INBOX)
    }

    /// Ids of the inbox entries followed by the visible rows.
    pub fn items(&self, replica: &Replica) -> Vec<NodeId> {
        replica
            .asks()
            .iter()
            .take(INBOX)
            .map(|a| a.agent.clone())
            .chain(self.visible(replica).iter().map(|(_, n)| n.id.clone()))
            .chain(self.listed_snoozed(replica).iter().map(|n| n.id.clone()))
            .collect()
    }

    pub fn active(&self) -> Option<&Col> {
        self.cols.get(self.act?)
    }

    pub fn state(&self, col: &Col) -> ColState {
        self.states.get(col).cloned().unwrap_or_default()
    }

    pub fn state_mut(&mut self, col: &Col) -> &mut ColState {
        self.states.entry(col.clone()).or_default()
    }

    /// The widgets on the dashboard.
    pub fn pinned(replica: &Replica) -> Vec<&Node> {
        replica
            .live()
            .map(|(_, n)| n)
            .filter(|n| n.pinned)
            .collect()
    }

    /// The node the keyboard is on: the active column, or the row under the cursor.
    pub fn focused_id(&self, replica: &Replica) -> Option<NodeId> {
        if let Some(on) = &self.on {
            return on.clone();
        }
        if self.dashboard {
            return Self::pinned(replica).get(self.dash).map(|n| n.id.clone());
        }
        match self.act {
            Some(i) => self.cols.get(i).map(|c| c.node.clone()),
            None => self.items(replica).get(self.cur).cloned(),
        }
    }

    pub fn ctx(&self, replica: &Replica) -> Ctx {
        if self.dashboard {
            return Ctx::Dashboard;
        }
        match self.active().map(|c| column_kind(replica, c)) {
            None => Ctx::Tree,
            Some(ColumnKind::Chat) => Ctx::Chat,
            Some(ColumnKind::Note | ColumnKind::File) => Ctx::Note,
            Some(ColumnKind::Review) => Ctx::Review,
            Some(ColumnKind::Widget) => Ctx::Widget,
            Some(ColumnKind::Page) => Ctx::Page,
            Some(ColumnKind::Terminal) => Ctx::Terminal,
            Some(ColumnKind::Job) => Ctx::Job,
        }
    }

    pub fn crumbs(&self, replica: &Replica) -> Vec<String> {
        let Some(id) = self.focused_id(replica) else {
            return Vec::new();
        };
        replica.path(&id).iter().map(|n| n.title.clone()).collect()
    }

    /// Call after the replica changes, which can remove what is open or shorten
    /// the list under the cursor.
    pub fn clamp(&mut self, replica: &Replica) {
        let (shown, kept) = (self.show_archived, self.kept.clone());
        self.keep_columns(|c| {
            let gone = match &c.view {
                View::Job(job) => !replica.jobs(&c.node).iter().any(|j| j.id == *job),
                _ => false,
            };
            let hidden = !shown && !kept.contains(&c.node) && replica.is_archived(&c.node);
            !gone && !hidden && replica.node(&c.node).is_some()
        });
        self.kept
            .retain(|id| self.cols.iter().any(|c| c.node == *id));
        if let Some(menu) = &self.jobs_menu
            && replica.jobs(&menu.node).is_empty()
        {
            self.jobs_menu = None;
        }
        self.cur = self.cur.min(self.items(replica).len().saturating_sub(1));
        self.dash = self.dash.min(Self::pinned(replica).len().saturating_sub(1));
    }

    /// Drops the columns `keep` refuses, holding on to the focused one.
    fn keep_columns(&mut self, keep: impl Fn(&Col) -> bool) {
        let focused = self.active().cloned();
        let before = self.cols.len();
        // The place left for the tree passes to a neighbour.
        if let Some(at) = self
            .left
            .as_ref()
            .and_then(|l| self.cols.iter().position(|c| c == l))
        {
            let (to_left, rest) = self.cols.split_at(at);
            let stays = |c: &&Col| keep(c);
            self.left = rest
                .first()
                .filter(stays)
                .or_else(|| to_left.iter().rev().find(stays))
                .or_else(|| rest.iter().find(stays))
                .cloned();
        }
        self.cols.retain(keep);
        if self.cols.len() != before {
            self.act = focused
                .and_then(|f| self.cols.iter().position(|c| *c == f))
                .or_else(|| self.act.and_then(|_| self.cols.len().checked_sub(1)));
        }
    }

    /// Call after the replica changes. An agent is unseen when a turn has ended
    /// that no device has shown; anything else when it is new since the last
    /// call and has not been looked at here.
    pub fn notice(&mut self, replica: &Replica) {
        let before = self.known.take();
        let mut known = HashMap::new();
        for (_, node) in replica.walk() {
            let id = &node.id;
            let ended = node.agent().map_or(0, |a| a.turns_ended);
            known.insert(id.clone(), ended);
            if let Some(agent) = node.agent() {
                let told = self.told.get(id).is_some_and(|told| *told >= ended);
                if agent.unread() && !told {
                    self.unseen.insert(id.clone());
                } else {
                    self.unseen.remove(id);
                }
            } else if before.as_ref().is_some_and(|b| !b.contains_key(id)) {
                self.unseen.insert(id.clone());
            }
        }
        self.notice_woken(replica);
        self.unseen.retain(|id| known.contains_key(id));
        self.told.retain(|id, _| known.contains_key(id));
        self.known = Some(known);
    }

    /// What the focused column shows has been seen. For an agent the server is
    /// to be told, with the command this returns, so that other devices know.
    pub fn look(&mut self, replica: &Replica) -> Option<Command> {
        if self.dashboard || self.unseen.is_empty() {
            return None;
        }
        let node = self.act.and_then(|a| self.cols.get(a))?.node.clone();
        self.woken.remove(&node);
        if !self.unseen.remove(&node) {
            return None;
        }
        let turns = replica.node(&node)?.agent()?.turns_ended;
        self.told.insert(node.clone(), turns);
        Some(Command::MarkSeen { node, turns })
    }

    /// Gives the keyboard to the tree.
    pub fn focus_tree(&mut self) {
        if let Some(col) = self.active().cloned() {
            self.left = Some(col);
        }
        self.act = None;
    }

    /// Focuses a column. One that is not open goes right of the focused column,
    /// or of the one left for the tree.
    pub fn show_view(&mut self, node: NodeId, view: View) {
        let col = Col { node, view };
        if let Some(from) = self.active().map(|c| c.node.clone()) {
            self.visit(from);
        }
        let i = self.cols.iter().position(|c| *c == col).unwrap_or_else(|| {
            let beside = self.active().or(self.left.as_ref());
            let at = beside
                .and_then(|b| self.cols.iter().position(|c| c == b))
                .map_or(self.cols.len(), |i| i + 1);
            self.cols.insert(at, col);
            at
        });
        self.act = Some(i);
        self.opened = true;
        self.dashboard = false;
    }

    pub fn show(&mut self, node: NodeId) {
        self.show_view(node, View::Main);
    }

    fn visit(&mut self, node: NodeId) {
        self.recent.retain(|n| *n != node);
        self.recent.push(node);
    }

    fn open_review(&mut self, node: NodeId) -> Vec<Effect> {
        self.show_view(node.clone(), View::Review);
        vec![send(Command::OpenReview { node })]
    }

    /// Puts column `from` at position `to` and focuses it.
    pub fn move_column(&mut self, from: usize, to: usize) {
        if from >= self.cols.len() || to >= self.cols.len() {
            return;
        }
        let col = self.cols.remove(from);
        self.cols.insert(to, col);
        self.act = Some(to);
        self.opened = true;
    }

    fn close_column(&mut self, i: usize) {
        if i < self.cols.len() {
            let col = self.cols.remove(i);
            self.visit(col.node);
            self.act = self.cols.len().checked_sub(1).map(|last| i.min(last));
            self.opened = true;
            self.writing = None;
        }
    }

    /// Whether archiving `id` would stop something.
    fn runs_something(replica: &Replica, id: &NodeId) -> bool {
        let inside = |n: &Node| replica.path(&n.id).iter().any(|p| p.id == *id);
        replica.walk().into_iter().any(|(_, n)| {
            let busy = match &n.kind {
                NodeKind::Agent(a) => matches!(
                    a.status,
                    AgentStatus::Starting | AgentStatus::Running | AgentStatus::Waiting
                ),
                _ => false,
            };
            (busy || replica.jobs(&n.id).iter().any(Job::running)) && inside(n)
        })
    }

    fn archive(&mut self, node: NodeId, replica: &Replica, keymap: &Keymap) -> Vec<Effect> {
        // Its columns close even while archived rows show.
        self.keep_columns(|c| !replica.path(&c.node).iter().any(|p| p.id == node));
        self.archived.push(node.clone());
        let said = format!(
            "Archived. {} undoes it, {} shows it.",
            keymap.shown(Act::UndoArchive),
            keymap.shown(Act::Archived)
        );
        let set = Command::SetArchived {
            node,
            archived: true,
        };
        vec![send(set), Effect::Toast(said)]
    }

    fn open_overlay(&mut self, overlay: Overlay) -> Vec<Effect> {
        self.overlay = Some(overlay);
        vec![Effect::Overlay]
    }

    fn toast(text: impl Into<String>) -> Vec<Effect> {
        vec![Effect::Toast(text.into())]
    }

    /// A key while no text field has focus: a single character, or a name such
    /// as `space`, `enter`, `escape`. `None` when it is not used.
    pub fn press(&mut self, key: &str, replica: &Replica, keymap: &Keymap) -> Option<Vec<Effect>> {
        if self.jobs_menu.is_some() {
            return Some(self.press_jobs(key, replica));
        }
        if self.settings.is_some() {
            return Some(self.press_settings(key, replica));
        }
        if self.schedules.is_some() {
            return Some(self.press_schedules(key, replica, keymap));
        }
        if key == "escape" && !self.pending.is_empty() {
            self.pending.clear();
            return Some(Vec::new());
        }
        if key == "backspace" && self.pending.len() > 1 {
            self.pending.pop();
            return Some(Vec::new());
        }
        let mut pressed = self.pending.clone();
        pressed.push(key.to_owned());
        match keymap.find(self.ctx(replica), &pressed) {
            Match::Pending => {
                self.pending = pressed;
                Some(Vec::new())
            }
            Match::Run(act) => {
                self.pending.clear();
                Some(self.run(act, replica, keymap))
            }
            Match::None => {
                let had = !std::mem::take(&mut self.pending).is_empty();
                had.then(Vec::new)
            }
        }
    }

    /// Gives `node` an emoji, leaving its colour.
    pub fn mark_emoji(&self, node: NodeId, emoji: String, replica: &Replica) -> Vec<Effect> {
        let Some(n) = replica.node(&node) else {
            return Vec::new();
        };
        let mark = Mark {
            emoji: Some(emoji),
            ..n.mark.clone()
        };
        vec![send(Command::SetMark { node, mark })]
    }

    /// Runs `act` on `node` without moving the keyboard to it, as a menu does.
    pub fn run_on(
        &mut self,
        node: Option<NodeId>,
        act: Act,
        replica: &Replica,
        keymap: &Keymap,
    ) -> Vec<Effect> {
        self.on = Some(node);
        let effects = self.run(act, replica, keymap);
        self.on = None;
        effects
    }

    /// Where a new node goes: under the focused agent or note, else
    /// beside the focused leaf.
    fn new_parent(&self, replica: &Replica) -> Option<NodeId> {
        let id = self.focused_id(replica)?;
        let node = replica.node(&id)?;
        if holds_nodes(node) {
            Some(id)
        } else {
            node.parent.clone()
        }
    }

    fn title_of(replica: &Replica, id: Option<&NodeId>) -> String {
        id.and_then(|id| replica.node(id))
            .map_or_else(|| "top level".into(), |n| n.title.clone())
    }

    /// The path above a node, for telling nodes with one title apart.
    fn above(replica: &Replica, id: &NodeId) -> String {
        let path = replica.path(id);
        path[..path.len().saturating_sub(1)]
            .iter()
            .map(|n| n.title.as_str())
            .collect::<Vec<_>>()
            .join(" / ")
    }

    fn title_overlay(replica: &Replica, parent: Option<NodeId>) -> Overlay {
        let title = format!("New note in {}", Self::title_of(replica, parent.as_ref()));
        Overlay::new(Kind::Title { parent }, title)
            .hint("Enter creates it. Tab puts it at the top level.")
    }

    fn terminal_overlay(replica: &Replica, parent: Option<NodeId>) -> Overlay {
        let title = format!(
            "New terminal in {}",
            Self::title_of(replica, parent.as_ref())
        );
        Overlay::new(Kind::Terminal { parent }, title)
            .query(own_shell())
            .hint("Enter starts it, or type a command instead. Tab puts it at the top level.")
    }

    fn harness_overlay(&self, flow: AgentFlow) -> Overlay {
        let mut items: Vec<_> = self
            .start
            .harnesses
            .iter()
            .map(|h| {
                let why = h.unavailable.clone().unwrap_or_default();
                Item_::new(&*h.id, &*h.label).detail(why)
            })
            .collect();
        if items.is_empty() {
            items.push(Item_::new("", "The server's default agent"));
        }
        let title = if flow.schedule.is_some() {
            "Schedule: which agent"
        } else {
            "Start an agent"
        };
        let now = self
            .start
            .harnesses
            .iter()
            .position(|h| h.id == flow.harness);
        let mut overlay = Overlay::new(Kind::Harness(flow), title)
            .items(items)
            .hint("Enter picks. Tab puts it at the top level.");
        overlay.sel = now.unwrap_or(0);
        overlay
    }

    /// Where an agent might work, the likeliest first.
    fn directories(&self, replica: &Replica, parent: Option<&NodeId>) -> Vec<String> {
        let mut dirs: Vec<String> = Vec::new();
        let offered = self.start.default_cwd.iter().chain(&self.start.recent);
        for d in offered.chain(&self.start.directories) {
            if !dirs.contains(d) {
                dirs.push(d.clone());
            }
        }
        // The nearest agents first: the ones in the same branch.
        let near = parent.map(|p| replica.children(Some(p)));
        let near = near.into_iter().flatten();
        let all = replica.walk().map(|(_, n)| &n.id);
        for id in near.chain(all) {
            if let Some(a) = replica.node(id).and_then(Node::agent)
                && !dirs.contains(&a.cwd)
            {
                dirs.push(a.cwd.clone());
            }
        }
        // Only where nothing else is known: the app's own directory means little.
        if dirs.is_empty()
            && let Ok(here) = std::env::current_dir()
            && here.parent().is_some()
        {
            let here = here.display().to_string();
            if !dirs.contains(&here) {
                dirs.push(here);
            }
        }
        dirs
    }

    fn dir_overlay(&self, replica: &Replica, flow: AgentFlow) -> Overlay {
        let dirs = self.directories(replica, flow.parent.as_ref());
        let home = std::env::var("HOME").unwrap_or_default();
        let items = dirs
            .into_iter()
            .map(|d| Item_::new(d.clone(), short_path(&d, &home)))
            .collect();
        Overlay::new(Kind::Dir(flow), "Working directory")
            .items(items)
            .hint("Enter takes the highlighted directory, or the path you type.")
    }

    fn harness(&self, id: &str) -> Option<&HarnessOption> {
        self.start.harnesses.iter().find(|h| h.id == id)
    }

    /// `choices` under a way to leave it to the agent, with `now` highlighted.
    fn choice_overlay(kind: Kind, what: &str, choices: &[Choice], now: Option<&str>) -> Overlay {
        let items = std::iter::once(Item_::new("", format!("Agent's own {what}")))
            .chain(choices.iter().map(|c| Item_::new(&*c.id, &*c.label)))
            .collect();
        let at = choices.iter().position(|c| Some(&*c.id) == now);
        let mut title = what.to_owned();
        title[..1].make_ascii_uppercase();
        let mut overlay = Overlay::new(kind, title).items(items);
        overlay.sel = at.map_or(0, |i| i + 1);
        overlay
    }

    fn model_overlay(&self, flow: AgentFlow) -> Overlay {
        let (harness, now) = (self.harness(&flow.harness), flow.model.clone());
        let models = harness.map_or(&[][..], |h| &h.models);
        Self::choice_overlay(Kind::Model(flow), "model", models, now.as_deref())
    }

    /// Offers the mode last chosen for that agent first.
    fn mode_overlay(&self, flow: AgentFlow) -> Overlay {
        let harness = self.harness(&flow.harness);
        let last = harness.and_then(|h| h.last_mode.clone());
        let now = match flow.edit {
            Some(_) => flow.mode.clone(),
            None => flow.mode.clone().or(last),
        };
        let modes = harness.map_or(&[][..], |h| &h.modes);
        let hint = match flow.schedule {
            Some(_) => "One that asks for permission can leave a run waiting until you are back.",
            None => "",
        };
        Self::choice_overlay(Kind::Mode(flow), "mode", modes, now.as_deref()).hint(hint)
    }

    fn effort_overlay(&self, flow: AgentFlow) -> Overlay {
        let (harness, now) = (self.harness(&flow.harness), flow.effort.clone());
        let efforts = harness.map_or(&[][..], |h| &h.efforts);
        Self::choice_overlay(Kind::Effort(flow), "effort", efforts, now.as_deref())
    }

    /// Puts in what the settings say a new agent of this harness gets.
    fn fill_defaults(&self, flow: &mut AgentFlow) {
        let own = self.start.defaults.agents.get(&flow.harness).cloned();
        let own = own.unwrap_or_default();
        let last = self
            .harness(&flow.harness)
            .and_then(|h| h.last_mode.clone());
        flow.model = own.model;
        flow.mode = own.mode.or(last);
        flow.effort = own.effort;
    }

    /// The first step of starting an agent: only its folder, unless the
    /// settings say to ask for everything or there is no usual agent to take.
    fn start_flow(&mut self, mut flow: AgentFlow, replica: &Replica) -> Vec<Effect> {
        if !self.start.defaults.ask_all {
            flow.quick = true;
            flow.harness = self.default_harness();
            let found = self.harness(&flow.harness);
            if found.is_some_and(|h| h.unavailable.is_none()) {
                self.fill_defaults(&mut flow);
                let next = self.dir_overlay(replica, flow);
                return self.open_overlay(next);
            }
        }
        let next = self.harness_overlay(flow);
        self.open_overlay(next)
    }

    /// What can still be changed beside the first message, in the order of
    /// their keys: which one, and what it is.
    pub fn chips(&self, flow: &AgentFlow) -> Vec<(usize, String)> {
        let Some(h) = self.harness(&flow.harness) else {
            return Vec::new();
        };
        let label = |choices: &[Choice], id: &Option<String>, what: &str| {
            let found = choices.iter().find(|c| Some(&c.id) == id.as_ref());
            match (found, id.as_deref()) {
                (Some(c), _) => c.label.clone(),
                (None, Some(id)) if !id.is_empty() => id.to_owned(),
                _ => format!("Agent's own {what}"),
            }
        };
        let mut chips = vec![(0, h.label.clone())];
        if !h.models.is_empty() {
            chips.push((1, label(&h.models, &flow.model, "model")));
        }
        if !h.modes.is_empty() {
            chips.push((2, label(&h.modes, &flow.mode, "mode")));
        }
        if !h.efforts.is_empty() {
            chips.push((3, label(&h.efforts, &flow.effort, "effort")));
        }
        chips
    }

    /// Picks another for the chip `at`, keeping what is typed.
    pub fn open_chip(&mut self, at: usize) -> Vec<Effect> {
        let Some(o) = &self.overlay else {
            return Vec::new();
        };
        let Kind::Prompt(flow) = &o.kind else {
            return Vec::new();
        };
        if !flow.quick || !self.chips(flow).iter().any(|(i, _)| *i == at) {
            return Vec::new();
        }
        let mut flow = flow.clone();
        flow.prompt = o.query.clone();
        flow.chip = true;
        let next = match at {
            0 => self.harness_overlay(flow),
            1 => self.model_overlay(flow),
            2 => self.mode_overlay(flow),
            _ => self.effort_overlay(flow),
        };
        self.open_overlay(next)
    }

    /// Escape in the overlay: back to the message from one of its chips, else
    /// shut.
    pub fn close_overlay(&mut self) -> Vec<Effect> {
        let flow = self.overlay.take().and_then(|o| o.kind.flow().cloned());
        match flow {
            Some(flow) if flow.chip => self.message_again(flow),
            Some(AgentFlow {
                hand: Some(hand), ..
            }) => self.take_back(*hand),
            _ => Vec::new(),
        }
    }

    fn message_again(&mut self, mut flow: AgentFlow) -> Vec<Effect> {
        flow.chip = false;
        self.open_overlay(Self::prompt_overlay(flow))
    }

    /// The step after the one `flow` just came from, skipping those with
    /// nothing to choose from. A change to a schedule is over after one.
    fn next_step(&mut self, flow: AgentFlow, asked: u8, replica: &Replica) -> Vec<Effect> {
        if flow.edit.is_some() {
            return self.finish_flow(flow, replica);
        }
        if flow.quick {
            return self.message_again(flow);
        }
        let harness = self.harness(&flow.harness);
        let some =
            |f: fn(&HarnessOption) -> &Vec<Choice>| harness.is_some_and(|h| !f(h).is_empty());
        let next = if asked < 1 && some(|h| &h.models) {
            self.model_overlay(flow)
        } else if asked < 2 && some(|h| &h.modes) {
            self.mode_overlay(flow)
        } else if asked < 3 && some(|h| &h.efforts) {
            self.effort_overlay(flow)
        } else {
            Self::prompt_overlay(flow)
        };
        self.open_overlay(next)
    }

    fn prompt_overlay(flow: AgentFlow) -> Overlay {
        let (title, hint) = if flow.schedule.is_some() {
            (
                "What should it do each time?",
                "Enter saves it, Shift-Enter adds a line. It is told how the last run went.",
            )
        } else {
            (
                "First message",
                "Enter starts it, Shift-Enter adds a line. It may be left empty.",
            )
        };
        let prompt = flow.prompt.clone();
        Overlay::new(Kind::Prompt(flow), title)
            .query(prompt)
            .hint(hint)
    }

    fn cron_overlay(flow: AgentFlow) -> Overlay {
        let items = ["0 9 * * *", "0 9 * * 1-5", "0 * * * *", "0 9 * * 1"]
            .map(|cron| Item_::new(cron, schedules::when(cron)).detail(cron));
        Overlay::new(Kind::Cron(flow), "When")
            .items(items.into())
            .hint("Pick one, or type five cron fields.")
    }

    fn jump_items(replica: &Replica) -> Vec<Item_> {
        let mut nodes: Vec<_> = replica.live().map(|(_, n)| n).collect();
        // Whoever needs you, then agents, then the rest.
        nodes.sort_by_key(|n| match (replica.ask_of(&n.id), n.agent()) {
            (Some(_), _) => 0,
            (None, Some(_)) => 1,
            _ => 2,
        });
        nodes
            .into_iter()
            .map(|n| {
                let item = Item_::new(n.id.as_str(), &*n.title).detail(Self::above(replica, &n.id));
                if replica.ask_of(&n.id).is_some() {
                    item.keys("needs you")
                } else {
                    item
                }
            })
            .collect()
    }

    /// What the palette lists: everything that is not moving around or picking.
    fn palette_items(&self, replica: &Replica, keymap: &Keymap, all: bool) -> Vec<Item_> {
        use Act::*;
        let ctx = self.ctx(replica);
        Act::all()
            .filter(|a| {
                all || !matches!(
                    a,
                    Down | Up | Out | In | Back | Open | NextRegion | Palette | Help
                ) && a.number().is_none()
            })
            .filter(|a| {
                // Only what can be done here.
                let k = keymap.shown(*a);
                all || k.is_empty() || k.starts_with("Space") || {
                    let keys: Vec<String> = k
                        .split_whitespace()
                        .map(|k| match k {
                            "Space" => "space".into(),
                            "Enter" => "enter".into(),
                            "Esc" => "escape".into(),
                            "Tab" => "tab".into(),
                            k => k.to_owned(),
                        })
                        .collect();
                    keymap.find(ctx, &keys) == Match::Run(*a)
                }
            })
            .map(|a| Item_::new(a.name(), a.label()).keys(keymap.shown(a)))
            .collect()
    }

    /// Approve, reject or pick for the focused node.
    fn answer(&mut self, act: Act, replica: &Replica) -> Vec<Effect> {
        let Some(id) = self.focused_id(replica) else {
            return Vec::new();
        };
        let allow = act == Act::Approve;
        // A menu names its node, whatever column the keyboard is in.
        let reviewing = self.on.is_none() && self.ctx(replica) == Ctx::Review;
        let ask = replica.ask_of(&id);
        let reply = |ask: &Ask, option: &str| {
            vec![send(Command::Answer {
                ask: ask.id.clone(),
                answer: Answer::Option { id: option.into() },
            })]
        };
        let decide = reviewing && matches!(act, Act::Approve | Act::Reject);
        if decide {
            return self.decide(id, allow, replica);
        }
        let Some(ask) = ask else {
            return Vec::new();
        };
        match &ask.kind {
            AskKind::Permission { options, .. } => {
                let chosen = match act.number() {
                    Some(n) => options.get(n - 1),
                    None => options.iter().find(|o| o.kind.allows() == allow),
                };
                chosen.map_or_else(Vec::new, |o| reply(ask, &o.id))
            }
            AskKind::Question { options, .. } => act
                .number()
                .and_then(|n| options.get(n - 1))
                .map_or_else(Vec::new, |o| reply(ask, &o.id)),
        }
    }

    /// Accept or send back. A review column must have looked at what it is
    /// deciding on.
    fn decide(&mut self, node: NodeId, accept: bool, replica: &Replica) -> Vec<Effect> {
        let col = Col {
            node: node.clone(),
            view: View::Review,
        };
        let end = Self::end_of(replica, &node).map(str::to_owned);
        if self.moved_on(&col, replica) {
            self.state_mut(&col).seen = end;
            return Self::toast(
                "The changes moved while you were looking: check, then press again",
            );
        }
        let waiting = diff::unsent(replica, &node);
        if !accept {
            let items = waiting
                .iter()
                .map(|c| {
                    let Anchor::Line { path, line, .. } = &c.anchor else {
                        unreachable!("unsent holds line comments");
                    };
                    let name = path.rsplit('/').next().unwrap_or(path);
                    Item_::new(c.id.as_str(), format!("{name}:{line}  {}", c.text)).keys("\u{2611}")
                })
                .collect::<Vec<_>>();
            let hint = if items.is_empty() {
                "Say what to change. Enter sends."
            } else {
                "Say what to change. Enter sends it with the ticked comments; Up, Down and Tab tick."
            };
            return self.open_overlay(
                Overlay::new(Kind::SendBack(node, end), "Send back")
                    .items(items)
                    .hint(hint),
            );
        }
        if waiting.is_empty() {
            return vec![send(Command::DecideReview {
                node,
                verdict: Verdict::Accepted,
                note: None,
                end,
                comments: None,
            })];
        }
        let n = waiting.len();
        let comments = if n == 1 { "comment" } else { "comments" };
        let ids = waiting.iter().map(|c| c.id.clone()).collect();
        let items = vec![
            Item_::new(
                "send",
                format!("Accept, and send {n} {comments} to the agent"),
            ),
            Item_::new("drop", format!("Accept, and drop {n} {comments}")),
            Item_::new("", "Not yet"),
        ];
        self.open_overlay(
            Overlay::new(
                Kind::Accept(node, end, ids),
                format!("{n} {comments} not sent"),
            )
            .items(items),
        )
    }

    /// The nearest agent above a widget, which its buttons talk to.
    pub fn widget_owner(replica: &Replica, widget: &NodeId) -> Option<NodeId> {
        let path = replica.path(widget);
        let owner = path.iter().rev().find(|n| n.agent().is_some());
        owner.map(|n| n.id.clone()).or_else(|| {
            // A widget under a note goes to the note's first agent.
            let parent = replica.node(widget)?.parent.as_ref();
            replica
                .children(parent)
                .iter()
                .find(|id| replica.node(id).is_some_and(|n| n.agent().is_some()))
                .cloned()
        })
    }

    /// Presses button `n` (from 0) of a widget node.
    pub fn widget_button(replica: &Replica, widget: &NodeId, n: usize) -> Vec<Effect> {
        let Some(NodeKind::Widget(w)) = replica.node(widget).map(|n| &n.kind) else {
            return Vec::new();
        };
        let button = w
            .blocks
            .iter()
            .filter_map(|b| match b {
                WidgetBlock::Buttons { buttons } => Some(buttons),
                _ => None,
            })
            .flatten()
            .nth(n);
        let Some(button) = button else {
            return Vec::new();
        };
        match Self::widget_owner(replica, widget) {
            Some(node) => vec![
                send(Command::Prompt {
                    node,
                    text: button.prompt.clone(),
                }),
                Effect::Toast(format!("Sent \"{}\"", button.label)),
            ],
            None => Self::toast("No agent owns this widget"),
        }
    }

    /// The first unresolved comment on the block or line under the cursor.
    pub fn comment_at_cursor<'a>(&self, replica: &'a Replica) -> Option<&'a Comment> {
        let col = self.active()?;
        let st = self.state(col);
        let content = replica.content(&col.node)?;
        let mut open = content.comments().iter().filter(|c| !c.resolved);
        match self.ctx(replica) {
            Ctx::Note => {
                let margin = Margin::new(replica, &col.node)?;
                let here = margin.comments(st.cursor);
                let picked = here.iter().find(|c| Some(&c.id) == self.thread.as_ref());
                picked.or(here.first()).copied()
            }
            Ctx::Page if !st.source => {
                let all = comments::page_threads(replica, &col.node, st.resolved);
                let picked = all.iter().find(|c| Some(&c.id) == self.thread.as_ref());
                picked.or(all.first()).copied()
            }
            Ctx::Review if self.shown_tab(replica, col) != 1 => {
                let doc = self.doc(replica, col);
                let stop = doc.resolve(st.at.as_ref());
                let id = doc.comments_at(replica, &col.node, stop)?;
                open.find(|c| c.id == id)
            }
            _ => None,
        }
    }

    /// The tab whose content a review shows: the behaviour tab falls back to
    /// the diff while there is no written review to show there.
    pub fn shown_tab(&self, replica: &Replica, col: &Col) -> usize {
        let tab = self.state(col).tab;
        let written = matches!(
            replica.review(&col.node).map(|r| &r.progress),
            Some(ReviewProgress::Ready { .. } | ReviewProgress::Generating)
        );
        if tab == 1 && !written { 2 } else { tab }
    }

    /// The diff of a review column as it stands.
    pub fn doc(&self, replica: &Replica, col: &Col) -> Rc<Doc> {
        let st = self.states.get(col);
        let (folded, unfolded) = (HashMap::new(), HashSet::new());
        let shape = Shape {
            tab: self.shown_tab(replica, col),
            folded: st.map_or(&folded, |s| &s.folded),
            unfolded: st.map_or(&unfolded, |s| &s.unfolded),
        };
        let version = replica.content(&col.node).map_or(0, |c| c.version());
        let mut docs = self.docs.0.borrow_mut();
        if let Some(d) = docs.get(col)
            && d.version == version
            && d.tab == shape.tab
            && d.folded == *shape.folded
            && d.unfolded == *shape.unfolded
        {
            return d.doc.clone();
        }
        let doc = Rc::new(Doc::build(replica, &col.node, &shape));
        docs.retain(|c, _| self.cols.contains(c));
        docs.insert(
            col.clone(),
            Built {
                version,
                tab: shape.tab,
                folded: shape.folded.clone(),
                unfolded: shape.unfolded.clone(),
                doc: doc.clone(),
            },
        );
        doc
    }

    fn end_of<'a>(replica: &'a Replica, node: &NodeId) -> Option<&'a str> {
        Some(replica.content(node)?.changes()?.end.as_str())
    }

    /// Records what a review column first showed.
    pub fn see(&mut self, col: &Col, replica: &Replica) {
        let end = Self::end_of(replica, &col.node).map(str::to_owned);
        let st = self.state_mut(col);
        if st.seen.is_none() {
            st.seen = end;
        }
    }

    /// Whether the changes moved since the cursor last looked at them.
    pub fn moved_on(&self, col: &Col, replica: &Replica) -> bool {
        let seen = self.states.get(col).and_then(|s| s.seen.as_deref());
        seen.is_some_and(|seen| Self::end_of(replica, &col.node).is_some_and(|end| end != seen))
    }

    /// Puts the cursor on `stop` of the diff. Moving is looking.
    fn put_at(&mut self, col: &Col, doc: &Doc, stop: usize, jumped: bool, replica: &Replica) {
        let at = doc.at(stop);
        let end = Self::end_of(replica, &col.node).map(str::to_owned);
        let st = self.state_mut(col);
        st.at = at;
        st.seen = end;
        st.moved += 1;
        st.jumped = jumped;
    }

    /// Moves the diff cursor to what `pick` chooses among its stops.
    fn go(
        &mut self,
        col: &Col,
        replica: &Replica,
        jumped: bool,
        pick: impl FnOnce(&Doc, usize) -> Option<usize>,
    ) {
        let doc = self.doc(replica, col);
        let here = doc.resolve(self.state(col).at.as_ref());
        let to = pick(&doc, here).filter(|s| *s < doc.stops.len());
        self.put_at(col, &doc, to.unwrap_or(here), jumped, replica);
    }

    /// Puts the diff cursor on a file, by number: its first line, or its
    /// header while folded.
    pub fn go_to_file(&mut self, col: &Col, file: usize, replica: &Replica) {
        self.go(col, replica, true, |doc, _| doc.files.get(file)?.stop);
    }

    /// Folds or unfolds a file of the diff.
    pub fn toggle_file(&mut self, col: &Col, file: usize, replica: &Replica) {
        let doc = self.doc(replica, col);
        let Some(f) = doc.files.get(file) else { return };
        let (path, folded, section) = (f.path.clone(), f.folded, f.section);
        let st = self.state_mut(col);
        st.folded.insert(path.clone(), !folded);
        st.mark = None;
        if !folded {
            st.at = Some(At::File { section, path });
        }
        st.moved += 1;
        st.jumped = false;
    }

    /// Marks a file as read, or takes the mark off; having marked the one the
    /// cursor is in, moves on to the next that is not.
    pub fn toggle_viewed(&mut self, col: &Col, file: usize, replica: &Replica) -> Vec<Effect> {
        let doc = self.doc(replica, col);
        let Some(f) = doc.files.get(file) else {
            return Vec::new();
        };
        if self.shown_tab(replica, col) == 3 {
            return Self::toast("Files are marked as viewed on the changes tab");
        }
        let here = doc.resolve(self.state(col).at.as_ref());
        let hash = (!f.viewed).then(|| f.hash.clone());
        let st = self.state_mut(col);
        // The mark decides the fold again.
        st.folded.remove(&f.path);
        st.mark = None;
        if hash.is_some() && doc.file_at(here) == Some(file) {
            let after = doc.files.iter().skip(file + 1);
            let next = after.chain(doc.files.iter().take(file)).find(|f| !f.viewed);
            match next.and_then(|f| f.stop) {
                Some(stop) => self.put_at(col, &doc, stop, true, replica),
                None => {
                    let st = self.state_mut(col);
                    st.at = Some(At::File {
                        section: f.section,
                        path: f.path.clone(),
                    });
                    st.moved += 1;
                }
            }
        }
        vec![send(Command::SetViewed {
            node: col.node.clone(),
            path: f.path.clone(),
            hash,
        })]
    }

    /// Opens a gap of unchanged lines.
    pub fn unfold(&mut self, col: &Col, path: String, gap: usize) -> Vec<Effect> {
        let st = self.state_mut(col);
        st.unfolded.insert((path.clone(), gap));
        st.moved += 1;
        st.jumped = false;
        vec![Effect::ReadFile {
            node: col.node.clone(),
            path,
        }]
    }

    fn step_cursor(&mut self, down: bool, replica: &Replica) -> Vec<Effect> {
        let step = |v: usize, len: usize| {
            if down {
                (v + 1).min(len.saturating_sub(1))
            } else {
                v.saturating_sub(1)
            }
        };
        if self.dashboard {
            self.dash = step(self.dash, Self::pinned(replica).len());
            return Vec::new();
        }
        let Some(col) = self.active().cloned() else {
            self.cur = step(self.cur, self.items(replica).len());
            return Vec::new();
        };
        let scroll = vec![Effect::Scroll(if down { 60. } else { -60. })];
        match column_kind(replica, &col) {
            ColumnKind::Note => {
                let shown = self.state(&col).resolved;
                let len = Margin::new(replica, &col.node).map_or(0, |m| m.stops(shown));
                let st = self.state_mut(&col);
                st.cursor = step(st.cursor, len);
                Vec::new()
            }
            ColumnKind::Review => {
                if self.shown_tab(replica, &col) != 1 {
                    self.go(&col, replica, false, |doc, here| {
                        Some(step(here, doc.stops.len()))
                    });
                } else {
                    let len = review_doc(replica, &col.node).map_or(0, |d| d.examples.len());
                    if len == 0 {
                        return scroll;
                    }
                    let st = self.state_mut(&col);
                    st.cursor = step(st.cursor, len);
                }
                Vec::new()
            }
            _ => scroll,
        }
    }

    /// Folds or unfolds a row of the tree.
    pub fn toggle_fold(&mut self, node: &NodeId) {
        if !self.closed.remove(node) {
            self.closed.insert(node.clone());
        }
    }

    /// Moves `node` above, below or into `target`.
    pub fn drop_node(
        &mut self,
        node: NodeId,
        target: &NodeId,
        place: Place,
        replica: &Replica,
    ) -> Vec<Effect> {
        let (Some(moved), Some(onto)) = (replica.node(&node), replica.node(target)) else {
            return Vec::new();
        };
        // Not onto itself or into its own subtree.
        if replica.path(target).iter().any(|n| n.id == node) {
            return Vec::new();
        }
        // The line under an unfolded parent is where its first child goes.
        let first_child = place == Place::Below
            && holds_nodes(onto)
            && !self.closed.contains(target)
            && !replica.children(Some(target)).is_empty();
        let parent = if place == Place::Inside || first_child {
            Some(target.clone())
        } else {
            onto.parent.clone()
        };
        let holds = parent
            .as_ref()
            .and_then(|p| replica.node(p))
            .is_none_or(holds_nodes);
        if !holds && parent != moved.parent {
            return Self::toast("Only an agent or a note can hold that");
        }
        // The index counts the siblings without the node being moved.
        let siblings: Vec<_> = replica
            .children(parent.as_ref())
            .iter()
            .filter(|c| **c != node)
            .collect();
        let at = siblings.iter().position(|c| *c == target);
        let index = match place {
            Place::Inside => None,
            Place::Below if first_child => Some(0),
            Place::Above => at,
            Place::Below => at.map(|i| i + 1),
        };
        if let Some(p) = &parent {
            self.closed.remove(p);
        }
        vec![send(Command::MoveNode {
            node,
            parent,
            index,
        })]
    }

    fn sibling(&mut self, down: bool, replica: &Replica) -> Vec<Effect> {
        let Some(node) = self.focused_id(replica) else {
            return Vec::new();
        };
        let parent = replica.node(&node).and_then(|n| n.parent.clone());
        let siblings = replica.children(parent.as_ref());
        let Some(at) = siblings.iter().position(|c| *c == node) else {
            return Vec::new();
        };
        let to = if down { at + 1 } else { at.wrapping_sub(1) };
        if to >= siblings.len() {
            return Vec::new();
        }
        // The window keeps the cursor on the node as the rows move.
        vec![send(Command::MoveNode {
            node,
            parent,
            index: Some(to),
        })]
    }

    /// Puts the tree cursor on a node's row.
    pub fn put_cursor(&mut self, node: &NodeId, replica: &Replica) {
        let inbox = Self::inbox_len(replica);
        let rows = self.visible(replica).into_iter().map(|(_, n)| n);
        if let Some(i) = rows
            .chain(self.listed_snoozed(replica))
            .position(|n| n.id == *node)
        {
            self.cur = inbox + i;
        }
    }

    /// Marks the node of the focused column in the tree, or the nearest of its
    /// parents that shows. A newly focused one is unfolded to. True if it is
    /// new, and so worth scrolling to.
    pub fn follow(&mut self, replica: &Replica) -> bool {
        let Some(id) = self.active().map(|c| c.node.clone()) else {
            self.followed = None;
            return false;
        };
        if replica.node(&id).is_none() {
            return false;
        }
        let path: Vec<NodeId> = replica.path(&id).iter().map(|n| n.id.clone()).collect();
        let new = self.followed.as_ref() != Some(&id);
        if new {
            for parent in &path[..path.len() - 1] {
                self.closed.remove(parent);
            }
            self.followed = Some(id);
        }
        // The inbox entry of the same agent will do.
        let items = self.items(replica);
        if items.get(self.cur) != path.last() {
            let rows = self.visible(replica);
            let shown = path
                .iter()
                .rev()
                .find(|id| rows.iter().any(|(_, n)| n.id == **id));
            if let Some(shown) = shown {
                self.put_cursor(shown, replica);
            }
        }
        new
    }

    pub fn run(&mut self, act: Act, replica: &Replica, keymap: &Keymap) -> Vec<Effect> {
        use Act::*;
        let focused = self.focused_id(replica);
        let node = focused.as_ref().and_then(|id| replica.node(id));
        let col = self.active().cloned().filter(|_| !self.dashboard);
        let ctx = self.ctx(replica);
        let none = Vec::new();
        match act {
            Down => return self.step_cursor(true, replica),
            Up => return self.step_cursor(false, replica),
            Out | ColumnLeft => {
                if self.act.is_some() {
                    match self.act.and_then(|a| a.checked_sub(1)) {
                        Some(a) => self.act = Some(a),
                        None => self.focus_tree(),
                    }
                } else if act == Out
                    && let Some(n) = node
                {
                    let row = self.cur >= Self::inbox_len(replica);
                    let open =
                        !replica.children(Some(&n.id)).is_empty() && !self.closed.contains(&n.id);
                    if row && open {
                        self.closed.insert(n.id.clone());
                    } else if let Some(parent) = n.parent.clone().filter(|_| row) {
                        self.put_cursor(&parent, replica);
                    }
                }
            }
            In | ColumnRight => match self.act {
                Some(a) => self.act = Some((a + 1).min(self.cols.len().saturating_sub(1))),
                None if act == ColumnRight => {
                    self.act = (!self.cols.is_empty()).then_some(0);
                }
                None => {
                    if let Some(id) = focused {
                        let row = self.cur >= Self::inbox_len(replica);
                        if !(row && self.closed.remove(&id)) {
                            self.show(id);
                            return none;
                        }
                    }
                }
            },
            Open => match (ctx, col, focused) {
                (Ctx::Tree, _, Some(id)) => {
                    self.show(id);
                    return none;
                }
                (Ctx::Dashboard, _, Some(id)) => self.show(id),
                (Ctx::Chat, ..) => return vec![Effect::FocusInput],
                (Ctx::Note, Some(col), _)
                    if replica.note(&col.node).is_some() && !read_only(replica, &col.node) =>
                {
                    let cursor = self.state(&col).cursor;
                    return vec![Effect::Write(col.node, cursor)];
                }
                (Ctx::Review, Some(col), _) => {
                    let st = self.state_mut(&col);
                    if st.tab == 1 && !st.open.remove(&st.cursor) {
                        st.open.insert(st.cursor);
                    }
                }
                (Ctx::Widget, Some(col), _) => {
                    let n = self.state(&col).cursor;
                    return Self::widget_button(replica, &col.node, n);
                }
                _ => {}
            },
            NextRegion => {
                self.dashboard = false;
                match self.act {
                    None => self.act = (!self.cols.is_empty()).then_some(0),
                    Some(a) if a + 1 < self.cols.len() => self.act = Some(a + 1),
                    Some(_) => self.focus_tree(),
                }
            }
            Back => {
                if self.dashboard {
                    self.dashboard = false;
                } else if let Some(col) = col.filter(|c| self.state(c).mark.is_some()) {
                    self.state_mut(&col).mark = None;
                } else {
                    self.focus_tree();
                }
            }
            NextNeed | PrevNeed => {
                let asks = replica.asks();
                let len = asks.len();
                if len == 0 {
                    return Self::toast("Nothing needs you");
                }
                // From the tree nothing is open yet, so start at the first one.
                let here = self
                    .act
                    .and(focused)
                    .and_then(|id| asks.iter().position(|a| a.agent == id));
                let next = match (here, act) {
                    (None, _) => 0,
                    (Some(i), NextNeed) => (i + 1) % len,
                    (Some(i), _) => (i + len - 1) % len,
                };
                self.cur = next.min(Self::inbox_len(replica).saturating_sub(1));
                self.show(asks[next].agent.clone());
                return none;
            }
            Approve | Reject => return self.answer(act, replica),
            Pick1 | Pick2 | Pick3 | Pick4 | Pick5 | Pick6 | Pick7 | Pick8 | Pick9 => {
                let n = act.number().unwrap_or(1) - 1;
                if matches!(ctx, Ctx::Widget | Ctx::Dashboard)
                    && let Some(id) = &focused
                {
                    return Self::widget_button(replica, id, n);
                }
                return self.answer(act, replica);
            }
            CloseColumn => {
                if self.dashboard {
                    self.dashboard = false;
                } else if let Some(a) = self.act {
                    self.close_column(a);
                }
            }
            MoveLeft => {
                if let Some(a) = self.act {
                    self.move_column(a, a.saturating_sub(1));
                }
            }
            MoveRight => {
                if let Some(a) = self.act {
                    self.move_column(a, a + 1);
                }
            }
            Wide => {
                if let Some(col) = col {
                    self.wide = (self.wide.as_ref() != Some(&col)).then_some(col);
                    self.opened = true;
                }
            }
            Details => self.details = !self.details,
            SiblingUp => return self.sibling(false, replica),
            SiblingDown => return self.sibling(true, replica),

            NewNote => {
                let parent = self.new_parent(replica);
                return self.open_overlay(Self::title_overlay(replica, parent));
            }
            NewAgent => {
                let flow = AgentFlow {
                    parent: self.new_parent(replica),
                    ..AgentFlow::default()
                };
                return self.start_flow(flow, replica);
            }
            Settings => self.settings = Some(0),
            Find => {
                self.open_find(replica);
                return vec![Effect::FocusFind];
            }
            NewSchedule => {
                let flow = AgentFlow {
                    parent: self.new_parent(replica),
                    ..AgentFlow::default()
                };
                return self.open_overlay(
                    Overlay::new(Kind::ScheduleTitle(flow), "Name of the schedule")
                        .hint("For example: Morning triage"),
                );
            }
            NewTerminal => {
                let parent = self.new_parent(replica);
                return self.open_overlay(Self::terminal_overlay(replica, parent));
            }
            QuickNote => {
                return self.open_overlay(
                    Overlay::new(Kind::QuickNote, "Quick note")
                        .hint("Enter saves, Shift-Enter adds a line."),
                );
            }
            Palette => {
                let items = self.palette_items(replica, keymap, false);
                return self.open_overlay(Overlay::new(Kind::Palette, "Commands").items(items));
            }
            Help => {
                let items = self.palette_items(replica, keymap, true);
                return self.open_overlay(
                    Overlay::new(Kind::Help, "All keys")
                        .items(items)
                        .hint("Type to search. Enter runs it."),
                );
            }
            SwitchAgent => {
                let items = Self::jump_items(replica);
                return self.open_overlay(Overlay::new(Kind::Jump, "Go to").items(items));
            }
            PrevAgent => {
                let here = col.map(|c| c.node);
                let found = self.recent.iter().rev().find(|id| {
                    Some(*id) != here.as_ref()
                        && replica.node(id).is_some_and(|n| n.agent().is_some())
                        && !replica.is_archived(id)
                });
                match found.cloned() {
                    Some(id) => self.show(id),
                    None => return Self::toast("No previous agent yet"),
                }
            }
            Home => {
                self.focus_tree();
                self.dashboard = false;
                self.cur = 0;
            }
            Dashboard => self.dashboard = !self.dashboard,
            Review => {
                let agent = |id: &NodeId| replica.node(id).is_some_and(|n| n.agent().is_some());
                let target = focused.clone().filter(agent);
                return match target {
                    Some(id) => self.open_review(id),
                    None => Self::toast("Pick an agent to review"),
                };
            }
            Schedules => self.schedules = Some(Default::default()),
            MoveNode => {
                let Some(id) = focused else { return none };
                let mut inside = HashSet::from([id.clone()]);
                let mut items = vec![Item_::new("", "Top level")];
                for (_, n) in replica.live() {
                    if n.parent.as_ref().is_some_and(|p| inside.contains(p)) {
                        inside.insert(n.id.clone());
                    } else if n.id != id && holds_nodes(n) {
                        items.push(
                            Item_::new(n.id.as_str(), &*n.title)
                                .detail(Self::above(replica, &n.id)),
                        );
                    }
                }
                let title = format!("Move \"{}\" to", Self::title_of(replica, Some(&id)));
                return self.open_overlay(Overlay::new(Kind::Move(id), title).items(items));
            }
            Rename => {
                let Some(n) = node else { return none };
                return self.open_overlay(
                    Overlay::new(Kind::Rename(n.id.clone()), "Rename").query(n.title.clone()),
                );
            }
            Delete => {
                let Some(n) = node else { return none };
                let inside = !replica.children(Some(&n.id)).is_empty();
                let what = if inside { " and everything in it" } else { "" };
                let title = format!("Delete \"{}\"{what}?", n.title);
                return self.open_overlay(
                    Overlay::new(Kind::Delete(n.id.clone()), title)
                        .items(vec![
                            Item_::new("", "Keep it"),
                            Item_::new("delete", "Delete"),
                        ])
                        .hint("This cannot be undone."),
                );
            }
            Archive => {
                let Some(n) = node else { return none };
                let set = |archived| {
                    send(Command::SetArchived {
                        node: n.id.clone(),
                        archived,
                    })
                };
                // The same key brings back what it put away.
                if n.archived {
                    return vec![set(false), Effect::Toast("Restored".into())];
                }
                let path = replica.path(&n.id);
                if let Some(above) = path.iter().rev().find(|p| p.archived) {
                    return Self::toast(format!("Restore \"{}\" to bring this back", above.title));
                }
                let id = n.id.clone();
                if Self::runs_something(replica, &id) {
                    let title = Self::title_of(replica, Some(&id));
                    let title = format!("Archive \"{title}\" and stop what is running?");
                    return self.open_overlay(
                        Overlay::new(Kind::Archive(id), title)
                            .items(vec![
                                Item_::new("", "Keep it"),
                                Item_::new("archive", "Archive"),
                            ])
                            .hint("Undo brings it back, but does not start it again."),
                    );
                }
                return self.archive(id, replica, keymap);
            }
            UndoArchive => {
                // Skipping what has since been restored or deleted.
                while let Some(id) = self.archived.pop() {
                    if replica.node(&id).is_some_and(|n| n.archived) {
                        let title = Self::title_of(replica, Some(&id));
                        return vec![
                            send(Command::SetArchived {
                                node: id,
                                archived: false,
                            }),
                            Effect::Toast(format!("Restored \"{title}\"")),
                        ];
                    }
                }
                return Self::toast("Nothing to undo".to_owned());
            }
            Archived => {
                self.show_archived = !self.show_archived;
                // The cursor stays on its row as others come and go.
                self.clamp(replica);
                if self.act.is_none()
                    && let Some(id) = focused
                {
                    self.put_cursor(&id, replica);
                }
            }
            Snooze => {
                let Some(n) = node else { return none };
                return self.snooze(n, replica);
            }
            Snoozed => {
                self.show_snoozed = !self.show_snoozed;
                self.clamp(replica);
                if self.act.is_none()
                    && let Some(id) = focused
                {
                    self.put_cursor(&id, replica);
                }
            }
            MarkDone => {
                let Some(n) = node else { return none };
                let mark = Mark {
                    done: !n.mark.done,
                    ..n.mark.clone()
                };
                return vec![send(Command::SetMark {
                    node: n.id.clone(),
                    mark,
                })];
            }
            MarkRed | MarkGreen | MarkPurple | MarkTeal | MarkPink | MarkClear => {
                let Some(n) = node else { return none };
                // A colour goes with the emoji there may be; clearing takes both.
                // Neither says whether it is done.
                let mark = match act {
                    MarkClear => Mark {
                        done: n.mark.done,
                        snoozed: n.mark.snoozed,
                        ..Mark::default()
                    },
                    _ => Mark {
                        color: Some(match act {
                            MarkRed => MarkColor::Red,
                            MarkGreen => MarkColor::Green,
                            MarkPurple => MarkColor::Purple,
                            MarkTeal => MarkColor::Teal,
                            _ => MarkColor::Pink,
                        }),
                        ..n.mark.clone()
                    },
                };
                return vec![send(Command::SetMark {
                    node: n.id.clone(),
                    mark,
                })];
            }
            MarkEmoji => {
                let Some(n) = node else { return none };
                let items = EMOJI
                    .iter()
                    .map(|(emoji, name)| Item_::new(*emoji, format!("{emoji}  {name}")))
                    .collect();
                return self.open_overlay(
                    Overlay::new(Kind::Emoji(n.id.clone()), "Mark with an emoji")
                        .items(items)
                        .hint("Type a name, or type or paste any emoji."),
                );
            }
            Pin => {
                let Some(n) = node else { return none };
                let said = if n.pinned {
                    "Unpinned from the dashboard"
                } else {
                    "Pinned to the dashboard"
                };
                return vec![
                    send(Command::SetPinned {
                        node: n.id.clone(),
                        pinned: !n.pinned,
                    }),
                    Effect::Toast(said.into()),
                ];
            }
            Jobs => return self.toggle_jobs(replica),
            StopJob => {
                if let Some(Col {
                    node,
                    view: View::Job(job),
                }) = col
                {
                    let running = replica
                        .jobs(&node)
                        .iter()
                        .any(|j| j.id == job && j.running());
                    return if running {
                        Self::stop_job(node, job)
                    } else {
                        Self::toast("It has already ended")
                    };
                }
            }
            Interrupt | Resume | SetModel | SetMode => {
                let Some((id, info)) = node.and_then(|n| Some((n.id.clone(), n.agent()?))) else {
                    return Self::toast("Pick an agent first");
                };
                return match act {
                    Interrupt => vec![send(Command::Interrupt { node: id })],
                    Resume => vec![send(Command::Resume { node: id })],
                    _ => {
                        let model = act == SetModel;
                        let (choices, current) = if model {
                            (&info.capabilities.models, &info.model)
                        } else {
                            (&info.capabilities.modes, &info.mode)
                        };
                        let what = if model { "model" } else { "mode" };
                        if choices.is_empty() {
                            return Self::toast(format!("This agent offers no choice of {what}"));
                        }
                        let items = choices
                            .iter()
                            .map(|c| {
                                let now = current.as_deref() == Some(&c.id);
                                Item_::new(&*c.id, &*c.label).keys(if now { "current" } else { "" })
                            })
                            .collect();
                        let kind = if model {
                            Kind::SetModel(id)
                        } else {
                            Kind::SetMode(id)
                        };
                        self.open_overlay(Overlay::new(kind, format!("Change {what}")).items(items))
                    }
                };
            }
            Theme => return vec![Effect::ToggleTheme],
            Font => return vec![Effect::CycleFont],
            Pair => return vec![Effect::Pair],
            Reconnect => return vec![Effect::Reconnect],

            Input => return vec![Effect::FocusInput],
            Top | Bottom => {
                if let Some(col) = col.filter(|_| ctx == Ctx::Review)
                    && self.shown_tab(replica, &col) != 1
                {
                    let end = act == Bottom;
                    self.go(&col, replica, true, |doc, _| {
                        Some(if end {
                            doc.stops.len().saturating_sub(1)
                        } else {
                            0
                        })
                    });
                } else {
                    return vec![Effect::ScrollEnd(act == Bottom)];
                }
            }
            Expand if ctx == Ctx::Review => {
                let Some(col) = col else { return none };
                let doc = self.doc(replica, &col);
                let here = doc.resolve(self.state(&col).at.as_ref());
                return match doc.gap_near(here) {
                    Some((path, gap)) => self.unfold(&col, path, gap),
                    None => Self::toast("No hidden lines in this file"),
                };
            }
            Expand => {
                if let Some(col) = col {
                    let st = self.state_mut(&col);
                    st.expand_all = !st.expand_all;
                    st.expanded.clear();
                }
            }
            Source => {
                if let Some(col) = col {
                    let st = self.state_mut(&col);
                    st.source = !st.source;
                }
            }
            Reload if ctx == Ctx::Terminal => {
                let Some(col) = col else { return none };
                return match replica.node(&col.node).map(|n| &n.kind) {
                    Some(NodeKind::Terminal(t)) if t.status != TerminalStatus::Running => {
                        vec![send(Command::RestartTerminal { node: col.node })]
                    }
                    _ => Self::toast("It is still running"),
                };
            }
            Reload => return col.map(Effect::ReloadPage).into_iter().collect(),
            Browser => return col.map(Effect::OpenInBrowser).into_iter().collect(),
            EditNote => {
                let Some(col) = col else { return none };
                if read_only(replica, &col.node) {
                    return Self::toast("Files are read only here");
                }
                if replica.note(&col.node).is_none() {
                    return Self::toast("Still loading");
                }
                let cursor = self.state(&col).cursor;
                return vec![Effect::Write(col.node, cursor)];
            }
            Tick => {
                let Some(col) = col else { return none };
                if read_only(replica, &col.node) {
                    return Self::toast("Files are read only here");
                }
                let margin = Margin::new(replica, &col.node);
                let cursor = self.state(&col).cursor;
                let task = margin.and_then(|m| m.units.get(cursor)?.task);
                return match task {
                    Some(task) => vec![Effect::Tick(col.node, task)],
                    None => Self::toast("No checkbox here"),
                };
            }
            CopyDraft => return col.map(Effect::CopyLetter).into_iter().collect(),
            Comment => return self.start_comment(replica),
            Reply => {
                let Some(c) = self.comment_at_cursor(replica) else {
                    return Self::toast("No comment here");
                };
                if ctx == Ctx::Note {
                    let (node, id) = (c.node.clone(), c.id.clone());
                    return self.reply_under(replica, node, id);
                }
                let overlay = Overlay::new(
                    Kind::Reply(c.node.clone(), c.id.clone()),
                    format!("Reply to \"{}\"", c.text),
                )
                .hint("Enter sends, Shift-Enter adds a line.");
                return self.open_overlay(overlay);
            }
            Resolve => {
                return match self.comment_at_cursor(replica) {
                    Some(c) if c.resolved => vec![send(Command::ReopenComment {
                        node: c.node.clone(),
                        comment: c.id.clone(),
                    })],
                    Some(c) => vec![send(Command::ResolveComment {
                        node: c.node.clone(),
                        comment: c.id.clone(),
                    })],
                    None => Self::toast("No comment here"),
                };
            }
            Tab1 | Tab2 | Tab3 => {
                if let Some(col) = col {
                    let st = self.state_mut(&col);
                    st.tab = match act {
                        Tab1 => 1,
                        Tab2 => 2,
                        _ => 3,
                    };
                    st.at = None;
                    st.mark = None;
                    st.moved += 1;
                    st.jumped = true;
                }
            }
            ShowResolved => {
                if let Some(col) = col {
                    let st = self.state_mut(&col);
                    st.resolved = !st.resolved;
                }
            }
            SendDrafts => return self.ask_about_drafts(replica),
            NextComment | PrevComment if matches!(ctx, Ctx::Note | Ctx::Page) => {
                self.step_thread(replica, act == NextComment);
            }
            NextPage | PrevPage | NextFile | PrevFile | NextChange | PrevChange | NextComment
            | PrevComment => {
                let Some(col) = col.filter(|c| self.shown_tab(replica, c) != 1) else {
                    return none;
                };
                let down = matches!(act, NextPage | NextFile | NextChange | NextComment);
                self.go(&col, replica, true, |doc, here| {
                    let stops: Vec<usize> = match act {
                        NextPage | PrevPage => {
                            let first = |section| {
                                doc.files
                                    .iter()
                                    .find(|f| f.section == section)
                                    .and_then(|f| f.stop)
                            };
                            (0..doc.sections.len()).filter_map(first).collect()
                        }
                        NextFile | PrevFile => doc.files.iter().filter_map(|f| f.stop).collect(),
                        NextChange | PrevChange => doc.changes.clone(),
                        _ => doc.comment_stops(),
                    };
                    if down {
                        stops.into_iter().find(|s| *s > here)
                    } else {
                        stops.into_iter().rev().find(|s| *s < here)
                    }
                });
            }
            Select | Viewed | FoldFile | FindFile | AskNow => {
                let Some(col) = col.filter(|c| self.shown_tab(replica, c) != 1) else {
                    return Self::toast("Press 2 for the changes");
                };
                let doc = self.doc(replica, &col);
                let here = doc.resolve(self.state(&col).at.as_ref());
                match act {
                    Select => {
                        let at = doc.line_at(here).and_then(|_| doc.at(here));
                        let st = self.state_mut(&col);
                        st.mark = if st.mark.is_some() { None } else { at };
                    }
                    Viewed | FoldFile => {
                        let Some(file) = doc.file_at(here) else {
                            return Self::toast("No file here");
                        };
                        if act == Viewed {
                            return self.toggle_viewed(&col, file, replica);
                        }
                        self.toggle_file(&col, file, replica);
                    }
                    FindFile => return self.open_overlay(Self::file_overlay(&doc, col)),
                    _ => return self.start_line_comment(&col, replica, true),
                }
            }
        }
        none
    }

    fn start_comment(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(col) = self.active().cloned() else {
            return Vec::new();
        };
        let st = self.state(&col).clone();
        match column_kind(replica, &col) {
            ColumnKind::Note => {
                let note = replica.note(&col.node);
                let margin = Margin::new(replica, &col.node);
                let unit = margin.as_ref().and_then(|m| m.units.get(st.cursor));
                let (Some(note), Some(unit)) = (note, unit) else {
                    return Self::toast("Nothing to comment on here: press e to write");
                };
                let mut anchor = Anchor::Text {
                    revision: note.revision,
                    start: unit.range.start,
                    end: unit.range.end,
                    quote: note.markdown[unit.range.clone()].into(),
                };
                // Only the words selected there, if they are still in it.
                let phrase = self.phrase.take();
                let phrase = phrase.filter(|p| p.node == col.node && p.unit == st.cursor);
                if let Some(Phrase { start, quote, .. }) = phrase {
                    let asked = Anchor::Text {
                        revision: note.revision,
                        start,
                        end: start + quote.len(),
                        quote: quote.clone(),
                    };
                    if let Some(at) = margin::phrase(&note.markdown, unit, &asked) {
                        anchor = Anchor::Text {
                            revision: note.revision,
                            start: at.start,
                            end: at.end,
                            quote,
                        };
                    }
                }
                let to = comments::Picker::new(replica.default_recipient(&col.node));
                self.writing = Some(Writing::Block {
                    node: col.node,
                    anchor,
                    to,
                });
            }
            ColumnKind::Review => {
                if self.shown_tab(replica, &col) == 1 {
                    return Self::toast("Comments go on lines of code: press 2 or 3");
                }
                return self.start_line_comment(&col, replica, false);
            }
            ColumnKind::Page => return self.start_page_comment(replica, &col),
            ColumnKind::Terminal => return vec![Effect::QuoteTerminal(col.node)],
            _ => return Vec::new(),
        }
        vec![Effect::FocusComment]
    }

    /// Opens the field under the cursor's line, or under the selection.
    fn start_line_comment(&mut self, col: &Col, replica: &Replica, ask: bool) -> Vec<Effect> {
        let doc = self.doc(replica, col);
        let st = self.state(col);
        let here = doc.resolve(st.at.as_ref());
        let mark = st.mark.as_ref().map(|m| doc.resolve(Some(m)));
        let (from, to) = match mark {
            Some(mark) => (here.min(mark), here.max(mark)),
            None => (here, here),
        };
        let index = |stop: usize| match doc.stops.get(stop).map(|r| &doc.rows[*r]) {
            Some(Row::Line(i)) => Some(*i),
            _ => None,
        };
        let (Some(first), Some(last), Some(at)) = (index(from), index(to), doc.at(to)) else {
            return Self::toast("No line here");
        };
        let lines = &doc.lines[first..=last.max(first)];
        if lines.iter().any(|l| l.file != doc.lines[first].file) {
            return Self::toast("A comment stays within one file");
        }
        let quote: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        let end = (lines.len() > 1).then(|| doc.lines[last].number());
        self.writing = Some(Writing::Line {
            node: col.node.clone(),
            at,
            path: doc.lines[first].path.clone(),
            line: doc.lines[first].number(),
            side: doc.lines[first].side(),
            end,
            quote: quote.join("\n"),
            ask,
        });
        vec![Effect::FocusComment]
    }

    fn file_overlay(doc: &Doc, col: Col) -> Overlay {
        let items = doc
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let title = &doc.sections[f.section].title;
                let mut about = Vec::new();
                if f.comments > 0 {
                    about.push(format!("{} commented", f.comments));
                }
                if f.viewed {
                    about.push("viewed".to_owned());
                }
                Item_::new(i.to_string(), &*f.path)
                    .detail(title.clone())
                    .keys(about.join(", "))
            })
            .collect();
        Overlay::new(Kind::FindFile(col.node), "Find a file").items(items)
    }

    /// Text entered in the comment field. `now` sends a line comment to its
    /// agent at once, whichever way the field was opened.
    pub fn add_comment(&mut self, text: &str, now: bool, replica: &Replica) -> Vec<Effect> {
        let Some(writing) = self.writing.take() else {
            return Vec::new();
        };
        let text = text.trim();
        if text.is_empty() {
            return Vec::new();
        }
        match writing {
            Writing::Reply { node, comment, to } => {
                let hand = comments::Hand::Reply {
                    node,
                    comment,
                    text: text.into(),
                };
                self.say(hand, to.to, replica)
            }
            Writing::Block { node, anchor, to } => {
                if matches!(anchor, Anchor::Page { .. }) {
                    self.page_selection = None;
                }
                let hand = comments::Hand::Comment {
                    node,
                    anchor,
                    text: text.into(),
                };
                self.say(hand, to.to, replica)
            }
            Writing::Output { node, quote, to } => {
                let hand = comments::Hand::Output {
                    title: Self::title_of(replica, Some(&node)),
                    node,
                    quote,
                    text: text.into(),
                };
                self.say(hand, to.to, replica)
            }
            // Line comments go out with the verdict, unless asked now.
            Writing::Line {
                node,
                path,
                line,
                side,
                end,
                quote,
                ask,
                ..
            } => {
                let to = (now || ask).then(|| node.clone());
                let said = if to.is_some() {
                    "Sent to the agent; the answer lands here"
                } else {
                    "Waits for your verdict"
                };
                self.state_mut(&Col {
                    node: node.clone(),
                    view: View::Review,
                })
                .mark = None;
                vec![
                    send(Command::AddComment {
                        node,
                        anchor: Anchor::Line {
                            path,
                            line,
                            quote,
                            side: Some(side),
                            end,
                        },
                        text: text.into(),
                        to,
                    }),
                    Effect::Toast(said.into()),
                ]
            }
        }
    }

    /// A message typed under a chat. It answers an open question that takes
    /// free text.
    pub fn submit_message(node: NodeId, text: &str, replica: &Replica) -> Vec<Effect> {
        let text = text.trim();
        if text.is_empty() {
            return Vec::new();
        }
        let question = replica.ask_of(&node).filter(|a| {
            matches!(
                a.kind,
                AskKind::Question {
                    free_text: true,
                    ..
                }
            )
        });
        vec![send(match question {
            Some(ask) => Command::Answer {
                ask: ask.id.clone(),
                answer: Answer::Text { text: text.into() },
            },
            None => Command::Prompt {
                node,
                text: text.into(),
            },
        })]
    }

    /// Tab in the overlay: a new node goes to the top level instead.
    pub fn overlay_to_top(&mut self, replica: &Replica) {
        let Some(o) = self.overlay.take() else { return };
        self.overlay = Some(match o.kind.clone() {
            Kind::Title { .. } => Self::title_overlay(replica, None).query(o.query),
            Kind::Terminal { .. } => Self::terminal_overlay(replica, None).query(o.query),
            Kind::Harness(mut flow) => {
                flow.parent = None;
                let mut next = self.harness_overlay(flow);
                next.title += " (top level)";
                next
            }
            Kind::Dir(mut flow) if flow.quick => {
                flow.parent = None;
                let mut next = self.dir_overlay(replica, flow).query(o.query);
                next.title += " (top level)";
                next
            }
            _ => o,
        });
    }

    /// Enter in the overlay.
    pub fn submit(&mut self, replica: &Replica, keymap: &Keymap) -> Vec<Effect> {
        let Some(o) = self.overlay.take() else {
            return Vec::new();
        };
        let text = o.query.trim().to_owned();
        let value = o.selected().map(|c| c.value.clone());
        // What must not be empty keeps the overlay open until it is not.
        let needs_text = matches!(
            o.kind,
            Kind::Title { .. }
                | Kind::Rename(_)
                | Kind::QuickNote
                | Kind::ScheduleTitle(_)
                | Kind::Reply(..)
        ) || matches!(&o.kind, Kind::Prompt(flow) if flow.schedule.is_some());
        let needs_value = !o.takes_text() && o.kind != Kind::Info;
        // A word that names none of the emoji.
        let no_emoji =
            matches!(o.kind, Kind::Emoji(_)) && !Mark::is_emoji(&text) && value.is_none();
        if (needs_text && text.is_empty()) || (needs_value && value.is_none()) || no_emoji {
            self.overlay = Some(o);
            return Vec::new();
        }
        match o.kind {
            Kind::Palette | Kind::Help => match value.as_deref().and_then(Act::from_name) {
                Some(act) => self.run(act, replica, keymap),
                None => Vec::new(),
            },
            Kind::Jump => {
                let id = NodeId::new(value.unwrap_or_default());
                self.put_cursor(&id, replica);
                self.show(id);
                Vec::new()
            }
            Kind::Emoji(node) => {
                // What was typed, if it is one, else the one picked by name.
                let emoji = Some(text).filter(|t| Mark::is_emoji(t)).or(value);
                let Some(emoji) = emoji else {
                    return Vec::new();
                };
                self.mark_emoji(node, emoji, replica)
            }
            Kind::Move(node) => {
                let parent = value.filter(|v| !v.is_empty()).map(NodeId::new);
                if let Some(p) = &parent {
                    self.closed.remove(p);
                }
                vec![send(Command::MoveNode {
                    node,
                    parent,
                    index: None,
                })]
            }
            Kind::Title { parent } => {
                if let Some(p) = &parent {
                    self.closed.remove(p);
                }
                let markdown = String::new();
                vec![create(Command::AddNode {
                    parent,
                    index: None,
                    title: text,
                    node: NewNode::Note { markdown },
                })]
            }
            Kind::Terminal { parent } => {
                if let Some(p) = &parent {
                    self.closed.remove(p);
                }
                vec![create(Command::AddNode {
                    parent,
                    index: None,
                    title: String::new(),
                    node: NewNode::Terminal {
                        cwd: String::new(),
                        // Left as offered, the server starts its own shell
                        // as a login shell.
                        command: Some(text).filter(|t| !t.is_empty() && *t != own_shell()),
                    },
                })]
            }
            Kind::Rename(node) => vec![send(Command::RenameNode { node, title: text })],
            Kind::Delete(node) => {
                if value.as_deref() == Some("delete") {
                    vec![send(Command::RemoveNode { node })]
                } else {
                    Vec::new()
                }
            }
            Kind::Archive(node) => {
                if value.as_deref() == Some("archive") {
                    self.archive(node, replica, keymap)
                } else {
                    Vec::new()
                }
            }
            Kind::Snooze(node) => {
                let choice = value.unwrap_or_default();
                self.snooze_for(node, &choice, replica, keymap)
            }
            Kind::QuickNote => vec![
                send(Command::QuickNote { text }),
                Effect::Toast("Saved under Quick notes".into()),
            ],
            Kind::Harness(mut flow) => {
                let harness = value.unwrap_or_default();
                let found = self.harness(&harness);
                if let Some(why) = found.and_then(|h| h.unavailable.clone()) {
                    let mut effects = vec![Effect::Toast(format!("!{why}"))];
                    if flow.chip {
                        effects.extend(self.message_again(flow));
                    }
                    return effects;
                }
                if flow.edit.is_some() {
                    // The other one's models and modes mean nothing to it.
                    if flow.harness != harness {
                        flow.model = None;
                        flow.mode = found.and_then(|h| h.last_mode.clone());
                        flow.effort = None;
                        flow.harness = harness;
                    }
                    return self.finish_flow(flow, replica);
                }
                // Picking the same one again keeps what was changed.
                if flow.harness != harness {
                    flow.harness = harness;
                    self.fill_defaults(&mut flow);
                }
                if flow.chip {
                    return self.message_again(flow);
                }
                self.open_overlay(self.dir_overlay(replica, flow))
            }
            Kind::Dir(mut flow) => {
                let typed_path = text.starts_with('/') || text.starts_with('~');
                flow.cwd = match value {
                    Some(v) if !typed_path => v,
                    _ => text,
                };
                self.next_step(flow, 0, replica)
            }
            Kind::Model(mut flow) => {
                // Empty asks for the agent's own, over any default.
                flow.model = value;
                if flow.chip {
                    return self.message_again(flow);
                }
                self.next_step(flow, 1, replica)
            }
            Kind::Mode(mut flow) => {
                flow.mode = value;
                if flow.chip {
                    return self.message_again(flow);
                }
                self.next_step(flow, 2, replica)
            }
            Kind::Effort(mut flow) => {
                flow.effort = value;
                if flow.chip {
                    return self.message_again(flow);
                }
                self.next_step(flow, 3, replica)
            }
            Kind::Default(field) => {
                // A folder may be typed rather than picked.
                let typed = text.starts_with('/') || text.starts_with('~') || text.is_empty();
                let value = match value {
                    Some(v) if !(field == DefaultField::Folder && typed && !text.is_empty()) => v,
                    _ => text,
                };
                self.set_default(&field, value)
            }
            Kind::Prompt(mut flow) => {
                flow.prompt = text;
                self.finish_flow(flow, replica)
            }
            Kind::ScheduleTitle(mut flow) => {
                if flow.edit.is_some() {
                    if let Some(s) = &mut flow.schedule {
                        s.0 = text;
                    }
                    return self.finish_flow(flow, replica);
                }
                flow.schedule = Some((text, String::new()));
                self.open_overlay(Self::cron_overlay(flow))
            }
            Kind::Cron(mut flow) => {
                let typed = text.split_whitespace().count() == 5;
                let cron = match value {
                    Some(v) if !typed => v,
                    _ if typed => text,
                    _ => {
                        return self.open_overlay(
                            Self::cron_overlay(flow)
                                .query(text)
                                .hint("A cron expression has five fields."),
                        );
                    }
                };
                if let Some(s) = &mut flow.schedule {
                    s.1 = cron;
                }
                if flow.edit.is_some() {
                    return self.finish_flow(flow, replica);
                }
                let next = self.harness_overlay(flow);
                self.open_overlay(next)
            }
            Kind::Edit(flow) => self.edit_step(&value.unwrap_or_default(), flow, replica),
            Kind::SetModel(node) => vec![send(Command::SetModel {
                node,
                model: value.unwrap_or_default(),
            })],
            Kind::SetMode(node) => vec![send(Command::SetMode {
                node,
                mode: value.unwrap_or_default(),
            })],
            Kind::Reply(node, comment) => vec![send(Command::ReplyComment {
                node,
                comment,
                text,
                to: None,
            })],
            Kind::SendBack(node, end) => {
                let ticked = o.items.iter().filter(|c| !o.off.contains(&c.value));
                vec![send(Command::DecideReview {
                    node,
                    verdict: Verdict::SentBack,
                    note: (!text.is_empty()).then_some(text),
                    end,
                    comments: Some(ticked.map(|c| CommentId::new(c.value.clone())).collect()),
                })]
            }
            Kind::Accept(node, end, ids) => {
                let comments = match value.as_deref() {
                    Some("send") => ids,
                    Some("drop") => Vec::new(),
                    _ => return Vec::new(),
                };
                vec![send(Command::DecideReview {
                    node,
                    verdict: Verdict::Accepted,
                    note: None,
                    end,
                    comments: Some(comments),
                })]
            }
            Kind::FindFile(node) => {
                if let Some(file) = value.and_then(|v| v.parse().ok()) {
                    let col = Col {
                        node,
                        view: View::Review,
                    };
                    self.go_to_file(&col, file, replica);
                }
                Vec::new()
            }
            Kind::Info => Vec::new(),
        }
    }
}

/// The shell offered for a new terminal.
pub fn own_shell() -> String {
    std::env::var("SHELL").unwrap_or_default()
}

/// A directory for a narrow list: the home as `~`, the middle left out when
/// long, so that the end, which tells directories apart, stays in view.
fn short_path(path: &str, home: &str) -> String {
    let path = match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => path.to_string(),
    };
    if path.chars().count() <= 58 {
        return path;
    }
    let parts: Vec<_> = path.split('/').collect();
    let tail = &parts[parts.len().saturating_sub(3)..];
    format!(".../{}", tail.join("/"))
}

#[cfg(test)]
mod tests;
