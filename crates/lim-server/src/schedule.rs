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
    // One whose folder is gone can still be turned off.
    if schedule.enabled {
        let harness = commands::harness_id(
            inner,
            state.replica.start_options(),
            &schedule.agent.harness,
        )?;
        if inner.harness(&harness).is_none() {
            return Err(error(
                ErrorCode::Invalid,
                format!("no harness called {harness}"),
            ));
        }
        commands::working_directory(inner, state.replica.start_options(), &schedule.agent.cwd)?;
    }
    let next_run = next(&schedule.cron, crate::now())?;
    schedule.next_run = schedule.enabled.then_some(next_run);
    // Only the server says when it ran and what came of it.
    let known = find(state, &schedule.id);
    schedule.last_run = known.and_then(|s| s.last_run);
    schedule.runs = known.map(|s| s.runs.clone()).unwrap_or_default();
    out.events.push(Event::ScheduleSaved { schedule });
    Ok(())
}

fn find<'a>(state: &'a State, id: &ScheduleId) -> Option<&'a Schedule> {
    state.replica.schedules().iter().find(|s| s.id == *id)
}

fn going(schedule: &Schedule) -> bool {
    schedule.runs.iter().any(|r| r.ended_at.is_none())
}

/// Adds a run, dropping the oldest that are over.
fn record(schedule: &mut Schedule, run: ScheduleRun) {
    schedule.runs.push(run);
    while schedule.runs.len() > Schedule::RUNS
        && let Some(old) = schedule.runs.iter().position(|r| r.ended_at.is_some())
    {
        schedule.runs.remove(old);
    }
}

/// Later than this, a run was missed rather than due.
const LATE_MS: i64 = 60_000;

/// Starts what is due. A run missed while the server was off happens once,
/// unless the schedule does not catch up.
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
        // Nothing new starts inside something archived.
        if in_archive(&state, &schedule) {
            continue;
        }
        let mut out = Outcome::default();
        let due = schedule.next_run.unwrap_or(at);
        let missed = !schedule.catch_up && at.0 - due.0 > LATE_MS;
        schedule.next_run = next(&schedule.cron, at).ok();
        let skipped = if missed {
            Some((due, "It was missed, and this schedule does not catch up."))
        } else {
            going(&schedule).then_some((at, "The run before it was still going."))
        };
        if let Some((when, why)) = skipped {
            record(
                &mut schedule,
                ScheduleRun {
                    agent: None,
                    at: when,
                    by_hand: false,
                    outcome: Some(RunOutcome::Skipped),
                    summary: Some(why.into()),
                    ended_at: Some(at),
                },
            );
        } else {
            start(inner, &state, &mut out, &mut schedule, at, &Actor::System);
        }
        out.events.push(Event::ScheduleSaved { schedule });
        if let Err(e) = commands::finish(inner, &mut state, None, out) {
            eprintln!("lim-server: schedule: {}", e.message);
        }
    }
}

fn in_archive(state: &State, schedule: &Schedule) -> bool {
    let parent = schedule.parent.as_ref();
    parent.is_some_and(|p| state.replica.node(p).is_some() && state.replica.is_archived(p))
}

pub(crate) fn run_now(
    inner: &Inner,
    state: &State,
    out: &mut Outcome,
    id: &ScheduleId,
    by: &Actor,
) -> Result<(), Error> {
    let known = find(state, id).ok_or_else(|| error(ErrorCode::NotFound, "no such schedule"))?;
    let mut schedule = known.clone();
    if going(&schedule) {
        return Err(error(ErrorCode::Conflict, "the last run is still going"));
    }
    if in_archive(state, &schedule) {
        return Err(error(
            ErrorCode::Invalid,
            "its runs go under something that is archived",
        ));
    }
    start(inner, state, out, &mut schedule, crate::now(), by);
    out.events.push(Event::ScheduleSaved { schedule });
    Ok(())
}

/// Starts an agent for a run. One that cannot be made is added as failed, so
/// that it shows where a run would have.
fn start(
    inner: &Inner,
    state: &State,
    out: &mut Outcome,
    schedule: &mut Schedule,
    at: Timestamp,
    by: &Actor,
) {
    let parent = schedule
        .parent
        .clone()
        .filter(|p| state.replica.node(p).is_some());
    let mut agent = schedule.agent.clone();
    agent.prompt = Some(brief(schedule));
    let mut started = Outcome::default();
    let result = commands::add_node(
        inner,
        state,
        &mut started,
        parent.clone(),
        None,
        schedule.title.clone(),
        NewNode::Agent(agent),
        by,
    );
    let mut run = ScheduleRun {
        agent: None,
        at,
        by_hand: *by != Actor::System,
        outcome: None,
        summary: None,
        ended_at: None,
    };
    match result {
        Ok(()) => {
            run.agent.clone_from(&started.created);
            *out = started;
        }
        Err(e) => {
            let node = failed(
                inner,
                state.replica.start_options(),
                schedule,
                parent,
                &e.message,
            );
            run.agent = Some(node.id.clone());
            run.outcome = Some(RunOutcome::Failed);
            run.summary = one_line(&e.message);
            run.ended_at = Some(at);
            out.created = Some(node.id.clone());
            out.events.push(Event::NodeAdded { node, index: None });
        }
    }
    schedule.last_run = Some(at);
    record(schedule, run);
}

fn failed(
    inner: &Inner,
    start: &StartOptions,
    schedule: &Schedule,
    parent: Option<NodeId>,
    error: &str,
) -> Node {
    let asked = &schedule.agent;
    let harness = commands::harness_id(inner, start, &asked.harness)
        .ok()
        .and_then(|id| inner.harness(&id));
    let harness = harness.map_or_else(
        || HarnessRef {
            id: asked.harness.clone(),
            label: asked.harness.clone(),
        },
        |h| h.info(),
    );
    Node {
        id: NodeId::new(crate::new_id()),
        parent,
        title: schedule.title.clone(),
        kind: NodeKind::Agent(Box::new(AgentInfo {
            harness,
            cwd: asked.cwd.clone(),
            status: AgentStatus::Failed {
                error: error.into(),
            },
            capabilities: Capabilities::default(),
            model: asked.model.clone(),
            mode: asked.mode.clone(),
            effort: asked.effort.clone(),
            usage: Usage::default(),
            jobs: Vec::new(),
            turns_ended: 1,
            seen_turns: Some(0),
            step: None,
            history: Vec::new(),
        })),
        created_at: crate::now(),
        author: None,
        pinned: false,
        archived: false,
        mark: Mark::default(),
    }
}

/// What a run is told: the last finding, how to end, and the user's prompt.
fn brief(schedule: &Schedule) -> String {
    let found = schedule.runs.iter().rev().find(|r| {
        matches!(
            r.outcome,
            Some(RunOutcome::Found | RunOutcome::SameAsBefore)
        )
    });
    let last = found.map_or_else(
        || "No run of this schedule has found anything yet.".to_owned(),
        |r| {
            let at = Local.timestamp_millis_opt(r.at.0).single();
            let at = at.map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M").to_string());
            let outcome = match r.outcome {
                Some(RunOutcome::SameAsBefore) => "same as before",
                _ => "found",
            };
            let summary = r.summary.as_deref().unwrap_or("no summary");
            format!(
                "The last finding was on {at} ({outcome}): {summary}\n\
                 If nothing has changed since, the outcome is \"same as before\"."
            )
        },
    );
    format!(
        "{last}\n\n\
         This is a scheduled run. When you are done, call the `finish_run` tool of the `lim` \
         MCP server with the outcome and a one-line summary.\n\n---\n\n{}",
        schedule.agent.prompt.as_deref().unwrap_or_default()
    )
}

/// The schedule whose run `agent` is, while the run is going, and its place.
fn run_of(state: &State, agent: &NodeId) -> Option<(Schedule, usize)> {
    state.replica.schedules().iter().find_map(|s| {
        let at = s
            .runs
            .iter()
            .rposition(|r| r.agent.as_ref() == Some(agent) && r.ended_at.is_none())?;
        Some((s.clone(), at))
    })
}

pub(crate) fn is_run(state: &State, agent: &NodeId) -> bool {
    run_of(state, agent).is_some()
}

/// The `finish_run` tool. The run goes on until the turn ends.
pub(crate) fn report(
    state: &State,
    agent: &NodeId,
    outcome: &str,
    summary: &str,
) -> Result<Event, String> {
    let (mut schedule, at) =
        run_of(state, agent).ok_or("this is not a scheduled run, or it is already over")?;
    let run = &mut schedule.runs[at];
    run.outcome = Some(match outcome {
        "found" => RunOutcome::Found,
        "same as before" => RunOutcome::SameAsBefore,
        "nothing" => RunOutcome::Nothing,
        other => return Err(format!("no such outcome: {other}")),
    });
    run.summary = one_line(summary);
    Ok(Event::ScheduleSaved { schedule })
}

/// Every client is sent all of them, so they stay short.
fn one_line(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = line.char_indices().nth(300).map(|(i, _)| i);
    let line = cut.map_or_else(|| line.clone(), |i| format!("{}…", &line[..i]));
    (!line.is_empty()).then_some(line)
}

/// Closes the run of an agent whose turn is over.
pub(crate) fn ended(
    state: &State,
    agent: &NodeId,
    error: Option<String>,
) -> Option<(Event, RunOutcome)> {
    let (mut schedule, at) = run_of(state, agent)?;
    let run = &mut schedule.runs[at];
    if let Some(error) = error {
        run.outcome = Some(RunOutcome::Failed);
        run.summary = one_line(&error);
    }
    let outcome = *run.outcome.get_or_insert(RunOutcome::Unknown);
    run.ended_at = Some(crate::now());
    Some((Event::ScheduleSaved { schedule }, outcome))
}

/// Closes the runs in a subtree that is being archived or removed.
pub(crate) fn stopped(state: &State, root: &NodeId) -> Vec<Event> {
    crate::subtree(&state.replica, root)
        .iter()
        .filter_map(|id| ended(state, id, None))
        .map(|(event, _)| event)
        .collect()
}

/// Whether a quiet run has to stay: it was sent something it has not got to,
/// or an agent it started is still at work.
pub(crate) fn wanted(state: &State, agent: &NodeId) -> bool {
    let busy = crate::subtree(&state.replica, agent).iter().any(|id| {
        let info = state.replica.node(id).and_then(Node::agent);
        id != agent
            && info.is_some_and(|a| {
                matches!(
                    a.status,
                    AgentStatus::Starting | AgentStatus::Running | AgentStatus::Waiting
                )
            })
    });
    let turns = state.store.turns(agent).unwrap_or_default();
    let items = state.store.page(agent, None, 100);
    let asked = items.map(|(items, _)| items).unwrap_or_default();
    busy || asked.iter().any(|i| {
        let mine = matches!(
            i.body,
            ItemBody::Message {
                role: Role::User,
                ..
            }
        );
        mine && i
            .turn
            .as_ref()
            .is_some_and(|t| !turns.iter().any(|row| row.turn.id == *t))
    })
}

/// Archives a run with nothing in it to read.
pub(crate) fn put_away(inner: &Arc<Inner>, state: &mut State, agent: &NodeId) {
    let mut out = Outcome::default();
    if let Some(info) = state.replica.node(agent).and_then(Node::agent) {
        out.events.push(Event::AgentSeen {
            node: agent.clone(),
            turns: info.turns_ended,
        });
    }
    commands::archive(state, &mut out, agent.clone());
    if let Err(e) = commands::finish(inner, state, None, out) {
        eprintln!("lim-server: {agent}: not archived: {}", e.message);
    }
}

/// After a restart no run is going.
pub(crate) fn recover(inner: &Inner) -> Result<(), Error> {
    let mut state = inner.state();
    let open: Vec<NodeId> = state
        .replica
        .schedules()
        .iter()
        .flat_map(|s| &s.runs)
        .filter(|r| r.ended_at.is_none())
        .filter_map(|r| r.agent.clone())
        .collect();
    let events = open
        .iter()
        .filter_map(|agent| {
            // What it had already said stands.
            let said = run_of(&state, agent).is_some_and(|(s, at)| s.runs[at].outcome.is_some());
            let error = (!said).then(|| "The server stopped during the run.".to_owned());
            ended(&state, agent, error)
        })
        .map(|(event, _)| event)
        .collect();
    state.commit(events, None, Vec::new())
}
