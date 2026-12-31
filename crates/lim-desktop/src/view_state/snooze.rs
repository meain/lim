//! Snoozing: a row and all under it leave the tree for a while, and are listed
//! under it until they are back.

use chrono::{DateTime, Datelike as _, Days, Local, TimeZone as _, Weekday};
use lim_core::Replica;
use lim_proto::{Command, Mark, Node, NodeId, Snooze, Timestamp};

use super::{Effect, Item_, ViewState, send};
use crate::keys::{Act, Keymap};
use crate::overlay::{Kind, Overlay};

const MORNING: u32 = 9;
const EVENING: u32 = 18;

/// The times offered at `now`: what is chosen, its label and when it ends.
fn choices(now: DateTime<Local>) -> Vec<(&'static str, String, Option<DateTime<Local>>)> {
    let on = |days: u64, hour| {
        let day = now.date_naive().checked_add_days(Days::new(days))?;
        let at = day.and_hms_opt(hour, 0, 0)?;
        Local.from_local_datetime(&at).earliest()
    };
    // To the next Monday, a week on if it is Monday.
    let monday = 7 - u64::from(now.weekday().num_days_from_monday());
    let timed = [
        (
            "hour",
            "For an hour",
            Some(now + chrono::Duration::hours(1)),
        ),
        ("evening", "This evening", on(0, EVENING)),
        ("tomorrow", "Tomorrow", on(1, MORNING)),
        ("week", "Next week", on(monday, MORNING)),
    ];
    let mut all: Vec<_> = timed
        .into_iter()
        .filter_map(|(id, label, at)| {
            let at = at.filter(|at| *at > now)?;
            // The label already says which day.
            let time = match id {
                "tomorrow" => at.format("%H:%M").to_string(),
                _ => when_at(at, now),
            };
            Some((id, format!("{label} · {time}"), Some(at)))
        })
        .collect();
    all.push(("open", "Until I wake it".to_owned(), None));
    all
}

/// The time today, else "tomorrow", a weekday within the week, or the date.
fn when_at(at: DateTime<Local>, now: DateTime<Local>) -> String {
    let days = (at.date_naive() - now.date_naive()).num_days();
    let day = match at.weekday() {
        Weekday::Mon => "Mon",
        Weekday::Tue => "Tue",
        Weekday::Wed => "Wed",
        Weekday::Thu => "Thu",
        Weekday::Fri => "Fri",
        Weekday::Sat => "Sat",
        Weekday::Sun => "Sun",
    };
    match days {
        ..=0 => at.format("%H:%M").to_string(),
        1 => format!("tomorrow {}", at.format("%H:%M")),
        2..=7 => format!("{day} {}", at.format("%H:%M")),
        _ => at.format("%-d %b").to_string(),
    }
}

/// When a snooze ends, as the list says it.
pub fn when(until: Option<Timestamp>) -> String {
    let at = until.and_then(|t| Local.timestamp_millis_opt(t.0).single());
    at.map_or_else(|| "until woken".to_owned(), |at| when_at(at, Local::now()))
}

fn set(node: &Node, snoozed: Option<Snooze>) -> Command {
    let mark = Mark {
        snoozed,
        ..node.mark.clone()
    };
    Command::SetMark {
        node: node.id.clone(),
        mark,
    }
}

impl ViewState {
    /// Every snoozed row, the next to wake first. What is archived is not
    /// among them.
    pub fn snoozed(replica: &Replica) -> Vec<&Node> {
        let mut all: Vec<_> = replica
            .live()
            .map(|(_, n)| n)
            .filter(|n| n.mark.snoozed.is_some())
            .collect();
        all.sort_by_key(|n| {
            let until = n.mark.snoozed.and_then(|s| s.until);
            until.map_or(i64::MAX, |t| t.0)
        });
        all
    }

    /// Those the list shows now, which the tree's cursor goes on to.
    pub fn listed_snoozed<'a>(&self, replica: &'a Replica) -> Vec<&'a Node> {
        match self.show_snoozed {
            true => Self::snoozed(replica),
            false => Vec::new(),
        }
    }

    pub fn wake(node: &Node) -> Vec<Effect> {
        vec![send(set(node, None))]
    }

    /// Wakes a snoozed row, or asks how long to snooze one that is not.
    pub(super) fn snooze(&mut self, node: &Node, replica: &Replica) -> Vec<Effect> {
        if node.mark.snoozed.is_some() {
            return Self::wake(node);
        }
        let path = replica.path(&node.id);
        if let Some(above) = path.iter().rev().find(|p| p.mark.snoozed.is_some()) {
            return Self::toast(format!("Wake \"{}\" to bring this back", above.title));
        }
        let items = choices(Local::now())
            .into_iter()
            .map(|(id, label, _)| Item_::new(id, label))
            .collect();
        let title = format!("Snooze \"{}\"", node.title);
        self.open_overlay(
            Overlay::new(Kind::Snooze(node.id.clone()), title)
                .items(items)
                .hint("It leaves the tree. Its agents keep running."),
        )
    }

    pub(super) fn snooze_for(
        &mut self,
        id: NodeId,
        choice: &str,
        replica: &Replica,
        keymap: &Keymap,
    ) -> Vec<Effect> {
        let Some(node) = replica.node(&id) else {
            return Vec::new();
        };
        let Some((.., at)) = choices(Local::now()).into_iter().find(|c| c.0 == choice) else {
            return Vec::new();
        };
        let until = at.map(|at| Timestamp(at.timestamp_millis()));
        self.keep_columns(|c| !replica.path(&c.node).iter().any(|p| p.id == id));
        let said = format!("Snoozed. {} lists it.", keymap.shown(Act::Snoozed));
        vec![send(set(node, Some(Snooze { until }))), Effect::Toast(said)]
    }

    /// Marks what was snoozed and no longer is as new.
    pub(super) fn notice_woken(&mut self, replica: &Replica) {
        for (_, node) in replica.walk() {
            if node.mark.snoozed.is_some() {
                self.asleep.insert(node.id.clone());
            } else if self.asleep.remove(&node.id) {
                self.woken.insert(node.id.clone());
            }
            if self.woken.contains(&node.id) {
                self.unseen.insert(node.id.clone());
            }
        }
        self.asleep.retain(|id| replica.node(id).is_some());
        self.woken.retain(|id| replica.node(id).is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_times_offered_follow_the_day() {
        let at = |day, hour| {
            let at = Local.with_ymd_and_hms(2026, 12, day, hour, 0, 0);
            at.earliest().unwrap()
        };
        let ids = |now| choices(now).iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!(
            ids(at(30, 10)),
            ["hour", "evening", "tomorrow", "week", "open"]
        );
        assert_eq!(ids(at(30, 19)), ["hour", "tomorrow", "week", "open"]);
        // Thursday the 31st, so Monday is the 4th of January.
        let week = choices(at(31, 10))[3].2.unwrap();
        assert_eq!((week.month(), week.day()), (1, 4));
        assert_eq!(when_at(at(31, 10), at(30, 10)), "tomorrow 10:00");
    }
}
