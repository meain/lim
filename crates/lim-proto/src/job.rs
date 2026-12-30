//! Work an agent has running beside its own turn: subagents and background
//! commands.

use serde::{Deserialize, Serialize};

use crate::{ItemId, JobId, Timestamp};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: JobId,
    /// The subagent that started it; `None` for the agent itself.
    #[serde(default)]
    pub parent: Option<JobId>,
    pub kind: JobKind,
    /// A subagent's title, or the command line.
    pub title: String,
    pub state: JobState,
    /// What a subagent is doing now.
    #[serde(default)]
    pub step: Option<String>,
    pub started_at: Timestamp,
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    /// The transcript item that shows it: a command's output, or the line
    /// where a subagent was started.
    #[serde(default)]
    pub item: Option<ItemId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Subagent,
    Command,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Done,
    Failed,
    /// Stopped by someone, or lost with its session.
    Stopped,
}

impl Job {
    pub fn running(&self) -> bool {
        self.state == JobState::Running
    }
}

/// Finished jobs kept per agent.
pub const FINISHED_JOBS: usize = 50;

/// Adds the job or replaces the one with its id, then drops the oldest
/// finished ones past [`FINISHED_JOBS`].
pub fn put_job(jobs: &mut Vec<Job>, job: &Job) {
    match jobs.iter_mut().find(|j| j.id == job.id) {
        Some(old) => *old = job.clone(),
        None => jobs.push(job.clone()),
    }
    let mut extra = jobs
        .iter()
        .filter(|j| !j.running())
        .count()
        .saturating_sub(FINISHED_JOBS);
    jobs.retain(|j| {
        let drop = extra > 0 && !j.running();
        extra -= usize::from(drop);
        !drop
    });
}
