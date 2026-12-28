//! What is open and focused, and what each action does. Local to this window:
//! the data is in the replica. Pure, so it can be tested without a window.

use std::collections::{HashMap, HashSet};

use lim_core::Replica;
use lim_proto::*;

use crate::blocks;
use crate::keys::{Act, Ctx, Keymap, Match};
use crate::overlay::{AgentFlow, Choice as Item_, Kind, Overlay};

/// How a node is shown: an agent's chat and its review can both be open.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum View {
    Main,
    Review,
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
}

pub fn column_kind(replica: &Replica, col: &Col) -> ColumnKind {
    if col.view == View::Review {
        return ColumnKind::Review;
    }
    match replica.node(&col.node).map(|n| &n.kind) {
        Some(NodeKind::Agent(_)) => ColumnKind::Chat,
        Some(NodeKind::Widget(_)) => ColumnKind::Widget,
        Some(NodeKind::File { .. } | NodeKind::Artifact { .. }) => ColumnKind::File,
        _ => ColumnKind::Note,
    }
}

/// The review of a node, once it is written.
pub fn review_doc<'a>(replica: &'a Replica, id: &NodeId) -> Option<&'a ReviewDoc> {
    match &replica.review(id)?.progress {
        ReviewProgress::Ready { doc } => Some(doc),
        _ => None,
    }
}

/// One line of a diff, with what a comment on it needs.
#[derive(Clone, PartialEq, Debug)]
pub struct CodeLine {
    pub path: String,
    /// In the new file, or in the old one for a removed line.
    pub line: u32,
    pub kind: LineKind,
    pub text: String,
}

pub fn code_lines<'a>(files: impl IntoIterator<Item = &'a FileDiff>) -> Vec<CodeLine> {
    let mut out = Vec::new();
    for file in files {
        for hunk in &file.hunks {
            let (mut old, mut new) = (hunk.old_start, hunk.new_start);
            for l in &hunk.lines {
                let line = if l.kind == LineKind::Remove { old } else { new };
                if l.kind != LineKind::Add {
                    old += 1;
                }
                if l.kind != LineKind::Remove {
                    new += 1;
                }
                out.push(CodeLine {
                    path: file.path.clone(),
                    line,
                    kind: l.kind,
                    text: l.text.clone(),
                });
            }
        }
    }
    out
}

/// What the walkthrough or turns tab shows.
pub struct Page<'a> {
    pub noun: &'static str,
    pub index: usize,
    pub count: usize,
    pub title: String,
    pub why: String,
    pub files: Vec<&'a FileDiff>,
    /// Other agents whose edits may be in this turn.
    pub shared_with: &'a [NodeId],
}

/// The page of tab 2 or 3. Without a written review the walkthrough is every
/// change of every turn.
pub fn review_page<'a>(
    replica: &'a Replica,
    node: &NodeId,
    tab: usize,
    page: usize,
) -> Option<Page<'a>> {
    let turns = replica.content(node).map_or(&[][..], |c| c.turns());
    let steps = review_doc(replica, node).map_or(&[][..], |d| &d.steps);
    if tab == 3 {
        let index = page.min(turns.len().checked_sub(1)?);
        let t = &turns[index];
        return Some(Page {
            noun: "Turn",
            index,
            count: turns.len(),
            title: format!("You asked: {}", t.prompt),
            why: t.summary.clone().unwrap_or_default(),
            files: t.files.iter().collect(),
            shared_with: &t.shared_with,
        });
    }
    if steps.is_empty() {
        let files: Vec<_> = turns.iter().flat_map(|t| &t.files).collect();
        return (!files.is_empty()).then(|| Page {
            noun: "All changes",
            index: 0,
            count: 1,
            title: "The diff".into(),
            why: String::new(),
            files,
            shared_with: &[],
        });
    }
    let index = page.min(steps.len() - 1);
    let s = &steps[index];
    Some(Page {
        noun: "Step",
        index,
        count: steps.len(),
        title: s.title.clone(),
        why: s.reason.clone(),
        files: s.files.iter().collect(),
        shared_with: &[],
    })
}

/// Cursors of one column.
#[derive(Clone, Debug)]
pub struct ColState {
    /// Block of a note, example of a review, or button of a widget.
    pub cursor: usize,
    /// Line of a diff.
    pub line: usize,
    pub tab: usize,
    pub page: usize,
    pub open: HashSet<usize>,
    pub expanded: HashSet<ItemId>,
    pub expand_all: bool,
}

impl Default for ColState {
    fn default() -> Self {
        Self {
            cursor: 0,
            line: 0,
            tab: 1,
            page: 0,
            open: HashSet::new(),
            expanded: HashSet::new(),
            expand_all: false,
        }
    }
}

/// Where the comment being typed goes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Writing {
    Block {
        node: NodeId,
        block: usize,
    },
    Line {
        node: NodeId,
        index: usize,
        path: String,
        line: u32,
        quote: String,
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
    /// The overlay changed kind: reset its field to its query.
    Overlay,
    StartEdit(String),
    ToggleTheme,
    CycleFont,
    Pair,
    Reconnect,
    /// To the clipboard.
    Copy(String),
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
    matches!(node.kind, NodeKind::Note | NodeKind::Task { .. })
}

/// How many asks the inbox shows.
pub const INBOX: usize = 4;

#[derive(Default)]
pub struct ViewState {
    pub cols: Vec<Col>,
    /// Active column; `None` means the tree has the keyboard.
    pub act: Option<usize>,
    /// The active column was just opened or moved; the view scrolls it into view.
    pub opened: bool,
    /// Cursor in the inbox followed by the visible tree rows.
    pub cur: usize,
    pub closed: HashSet<NodeId>,
    /// Keys of an unfinished sequence.
    pub pending: Vec<String>,
    pub states: HashMap<Col, ColState>,
    pub overlay: Option<Overlay>,
    pub writing: Option<Writing>,
    /// The note whose markdown is being edited, and the revision it started from.
    pub editing: Option<(NodeId, u64)>,
    pub wide: Option<Col>,
    pub details: bool,
    pub dashboard: bool,
    /// Widget under the cursor on the dashboard.
    pub dash: usize,
    /// Agents visited, most recent last.
    pub recent: Vec<NodeId>,
    /// What the server can start.
    pub start: StartOptions,
    /// While a menu's action runs, the node it is about in place of the one the
    /// keyboard is on; `Some(None)` is no node at all.
    on: Option<Option<NodeId>>,
}

impl ViewState {
    pub fn new() -> Self {
        Self::default()
    }

    /// The rows that are not inside a collapsed node: depth and node.
    pub fn visible<'a>(&self, replica: &'a Replica) -> Vec<(usize, &'a Node)> {
        let mut skip = usize::MAX;
        let mut out = Vec::new();
        for (depth, n) in replica.live() {
            if depth > skip {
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
        let focused = self.active().cloned();
        let before = self.cols.len();
        self.cols
            .retain(|c| replica.node(&c.node).is_some() && !replica.is_archived(&c.node));
        if self.cols.len() != before {
            self.act = focused
                .and_then(|f| self.cols.iter().position(|c| *c == f))
                .or_else(|| self.act.and_then(|_| self.cols.len().checked_sub(1)));
        }
        self.cur = self.cur.min(self.items(replica).len().saturating_sub(1));
        self.dash = self.dash.min(Self::pinned(replica).len().saturating_sub(1));
    }

    /// Focuses a column, appending it at the far right if it is not open.
    pub fn show_view(&mut self, node: NodeId, view: View) {
        let col = Col { node, view };
        if let Some(from) = self.active().map(|c| c.node.clone()) {
            self.visit(from);
        }
        let i = self.cols.iter().position(|c| *c == col).unwrap_or_else(|| {
            self.cols.push(col);
            self.cols.len() - 1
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

    /// Opens what the inbox entry or notification of `agent` is about.
    pub fn show_need(&mut self, agent: NodeId, replica: &Replica) -> Vec<Effect> {
        match replica.ask_of(&agent).map(|a| &a.kind) {
            Some(AskKind::Review { .. }) => self.open_review(agent),
            _ => {
                self.show(agent);
                Vec::new()
            }
        }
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
            self.editing = None;
            self.writing = None;
        }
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

    /// Where a new node goes: under the focused task or note, else beside the
    /// focused leaf.
    fn new_parent(&self, replica: &Replica) -> Option<NodeId> {
        let id = self.focused_id(replica)?;
        let node = replica.node(&id)?;
        match node.kind {
            NodeKind::Note | NodeKind::Task { .. } => Some(id),
            _ => node.parent.clone(),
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

    fn title_overlay(replica: &Replica, task: bool, parent: Option<NodeId>) -> Overlay {
        let what = if task { "task" } else { "note" };
        let title = format!("New {what} in {}", Self::title_of(replica, parent.as_ref()));
        Overlay::new(Kind::Title { task, parent }, title)
            .hint("Enter creates it. Tab puts it at the top level.")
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
        Overlay::new(Kind::Harness(flow), title)
            .items(items)
            .hint("Enter picks. Tab puts it at the top level.")
    }

    fn dir_overlay(&self, replica: &Replica, flow: AgentFlow) -> Overlay {
        let mut dirs: Vec<String> = Vec::new();
        let offered = self.start.default_cwd.iter().chain(&self.start.recent);
        for d in offered.chain(&self.start.directories) {
            if !dirs.contains(d) {
                dirs.push(d.clone());
            }
        }
        // The nearest agents first: the ones in the same branch.
        let near = flow.parent.as_ref().map(|p| replica.children(Some(p)));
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
        let home = std::env::var("HOME").unwrap_or_default();
        let items = dirs
            .into_iter()
            .map(|d| Item_::new(d.clone(), short_path(&d, &home)))
            .collect();
        Overlay::new(Kind::Dir(flow), "Working directory")
            .items(items)
            .hint("Enter takes the highlighted directory, or the path you type.")
    }

    fn model_choices(&self, harness: &str) -> Vec<Item_> {
        let found = self.start.harnesses.iter().find(|h| h.id == harness);
        let models = found.map_or(&[][..], |h| &h.models);
        if models.is_empty() {
            return Vec::new();
        }
        std::iter::once(Item_::new("", "Default model"))
            .chain(models.iter().map(|m| Item_::new(&*m.id, &*m.label)))
            .collect()
    }

    fn prompt_overlay(flow: AgentFlow) -> Overlay {
        let title = if flow.schedule.is_some() {
            "What should it do each time?"
        } else {
            "First message"
        };
        Overlay::new(Kind::Prompt(flow), title)
            .hint("Enter starts it, Shift-Enter adds a line. It may be left empty.")
    }

    fn schedules_overlay(replica: &Replica) -> Overlay {
        let mut items = vec![Item_::new("", "New schedule...")];
        let home = std::env::var("HOME").unwrap_or_default();
        items.extend(replica.schedules().iter().map(|s| {
            let state = if s.enabled { "on" } else { "off" };
            Item_::new(s.id.as_str(), &*s.title)
                .detail(format!("{}  {}", s.cron, short_path(&s.agent.cwd, &home)))
                .keys(state)
        }));
        Overlay::new(Kind::Schedules, "Schedules")
            .items(items)
            .hint("Enter turns one on or off. Ctrl-D removes it.")
    }

    /// What was archived, leaving out what is only hidden by its parent.
    fn archived_overlay(replica: &Replica) -> Overlay {
        let items = replica
            .walk()
            .map(|(_, n)| n)
            .filter(|n| n.archived && !n.parent.as_ref().is_some_and(|p| replica.is_archived(p)))
            .map(|n| Item_::new(n.id.as_str(), &*n.title).detail(Self::above(replica, &n.id)))
            .collect();
        Overlay::new(Kind::Archived, "Archived")
            .items(items)
            .hint("Enter restores it.")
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
        let decide = matches!(act, Act::Approve | Act::Reject)
            && (reviewing
                || matches!(
                    ask,
                    Some(Ask {
                        kind: AskKind::Review { .. },
                        ..
                    })
                ));
        if decide {
            if allow {
                return vec![send(Command::DecideReview {
                    node: id,
                    verdict: Verdict::Accepted,
                    note: None,
                })];
            }
            return self.open_overlay(
                Overlay::new(Kind::SendBack(id), "Send back")
                    .hint("Say what to change. Enter sends, with your line comments."),
            );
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
            AskKind::Review { .. } => Vec::new(),
        }
    }

    /// The nearest agent above a widget, which its buttons talk to.
    pub fn widget_owner(replica: &Replica, widget: &NodeId) -> Option<NodeId> {
        let path = replica.path(widget);
        let owner = path.iter().rev().find(|n| n.agent().is_some());
        owner.map(|n| n.id.clone()).or_else(|| {
            // A widget under a task goes to the task's first agent.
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
        let open = content.comments().iter().filter(|c| !c.resolved);
        match self.ctx(replica) {
            Ctx::Note => {
                let range = blocks::body(&content.note()?.markdown)
                    .get(st.cursor)?
                    .clone();
                let mut open = open;
                open.find(
                    |c| matches!(c.anchor, Anchor::Text { start, .. } if range.contains(&start)),
                )
            }
            Ctx::Review => {
                let page = review_page(replica, &col.node, st.tab, st.page)?;
                let at = code_lines(page.files).get(st.line)?.clone();
                let mut open = open;
                open.find(|c| {
                    matches!(&c.anchor, Anchor::Line { path, line, .. }
                        if *path == at.path && *line == at.line)
                })
            }
            _ => None,
        }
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
                let len = replica
                    .note(&col.node)
                    .map_or(0, |n| blocks::body(&n.markdown).len());
                let st = self.state_mut(&col);
                st.cursor = step(st.cursor, len);
                Vec::new()
            }
            ColumnKind::Review => {
                let st = self.state(&col);
                if st.tab == 1 {
                    let len = review_doc(replica, &col.node).map_or(0, |d| d.examples.len());
                    if len == 0 {
                        return scroll;
                    }
                    let st = self.state_mut(&col);
                    st.cursor = step(st.cursor, len);
                } else {
                    let len = review_page(replica, &col.node, st.tab, st.page)
                        .map_or(0, |p| code_lines(p.files).len());
                    let st = self.state_mut(&col);
                    st.line = step(st.line, len);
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
            return Self::toast("Only a note or a task can hold that");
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
        if let Some(i) = self
            .visible(replica)
            .iter()
            .position(|(_, n)| n.id == *node)
        {
            self.cur = inbox + i;
        }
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
                    self.act = self.act.and_then(|a| a.checked_sub(1));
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
                            return self.show_need(id, replica);
                        }
                    }
                }
            },
            Open => match (ctx, col, focused) {
                (Ctx::Tree, _, Some(id)) => {
                    return if self.cur < Self::inbox_len(replica) {
                        self.show_need(id, replica)
                    } else {
                        self.show(id);
                        none
                    };
                }
                (Ctx::Dashboard, _, Some(id)) => self.show(id),
                (Ctx::Chat, ..) => return vec![Effect::FocusInput],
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
                self.act = match self.act {
                    None => (!self.cols.is_empty()).then_some(0),
                    Some(a) => (a + 1 < self.cols.len()).then_some(a + 1),
                };
            }
            Back => {
                if self.dashboard {
                    self.dashboard = false;
                } else {
                    self.act = None;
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
                return self.show_need(asks[next].agent.clone(), replica);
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

            NewTask | NewNote => {
                let parent = self.new_parent(replica);
                return self.open_overlay(Self::title_overlay(replica, act == NewTask, parent));
            }
            NewAgent => {
                let flow = AgentFlow {
                    parent: self.new_parent(replica),
                    ..AgentFlow::default()
                };
                return self.open_overlay(self.harness_overlay(flow));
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
                self.act = None;
                self.dashboard = false;
                self.cur = 0;
            }
            Dashboard => self.dashboard = !self.dashboard,
            Review => {
                let agent = |id: &NodeId| replica.node(id).is_some_and(|n| n.agent().is_some());
                let target = focused.clone().filter(agent).or_else(|| {
                    replica
                        .asks()
                        .iter()
                        .find(|a| matches!(a.kind, AskKind::Review { .. }))
                        .map(|a| a.agent.clone())
                });
                return match target {
                    Some(id) => self.open_review(id),
                    None => Self::toast("Pick an agent to review"),
                };
            }
            Schedules => return self.open_overlay(Self::schedules_overlay(replica)),
            MoveNode => {
                let Some(id) = focused else { return none };
                let mut inside = HashSet::from([id.clone()]);
                let mut items = vec![Item_::new("", "Top level")];
                for (_, n) in replica.live() {
                    if n.parent.as_ref().is_some_and(|p| inside.contains(p)) {
                        inside.insert(n.id.clone());
                    } else if n.id != id && matches!(n.kind, NodeKind::Note | NodeKind::Task { .. })
                    {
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
                let said = format!("Archived. {} lists it.", keymap.shown(Archived));
                return vec![
                    send(Command::SetArchived {
                        node: n.id.clone(),
                        archived: true,
                    }),
                    Effect::Toast(said),
                ];
            }
            Archived => return self.open_overlay(Self::archived_overlay(replica)),
            ToggleDone => {
                let Some(n) = node else { return none };
                return match &n.kind {
                    NodeKind::Task { done } => vec![send(Command::SetTaskDone {
                        node: n.id.clone(),
                        done: !done,
                    })],
                    NodeKind::Note => self.make_task(n, replica),
                    _ => Self::toast("Only a task can be ticked"),
                };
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
            Top | Bottom => return vec![Effect::ScrollEnd(act == Bottom)],
            Expand => {
                if let Some(col) = col {
                    let st = self.state_mut(&col);
                    st.expand_all = !st.expand_all;
                    st.expanded.clear();
                }
            }
            EditNote => {
                let Some(col) = col else { return none };
                if column_kind(replica, &col) == ColumnKind::File {
                    return Self::toast("Files are read only here");
                }
                let Some(note) = replica.note(&col.node) else {
                    return Self::toast("Still loading");
                };
                self.editing = Some((col.node, note.revision));
                return vec![Effect::StartEdit(note.markdown.clone())];
            }
            Comment => return self.start_comment(replica),
            Reply => {
                let Some(c) = self.comment_at_cursor(replica) else {
                    return Self::toast("No comment here");
                };
                let overlay = Overlay::new(
                    Kind::Reply(c.node.clone(), c.id.clone()),
                    format!("Reply to \"{}\"", c.text),
                )
                .hint("Enter sends, Shift-Enter adds a line.");
                return self.open_overlay(overlay);
            }
            Resolve => {
                return match self.comment_at_cursor(replica) {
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
                    st.page = 0;
                    st.line = 0;
                }
            }
            PrevPage | NextPage => {
                if let Some(col) = col {
                    let st = self.state(&col);
                    let count =
                        review_page(replica, &col.node, st.tab, st.page).map_or(0, |p| p.count);
                    let st = self.state_mut(&col);
                    let page = if act == NextPage {
                        (st.page + 1).min(count.saturating_sub(1))
                    } else {
                        st.page.saturating_sub(1)
                    };
                    if page != st.page {
                        st.page = page;
                        st.line = 0;
                    }
                }
            }
        }
        none
    }

    /// A note becomes a task by being made again as one, since its kind is fixed.
    fn make_task(&mut self, note: &Node, replica: &Replica) -> Vec<Effect> {
        if !replica.children(Some(&note.id)).is_empty() {
            return Self::toast("Only an empty note can become a task");
        }
        let Some(doc) = replica.note(&note.id) else {
            return Self::toast("Open the note first, then make it a task");
        };
        let index = replica
            .children(note.parent.as_ref())
            .iter()
            .position(|c| *c == note.id);
        vec![
            create(Command::AddNode {
                parent: note.parent.clone(),
                index,
                title: note.title.clone(),
                node: NewNode::Task {
                    markdown: doc.markdown.clone(),
                },
            }),
            send(Command::RemoveNode {
                node: note.id.clone(),
            }),
        ]
    }

    fn start_comment(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(col) = self.active().cloned() else {
            return Vec::new();
        };
        let st = self.state(&col);
        match column_kind(replica, &col) {
            ColumnKind::Note => {
                let blocks = replica
                    .note(&col.node)
                    .map_or(0, |n| blocks::body(&n.markdown).len());
                if st.cursor >= blocks {
                    return Self::toast("Nothing to comment on yet: press e to write");
                }
                self.writing = Some(Writing::Block {
                    node: col.node,
                    block: st.cursor,
                });
            }
            ColumnKind::Review => {
                if st.tab == 1 {
                    return Self::toast("Comments go on lines of code: press 2 or 3");
                }
                let line = review_page(replica, &col.node, st.tab, st.page)
                    .and_then(|p| code_lines(p.files).get(st.line).cloned());
                let Some(l) = line else {
                    return Self::toast("No line here");
                };
                self.writing = Some(Writing::Line {
                    node: col.node,
                    index: st.line,
                    path: l.path,
                    line: l.line,
                    quote: l.text,
                });
            }
            _ => return Vec::new(),
        }
        vec![Effect::FocusComment]
    }

    /// The agent a comment on `note` is sent to: the first under it, or beside it.
    pub fn comment_target(replica: &Replica, note: &NodeId) -> Option<NodeId> {
        let agent = |parent| {
            replica
                .children(parent)
                .iter()
                .find(|id| replica.node(id).is_some_and(|n| n.agent().is_some()))
        };
        let parent = replica.node(note).and_then(|n| n.parent.as_ref());
        agent(Some(note)).or_else(|| agent(parent)).cloned()
    }

    /// Text entered in the comment field.
    pub fn add_comment(&mut self, text: &str, replica: &Replica) -> Vec<Effect> {
        let Some(writing) = self.writing.take() else {
            return Vec::new();
        };
        let text = text.trim();
        if text.is_empty() {
            return Vec::new();
        }
        match writing {
            Writing::Block { node, block } => {
                let Some(note) = replica.note(&node) else {
                    return Vec::new();
                };
                let Some(range) = blocks::body(&note.markdown).get(block).cloned() else {
                    return Vec::new();
                };
                let to = Self::comment_target(replica, &node);
                let said = match &to {
                    Some(a) => format!("Sent to {}", Self::title_of(replica, Some(a))),
                    None => "Saved: there is no agent here to send it to".into(),
                };
                vec![
                    send(Command::AddComment {
                        anchor: Anchor::Text {
                            revision: note.revision,
                            start: range.start,
                            end: range.end,
                            quote: note.markdown[range].into(),
                        },
                        node,
                        text: text.into(),
                        to,
                    }),
                    Effect::Toast(said),
                ]
            }
            // Line comments go out together when the change is sent back.
            Writing::Line {
                node,
                path,
                line,
                quote,
                ..
            } => vec![
                send(Command::AddComment {
                    node,
                    anchor: Anchor::Line { path, line, quote },
                    text: text.into(),
                    to: None,
                }),
                Effect::Toast("Goes to the agent when you send the change back".into()),
            ],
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

    /// The editor was left with `text` in it.
    pub fn save_edit(&mut self, text: &str, replica: &Replica) -> Vec<Effect> {
        let Some((node, base_revision)) = self.editing.take() else {
            return Vec::new();
        };
        if replica.note(&node).is_some_and(|n| n.markdown == text) {
            return Vec::new();
        }
        vec![send(Command::EditNote {
            node,
            base_revision,
            markdown: text.into(),
        })]
    }

    /// Tab in the overlay: a new node goes to the top level instead.
    pub fn overlay_to_top(&mut self, replica: &Replica) {
        let Some(o) = self.overlay.take() else { return };
        self.overlay = Some(match o.kind.clone() {
            Kind::Title { task, .. } => Self::title_overlay(replica, task, None).query(o.query),
            Kind::Harness(mut flow) => {
                flow.parent = None;
                let mut next = self.harness_overlay(flow);
                next.title += " (top level)";
                next
            }
            _ => o,
        });
    }

    /// Ctrl-D in a list: removes a schedule.
    pub fn overlay_remove(&mut self) -> Vec<Effect> {
        let Some(o) = &self.overlay else {
            return Vec::new();
        };
        let id = o.selected().map(|c| c.value.clone()).unwrap_or_default();
        if o.kind != Kind::Schedules || id.is_empty() {
            return Vec::new();
        }
        self.overlay = None;
        vec![send(Command::RemoveSchedule {
            schedule: ScheduleId::new(id),
        })]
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
        );
        let needs_value = !o.takes_text() && o.kind != Kind::Info;
        if (needs_text && text.is_empty()) || (needs_value && value.is_none()) {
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
                self.show_need(id, replica)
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
            Kind::Title { task, parent } => {
                if let Some(p) = &parent {
                    self.closed.remove(p);
                }
                let markdown = String::new();
                vec![create(Command::AddNode {
                    parent,
                    index: None,
                    title: text,
                    node: if task {
                        NewNode::Task { markdown }
                    } else {
                        NewNode::Note { markdown }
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
            Kind::Archived => vec![
                send(Command::SetArchived {
                    node: NodeId::new(value.unwrap_or_default()),
                    archived: false,
                }),
                Effect::Toast("Restored".into()),
            ],
            Kind::QuickNote => vec![
                send(Command::QuickNote { text }),
                Effect::Toast("Saved under Quick notes".into()),
            ],
            Kind::Harness(mut flow) => {
                flow.harness = value.unwrap_or_default();
                let found = self.start.harnesses.iter().find(|h| h.id == flow.harness);
                if let Some(why) = found.and_then(|h| h.unavailable.as_ref()) {
                    return vec![Effect::Toast(format!("!{why}"))];
                }
                self.open_overlay(self.dir_overlay(replica, flow))
            }
            Kind::Dir(mut flow) => {
                let typed_path = text.starts_with('/') || text.starts_with('~');
                flow.cwd = match value {
                    Some(v) if !typed_path => v,
                    _ => text,
                };
                let models = self.model_choices(&flow.harness);
                self.open_overlay(if models.is_empty() {
                    Self::prompt_overlay(flow)
                } else {
                    Overlay::new(Kind::Model(flow), "Model").items(models)
                })
            }
            Kind::Model(mut flow) => {
                flow.model = value.filter(|v| !v.is_empty());
                self.open_overlay(Self::prompt_overlay(flow))
            }
            Kind::Prompt(flow) => {
                let agent = StartAgent {
                    harness: flow.harness,
                    cwd: flow.cwd,
                    prompt: (!text.is_empty()).then_some(text),
                    model: flow.model,
                    mode: None,
                };
                if let Some(p) = &flow.parent {
                    self.closed.remove(p);
                }
                match flow.schedule {
                    Some((title, cron)) => vec![
                        send(Command::SaveSchedule {
                            schedule: Schedule {
                                id: ScheduleId::new(uuid::Uuid::new_v4().to_string()),
                                parent: flow.parent,
                                title,
                                cron,
                                agent,
                                enabled: true,
                                last_run: None,
                                next_run: None,
                            },
                        }),
                        Effect::Toast("Scheduled".into()),
                    ],
                    None => vec![create(Command::AddNode {
                        parent: flow.parent,
                        index: None,
                        title: String::new(),
                        node: NewNode::Agent(agent),
                    })],
                }
            }
            Kind::ScheduleTitle(mut flow) => {
                flow.schedule = Some((text, String::new()));
                let items = [
                    ("0 9 * * *", "Every day at 09:00"),
                    ("0 9 * * 1-5", "Weekdays at 09:00"),
                    ("0 * * * *", "Every hour"),
                    ("0 9 * * 1", "Mondays at 09:00"),
                ]
                .map(|(v, l)| Item_::new(v, l).detail(v));
                self.open_overlay(
                    Overlay::new(Kind::Cron(flow), "When")
                        .items(items.into())
                        .hint("Pick one, or type five cron fields."),
                )
            }
            Kind::Cron(mut flow) => {
                let typed = text.split_whitespace().count() == 5;
                let cron = match value {
                    Some(v) if !typed => v,
                    _ if typed => text,
                    _ => {
                        return self.open_overlay(
                            Overlay::new(Kind::Cron(flow), "When")
                                .query(text)
                                .hint("A cron expression has five fields."),
                        );
                    }
                };
                if let Some(s) = &mut flow.schedule {
                    s.1 = cron;
                }
                let next = self.harness_overlay(flow);
                self.open_overlay(next)
            }
            Kind::Schedules => {
                let id = value.unwrap_or_default();
                if id.is_empty() {
                    let act = Act::NewSchedule;
                    return self.run(act, replica, keymap);
                }
                let found = replica.schedules().iter().find(|s| s.id.as_str() == id);
                found.map_or_else(Vec::new, |s| {
                    let mut schedule = s.clone();
                    schedule.enabled = !schedule.enabled;
                    vec![send(Command::SaveSchedule { schedule })]
                })
            }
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
            })],
            Kind::SendBack(node) => vec![send(Command::DecideReview {
                node,
                verdict: Verdict::SentBack,
                note: (!text.is_empty()).then_some(text),
            })],
            Kind::Info => Vec::new(),
        }
    }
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
