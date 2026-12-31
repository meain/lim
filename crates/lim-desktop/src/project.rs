//! What a tree row shows of its node: the colour of its top-level item, its
//! state, and what an agent did over the last hour.

use std::collections::{HashMap, HashSet};

use lim_core::Replica;
use lim_proto::{AgentStatus, HISTORY, MarkColor, Node, NodeId, Phase, Stint, Timestamp};

/// Which of [`crate::theme::Palette::project`]'s colours.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tint {
    Mark(MarkColor),
    Slate,
}

/// Handed out in turn. Red is left to those who ask for it, as it also means
/// failed.
const TURNS: [Tint; 5] = [
    Tint::Mark(MarkColor::Green),
    Tint::Mark(MarkColor::Purple),
    Tint::Mark(MarkColor::Teal),
    Tint::Mark(MarkColor::Pink),
    Tint::Slate,
];

/// The colour of every top-level item: its mark, else the next in turn by age,
/// so that moving rows around changes nobody's colour.
pub fn tints(replica: &Replica) -> HashMap<NodeId, Tint> {
    let mut roots: Vec<_> = replica
        .children(None)
        .iter()
        .filter_map(|id| replica.node(id))
        .collect();
    roots.sort_by_key(|n| (n.created_at.0, &n.id));
    roots
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            let turn = TURNS[i % TURNS.len()];
            (n.id.clone(), n.mark.color.map_or(turn, Tint::Mark))
        })
        .collect()
}

/// Of the top-level item `id` is under.
pub fn tint(replica: &Replica, id: &NodeId) -> Tint {
    let root = replica.path(id).first().map(|n| n.id.clone());
    root.and_then(|root| tints(replica).get(&root).copied())
        .unwrap_or(Tint::Slate)
}

/// What a row has to say for itself, the least urgent first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum State {
    /// Not opened since it appeared, or since its turn ended.
    Unread,
    Working,
    Failed,
    NeedsYou,
}

/// `None` for what is at rest, and for what is archived: archiving is what
/// stopped it.
pub fn state(replica: &Replica, node: &Node, unseen: &HashSet<NodeId>) -> Option<State> {
    if replica.is_archived(&node.id) {
        return None;
    }
    let unread = unseen.contains(&node.id).then_some(State::Unread);
    let status = node.agent().map(|a| &a.status);
    match status {
        _ if replica.ask_of(&node.id).is_some() => Some(State::NeedsYou),
        Some(AgentStatus::Waiting) => Some(State::NeedsYou),
        Some(AgentStatus::Failed { .. } | AgentStatus::Interrupted) => Some(State::Failed),
        Some(AgentStatus::Starting | AgentStatus::Running) => Some(State::Working),
        Some(AgentStatus::Idle) | None => unread,
    }
}

/// How many rows folding `id` puts out of sight, and the most urgent state
/// among them.
pub fn folded(
    replica: &Replica,
    id: &NodeId,
    unseen: &HashSet<NodeId>,
    archived_shown: bool,
) -> (usize, Option<State>) {
    let (mut count, mut most) = (0, None);
    let mut left = replica.children(Some(id)).to_vec();
    while let Some(id) = left.pop() {
        let Some(node) = replica.node(&id) else {
            continue;
        };
        if node.mark.snoozed.is_some() || !archived_shown && replica.is_archived(&id) {
            continue;
        }
        count += 1;
        most = most.max(state(replica, node, unseen));
        left.extend_from_slice(replica.children(Some(&id)));
    }
    (count, most)
}

/// Each is five minutes.
pub const SLOTS: usize = 12;

/// The last hour in slots, oldest first; `None` if nothing happened in it.
pub fn last_hour(history: &[Stint], now: Timestamp) -> Option<[Phase; SLOTS]> {
    let slot = HISTORY / SLOTS as i64;
    let start = now.0 - HISTORY;
    let mut slots = [Phase::Idle; SLOTS];
    for (i, stint) in history.iter().enumerate() {
        let from = stint.from.0;
        let to = match stint.phase {
            // It failed once, not for as long as nobody looks.
            Phase::Failed => from,
            _ => history.get(i + 1).map_or(now.0, |next| next.from.0),
        };
        if to < start {
            continue;
        }
        let at = |t: i64| ((t - start) / slot).clamp(0, SLOTS as i64 - 1) as usize;
        for s in &mut slots[at(from.max(start))..=at(to)] {
            *s = (*s).max(stint.phase);
        }
    }
    slots.iter().any(|s| *s != Phase::Idle).then_some(slots)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_hour_shows_what_mattered_in_each_slot() {
        let at = |minute: i64, phase| Stint {
            from: Timestamp(minute * 60_000),
            phase,
        };
        let now = Timestamp(100 * 60_000);
        use Phase::*;
        let history = [
            at(0, Working),
            at(42, Idle),
            at(61, Failed),
            at(81, Working),
            at(88, Waiting),
            at(89, Working),
        ];
        assert_eq!(
            last_hour(&history, now),
            Some([
                Working, Idle, Idle, Idle, Failed, Idle, Idle, Idle, Working, Waiting, Working,
                Working
            ])
        );
        assert_eq!(last_hour(&[at(0, Working), at(10, Idle)], now), None);
        assert_eq!(last_hour(&[], now), None);
    }

    #[test]
    fn a_folded_row_tells_the_most_urgent_of_what_is_in_it() {
        let replica = &crate::fixture::Fixture::default().replica();
        let unseen = HashSet::from(["report".into()]);
        let report = replica.node(&"report".into()).unwrap();
        assert_eq!(state(replica, report, &unseen), Some(State::Unread));
        let (count, most) = folded(replica, &"ship".into(), &unseen, false);
        assert_eq!(most, Some(State::NeedsYou));
        assert!(count > 2, "{count}");
        assert_eq!(folded(replica, &"report".into(), &unseen, false), (0, None));
    }

    #[test]
    fn a_mark_colours_all_under_it_and_the_rest_take_turns() {
        let replica = &crate::fixture::Fixture::default().replica();
        let all = tints(replica);
        let distinct: Vec<_> = all.values().collect();
        assert!(
            distinct
                .iter()
                .all(|t| distinct.iter().filter(|o| o == &t).count() == 1)
        );
        assert_eq!(tint(replica, &"a1".into()), all["ship"]);
        assert_eq!(tint(replica, &"report".into()), all["ship"]);
        assert_eq!(tint(replica, &"nobody".into()), Tint::Slate);
    }
}
