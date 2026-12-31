//! Who a comment goes to, and what is being typed about one.

use lim_core::Replica;
use lim_proto::{AgentStatus, Command, NodeId};

use super::{Effect, ViewState, Writing, create, send};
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
        anchor: lim_proto::Anchor,
        text: String,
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
        }
    }
}

impl ViewState {
    pub fn shown_picker(&self) -> Option<&Picker> {
        match &self.writing {
            Some(Writing::Block { to, .. }) => Some(to),
            _ => None,
        }
    }

    /// The picker of the box being typed in.
    pub fn picker(&mut self) -> Option<&mut Picker> {
        match &mut self.writing {
            Some(Writing::Block { to, .. }) => Some(to),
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
                    Hand::Comment { node, anchor, text } => Command::AddComment {
                        node,
                        anchor,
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
            Hand::Comment { node, .. } => node.clone(),
        };
        let flow = AgentFlow {
            parent: Some(parent),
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
        }
    }
}
