//! Turns, diffs and the behaviour review.

use serde::{Deserialize, Serialize};

use crate::{ItemId, NodeId, Timestamp, TurnId};

/// One prompt and everything the agent did about it.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Turn {
    pub id: TurnId,
    pub prompt: String,
    pub summary: Option<String>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    /// What changed in the working directory, filled in when the turn ends.
    #[serde(default)]
    pub files: Vec<FileDiff>,
    /// Other agents working in the same directory, whose edits may be in here.
    #[serde(default)]
    pub shared_with: Vec<NodeId>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: String,
    #[serde(default)]
    pub old_path: Option<String>,
    pub change: FileChange,
    /// Empty for binary files.
    pub hunks: Vec<Hunk>,
    /// Names this version of the change, so that a "viewed" mark lapses when
    /// the change does. Empty in diffs recorded before it was added.
    #[serde(default)]
    pub hash: String,
}

/// Everything that changed since the last accept: what is up for review.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Changes {
    /// The snapshot the diff ends at. Deciding on the review names it.
    pub end: String,
    pub files: Vec<FileDiff>,
}

/// A file the user has marked as read, at one version of its change.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Viewed {
    pub path: String,
    /// [`FileDiff::hash`] when it was marked.
    pub hash: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: u32,
    pub new_start: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Add,
    Remove,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ReviewState {
    pub progress: ReviewProgress,
    pub verdict: Option<Verdict>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ReviewProgress {
    Generating,
    Ready {
        doc: Box<ReviewDoc>,
    },
    /// Show the plain diff instead.
    Failed {
        error: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Accepted,
    SentBack,
}

/// What the reviewing session submits. The turns tab is built from [`Turn`]s.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ReviewDoc {
    pub title: String,
    /// Cache key.
    pub diff_hash: String,
    /// The one sentence to read first.
    pub lead: String,
    pub examples: Vec<Example>,
    pub unchanged: Vec<String>,
    pub unsure: Vec<String>,
    /// The walkthrough, riskiest first.
    pub steps: Vec<Step>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Example {
    pub input: String,
    pub evidence: Evidence,
    pub before: Marked,
    pub after: Marked,
    pub code: Vec<DiffLine>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Evidence {
    /// Cites the tool call whose recorded command result shows it.
    Tested {
        command: ItemId,
    },
    Inferred,
}

/// A sentence with the part that differs picked out.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Marked {
    pub prefix: String,
    pub mark: String,
    pub suffix: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Step {
    pub title: String,
    pub reason: String,
    pub files: Vec<FileDiff>,
}
