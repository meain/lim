//! The reducer the server and every client share. No IO, no clock, no randomness.

pub mod draft;
pub mod html;
pub mod letter;
pub mod merge;
pub mod slash;
pub mod units;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use lim_proto::{
    AgentStatus, Ask, Changes, Comment, Delivery, Envelope, Event, Grid, HISTORY, HarnessRef, Item,
    ItemBody, ItemId, Job, JobId, Line, MarkColor, Node, NodeDetail, NodeId, NodeKind, NoteDoc,
    Phase, ReviewProgress, ReviewState, Schedule, Screen, Seq, Snapshot, StartOptions, Stint,
    Timestamp, Turn, Viewed, put_job,
};

/// The content of a node, as far as this replica has it.
#[derive(Clone, Default, Debug)]
pub struct Content {
    /// The agent's own transcript.
    items: Vec<Item>,
    /// Those of its subagents.
    lanes: BTreeMap<JobId, Vec<Item>>,
    /// Every item loaded, across the lanes, oldest first.
    order: Vec<ItemId>,
    index: HashMap<ItemId, (Option<JobId>, usize)>,
    more_before: bool,
    note: Option<NoteDoc>,
    comments: Vec<Comment>,
    turns: Vec<Turn>,
    review: Option<ReviewState>,
    changes: Option<Changes>,
    /// Path to the hash it was marked at.
    viewed: BTreeMap<String, String>,
    /// Whole files asked for, by path, as they are at `changes.end`. Not part
    /// of the state the log describes, so not compared.
    files: BTreeMap<String, Arc<Vec<String>>>,
    /// A terminal's screen and, once asked for, the lines above it. Like
    /// `files`, not described by the log.
    grid: Option<Grid>,
    scrollback: Option<Arc<Vec<Line>>>,
    version: u64,
}

/// Never the same twice, so that not even content that was dropped and loaded
/// again passes for what it was.
fn next_version() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Adds to an agent's history, and drops what is too old to show.
fn remember(history: &mut Vec<Stint>, at: Timestamp, phase: Phase) {
    /// For an agent that asks all the time.
    const MOST: usize = 120;
    if history.last().is_none_or(|last| last.phase != phase) {
        history.push(Stint { from: at, phase });
    }
    // The one under way an hour ago started before that.
    let recent = history.partition_point(|s| s.from.0 <= at.0 - HISTORY);
    let extra = history.len().saturating_sub(MOST);
    history.drain(..recent.saturating_sub(1).max(extra));
}

impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        // `index` follows from the items.
        self.items == other.items
            && self.lanes == other.lanes
            && self.order == other.order
            && self.more_before == other.more_before
            && self.note == other.note
            && self.comments == other.comments
            && self.turns == other.turns
            && self.review == other.review
            && self.changes == other.changes
            && self.viewed == other.viewed
    }
}

impl Content {
    /// Differs whenever anything but the transcript or a terminal's screen
    /// does, for what is worked out from the rest to be kept.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The transcript of a subagent.
    pub fn job_items(&self, job: &JobId) -> &[Item] {
        self.lanes.get(job).map_or(&[], Vec::as_slice)
    }

    /// In the agent's own transcript or a subagent's.
    pub fn item(&self, id: &ItemId) -> Option<&Item> {
        let (lane, at) = self.index.get(id)?;
        match lane {
            None => self.items.get(*at),
            Some(job) => self.lanes.get(job)?.get(*at),
        }
    }

    /// The oldest item loaded in any lane; older ones are paged from here.
    pub fn oldest(&self) -> Option<&ItemId> {
        self.order.first()
    }

    /// Every item loaded before `id`, oldest first.
    pub fn before(&self, id: &ItemId) -> Vec<Item> {
        let at = self.order.iter().position(|i| i == id).unwrap_or(0);
        let older = self.order[..at].iter().filter_map(|i| self.item(i));
        older.cloned().collect()
    }

    /// Every item loaded, oldest first.
    fn all_items(&self) -> Vec<Item> {
        let all = self.order.iter().filter_map(|i| self.item(i));
        all.cloned().collect()
    }

    fn item_mut(&mut self, id: &ItemId) -> Option<&mut Item> {
        let (lane, at) = self.index.get(id)?;
        match lane {
            None => self.items.get_mut(*at),
            Some(job) => self.lanes.get_mut(job)?.get_mut(*at),
        }
    }

    pub fn more_before(&self) -> bool {
        self.more_before
    }

    pub fn note(&self) -> Option<&NoteDoc> {
        self.note.as_ref()
    }

    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    pub fn turns(&self) -> &[Turn] {
        &self.turns
    }

    pub fn review(&self) -> Option<&ReviewState> {
        self.review.as_ref()
    }

    /// What is up for review.
    pub fn changes(&self) -> Option<&Changes> {
        self.changes.as_ref()
    }

    /// The marks on files that were read: path to hash.
    pub fn viewed(&self) -> &BTreeMap<String, String> {
        &self.viewed
    }

    /// A whole changed file, if it has been asked for.
    pub fn file(&self, path: &str) -> Option<&Arc<Vec<String>>> {
        self.files.get(path)
    }

    /// A terminal's screen, once it has arrived.
    pub fn grid(&self) -> Option<&Grid> {
        self.grid.as_ref()
    }

    /// The lines above the screen, as they were when asked for.
    pub fn scrollback(&self) -> Option<&Arc<Vec<Line>>> {
        self.scrollback.as_ref()
    }

    /// Adds the item, or replaces the one with its id.
    fn put(&mut self, item: &Item) {
        if let Some(old) = self.item_mut(&item.id) {
            *old = item.clone();
            return;
        }
        let lane = match &item.job {
            None => &mut self.items,
            Some(job) => self.lanes.entry(job.clone()).or_default(),
        };
        self.index
            .insert(item.id.clone(), (item.job.clone(), lane.len()));
        lane.push(item.clone());
        self.order.push(item.id.clone());
    }

    /// Replaces the transcript with `items`, oldest first.
    fn replace(&mut self, items: &[Item]) {
        self.items.clear();
        self.lanes.clear();
        self.order.clear();
        self.index.clear();
        for item in items {
            self.put(item);
        }
    }

    fn comment(&mut self, id: &lim_proto::CommentId) -> Option<&mut Comment> {
        self.comments.iter_mut().find(|c| c.id == *id)
    }
}

/// A copy of the server's state. It changes only through [`Replica::apply`],
/// [`Replica::load`] and [`Replica::prepend`].
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Replica {
    seq: Seq,
    nodes: BTreeMap<NodeId, Node>,
    roots: Vec<NodeId>,
    children: BTreeMap<NodeId, Vec<NodeId>>,
    asks: Vec<Ask>,
    schedules: Vec<Schedule>,
    harnesses: Vec<HarnessRef>,
    start_options: StartOptions,
    content: BTreeMap<NodeId, Content>,
}

impl Replica {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_snapshot(snapshot: Snapshot) -> Self {
        let mut replica = Self {
            seq: snapshot.seq,
            asks: snapshot.asks,
            schedules: snapshot.schedules,
            harnesses: snapshot.harnesses,
            start_options: snapshot.start_options,
            ..Self::default()
        };
        for node in snapshot.nodes {
            replica.insert(node, None);
        }
        for detail in snapshot.details {
            replica.load(detail);
        }
        replica
    }

    /// The state now, with the content of `subscribed` nodes.
    pub fn snapshot<'a>(&self, subscribed: impl IntoIterator<Item = &'a NodeId>) -> Snapshot {
        Snapshot {
            seq: self.seq,
            nodes: self.walk().map(|(_, node)| node.clone()).collect(),
            asks: self.asks.clone(),
            schedules: self.schedules.clone(),
            harnesses: self.harnesses.clone(),
            start_options: self.start_options.clone(),
            details: subscribed
                .into_iter()
                .filter_map(|id| self.detail(id))
                .collect(),
        }
    }

    /// The content of a node, or `None` if it has none.
    pub fn detail(&self, id: &NodeId) -> Option<NodeDetail> {
        let c = self.content.get(id)?;
        Some(NodeDetail {
            node: id.clone(),
            items: c.items.clone(),
            more_before: c.more_before,
            note: c.note.clone(),
            comments: c.comments.clone(),
            turns: c.turns.clone(),
            review: c.review.clone(),
            changes: c.changes.clone(),
            viewed: c
                .viewed
                .iter()
                .map(|(path, hash)| Viewed {
                    path: path.clone(),
                    hash: hash.clone(),
                })
                .collect(),
        })
    }

    /// Takes in the content of a node that was just subscribed to.
    pub fn load(&mut self, detail: NodeDetail) {
        let mut content = Content {
            more_before: detail.more_before,
            note: detail.note,
            comments: detail.comments,
            turns: detail.turns,
            review: detail.review,
            changes: detail.changes,
            viewed: detail
                .viewed
                .into_iter()
                .map(|v| (v.path, v.hash))
                .collect(),
            version: next_version(),
            ..Content::default()
        };
        content.replace(&detail.items);
        self.content.insert(detail.node, content);
    }

    /// Takes in a page of older transcript items.
    pub fn prepend(&mut self, node: &NodeId, mut items: Vec<Item>, more_before: bool) {
        let content = self.content.entry(node.clone()).or_default();
        items.retain(|item| !content.index.contains_key(&item.id));
        let have = content.all_items();
        items.extend(have);
        content.replace(&items);
        content.more_before = more_before;
    }

    /// Takes in a whole changed file. Dropped if the changes have moved on.
    pub fn put_file(&mut self, node: &NodeId, path: String, end: &str, lines: Vec<String>) {
        if let Some(content) = self.content.get_mut(node)
            && content.changes.as_ref().is_some_and(|c| c.end == end)
        {
            content.files.insert(path, Arc::new(lines));
            content.version = next_version();
        }
    }

    /// Takes in a terminal's screen, for a node that is loaded.
    pub fn put_screen(&mut self, node: &NodeId, screen: Screen) {
        if let Some(content) = self.content.get_mut(node) {
            content.grid.get_or_insert_default().apply(screen);
        }
    }

    pub fn put_scrollback(&mut self, node: &NodeId, lines: Option<Vec<Line>>) {
        if let Some(content) = self.content.get_mut(node) {
            content.scrollback = lines.map(Arc::new);
        }
    }

    /// Forgets the content of a node that is no longer subscribed to.
    pub fn unload(&mut self, node: &NodeId) {
        self.content.remove(node);
    }

    /// Applies one event. A stored event that is already included is skipped,
    /// and an event about something unknown changes nothing.
    pub fn apply(&mut self, envelope: &Envelope) {
        if let Some(seq) = envelope.seq {
            if seq <= self.seq {
                return;
            }
            self.seq = seq;
        }
        match &envelope.event {
            Event::NodeAdded { node, index } => {
                if !self.nodes.contains_key(&node.id) {
                    self.insert(node.clone(), *index);
                }
            }
            Event::NodeRenamed { node, title } => {
                if let Some(n) = self.nodes.get_mut(node) {
                    n.title = title.clone();
                }
            }
            Event::NodeMoved {
                node,
                parent,
                index,
            } => {
                let cycle = parent
                    .as_ref()
                    .is_some_and(|p| !self.nodes.contains_key(p) || self.within(p, node));
                if cycle || !self.nodes.contains_key(node) {
                    return;
                }
                self.detach(node);
                if let Some(mut n) = self.nodes.remove(node) {
                    n.parent = parent.clone();
                    self.insert(n, *index);
                }
            }
            Event::NodeRemoved { node } => self.remove(node),
            Event::NodePinned { node, pinned } => {
                if let Some(n) = self.nodes.get_mut(node) {
                    n.pinned = *pinned;
                }
            }
            Event::NodeMarked { node, mark } => {
                if let Some(n) = self.nodes.get_mut(node) {
                    n.mark = mark.clone();
                }
            }
            Event::NodeArchived { node, archived } => {
                if let Some(n) = self.nodes.get_mut(node) {
                    n.archived = *archived;
                }
            }
            Event::WidgetUpdated { node, widget } => {
                if let Some(NodeKind::Widget(w)) = self.nodes.get_mut(node).map(|n| &mut n.kind) {
                    *w = widget.clone();
                }
            }
            Event::TerminalStatusChanged { node, status } => {
                if let Some(NodeKind::Terminal(t)) = self.nodes.get_mut(node).map(|n| &mut n.kind) {
                    t.status = *status;
                }
            }
            Event::AgentStatusChanged { node, status } => {
                if let Some(a) = self.agent_mut(node) {
                    let busy = matches!(a.status, AgentStatus::Running | AgentStatus::Waiting);
                    // One that never got going is news as well.
                    let ended = match status {
                        AgentStatus::Idle => busy,
                        AgentStatus::Failed { .. } => busy || a.status == AgentStatus::Starting,
                        _ => false,
                    };
                    if ended {
                        a.seen_turns.get_or_insert(a.turns_ended);
                        a.turns_ended += 1;
                    }
                    a.status = status.clone();
                    if !matches!(status, AgentStatus::Running | AgentStatus::Waiting) {
                        a.step = None;
                    }
                    remember(&mut a.history, envelope.at, status.phase());
                }
            }
            Event::AgentSeen { node, turns } => {
                if let Some(a) = self.agent_mut(node) {
                    let seen = (*turns).min(a.turns_ended);
                    a.seen_turns = a.seen_turns.map(|before| before.max(seen));
                }
            }
            Event::AgentStepped { node, step } => {
                if let Some(a) = self.agent_mut(node)
                    && matches!(a.status, AgentStatus::Running | AgentStatus::Waiting)
                {
                    a.step = Some(step.clone());
                }
            }
            Event::AgentConfigured {
                node,
                capabilities,
                model,
                mode,
                effort,
            } => {
                if let Some(a) = self.agent_mut(node) {
                    a.capabilities = capabilities.clone();
                    a.model = model.clone();
                    a.mode = mode.clone();
                    a.effort = effort.clone();
                }
            }
            Event::UsageUpdated { node, usage } => {
                if let Some(a) = self.agent_mut(node) {
                    a.usage = usage.clone();
                }
            }
            Event::JobChanged { node, job } => {
                if let Some(a) = self.agent_mut(node) {
                    put_job(&mut a.jobs, job);
                }
            }
            Event::AskOpened { ask } => match self.asks.iter_mut().find(|a| a.id == ask.id) {
                Some(open) => *open = ask.clone(),
                None => self.asks.push(ask.clone()),
            },
            Event::AskResolved { ask, .. } => self.asks.retain(|a| a.id != *ask),
            Event::ScheduleSaved { schedule } => {
                match self.schedules.iter_mut().find(|s| s.id == schedule.id) {
                    Some(old) => *old = schedule.clone(),
                    None => self.schedules.push(schedule.clone()),
                }
            }
            Event::ScheduleRemoved { schedule } => self.schedules.retain(|s| s.id != *schedule),
            Event::ItemAdded { node, item } | Event::ItemUpdated { node, item } => {
                self.transcript_mut(node).put(item);
            }
            Event::TextAppended { node, item, text } => {
                if let Some(item) = self.transcript_mut(node).item_mut(item) {
                    match &mut item.body {
                        ItemBody::Message { text: t, .. } | ItemBody::Thought { text: t } => {
                            t.push_str(text)
                        }
                        ItemBody::Tool(_) => {}
                    }
                }
            }
            Event::NoteRevised { node, note, .. } => {
                self.content_mut(node).note = Some(note.clone());
            }
            Event::CommentAdded { comment } => {
                let content = self.content_mut(&comment.node);
                match content.comment(&comment.id) {
                    Some(old) => *old = comment.clone(),
                    None => content.comments.push(comment.clone()),
                }
            }
            Event::CommentReplied {
                node,
                comment,
                reply,
            } => {
                if let Some(c) = self.content_mut(node).comment(comment) {
                    c.replies.push(reply.clone());
                }
            }
            Event::CommentResolved { node, comment, by } => {
                if let Some(c) = self.content_mut(node).comment(comment) {
                    c.resolved = true;
                    c.resolved_by = Some(by.clone());
                }
            }
            Event::CommentReopened { node, comment } => {
                if let Some(c) = self.content_mut(node).comment(comment) {
                    c.resolved = false;
                    c.resolved_by = None;
                }
            }
            Event::TurnStarted { node, turn } => {
                let turns = &mut self.content_mut(node).turns;
                match turns.iter_mut().find(|t| t.id == turn.id) {
                    Some(old) => *old = turn.clone(),
                    None => turns.push(turn.clone()),
                }
            }
            Event::TurnFinished {
                node,
                turn,
                summary,
                files,
            } => {
                let turns = &mut self.content_mut(node).turns;
                if let Some(t) = turns.iter_mut().find(|t| t.id == *turn) {
                    t.summary = summary.clone();
                    t.files = files.clone();
                    t.ended_at = Some(envelope.at);
                }
            }
            Event::ReviewChanged { node, progress } => {
                // A new diff has not been decided on.
                let verdict = match progress {
                    ReviewProgress::Generating => None,
                    _ => self.review(node).and_then(|r| r.verdict),
                };
                self.content_mut(node).review = Some(ReviewState {
                    progress: progress.clone(),
                    verdict,
                });
            }
            Event::ReviewDecided { node, verdict } => {
                if let Some(r) = self.content_mut(node).review.as_mut() {
                    r.verdict = Some(*verdict);
                }
            }
            Event::ChangesChanged { node, changes } => {
                let content = self.content_mut(node);
                // A new snapshot has not been decided on.
                if content
                    .changes
                    .as_ref()
                    .is_some_and(|c| c.end != changes.end)
                    && let Some(review) = content.review.as_mut()
                {
                    review.verdict = None;
                }
                content.files.clear();
                content.changes = Some(changes.clone());
            }
            Event::FileViewed { node, path, hash } => {
                let viewed = &mut self.content_mut(node).viewed;
                match hash {
                    Some(hash) => viewed.insert(path.clone(), hash.clone()),
                    None => viewed.remove(path),
                };
            }
            Event::CommentDelivered { node, comment } => {
                if let Some(c) = self.content_mut(node).comment(comment) {
                    c.sent = true;
                    c.delivery = Delivery::Delivered;
                }
            }
            Event::CommentQueued { node, comment, to } => {
                if let Some(c) = self.content_mut(node).comment(comment) {
                    c.to = Some(to.clone());
                    c.sent = true;
                    c.delivery = Delivery::Queued;
                }
            }
            Event::CommentReturned { node, comment } => {
                if let Some(c) = self.content_mut(node).comment(comment) {
                    c.sent = false;
                    c.delivery = Delivery::Draft;
                }
            }
            Event::StartOptionsChanged { options } => self.start_options = options.clone(),
            Event::Unknown => {}
        }
    }

    /// The last stored event applied.
    pub fn seq(&self) -> Seq {
        self.seq
    }

    pub fn node(&self, id: &NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    /// Ordered children of `parent`, or the roots.
    pub fn children(&self, parent: Option<&NodeId>) -> &[NodeId] {
        match parent {
            None => &self.roots,
            Some(id) => self.children.get(id).map_or(&[], Vec::as_slice),
        }
    }

    /// Every node with its depth, in the order the tree shows them.
    pub fn walk(&self) -> impl Iterator<Item = (usize, &Node)> {
        let mut stack: Vec<(usize, &NodeId)> = self.roots.iter().rev().map(|id| (0, id)).collect();
        std::iter::from_fn(move || {
            let (depth, id) = stack.pop()?;
            let kids = self.children(Some(id));
            stack.extend(kids.iter().rev().map(|kid| (depth + 1, kid)));
            Some((depth, &self.nodes[id]))
        })
    }

    /// [`Replica::walk`] without what is archived.
    pub fn live(&self) -> impl Iterator<Item = (usize, &Node)> {
        let mut skip = usize::MAX;
        self.walk().filter(move |(depth, node)| {
            if *depth > skip {
                return false;
            }
            skip = if node.archived { *depth } else { usize::MAX };
            !node.archived
        })
    }

    /// Whether `id` or anything above it is snoozed.
    pub fn is_snoozed(&self, id: &NodeId) -> bool {
        self.path(id).iter().any(|n| n.mark.snoozed.is_some())
    }

    /// Whether `id` or anything above it is archived.
    pub fn is_archived(&self, id: &NodeId) -> bool {
        self.path(id).iter().any(|n| n.archived)
    }

    /// Who a new comment on `node` is for unless another is picked: whoever the
    /// newest one there was for, nobody included; then the agent that made the
    /// node; then the first agent under it, else the one it is in, else the
    /// first beside it. Its comments must be loaded for the first to count.
    pub fn default_recipient(&self, node: &NodeId) -> Option<NodeId> {
        let is_agent = |id: &NodeId| self.node(id).is_some_and(|n| n.agent().is_some());
        let reachable = |id: &&NodeId| is_agent(id) && !self.is_archived(id);
        if let Some(newest) = self.content(node).and_then(|c| c.comments().last()) {
            match &newest.to {
                None => return None,
                Some(to) if reachable(&to) => return Some(to.clone()),
                Some(_) => {}
            }
        }
        let found = self.node(node)?;
        let first = |parent| self.children(parent).iter().find(reachable);
        let parent = found.parent.as_ref();
        found
            .author
            .as_ref()
            .filter(reachable)
            .or_else(|| first(Some(node)))
            .or_else(|| parent.filter(reachable))
            .or_else(|| first(parent))
            .cloned()
    }

    /// From the root down to `id`.
    pub fn path(&self, id: &NodeId) -> Vec<&Node> {
        let mut path = Vec::new();
        let mut at = self.nodes.get(id);
        while let Some(node) = at {
            path.push(node);
            at = node.parent.as_ref().and_then(|p| self.nodes.get(p));
        }
        path.reverse();
        path
    }

    /// Open asks, oldest first.
    pub fn asks(&self) -> &[Ask] {
        &self.asks
    }

    /// The oldest open ask of an agent.
    pub fn ask_of(&self, node: &NodeId) -> Option<&Ask> {
        self.asks.iter().find(|a| a.agent == *node)
    }

    /// The colour of every top-level item: its mark, else the next in turn by
    /// age, so that moving rows around changes nobody's colour. Archived ones
    /// keep their turn. `None` is slate.
    pub fn tints(&self) -> HashMap<NodeId, Option<MarkColor>> {
        // Red is left to those who ask for it, as it also means failed.
        const TURNS: [Option<MarkColor>; 5] = [
            Some(MarkColor::Green),
            Some(MarkColor::Purple),
            Some(MarkColor::Teal),
            Some(MarkColor::Pink),
            None,
        ];
        let mut roots: Vec<_> = self.roots.iter().filter_map(|id| self.node(id)).collect();
        roots.sort_by_key(|n| (n.created_at.0, &n.id));
        roots
            .into_iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), n.mark.color.or(TURNS[i % TURNS.len()])))
            .collect()
    }

    pub fn schedules(&self) -> &[Schedule] {
        &self.schedules
    }

    /// What agents can be started with, the server's default first. As of the
    /// last snapshot.
    pub fn harnesses(&self) -> &[HarnessRef] {
        &self.harnesses
    }

    /// What a "start agent" form offers.
    pub fn start_options(&self) -> &StartOptions {
        &self.start_options
    }

    pub fn content(&self, node: &NodeId) -> Option<&Content> {
        self.content.get(node)
    }

    pub fn items(&self, node: &NodeId) -> &[Item] {
        self.content(node).map_or(&[], Content::items)
    }

    pub fn job_items(&self, node: &NodeId, job: &JobId) -> &[Item] {
        self.content(node).map_or(&[], |c| c.job_items(job))
    }

    /// An agent's subagents and background commands, oldest first.
    pub fn jobs(&self, node: &NodeId) -> &[Job] {
        let agent = self.node(node).and_then(Node::agent);
        agent.map_or(&[], |a| a.jobs.as_slice())
    }

    pub fn note(&self, node: &NodeId) -> Option<&NoteDoc> {
        self.content(node)?.note()
    }

    pub fn review(&self, node: &NodeId) -> Option<&ReviewState> {
        self.content(node)?.review()
    }

    /// Agents that are starting or running.
    pub fn running(&self) -> usize {
        self.nodes
            .values()
            .filter_map(Node::agent)
            .filter(|a| matches!(a.status, AgentStatus::Starting | AgentStatus::Running))
            .count()
    }

    /// To change the items of, which [`Content::version`] leaves out.
    fn transcript_mut(&mut self, node: &NodeId) -> &mut Content {
        self.content.entry(node.clone()).or_default()
    }

    /// To change anything else of.
    fn content_mut(&mut self, node: &NodeId) -> &mut Content {
        let content = self.transcript_mut(node);
        content.version = next_version();
        content
    }

    fn agent_mut(&mut self, node: &NodeId) -> Option<&mut lim_proto::AgentInfo> {
        match &mut self.nodes.get_mut(node)?.kind {
            NodeKind::Agent(info) => Some(info),
            _ => None,
        }
    }

    /// Whether `id` is `root` or below it.
    fn within(&self, id: &NodeId, root: &NodeId) -> bool {
        self.path(id).iter().any(|n| n.id == *root)
    }

    /// Ignores a node whose parent is unknown.
    fn insert(&mut self, node: Node, index: Option<usize>) {
        let siblings = match &node.parent {
            None => &mut self.roots,
            Some(p) if self.nodes.contains_key(p) => self.children.entry(p.clone()).or_default(),
            Some(_) => return,
        };
        let at = index.map_or(siblings.len(), |i| i.min(siblings.len()));
        siblings.insert(at, node.id.clone());
        self.nodes.insert(node.id.clone(), node);
    }

    /// Takes `id` out of its siblings.
    fn detach(&mut self, id: &NodeId) {
        match self.nodes.get(id).and_then(|n| n.parent.clone()) {
            None => self.roots.retain(|r| r != id),
            Some(parent) => {
                if let Some(kids) = self.children.get_mut(&parent) {
                    kids.retain(|k| k != id);
                    if kids.is_empty() {
                        self.children.remove(&parent);
                    }
                }
            }
        }
    }

    fn remove(&mut self, id: &NodeId) {
        if !self.nodes.contains_key(id) {
            return;
        }
        self.detach(id);
        let mut gone = vec![id.clone()];
        while let Some(id) = gone.pop() {
            gone.extend(self.children.remove(&id).unwrap_or_default());
            self.nodes.remove(&id);
            self.content.remove(&id);
            self.asks.retain(|a| a.agent != id);
        }
    }
}
