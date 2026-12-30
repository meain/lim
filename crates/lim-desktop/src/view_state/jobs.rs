//! The popup that lists an agent's subagents and background commands.

use std::collections::HashSet;

use lim_core::Replica;
use lim_proto::{Command, Job, JobId, NodeId};

use super::{Effect, View, ViewState, send};

/// The open popup, and what in it is selected and unfolded.
#[derive(Clone, PartialEq, Debug)]
pub struct JobsMenu {
    pub node: NodeId,
    pub cursor: usize,
    /// Jobs whose children are hidden.
    pub shut: HashSet<JobId>,
    /// Where the finished ones are listed: under a job, or at the top.
    pub unfolded: HashSet<Option<JobId>>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum JobRow<'a> {
    Job {
        depth: usize,
        job: &'a Job,
        /// Whether its children are shown; `None` when it has none.
        open: Option<bool>,
        /// It, or something under it, is running.
        live: bool,
    },
    /// The fold over the finished jobs of one level.
    Finished {
        depth: usize,
        parent: Option<JobId>,
        count: usize,
        open: bool,
    },
}

/// Whether the job or anything under it is running.
fn live(jobs: &[Job], job: &Job) -> bool {
    job.running()
        || jobs
            .iter()
            .any(|j| j.parent.as_ref() == Some(&job.id) && live(jobs, j))
}

impl JobsMenu {
    pub fn new(node: NodeId) -> Self {
        Self {
            node,
            cursor: 0,
            shut: HashSet::new(),
            unfolded: HashSet::new(),
        }
    }

    /// The tree, level by level: the running ones, then a fold of the rest.
    pub fn rows<'a>(&self, jobs: &'a [Job]) -> Vec<JobRow<'a>> {
        let mut out = Vec::new();
        self.level(jobs, None, 0, &mut out);
        out
    }

    fn level<'a>(
        &self,
        jobs: &'a [Job],
        parent: Option<&JobId>,
        depth: usize,
        out: &mut Vec<JobRow<'a>>,
    ) {
        let (running, finished): (Vec<&Job>, Vec<&Job>) = jobs
            .iter()
            // One whose parent was dropped moves up to the top.
            .filter(|j| {
                let p = j
                    .parent
                    .as_ref()
                    .filter(|p| jobs.iter().any(|j| j.id == **p));
                p == parent
            })
            .partition(|j| live(jobs, j));
        for job in &running {
            self.push(jobs, job, depth, out);
        }
        if finished.is_empty() {
            return;
        }
        let key = parent.cloned();
        let open = self.unfolded.contains(&key);
        out.push(JobRow::Finished {
            depth,
            parent: key,
            count: finished.len(),
            open,
        });
        if open {
            for job in finished {
                self.push(jobs, job, depth, out);
            }
        }
    }

    fn push<'a>(&self, jobs: &'a [Job], job: &'a Job, depth: usize, out: &mut Vec<JobRow<'a>>) {
        let parent = jobs.iter().any(|j| j.parent.as_ref() == Some(&job.id));
        let open = parent.then(|| !self.shut.contains(&job.id));
        out.push(JobRow::Job {
            depth,
            job,
            open,
            live: live(jobs, job),
        });
        if open == Some(true) {
            self.level(jobs, Some(&job.id), depth + 1, out);
        }
    }
}

impl ViewState {
    /// Opens the popup of the agent in focus, or closes it.
    pub(super) fn toggle_jobs(&mut self, replica: &Replica) -> Vec<Effect> {
        if self.jobs_menu.take().is_some() {
            return Vec::new();
        }
        let Some(node) = self.focused_id(replica) else {
            return Vec::new();
        };
        if replica.jobs(&node).is_empty() {
            return Self::toast("No subagents or commands");
        }
        // The popup hangs from the header of the agent's chat.
        self.show(node.clone());
        self.jobs_menu = Some(JobsMenu::new(node));
        Vec::new()
    }

    /// Opens the job's transcript or output in a column of its own.
    pub fn show_job(&mut self, node: NodeId, job: JobId) {
        self.jobs_menu = None;
        self.show_view(node, View::Job(job));
    }

    /// Enter, or a click, on row `i` of the popup.
    pub fn pick_job_row(&mut self, i: usize, replica: &Replica) {
        let Some(menu) = &mut self.jobs_menu else {
            return;
        };
        menu.cursor = i;
        let node = menu.node.clone();
        match menu.rows(replica.jobs(&node)).get(i) {
            Some(JobRow::Job { job, .. }) => {
                let id = job.id.clone();
                self.show_job(node, id);
            }
            Some(JobRow::Finished { parent, .. }) => {
                let parent = parent.clone();
                if !menu.unfolded.remove(&parent) {
                    menu.unfolded.insert(parent);
                }
            }
            None => {}
        }
    }

    /// Shows or hides what is under row `i`.
    pub fn fold_job_row(&mut self, i: usize, open: Option<bool>, replica: &Replica) {
        let Some(menu) = &mut self.jobs_menu else {
            return;
        };
        match menu.rows(replica.jobs(&menu.node)).get(i) {
            Some(JobRow::Job { job, open: was, .. }) => {
                let Some(was) = *was else { return };
                if open.unwrap_or(!was) {
                    menu.shut.remove(&job.id);
                } else {
                    menu.shut.insert(job.id.clone());
                }
            }
            Some(JobRow::Finished {
                parent, open: was, ..
            }) => {
                let parent = parent.clone();
                if open.unwrap_or(!*was) {
                    menu.unfolded.insert(parent);
                } else {
                    menu.unfolded.remove(&parent);
                }
            }
            None => {}
        }
    }

    pub fn stop_job(node: NodeId, job: JobId) -> Vec<Effect> {
        vec![send(Command::StopJob { node, job })]
    }

    /// A key while the popup is open; it takes all of them.
    pub(super) fn press_jobs(&mut self, key: &str, replica: &Replica) -> Vec<Effect> {
        let Some(menu) = &mut self.jobs_menu else {
            return Vec::new();
        };
        let rows = menu.rows(replica.jobs(&menu.node));
        let len = rows.len();
        let at = menu.cursor.min(len.saturating_sub(1));
        match key {
            "j" | "down" => menu.cursor = (at + 1).min(len.saturating_sub(1)),
            "k" | "up" => menu.cursor = at.saturating_sub(1),
            "h" | "left" => self.fold_job_row(at, Some(false), replica),
            "l" | "right" => self.fold_job_row(at, Some(true), replica),
            "enter" => self.pick_job_row(at, replica),
            "x" => {
                if let Some(JobRow::Job {
                    job, live: true, ..
                }) = rows.get(at)
                {
                    return Self::stop_job(menu.node.clone(), job.id.clone());
                }
            }
            "escape" | "q" => self.jobs_menu = None,
            _ => {}
        }
        Vec::new()
    }
}
