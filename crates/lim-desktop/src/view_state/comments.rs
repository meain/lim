//! Who a comment goes to, and what is being typed about one.

use lim_core::Replica;
use lim_proto::{AgentStatus, Anchor, Command, Comment, CommentId, NodeId, NodeKind, ThreadState};

use super::{Col, Effect, ViewState, Writing, create, send};
use crate::keys::Ctx;
use crate::margin::Margin;
use crate::overlay::AgentFlow;

/// Who a comment is for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Recipient {
    Agent(NodeId),
    /// An agent still to be started.
    New,
    /// It is only saved.
    Nobody,
}

/// The recipient of one box, and whether the list of them is shown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Picker {
    pub to: Recipient,
    pub open: bool,
}

impl Picker {
    pub fn new(to: Option<NodeId>) -> Self {
        Self {
            to: to.map_or(Recipient::Nobody, Recipient::Agent),
            open: false,
        }
    }

    /// Opens the list and moves to the next of `choices`.
    pub fn step(&mut self, choices: &[Choice], down: bool) {
        self.open = true;
        let n = choices.len();
        let at = choices.iter().position(|c| c.to == self.to);
        let next = match at {
            Some(i) => (i + if down { 1 } else { n - 1 }) % n,
            None => 0,
        };
        if let Some(choice) = choices.get(next) {
            self.to = choice.to.clone();
        }
    }
}

/// A line of the list of recipients.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Choice {
    pub to: Recipient,
    pub label: String,
    pub detail: &'static str,
}

/// The agents near `node`, nearest first: who wrote it, who is under it, the
/// one it is in, and those beside it.
pub fn nearby(replica: &Replica, node: &NodeId) -> Vec<NodeId> {
    let Some(found) = replica.node(node) else {
        return Vec::new();
    };
    let parent = found.parent.as_ref();
    let beside = parent.map_or(&[][..], |p| replica.children(Some(p)));
    let all = found
        .author
        .iter()
        .chain(replica.children(Some(node)))
        .chain(parent)
        .chain(beside);
    let mut agents = Vec::new();
    for id in all {
        let agent = replica.node(id).is_some_and(|n| n.agent().is_some());
        if agent && !replica.is_archived(id) && !agents.contains(id) {
            agents.push(id.clone());
        }
    }
    agents
}

/// Who a comment on `node` can be for. `first` heads the list, and `nobody`
/// is whether it can be saved for later.
pub fn choices(
    replica: &Replica,
    node: &NodeId,
    first: Option<&NodeId>,
    nobody: bool,
) -> Vec<Choice> {
    let mut agents: Vec<NodeId> = first.cloned().into_iter().collect();
    let others = replica
        .live()
        .filter(|(_, n)| n.agent().is_some() && !replica.is_snoozed(&n.id))
        .map(|(_, n)| n.id.clone());
    for id in nearby(replica, node).into_iter().chain(others) {
        if !agents.contains(&id) {
            agents.push(id);
        }
    }
    let author = replica.node(node).and_then(|n| n.author.as_ref());
    let mut all: Vec<Choice> = agents
        .iter()
        .filter_map(|id| {
            let found = replica.node(id)?;
            let status = &found.agent()?.status;
            Some(Choice {
                to: Recipient::Agent(id.clone()),
                label: found.title.clone(),
                detail: match status {
                    _ if author == Some(id) => "wrote this note",
                    AgentStatus::Starting => "starting",
                    AgentStatus::Running => "running",
                    AgentStatus::Waiting => "needs you",
                    AgentStatus::Failed { .. } => "failed",
                    _ => "idle",
                },
            })
        })
        .collect();
    all.push(Choice {
        to: Recipient::New,
        label: "New agent\u{2026}".into(),
        detail: "",
    });
    if nobody {
        all.push(Choice {
            to: Recipient::Nobody,
            label: "Nobody yet".into(),
            detail: "save it",
        });
    }
    all
}

/// The name shown for a recipient.
pub fn name_of(replica: &Replica, to: &Recipient) -> String {
    match to {
        Recipient::Agent(id) => ViewState::title_of(replica, Some(id)),
        Recipient::New => "New agent".into(),
        Recipient::Nobody => "Nobody yet".into(),
    }
}

/// What waits for an agent that is being started for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Hand {
    Comment {
        node: NodeId,
        anchor: Anchor,
        text: String,
    },
    Reply {
        node: NodeId,
        comment: CommentId,
        text: String,
    },
    /// A note on the output of a terminal, sent as an ordinary message.
    Output {
        node: NodeId,
        title: String,
        quote: String,
        text: String,
    },
    /// Drafts to be sent.
    Send {
        node: NodeId,
        comments: Vec<CommentId>,
    },
}

impl Hand {
    /// What gives it to the agent `to`.
    pub fn command(self, to: NodeId) -> Command {
        match self {
            Self::Comment { node, anchor, text } => Command::AddComment {
                node,
                anchor,
                text,
                to: Some(to),
            },
            Self::Reply {
                node,
                comment,
                text,
            } => Command::ReplyComment {
                node,
                comment,
                text,
                to: Some(to),
            },
            Self::Send { node, comments } => Command::SendComments { node, comments, to },
            Self::Output {
                title, quote, text, ..
            } => Command::Prompt {
                node: to,
                text: with_output(&title, &quote, &text),
            },
        }
    }
}

/// The most of a terminal's output sent with a note, in characters.
const MOST_OUTPUT: usize = 16_000;

/// A note about lines of a terminal, as the agent is given it.
fn with_output(title: &str, quote: &str, text: &str) -> String {
    // The end is what is kept: that is where a command says how it went.
    let over = quote.chars().count().saturating_sub(MOST_OUTPUT);
    let cut: String = quote.chars().skip(over).collect();
    let more = if over > 0 { "[...]\n" } else { "" };
    let mut fence = "```".to_string();
    while cut.contains(&fence) {
        fence.push('`');
    }
    format!("From the terminal \"{title}\":\n{fence}\n{more}{cut}\n{fence}\n\n{text}")
}

/// The threads on a page, in the order they are listed: the open ones, then
/// the resolved ones if they are `shown`.
pub fn page_threads<'a>(replica: &'a Replica, node: &NodeId, shown: bool) -> Vec<&'a Comment> {
    let all = replica.content(node).map_or(&[][..], |c| c.comments());
    let page = |c: &&Comment| matches!(c.anchor, Anchor::Page { .. });
    let open = all.iter().filter(page).filter(|c| !c.resolved);
    let resolved = all.iter().filter(page).filter(|c| shown && c.resolved);
    open.chain(resolved).collect()
}

/// Whether a page takes comments: a published one, not one read from a file.
pub fn takes_comments(replica: &Replica, node: &NodeId) -> bool {
    let kind = replica.node(node).map(|n| &n.kind);
    matches!(kind, Some(NodeKind::Artifact { .. }))
}

/// The comments of a note that are still to be sent.
pub fn drafts<'a>(replica: &'a Replica, node: &NodeId) -> Vec<&'a Comment> {
    let all = replica.content(node).map_or(&[][..], |c| c.comments());
    all.iter()
        .filter(|c| matches!(c.anchor, Anchor::Text { .. } | Anchor::Page { .. }))
        .filter(|c| c.state() == ThreadState::Draft)
        .collect()
}

/// Who the drafts of a note go to unless another is picked: whoever one of them
/// was last meant for, then as for a new comment, then an agent nearby.
fn drafts_to(replica: &Replica, node: &NodeId) -> Option<NodeId> {
    let there = |to: &NodeId| replica.node(to).is_some() && !replica.is_archived(to);
    let drafts = drafts(replica, node);
    let mut meant = drafts.iter().rev().filter_map(|c| c.to.as_ref());
    meant
        .find(|to| there(to))
        .cloned()
        .or_else(|| replica.default_recipient(node))
        .or_else(|| nearby(replica, node).into_iter().next())
}

fn thread<'a>(replica: &'a Replica, node: &NodeId, id: &CommentId) -> Option<&'a Comment> {
    let comments = replica.content(node)?.comments();
    comments.iter().find(|c| c.id == *id)
}

impl ViewState {
    pub fn shown_picker(&self) -> Option<&Picker> {
        match &self.writing {
            Some(
                Writing::Block { to, .. } | Writing::Reply { to, .. } | Writing::Output { to, .. },
            ) => Some(to),
            _ => None,
        }
    }

    /// The picker of the box being typed in.
    pub fn picker(&mut self) -> Option<&mut Picker> {
        match &mut self.writing {
            Some(
                Writing::Block { to, .. } | Writing::Reply { to, .. } | Writing::Output { to, .. },
            ) => Some(to),
            _ => None,
        }
    }

    /// What the picker being typed beside offers.
    pub fn box_choices(&self, replica: &Replica) -> Vec<Choice> {
        match &self.writing {
            Some(Writing::Block { node, .. }) => {
                let first = replica.default_recipient(node);
                choices(replica, node, first.as_ref(), true)
            }
            Some(Writing::Reply { node, comment, .. }) => {
                let with = thread(replica, node, comment).and_then(|c| c.to.clone());
                // A thread with an agent cannot be taken from it for nobody.
                let first = with.clone().or_else(|| replica.default_recipient(node));
                choices(replica, node, first.as_ref(), with.is_none())
            }
            Some(Writing::Output { node, .. }) => {
                let first = replica.default_recipient(node);
                choices(replica, node, first.as_ref(), false)
            }
            _ => Vec::new(),
        }
    }

    /// Sends `text`, typed about `node`, the way the box says.
    pub fn say(&mut self, hand: Hand, to: Recipient, replica: &Replica) -> Vec<Effect> {
        match to {
            Recipient::New => self.start_for(hand, replica),
            Recipient::Agent(agent) => {
                let said = format!("Sent to {}", Self::title_of(replica, Some(&agent)));
                vec![send(hand.command(agent)), Effect::Toast(said)]
            }
            Recipient::Nobody => {
                let command = match hand {
                    // Drafts are saved as they are.
                    // Neither can be saved for nobody.
                    Hand::Send { .. } | Hand::Output { .. } => return Vec::new(),
                    Hand::Comment { node, anchor, text } => Command::AddComment {
                        node,
                        anchor,
                        text,
                        to: None,
                    },
                    Hand::Reply {
                        node,
                        comment,
                        text,
                    } => Command::ReplyComment {
                        node,
                        comment,
                        text,
                        to: None,
                    },
                };
                vec![send(command), Effect::Toast("Saved as a draft".into())]
            }
        }
    }

    /// Asks what agent to start, which is then given `hand`.
    fn start_for(&mut self, hand: Hand, replica: &Replica) -> Vec<Effect> {
        let parent = match &hand {
            Hand::Comment { node, .. } | Hand::Reply { node, .. } | Hand::Send { node, .. } => {
                Some(node.clone())
            }
            // An agent goes beside a terminal, not in it.
            Hand::Output { node, .. } => replica.node(node).and_then(|n| n.parent.clone()),
        };
        let flow = AgentFlow {
            parent,
            hand: Some(Box::new(hand)),
            ..AgentFlow::default()
        };
        self.start_flow(flow, replica)
    }

    /// The agent of `flow` is started, and given what it was started for.
    pub(super) fn start_with(flow: AgentFlow, command: Command) -> Vec<Effect> {
        match flow.hand {
            Some(hand) => vec![Effect::Start {
                command: Box::new(command),
                then: hand,
            }],
            None => vec![create(command)],
        }
    }

    /// Puts back what was typed for an agent that was then not started.
    pub fn take_back(&mut self, hand: Hand) -> Vec<Effect> {
        match hand {
            Hand::Comment { node, anchor, text } => {
                self.writing = Some(Writing::Block {
                    node,
                    anchor,
                    to: Picker {
                        to: Recipient::New,
                        open: false,
                    },
                });
                vec![Effect::RestoreComment(text)]
            }
            Hand::Reply {
                node,
                comment,
                text,
            } => {
                self.writing = Some(Writing::Reply {
                    node,
                    comment,
                    to: Picker {
                        to: Recipient::New,
                        open: false,
                    },
                });
                vec![Effect::RestoreComment(text)]
            }
            Hand::Output {
                node, quote, text, ..
            } => {
                self.writing = Some(Writing::Output {
                    node,
                    quote,
                    to: Picker {
                        to: Recipient::New,
                        open: false,
                    },
                });
                vec![Effect::RestoreComment(text)]
            }
            // They are drafts still.
            Hand::Send { .. } => Vec::new(),
        }
    }

    /// The recipient of the drafts of a note. `Nobody` is that none is picked.
    pub fn bar_picker(&self, replica: &Replica, node: &NodeId) -> Picker {
        match &self.bar {
            Some((of, picker)) if of == node => picker.clone(),
            _ => Picker::new(drafts_to(replica, node)),
        }
    }

    pub fn bar_choices(&self, replica: &Replica, node: &NodeId) -> Vec<Choice> {
        choices(replica, node, drafts_to(replica, node).as_ref(), false)
    }

    /// The note whose list of recipients for drafts has the keyboard.
    pub fn bar_open(&self) -> Option<&NodeId> {
        let (node, picker) = self.bar.as_ref()?;
        let here = self.active().is_some_and(|col| col.node == *node);
        (picker.open && here).then_some(node)
    }

    /// Lists who the drafts of a note can go to.
    pub(super) fn ask_about_drafts(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(node) = self.active().map(|col| col.node.clone()) else {
            return Vec::new();
        };
        if drafts(replica, &node).is_empty() {
            return Self::toast("No drafts here");
        }
        let mut picker = self.bar_picker(replica, &node);
        if picker.to == Recipient::Nobody {
            picker.step(&self.bar_choices(replica, &node), true);
        }
        picker.open = true;
        self.bar = Some((node, picker));
        Vec::new()
    }

    /// Sends all the drafts of a note in one prompt.
    pub fn send_drafts(&mut self, replica: &Replica, node: NodeId) -> Vec<Effect> {
        let to = self.bar_picker(replica, &node).to;
        let comments: Vec<CommentId> = drafts(replica, &node)
            .iter()
            .map(|c| c.id.clone())
            .collect();
        if comments.is_empty() {
            return Self::toast("No drafts here");
        }
        if to == Recipient::Nobody {
            let picker = Picker { to, open: true };
            self.bar = Some((node, picker));
            return Vec::new();
        }
        self.bar = None;
        self.say(Hand::Send { node, comments }, to, replica)
    }

    /// Opens the reply box of a thread.
    pub fn reply_under(&mut self, replica: &Replica, node: NodeId, id: CommentId) -> Vec<Effect> {
        let Some(found) = thread(replica, &node, &id) else {
            return Self::toast("No comment here");
        };
        if found.resolved {
            return Self::toast("Reopen it first");
        }
        let there = |to: &NodeId| replica.node(to).is_some() && !replica.is_archived(to);
        let to = match &found.to {
            Some(to) if !there(to) => replica.default_recipient(&node),
            to => to.clone(),
        };
        self.thread = Some(id.clone());
        self.writing = Some(Writing::Reply {
            node,
            comment: id,
            to: Picker::new(to),
        });
        vec![Effect::FocusComment]
    }

    /// Opens the box for a comment on what is selected in a page.
    pub(super) fn start_page_comment(&mut self, replica: &Replica, col: &Col) -> Vec<Effect> {
        if !takes_comments(replica, &col.node) {
            return Self::toast("Comments go on published pages, not on files");
        }
        if self.state(col).source {
            return Self::toast("Show the page to comment on it");
        }
        let selected = self.page_selection.as_ref();
        let Some(selected) = selected.filter(|s| s.node == col.node) else {
            return Self::toast("Select some words on the page first");
        };
        let Some(note) = replica.note(&col.node) else {
            return Self::toast("Still loading");
        };
        let anchor = Anchor::Page {
            revision: note.revision,
            quote: selected.quote.clone(),
            prefix: selected.prefix.clone(),
            suffix: selected.suffix.clone(),
        };
        let to = Picker::new(replica.default_recipient(&col.node));
        self.writing = Some(Writing::Block {
            node: col.node.clone(),
            anchor,
            to,
        });
        vec![Effect::FocusComment]
    }

    /// Opens the box for a note on `quote`, selected in a terminal.
    pub fn quote_output(&mut self, replica: &Replica, node: NodeId, quote: String) -> Vec<Effect> {
        let near = || nearby(replica, &node).into_iter().next();
        let to = replica.default_recipient(&node).or_else(near);
        let to = Picker {
            to: to.map_or(Recipient::New, Recipient::Agent),
            open: false,
        };
        self.writing = Some(Writing::Output { node, quote, to });
        vec![Effect::FocusComment]
    }

    /// Marks a node an agent has started a thread on, unless it is being
    /// looked at.
    pub fn commented(&mut self, node: NodeId) {
        if self.active().is_none_or(|col| col.node != node) {
            self.unseen.insert(node);
        }
    }

    /// Moves to the next thread of the note in the focused column.
    pub(super) fn step_thread(&mut self, replica: &Replica, down: bool) {
        let Some(col) = self.active().cloned() else {
            return;
        };
        if self.ctx(replica) == Ctx::Page {
            let resolved = self.state(&col).resolved;
            let all = page_threads(replica, &col.node, resolved);
            let at = all.iter().position(|c| Some(&c.id) == self.thread.as_ref());
            let next = match at {
                Some(i) if down => i + 1,
                Some(i) => i.saturating_sub(1),
                // The first one is the picked one until another is.
                None if down => 1.min(all.len().saturating_sub(1)),
                None => 0,
            };
            if let Some(found) = all.get(next) {
                self.thread = Some(found.id.clone());
            }
            return;
        }
        let Some(margin) = Margin::new(replica, &col.node) else {
            return;
        };
        let st = self.state(&col);
        let all: Vec<(usize, CommentId)> = (0..margin.stops(st.resolved))
            .flat_map(|stop| {
                let here = margin.comments(stop);
                here.into_iter().map(move |c| (stop, c.id.clone()))
            })
            .collect();
        let cursor = st.cursor;
        let at = self.comment_at_cursor(replica).map(|c| c.id.clone());
        let at = all.iter().position(|(_, id)| Some(id) == at.as_ref());
        let next = match at {
            Some(i) if down => all.get(i + 1),
            Some(i) => i.checked_sub(1).and_then(|i| all.get(i)),
            None if down => all.iter().find(|(stop, _)| *stop > cursor),
            None => all.iter().rev().find(|(stop, _)| *stop < cursor),
        };
        if let Some((stop, id)) = next {
            self.thread = Some(id.clone());
            self.state_mut(&col).cursor = *stop;
        }
    }
}
