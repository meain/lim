//! Agents started on a timer. Cron expressions are in the server's time zone.

use std::sync::Arc;

use chrono::{Local, TimeZone as _};
use croner::Cron;
use lim_proto::*;

use crate::commands::{self, Outcome};
use crate::{Inner, State, error};

fn next(cron: &str, after: Timestamp) -> Result<Timestamp, Error> {
    let bad = |e: String| error(ErrorCode::Invalid, format!("bad schedule \"{cron}\": {e}"));
    if cron.split_whitespace().count() != 5 {
        return Err(bad("five fields are expected".into()));
    }
    let parsed = Cron::new(cron).parse().map_err(|e| bad(e.to_string()))?;
    let after = Local
        .timestamp_millis_opt(after.0)
        .single()
        .ok_or_else(|| bad("bad time".into()))?;
    let next = parsed
        .find_next_occurrence(&after, false)
        .map_err(|e| bad(e.to_string()))?;
    Ok(Timestamp(next.timestamp_millis()))
}

pub(crate) fn save(
    inner: &Inner,
    state: &State,
    out: &mut Outcome,
    mut schedule: Schedule,
) -> Result<(), Error> {
    if let Some(parent) = &schedule.parent {
        commands::node(state, parent)?;
    }
    let harness = commands::harness_id(inner, &schedule.agent.harness)?;
    if inner.harness(&harness).is_none() {
        return Err(error(
            ErrorCode::Invalid,
            format!("no harness called {harness}"),
        ));
    }
    commands::working_directory(inner, &schedule.agent.cwd)?;
    let next_run = next(&schedule.cron, crate::now())?;
    schedule.next_run = schedule.enabled.then_some(next_run);
    // Only the server says when it last ran.
    schedule.last_run = state
        .replica
        .schedules()
        .iter()
        .find(|s| s.id == schedule.id)
        .and_then(|s| s.last_run);
    out.events.push(Event::ScheduleSaved { schedule });
    Ok(())
}

/// Starts what is due. A run missed while the server was off happens once.
pub(crate) fn tick(inner: &Arc<Inner>, at: Timestamp) {
    let mut state = inner.state();
    let due: Vec<Schedule> = state
        .replica
        .schedules()
        .iter()
        .filter(|s| s.enabled && s.next_run.is_some_and(|n| n <= at))
        .cloned()
        .collect();
    for mut schedule in due {
        let mut out = Outcome::default();
        let parent = schedule
            .parent
            .clone()
            .filter(|p| state.replica.node(p).is_some());
        // Nothing new starts inside something archived.
        if parent
            .as_ref()
            .is_some_and(|p| state.replica.is_archived(p))
        {
            continue;
        }
        let started = commands::add_node(
            inner,
            &state,
            &mut out,
            parent,
            None,
            schedule.title.clone(),
            NewNode::Agent(schedule.agent.clone()),
            &Actor::System,
        );
        if let Err(e) = started {
            eprintln!("lim-server: schedule {}: {}", schedule.title, e.message);
            out = Outcome::default();
        } else {
            schedule.last_run = Some(at);
        }
        schedule.next_run = next(&schedule.cron, at).ok();
        out.events.push(Event::ScheduleSaved { schedule });
        if let Err(e) = commands::finish(inner, &mut state, None, out) {
            eprintln!("lim-server: schedule: {}", e.message);
        }
    }
}
