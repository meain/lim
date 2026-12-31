//! The window with the schedules, and what each of their runs came to.

use lim_core::Replica;
use lim_proto::{
    Command, NewNode, RunOutcome, Schedule, ScheduleId, ScheduleRun, StartAgent, Timestamp,
};

use super::{Effect, ViewState, send, short_path};
use crate::keys::Act;
use crate::overlay::{AgentFlow, Choice, Kind, Overlay};

/// The open window, and what in it is selected.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Schedules {
    /// The first one until another is picked, or when it is gone.
    pub picked: Option<ScheduleId>,
    /// When the picked run was; the newest one until another is picked.
    pub run: Option<Timestamp>,
}

impl Schedules {
    pub fn schedule<'a>(&self, replica: &'a Replica) -> Option<&'a Schedule> {
        let all = replica.schedules();
        let found = all.iter().find(|s| Some(&s.id) == self.picked.as_ref());
        found.or_else(|| all.first())
    }

    /// Its place among the runs of `schedule`.
    pub fn run_at(&self, schedule: &Schedule) -> Option<usize> {
        let picked = schedule.runs.iter().position(|r| Some(r.at) == self.run);
        picked.or_else(|| schedule.runs.len().checked_sub(1))
    }
}

pub fn outcome_word(run: &ScheduleRun) -> &'static str {
    match (run.ended_at, run.outcome) {
        (None, _) => "running",
        (_, Some(RunOutcome::Found)) => "found something",
        (_, Some(RunOutcome::SameAsBefore)) => "same as before",
        (_, Some(RunOutcome::Nothing)) => "nothing new",
        (_, Some(RunOutcome::Failed)) => "failed",
        (_, Some(RunOutcome::Skipped)) => "skipped",
        (_, Some(RunOutcome::Unknown) | None) => "did not say",
    }
}

/// The run before last counts while the last one is going or was skipped.
pub fn last_failed(schedule: &Schedule) -> bool {
    let ran = schedule
        .runs
        .iter()
        .rev()
        .find(|r| r.ended_at.is_some() && r.outcome != Some(RunOutcome::Skipped));
    ran.is_some_and(|r| r.outcome == Some(RunOutcome::Failed))
}

/// "Weekdays at 08:30", for the expressions people use most; others as they are.
pub fn when(cron: &str) -> String {
    let fields: Vec<&str> = cron.split_whitespace().collect();
    let &[minute, hour, "*", "*", day] = fields.as_slice() else {
        return cron.to_owned();
    };
    let Ok(minute) = minute.parse::<u8>() else {
        return cron.to_owned();
    };
    if hour == "*" && day == "*" {
        return match minute {
            0 => "Every hour".into(),
            _ => format!("Every hour at :{minute:02}"),
        };
    }
    let Ok(hour) = hour.parse::<u8>() else {
        return cron.to_owned();
    };
    let days = match day {
        "*" => "Every day",
        "1-5" => "Weekdays",
        "0" | "7" => "Sundays",
        "1" => "Mondays",
        "2" => "Tuesdays",
        "3" => "Wednesdays",
        "4" => "Thursdays",
        "5" => "Fridays",
        "6" => "Saturdays",
        _ => return cron.to_owned(),
    };
    format!("{days} at {hour:02}:{minute:02}")
}

impl ViewState {
    /// A key while the window is open; it takes all of them.
    pub(super) fn press_schedules(
        &mut self,
        key: &str,
        replica: &Replica,
        keymap: &crate::keys::Keymap,
    ) -> Vec<Effect> {
        let Some(open) = &mut self.schedules else {
            return Vec::new();
        };
        match key {
            "escape" | "q" => self.schedules = None,
            "n" => return self.run(Act::NewSchedule, replica, keymap),
            _ => {
                let Some(schedule) = open.schedule(replica) else {
                    return Vec::new();
                };
                let all = replica.schedules();
                let at = all.iter().position(|s| s.id == schedule.id).unwrap_or(0);
                let run = open.run_at(schedule).unwrap_or(0);
                match key {
                    "j" | "down" | "k" | "up" => {
                        let to = if matches!(key, "j" | "down") {
                            (at + 1).min(all.len() - 1)
                        } else {
                            at.saturating_sub(1)
                        };
                        if to != at {
                            open.picked = Some(all[to].id.clone());
                            open.run = None;
                        }
                    }
                    "h" | "left" => {
                        let to = schedule.runs.get(run.saturating_sub(1));
                        open.run = to.map(|r| r.at);
                    }
                    // On the newest it stays with the newest.
                    "l" | "right" => {
                        let to = schedule.runs.get(run + 1);
                        let last = run + 2 >= schedule.runs.len();
                        open.run = to.filter(|_| !last).map(|r| r.at);
                    }
                    "r" => return self.run_schedule(replica),
                    "e" => return self.edit_schedule(replica),
                    "o" => return self.toggle_schedule(replica),
                    "c" => return self.toggle_catch_up(replica),
                    "enter" => return self.open_run(replica),
                    _ => {}
                }
            }
        }
        Vec::new()
    }

    fn picked_schedule<'a>(&self, replica: &'a Replica) -> Option<&'a Schedule> {
        self.schedules.as_ref()?.schedule(replica)
    }

    pub fn run_schedule(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(id) = self.picked_schedule(replica).map(|s| s.id.clone()) else {
            return Vec::new();
        };
        if let Some(open) = &mut self.schedules {
            open.run = None;
        }
        vec![send(Command::RunSchedule { schedule: id })]
    }

    pub fn toggle_schedule(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(mut schedule) = self.picked_schedule(replica).cloned() else {
            return Vec::new();
        };
        schedule.enabled = !schedule.enabled;
        vec![send(Command::SaveSchedule { schedule })]
    }

    pub fn toggle_catch_up(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(mut schedule) = self.picked_schedule(replica).cloned() else {
            return Vec::new();
        };
        schedule.catch_up = !schedule.catch_up;
        vec![send(Command::SaveSchedule { schedule })]
    }

    pub fn remove_schedule(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(schedule) = self.picked_schedule(replica) else {
            return Vec::new();
        };
        vec![
            send(Command::RemoveSchedule {
                schedule: schedule.id.clone(),
            }),
            Effect::Toast(format!("Removed {}", schedule.title)),
        ]
    }

    /// Opens the agent of the picked run, also one that was archived.
    pub fn open_run(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(open) = &self.schedules else {
            return Vec::new();
        };
        let Some(run) = open
            .schedule(replica)
            .and_then(|s| s.runs.get(open.run_at(s)?))
        else {
            return Self::toast("It has not run yet");
        };
        let Some(agent) = &run.agent else {
            return Self::toast("That run was skipped");
        };
        if replica.node(agent).is_none() {
            return Self::toast("That run was deleted");
        }
        let agent = agent.clone();
        self.schedules = None;
        if replica.is_archived(&agent) {
            self.kept.insert(agent.clone());
        }
        self.show(agent);
        Vec::new()
    }

    /// Lists what can be changed. Each choice asks for that one thing.
    pub fn edit_schedule(&mut self, replica: &Replica) -> Vec<Effect> {
        let Some(s) = self.picked_schedule(replica).cloned() else {
            return Vec::new();
        };
        let home = std::env::var("HOME").unwrap_or_default();
        let harness = self
            .start
            .harnesses
            .iter()
            .find(|h| h.id == s.agent.harness);
        let label = |id: &Option<String>, choices: Option<&Vec<lim_proto::Choice>>| {
            let Some(id) = id.as_ref().filter(|id| !id.is_empty()) else {
                return "default".to_owned();
            };
            let found = choices.into_iter().flatten().find(|c| c.id == *id);
            found.map_or_else(|| id.clone(), |c| c.label.clone())
        };
        let prompt = s.agent.prompt.clone().unwrap_or_default();
        let first = prompt.lines().next().unwrap_or_default().to_owned();
        let agent = harness.map_or_else(|| s.agent.harness.clone(), |h| h.label.clone());
        let mut items = vec![
            Choice::new("prompt", "What it does").detail(first),
            Choice::new("when", "When").detail(when(&s.cron)),
            Choice::new("mode", "Mode").detail(label(&s.agent.mode, harness.map(|h| &h.modes))),
            Choice::new("model", "Model").detail(label(&s.agent.model, harness.map(|h| &h.models))),
            Choice::new("effort", "Effort")
                .detail(label(&s.agent.effort, harness.map(|h| &h.efforts))),
            Choice::new("title", "Name").detail(s.title.clone()),
            Choice::new("dir", "Working directory").detail(short_path(&s.agent.cwd, &home)),
            Choice::new("harness", "Agent").detail(agent),
        ];
        // Nothing to choose from until one of its sessions has been up.
        items.retain(|c| match c.value.as_str() {
            "mode" => harness.is_some_and(|h| !h.modes.is_empty()),
            "model" => harness.is_some_and(|h| !h.models.is_empty()),
            "effort" => harness.is_some_and(|h| !h.efforts.is_empty()),
            _ => true,
        });
        let title = format!("Change {}", s.title);
        let flow = AgentFlow {
            parent: s.parent,
            harness: s.agent.harness,
            cwd: s.agent.cwd,
            model: s.agent.model,
            mode: s.agent.mode,
            effort: s.agent.effort,
            prompt,
            schedule: Some((s.title, s.cron)),
            edit: Some(s.id),
            ..AgentFlow::default()
        };
        self.open_overlay(Overlay::new(Kind::Edit(flow), title).items(items))
    }

    pub(super) fn edit_step(
        &mut self,
        what: &str,
        flow: AgentFlow,
        replica: &Replica,
    ) -> Vec<Effect> {
        let (title, cron) = flow.schedule.clone().unwrap_or_default();
        let next = match what {
            "prompt" => Self::prompt_overlay(flow),
            "when" => Self::cron_overlay(flow).query(cron),
            "mode" => self.mode_overlay(flow),
            "model" => self.model_overlay(flow),
            "effort" => self.effort_overlay(flow),
            "title" => Overlay::new(Kind::ScheduleTitle(flow), "Name of the schedule").query(title),
            "dir" => {
                let cwd = flow.cwd.clone();
                self.dir_overlay(replica, flow).query(cwd)
            }
            _ => self.harness_overlay(flow),
        };
        self.open_overlay(next)
    }

    /// The end of the steps: the agent, or the schedule that starts it.
    pub(super) fn finish_flow(&mut self, flow: AgentFlow, replica: &Replica) -> Vec<Effect> {
        let prompt = flow.prompt.trim();
        let agent = StartAgent {
            harness: flow.harness.clone(),
            cwd: flow.cwd.clone(),
            prompt: (!prompt.is_empty()).then(|| prompt.to_owned()),
            model: flow.model.clone(),
            mode: flow.mode.clone(),
            effort: flow.effort.clone(),
        };
        if let Some(p) = &flow.parent {
            self.closed.remove(p);
        }
        let Some((title, cron)) = flow.schedule.clone() else {
            let command = Command::AddNode {
                parent: flow.parent.clone(),
                index: None,
                title: String::new(),
                node: NewNode::Agent(agent),
            };
            return Self::start_with(flow, command);
        };
        let old = flow
            .edit
            .as_ref()
            .and_then(|id| replica.schedules().iter().find(|s| s.id == *id));
        let id = flow
            .edit
            .clone()
            .unwrap_or_else(|| ScheduleId::new(uuid::Uuid::new_v4().to_string()));
        self.schedules = Some(Schedules {
            picked: Some(id.clone()),
            run: None,
        });
        vec![send(Command::SaveSchedule {
            schedule: Schedule {
                id,
                parent: flow.parent,
                title,
                cron,
                agent,
                enabled: old.is_none_or(|s| s.enabled),
                catch_up: old.is_none_or(|s| s.catch_up),
                // The server keeps its own account of these.
                last_run: None,
                next_run: None,
                runs: Vec::new(),
            },
        })]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_times_are_put_in_words() {
        for (cron, words) in [
            ("30 8 * * 1-5", "Weekdays at 08:30"),
            ("0 9 * * *", "Every day at 09:00"),
            ("0 9 * * 1", "Mondays at 09:00"),
            ("0 * * * *", "Every hour"),
            ("15 * * * *", "Every hour at :15"),
            ("*/5 * * * *", "*/5 * * * *"),
            ("0 9 1 * *", "0 9 1 * *"),
            ("0 9 * * 1,3", "0 9 * * 1,3"),
            ("0 */2 * * *", "0 */2 * * *"),
        ] {
            assert_eq!(when(cron), words);
        }
    }
}
