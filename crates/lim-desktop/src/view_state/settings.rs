//! The window with what new agents get, and its rows.

use lim_core::Replica;
use lim_proto::{Command, Defaults, HarnessOption};

use super::{Effect, ViewState, send, short_path};
use crate::overlay::{Choice, DefaultField, Kind, Overlay};

/// One setting: what it can be, and what it is. An empty value is unset.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Row {
    /// The heading it is under.
    pub section: String,
    pub field: DefaultField,
    pub label: &'static str,
    pub options: Vec<Choice>,
    pub value: String,
    /// Shows every option beside the others.
    pub segmented: bool,
}

impl Row {
    /// The chosen option's label.
    pub fn shown(&self) -> String {
        let found = self.options.iter().find(|o| o.value == self.value);
        match found {
            Some(o) => o.label.clone(),
            None if self.value.is_empty() => "Not set".into(),
            None => self.value.clone(),
        }
    }
}

/// `choices` after a way to leave it unset.
fn unset<'a>(label: &str, choices: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Choice> {
    std::iter::once(Choice::new("", label))
        .chain(
            choices
                .into_iter()
                .map(|(id, label)| Choice::new(id, label)),
        )
        .collect()
}

fn pairs(choices: &[lim_proto::Choice]) -> impl Iterator<Item = (&str, &str)> {
    choices.iter().map(|c| (&*c.id, &*c.label))
}

impl ViewState {
    /// The harness a new agent starts with.
    pub(super) fn default_harness(&self) -> String {
        let chosen = self.start.defaults.harness.clone();
        chosen
            .or_else(|| self.start.harnesses.first().map(|h| h.id.clone()))
            .unwrap_or_default()
    }

    pub fn setting_rows(&self) -> Vec<Row> {
        let defaults = &self.start.defaults;
        let row = |section: &str, field, label, options, value: Option<String>| Row {
            section: section.to_owned(),
            field,
            label,
            options,
            value: value.unwrap_or_default(),
            segmented: false,
        };
        let segmented = |row: Row| Row {
            segmented: true,
            ..row
        };
        let usable: Vec<&HarnessOption> = self
            .start
            .harnesses
            .iter()
            .filter(|h| h.unavailable.is_none())
            .collect();
        let agents = || usable.iter().map(|h| (&*h.id, &*h.label));
        let yes_no = |no: &str, yes: &str| vec![Choice::new("", no), Choice::new("yes", yes)];
        let yes = |on: bool| on.then(|| "yes".to_owned());

        const MINE: &str = "When I start one";
        let mut rows = vec![
            segmented(row(
                MINE,
                DefaultField::Ask,
                "Ask me",
                yes_no("Folder and message", "Every setting"),
                yes(defaults.ask_all),
            )),
            segmented(row(
                MINE,
                DefaultField::Harness,
                "Agent",
                agents().map(|(id, label)| Choice::new(id, label)).collect(),
                Some(self.default_harness()),
            )),
            row(
                MINE,
                DefaultField::Folder,
                "Folder",
                Vec::new(),
                self.start.default_cwd.clone(),
            ),
        ];
        for h in &usable {
            let own = defaults.agents.get(&h.id).cloned().unwrap_or_default();
            let mut add = |field, label, none: &str, choices: &[lim_proto::Choice], value| {
                if !choices.is_empty() {
                    let options = unset(none, pairs(choices));
                    rows.push(row(&h.label, field, label, options, value));
                }
            };
            let id = || h.id.clone();
            add(
                DefaultField::Model(id()),
                "Model",
                "Agent's own",
                &h.models,
                own.model,
            );
            add(
                DefaultField::Mode(id()),
                "Mode",
                "Last chosen",
                &h.modes,
                own.mode,
            );
            add(
                DefaultField::Effort(id()),
                "Effort",
                "Agent's own",
                &h.efforts,
                own.effort,
            );
        }

        const OTHERS: &str = "Without me";
        rows.push(segmented(row(
            OTHERS,
            DefaultField::Spawned,
            "Started by an agent",
            yes_no("Same as parent", "My defaults"),
            yes(defaults.spawned_use_defaults),
        )));
        rows.push(row(
            OTHERS,
            DefaultField::Reviewer,
            "Reviews written by",
            unset("The reviewed agent", agents()),
            defaults.review_harness.clone(),
        ));
        let reviewer = usable
            .iter()
            .find(|h| Some(&h.id) == defaults.review_harness.as_ref());
        if let Some(h) = reviewer.filter(|h| !h.models.is_empty()) {
            rows.push(row(
                OTHERS,
                DefaultField::ReviewModel,
                "Review model",
                unset("Automatic", pairs(&h.models)),
                defaults.review_model.clone(),
            ));
        }
        rows
    }

    pub fn set_default(&mut self, field: &DefaultField, value: String) -> Vec<Effect> {
        let mut defaults: Defaults = self.start.defaults.clone();
        let chosen = Some(value).filter(|v| !v.is_empty());
        match field {
            DefaultField::Ask => defaults.ask_all = chosen.is_some(),
            DefaultField::Harness => defaults.harness = chosen,
            DefaultField::Folder => defaults.cwd = chosen,
            DefaultField::Model(h) => defaults.agents.entry(h.clone()).or_default().model = chosen,
            DefaultField::Mode(h) => defaults.agents.entry(h.clone()).or_default().mode = chosen,
            DefaultField::Effort(h) => {
                defaults.agents.entry(h.clone()).or_default().effort = chosen
            }
            DefaultField::Spawned => defaults.spawned_use_defaults = chosen.is_some(),
            DefaultField::Reviewer => {
                // The other one's models mean nothing to it.
                if defaults.review_harness != chosen {
                    defaults.review_model = None;
                }
                defaults.review_harness = chosen;
            }
            DefaultField::ReviewModel => defaults.review_model = chosen,
        }
        // Shown at once; the server's word follows.
        if let DefaultField::Folder = field {
            self.start.default_cwd = defaults.cwd.clone();
        }
        self.start.defaults = defaults.clone();
        vec![send(Command::SetDefaults { defaults })]
    }

    /// Opens the list for the row at `at`.
    pub fn open_setting(&mut self, at: usize, replica: &Replica) -> Vec<Effect> {
        let Some(row) = self.setting_rows().into_iter().nth(at) else {
            return Vec::new();
        };
        self.settings = Some(at);
        let kind = Kind::Default(row.field.clone());
        let mut overlay = Overlay::new(kind, row.label);
        if row.field == DefaultField::Folder {
            let home = std::env::var("HOME").unwrap_or_default();
            let dirs = self.directories(replica, None).into_iter();
            overlay = overlay
                .items(
                    dirs.map(|d| Choice::new(d.clone(), short_path(&d, &home)))
                        .collect(),
                )
                .hint("Used when a new agent is given no folder.");
        } else {
            overlay.sel = row
                .options
                .iter()
                .position(|o| o.value == row.value)
                .unwrap_or(0);
            overlay = overlay.items(row.options);
        }
        self.open_overlay(overlay)
    }

    /// Takes the option before or after the one chosen.
    pub(super) fn turn_setting(&mut self, at: usize, on: bool) -> Vec<Effect> {
        let Some(row) = self.setting_rows().into_iter().nth(at) else {
            return Vec::new();
        };
        let len = row.options.len();
        if len == 0 {
            return Vec::new();
        }
        let now = row.options.iter().position(|o| o.value == row.value);
        let now = now.unwrap_or(0);
        let to = if on { now + 1 } else { now + len - 1 } % len;
        self.set_default(&row.field, row.options[to].value.clone())
    }

    pub(super) fn press_settings(&mut self, key: &str, replica: &Replica) -> Vec<Effect> {
        let Some(at) = self.settings else {
            return Vec::new();
        };
        let last = self.setting_rows().len().saturating_sub(1);
        match key {
            "escape" | "q" => self.settings = None,
            "j" | "down" => self.settings = Some((at + 1).min(last)),
            "k" | "up" => self.settings = Some(at.min(last).saturating_sub(1)),
            "h" | "left" => return self.turn_setting(at, false),
            "l" | "right" => return self.turn_setting(at, true),
            "enter" | "space" => return self.open_setting(at, replica),
            _ => {}
        }
        Vec::new()
    }
}
