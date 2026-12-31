//! Agents started on a timer.

use serde::{Deserialize, Serialize};

use crate::{NodeId, ScheduleId, StartAgent, Timestamp};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Schedule {
    pub id: ScheduleId,
    /// Where the agents it starts are put.
    pub parent: Option<NodeId>,
    pub title: String,
    /// Five-field cron expression, in the server's time zone.
    pub cron: String,
    pub agent: StartAgent,
    pub enabled: bool,
    /// A run missed while the server was off, or its machine asleep, happens
    /// once it is back. Without, it is skipped.
    #[serde(default = "yes")]
    pub catch_up: bool,
    pub last_run: Option<Timestamp>,
    pub next_run: Option<Timestamp>,
    /// The newest [`Schedule::RUNS`], oldest first. The server's: what a
    /// client saves here is ignored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<ScheduleRun>,
}

fn yes() -> bool {
    true
}

impl Schedule {
    pub const RUNS: usize = 50;
}

/// One time a schedule was due, or was started by hand.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ScheduleRun {
    /// `None` when it was skipped.
    pub agent: Option<NodeId>,
    pub at: Timestamp,
    #[serde(default)]
    pub by_hand: bool,
    /// Reported by the agent before its turn ends; `None` until then.
    #[serde(default)]
    pub outcome: Option<RunOutcome>,
    /// One line on what came of it, or the error.
    #[serde(default)]
    pub summary: Option<String>,
    /// `None` while it is going.
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Found,
    /// What an earlier run found is still so, and nothing else.
    SameAsBefore,
    Nothing,
    Failed,
    /// It was due while the one before was still going, or was missed by a
    /// schedule that does not catch up.
    Skipped,
    /// The agent ended without saying. Also one from a newer server.
    #[serde(other)]
    Unknown,
}

impl RunOutcome {
    /// Whether there is nothing in it to read.
    pub fn quiet(self) -> bool {
        matches!(self, Self::Nothing | Self::SameAsBefore)
    }
}
