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
    pub last_run: Option<Timestamp>,
    pub next_run: Option<Timestamp>,
}
