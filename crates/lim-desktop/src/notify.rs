//! What is worth telling the user while they look elsewhere: a new ask, a
//! finished turn or a failure. And what the menu bar shows.

use std::collections::{HashMap, HashSet};

use lim_core::Replica;
use lim_proto::{AgentStatus, Ask, AskId, AskKind, LineKind, NodeId, Turn};
use lim_tray::{Entry, Status};

#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub agent: NodeId,
    pub title: String,
    pub body: String,
    /// The ask's answers, when they can be given from the notification.
    pub actions: Vec<(String, String)>,
}

/// Text for a single line that does not render markdown.
pub fn plain(text: &str) -> String {
    let lines: Vec<_> = text
        .lines()
        .map(|l| l.trim_start_matches('#').trim())
        .filter(|l| !l.is_empty())
        .collect();
    lines.join(" ").replace("**", "").replace('`', "")
}

/// "2 files changed, +10 -3", or nothing when no file changed.
pub fn change_summary(turns: &[Turn]) -> Option<String> {
    let files = turns.iter().flat_map(|t| &t.files);
    let paths: HashSet<_> = files.clone().map(|f| &f.path).collect();
    let count = |kind| {
        let lines = files.clone().flat_map(|f| &f.hunks).flat_map(|h| &h.lines);
        lines.filter(|l| l.kind == kind).count()
    };
    let noun = if paths.len() == 1 { "file" } else { "files" };
    (!paths.is_empty()).then(|| {
        let (added, removed) = (count(LineKind::Add), count(LineKind::Remove));
        format!("{} {noun} changed, +{added} -{removed}", paths.len())
    })
}

/// What was there at the last look.
#[derive(Default)]
pub struct Watch {
    asks: HashSet<AskId>,
    statuses: HashMap<NodeId, AgentStatus>,
    primed: bool,
}

impl Watch {
    /// Forget everything, such as after a reconnect replaced the replica.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// What has happened since the last call. The first says nothing.
    pub fn changes(&mut self, replica: &Replica) -> Vec<Note> {
        let mut notes = Vec::new();
        let title = |id: &NodeId| {
            replica
                .node(id)
                .map_or_else(|| "Agent".to_owned(), |n| n.title.clone())
        };
        for ask in replica.asks() {
            if !self.asks.contains(&ask.id) {
                notes.push(note_of(ask, title(&ask.agent)));
            }
        }
        self.asks = replica.asks().iter().map(|a| a.id.clone()).collect();
        for (_, node) in replica.walk() {
            let Some(info) = node.agent() else { continue };
            let before = self.statuses.insert(node.id.clone(), info.status.clone());
            // Not `Starting`: a session that has only come up finished nothing.
            let was_busy = matches!(before, Some(AgentStatus::Running | AgentStatus::Waiting));
            let body = match &info.status {
                AgentStatus::Idle if was_busy && replica.ask_of(&node.id).is_none() => {
                    "Finished".to_owned()
                }
                AgentStatus::Failed { error }
                    if !matches!(before, Some(AgentStatus::Failed { .. }) | None) =>
                {
                    format!("Failed: {error}")
                }
                _ => continue,
            };
            notes.push(Note {
                agent: node.id.clone(),
                title: node.title.clone(),
                body,
                actions: Vec::new(),
            });
        }
        if !std::mem::replace(&mut self.primed, true) {
            return Vec::new();
        }
        notes
    }
}

fn note_of(ask: &Ask, title: String) -> Note {
    let (body, actions) = match &ask.kind {
        AskKind::Permission {
            title: what,
            detail,
            options,
            ..
        } => {
            let body = match detail {
                Some(d) => format!("{}\n{d}", plain(what)),
                None => plain(what),
            };
            let actions = [true, false]
                .iter()
                .filter_map(|allow| options.iter().find(|o| o.kind.allows() == *allow))
                .map(|o| (o.id.clone(), o.label.clone()))
                .collect();
            (body, actions)
        }
        AskKind::Question { question, .. } => (plain(question), Vec::new()),
        AskKind::Review { summary } => {
            // Until the review is written the server sends "Review: <agent>".
            let summary = plain(summary);
            let what = summary.strip_prefix("Review: ").unwrap_or(&summary);
            (format!("Ready to review: {what}"), Vec::new())
        }
    };
    Note {
        agent: ask.agent.clone(),
        title,
        body,
        actions,
    }
}

/// The running and waiting counts, and the agents behind them.
pub fn status(replica: &Replica) -> Status {
    let mut agents = Vec::new();
    let mut running = 0;
    for (_, node) in replica.walk() {
        let Some(info) = node.agent() else { continue };
        let waiting = replica.ask_of(&node.id).is_some();
        let busy = matches!(info.status, AgentStatus::Running | AgentStatus::Starting);
        running += usize::from(busy);
        if waiting || busy {
            agents.push(Entry {
                id: node.id.to_string(),
                title: node.title.clone(),
                waiting,
            });
        }
    }
    agents.sort_by_key(|a| !a.waiting);
    let waiting = agents.iter().filter(|a| a.waiting).count();
    Status {
        running,
        waiting,
        agents,
    }
}

#[cfg(test)]
mod tests {
    use lim_proto::{DiffLine, FileChange, FileDiff, Hunk};

    use super::*;
    use crate::fixture::Fixture;
    use lim_proto::{Envelope, Event, Timestamp};

    #[test]
    fn only_what_is_new_is_told() {
        let mut replica = Fixture::default().replica();
        let mut watch = Watch::default();
        assert!(watch.changes(&replica).is_empty(), "nothing at startup");
        assert!(watch.changes(&replica).is_empty());
        let event = Event::AgentStatusChanged {
            node: "a2".into(),
            status: AgentStatus::Idle,
        };
        replica.apply(&Envelope::new(None, Timestamp(0), event));
        let notes = watch.changes(&replica);
        assert_eq!(notes.len(), 1);
        assert_eq!(
            (notes[0].agent.as_str(), notes[0].body.as_str()),
            ("a2", "Finished")
        );
    }

    #[test]
    fn an_agent_that_only_came_up_finished_nothing() {
        let mut replica = Fixture::default().replica();
        let mut watch = Watch::default();
        for status in [AgentStatus::Starting, AgentStatus::Idle] {
            let event = Event::AgentStatusChanged {
                node: "a2".into(),
                status,
            };
            replica.apply(&Envelope::new(None, Timestamp(0), event));
            assert!(watch.changes(&replica).is_empty());
        }
    }

    #[test]
    fn markdown_is_dropped_from_single_lines() {
        assert_eq!(
            plain("## Done. **a.txt** holds `x`.\n\nMore"),
            "Done. a.txt holds x. More"
        );
    }

    #[test]
    fn a_change_is_summed_up_in_one_line() {
        let file = |path: &str, kinds: &[LineKind]| FileDiff {
            hash: String::new(),
            path: path.into(),
            old_path: None,
            change: FileChange::Modified,
            hunks: vec![Hunk {
                old_start: 1,
                new_start: 1,
                lines: kinds
                    .iter()
                    .map(|&kind| DiffLine {
                        kind,
                        text: String::new(),
                    })
                    .collect(),
            }],
        };
        let turn = |files| Turn {
            id: "t".into(),
            prompt: String::new(),
            summary: None,
            started_at: Default::default(),
            ended_at: None,
            files,
            shared_with: Vec::new(),
        };
        use LineKind::{Add, Context, Remove};
        let turns = [
            turn(vec![file("a", &[Add, Add, Context])]),
            turn(vec![file("a", &[Remove]), file("b", &[Add])]),
        ];
        assert_eq!(change_summary(&turns).unwrap(), "2 files changed, +3 -1");
        assert_eq!(change_summary(&[]), None);
    }

    #[test]
    fn menu_bar_lists_waiting_first() {
        let status = status(&Fixture::default().replica());
        assert_eq!((status.running, status.waiting), (3, 3));
        assert!(status.agents[0].waiting);
    }
}
