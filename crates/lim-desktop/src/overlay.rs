//! The one floating layer: a filtered list, a line or a few of text, or both.
//! The palette, every "pick a node" and each step of starting an agent use it.

use std::collections::HashSet;

use lim_proto::{CommentId, NodeId, ScheduleId};

/// What has been chosen so far about an agent to start.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct AgentFlow {
    pub parent: Option<NodeId>,
    pub harness: String,
    pub cwd: String,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub effort: Option<String>,
    /// Only the folder and first message are asked for; the rest can be
    /// changed beside the message.
    pub quick: bool,
    /// Picking one of those, after which the message comes back.
    pub chip: bool,
    pub prompt: String,
    /// Title and cron, when this is for a schedule.
    pub schedule: Option<(String, String)>,
    /// The schedule being changed. Each step is then the last.
    pub edit: Option<ScheduleId>,
    /// What the agent is being started for.
    pub hand: Option<Box<crate::view_state::comments::Hand>>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    Palette,
    Help,
    Jump,
    Move(NodeId),
    Title {
        parent: Option<NodeId>,
    },
    Terminal {
        parent: Option<NodeId>,
    },
    Rename(NodeId),
    /// Typed or picked from the list.
    Emoji(NodeId),
    Delete(NodeId),
    /// Asked before archiving what has something running in it.
    Archive(NodeId),
    Snooze(NodeId),
    QuickNote,
    Harness(AgentFlow),
    Dir(AgentFlow),
    Model(AgentFlow),
    Mode(AgentFlow),
    Effort(AgentFlow),
    Prompt(AgentFlow),
    ScheduleTitle(AgentFlow),
    Cron(AgentFlow),
    /// What to change about a schedule.
    Edit(AgentFlow),
    SetModel(NodeId),
    SetMode(NodeId),
    Reply(NodeId, CommentId),
    /// With the end of the changes it is about.
    SendBack(NodeId, Option<String>),
    /// Accept with comments still unsent: the changes' end and the comments.
    Accept(NodeId, Option<String>, Vec<CommentId>),
    FindFile(NodeId),
    Info,
    /// What one of the settings for new agents should be.
    Default(DefaultField),
}

impl Kind {
    /// The start this is a step of.
    pub fn flow(&self) -> Option<&AgentFlow> {
        use Kind::*;
        match self {
            Harness(f) | Dir(f) | Model(f) | Mode(f) | Effort(f) | Prompt(f) => Some(f),
            _ => None,
        }
    }
}

/// A setting for new agents; the harness's id where it is one harness's.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DefaultField {
    Ask,
    Harness,
    Folder,
    Model(String),
    Mode(String),
    Effort(String),
    Spawned,
    Reviewer,
    ReviewModel,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Choice {
    pub label: String,
    /// Muted, after the label.
    pub detail: String,
    /// Shown at the right: the keys of an action.
    pub keys: String,
    pub value: String,
}

impl Choice {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            detail: String::new(),
            keys: String::new(),
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = keys.into();
        self
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Overlay {
    pub kind: Kind,
    pub title: String,
    /// One line under the field that says what the keys do.
    pub hint: String,
    pub items: Vec<Choice>,
    /// Index into [`Overlay::filtered`].
    pub sel: usize,
    pub query: String,
    /// Values of the items unticked, in a list of things to tick.
    pub off: HashSet<String>,
}

impl Overlay {
    pub fn new(kind: Kind, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            hint: String::new(),
            items: Vec::new(),
            sel: 0,
            query: String::new(),
            off: HashSet::new(),
        }
    }

    pub fn items(mut self, items: Vec<Choice>) -> Self {
        self.items = items;
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn query(mut self, query: impl Into<String>) -> Self {
        self.query = query.into();
        self
    }

    /// Whether what is typed is itself an answer, and does not only filter.
    pub fn takes_text(&self) -> bool {
        use Kind::*;
        matches!(
            self.kind,
            Title { .. }
                | Rename(_)
                | Terminal { .. }
                | Emoji(_)
                | QuickNote
                | Dir(_)
                | Default(DefaultField::Folder)
                | Prompt(_)
                | ScheduleTitle(_)
                | Cron(_)
                | Reply(..)
                | SendBack(..)
        )
    }

    /// Several lines, with Shift-Enter for a new one.
    pub fn multiline(&self) -> bool {
        use Kind::*;
        matches!(self.kind, QuickNote | Prompt(_) | Reply(..) | SendBack(..))
    }

    /// The items that match every word typed. A free-text field lists all its
    /// suggestions until it narrows them.
    pub fn filtered(&self) -> Vec<&Choice> {
        // What is typed there is the note, not a filter.
        if self.ticks() {
            return self.items.iter().collect();
        }
        let words: Vec<String> = self
            .query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let has_all = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        let mut found: Vec<_> = self
            .items
            .iter()
            .filter(|c| has_all(&format!("{} {}", c.label, c.detail)))
            .collect();
        // What is named comes before what only mentions the words.
        found.sort_by_key(|c| !has_all(&c.label));
        found
    }

    /// Whether the items are ticked and unticked rather than picked.
    pub fn ticks(&self) -> bool {
        matches!(self.kind, Kind::SendBack(..))
    }

    /// Ticks or unticks the highlighted item.
    pub fn tick(&mut self) {
        let Some(value) = self.selected().map(|c| c.value.clone()) else {
            return;
        };
        if !self.off.remove(&value) {
            self.off.insert(value.clone());
        }
        let off = self.off.contains(&value);
        if let Some(item) = self.items.iter_mut().find(|c| c.value == value) {
            item.keys = if off { "\u{2610}" } else { "\u{2611}" }.into();
        }
    }

    pub fn selected(&self) -> Option<&Choice> {
        self.filtered().get(self.sel).copied()
    }

    pub fn set_query(&mut self, query: &str) {
        if self.query != query {
            self.query = query.to_owned();
            self.sel = 0;
        }
    }

    pub fn step(&mut self, down: bool) {
        let len = self.filtered().len();
        if len > 0 {
            self.sel = if down {
                (self.sel + 1) % len
            } else {
                (self.sel + len - 1) % len
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtering_matches_all_words_and_wraps() {
        let mut o = Overlay::new(Kind::Jump, "Go to").items(vec![
            Choice::new("a", "Add limiter").detail("Ship"),
            Choice::new("b", "Burst tests").detail("Ship"),
            Choice::new("c", "Disk cleanup").detail("Home"),
        ]);
        o.set_query("ship t");
        assert_eq!(o.filtered().len(), 2);
        o.step(false);
        assert_eq!(o.selected().unwrap().value, "b");
        o.step(true);
        assert_eq!(o.selected().unwrap().value, "a");
    }

    #[test]
    fn a_name_beats_a_mention() {
        let mut o = Overlay::new(Kind::Jump, "Go to").items(vec![
            Choice::new("agent", "Greeter").detail("Chores"),
            Choice::new("task", "Chores"),
        ]);
        o.set_query("chores");
        assert_eq!(o.selected().unwrap().value, "task");
    }
}
