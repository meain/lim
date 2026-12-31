//! Every action, where it applies and the keys that run it. The leader menu,
//! the palette, the help list and the config file all read this one table.

use std::collections::BTreeMap;

use serde::Deserialize;

/// What has the keyboard, which decides what a key means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ctx {
    Tree,
    Chat,
    Note,
    Review,
    Widget,
    /// A rendered HTML page, or its source.
    Page,
    /// A terminal that is not being typed into.
    Terminal,
    /// A subagent or a background command.
    Job,
    Dashboard,
}

macro_rules! actions {
    ($($act:ident $name:literal [$($key:literal),*] [$($ctx:ident),*] $label:literal;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Act { $($act),* }

        /// The action, its name in the config file, default keys, the contexts
        /// it is limited to (none means everywhere) and its label.
        const TABLE: &[(Act, &str, &[&str], &[Ctx], &str)] = &[
            $((Act::$act, $name, &[$($key),*], &[$(Ctx::$ctx),*], $label)),*
        ];
    };
}

actions! {
    // In the order the leader menu and the palette list them.
    NewNote "new_note" ["space c n"] [] "New note";
    NewAgent "new_agent" ["space c a"] [] "Start an agent";
    NewTerminal "new_terminal" ["space c e"] [] "New terminal";
    NewSchedule "new_schedule" ["space c s"] [] "Schedule an agent";
    QuickNote "quick_note" ["space q"] [] "Quick note";
    Palette "palette" ["space space"] [] "Command palette";
    SwitchAgent "switch_agent" ["space a"] [] "Go to an agent or note";
    PrevAgent "previous_agent" ["space tab"] [] "Previous agent";
    Home "home" ["space h"] [] "Go to the tree";
    Dashboard "dashboard" ["space d"] [] "Dashboard";
    Review "review" ["space r"] [] "Review the change";
    Schedules "schedules" ["space s"] [] "Schedules";
    Settings "settings" ["space ,"] [] "Settings for new agents";
    MoveNode "move_node" ["space m"] [] "Move to...";
    Rename "rename" ["space n", "R"] [] "Rename";
    Delete "delete" ["space D"] [] "Delete";
    Archive "archive" ["space A"] [] "Archive";
    UndoArchive "undo_archive" ["u"] [] "Undo archive";
    Archived "archived" ["space Z"] [] "Show or hide archived";
    Pin "pin" ["space p"] [] "Pin to dashboard";
    MarkRed "mark_red" ["space k r"] [] "Mark red";
    MarkGreen "mark_green" ["space k g"] [] "Mark green";
    MarkPurple "mark_purple" ["space k p"] [] "Mark purple";
    MarkTeal "mark_teal" ["space k t"] [] "Mark teal";
    MarkPink "mark_pink" ["space k i"] [] "Mark pink";
    MarkEmoji "mark_emoji" ["space k e"] [] "Mark with an emoji";
    MarkDone "mark_done" ["space k d"] [] "Mark done or not";
    Snooze "snooze" ["space k s"] [] "Snooze or wake";
    Snoozed "snoozed" ["space k z"] [] "Show or hide what is snoozed";
    MarkClear "mark_clear" ["space k x"] [] "Clear the mark";
    Interrupt "interrupt" ["space i", "I"] [] "Stop the agent";
    Resume "resume" ["space u"] [] "Resume the agent";
    Jobs "jobs" ["space b"] [] "Subagents and commands";
    SetModel "set_model" ["space o m"] [] "Change model";
    SetMode "set_mode" ["space o o"] [] "Change mode";
    Theme "theme" ["space t"] [] "Light or dark";
    Font "font" ["space f"] [] "Change reading font";
    Pair "pair" ["space l"] [] "Pair a phone";
    Reconnect "reconnect" ["space R"] [] "Reconnect";
    Help "help" ["space ?", "?"] [] "All keys";

    Find "find" ["/"] [Tree] "Find in the tree";

    Down "down" ["j", "down"] [] "Down";
    Up "up" ["k", "up"] [] "Up";
    Out "out" ["h", "left"] [] "Out, or column to the left";
    In "in" ["l", "right"] [] "In, or column to the right";
    ColumnLeft "column_left" ["H"] [] "Column to the left";
    ColumnRight "column_right" ["L"] [] "Column to the right";
    Open "open" ["enter"] [] "Open";
    NextRegion "next_region" ["tab"] [] "Next region";
    Back "back" ["escape"] [] "Back";
    NextNeed "next_need" ["n"] [] "Next that needs you";
    PrevNeed "previous_need" ["N"] [] "Previous that needs you";
    Approve "approve" ["y"] [] "Approve or accept";
    Reject "reject" ["x"] [] "Reject or send back";
    Pick1 "pick_1" ["1"] [] "Pick 1";
    Pick2 "pick_2" ["2"] [] "Pick 2";
    Pick3 "pick_3" ["3"] [] "Pick 3";
    Pick4 "pick_4" ["4"] [] "Pick 4";
    Pick5 "pick_5" ["5"] [] "Pick 5";
    Pick6 "pick_6" ["6"] [] "Pick 6";
    Pick7 "pick_7" ["7"] [] "Pick 7";
    Pick8 "pick_8" ["8"] [] "Pick 8";
    Pick9 "pick_9" ["9"] [] "Pick 9";
    CloseColumn "close" ["q"] [] "Close column";
    MoveLeft "move_left" ["<"] [] "Move column left";
    MoveRight "move_right" [">"] [] "Move column right";
    Wide "wide" ["="] [] "Widen column";
    Details "details" ["d"] [] "Show details";
    SiblingUp "sibling_up" ["K"] [Tree] "Move node up";
    SiblingDown "sibling_down" ["J"] [Tree] "Move node down";

    Input "type" ["i"] [Chat, Terminal] "Type a message or into the terminal";
    Top "top" ["g"] [Chat, Note, Review, Page, Terminal, Job] "To the start";
    Bottom "bottom" ["G"] [Chat, Note, Review, Page, Terminal, Job] "To the end";
    Expand "expand" ["o"] [Chat, Review, Job] "Show tool details or hidden lines";

    StopJob "stop_job" ["x"] [Job] "Stop this subagent or command";

    Source "source" ["s"] [Page] "Page or source";
    Reload "reload" ["r"] [Page, Terminal] "Reload, or restart";
    Browser "browser" ["b"] [Page] "Open in the browser";

    CopyDraft "copy_draft" ["Y"] [Chat, Note, Widget] "Copy the draft";

    EditNote "edit" ["e", "i"] [Note] "Write";
    Tick "tick" ["t"] [Note] "Tick or untick";
    Comment "comment" ["c"] [Note, Review, Page, Terminal] "Comment";
    Reply "reply" ["r"] [Note, Review] "Reply to comment";
    Resolve "resolve" ["v"] [Note, Review, Page] "Resolve or reopen comment";
    NextComment "next_comment" ["}"] [Note, Review, Page] "Next comment";
    PrevComment "previous_comment" ["{"] [Note, Review, Page] "Previous comment";
    SendDrafts "send_drafts" ["S"] [Note, Page] "Send the draft comments";
    ShowResolved "show_resolved" ["z"] [Note, Page] "Show or hide resolved comments";

    Tab1 "behaviour" ["1"] [Review] "Behaviour tab";
    Tab2 "changes" ["2"] [Review] "Changes tab";
    Tab3 "turns" ["3"] [Review] "Turns tab";
    PrevPage "previous_page" [","] [Review] "Previous step or turn";
    NextPage "next_page" ["."] [Review] "Next step or turn";
    NextChange "next_change" ["]"] [Review] "Next change";
    PrevChange "previous_change" ["["] [Review] "Previous change";
    NextFile "next_file" ["J"] [Review] "Next file";
    PrevFile "previous_file" ["K"] [Review] "Previous file";
    FindFile "find_file" ["f"] [Review] "Find a file";
    Viewed "viewed" ["m"] [Review] "Mark file viewed, go to the next";
    FoldFile "fold_file" ["z"] [Review] "Fold or unfold file";
    Select "select_lines" ["V"] [Review] "Select lines";
    AskNow "ask_now" ["a"] [Review] "Ask the agent about the line now";
}

impl Act {
    fn row(
        self,
    ) -> &'static (
        Act,
        &'static str,
        &'static [&'static str],
        &'static [Ctx],
        &'static str,
    ) {
        &TABLE[self as usize]
    }

    pub fn name(self) -> &'static str {
        self.row().1
    }

    pub fn label(self) -> &'static str {
        self.row().4
    }

    pub fn from_name(name: &str) -> Option<Act> {
        TABLE.iter().find(|r| r.1 == name).map(|r| r.0)
    }

    pub fn all() -> impl Iterator<Item = Act> {
        TABLE.iter().map(|r| r.0)
    }

    /// The number of a `Pick` or a review tab.
    pub fn number(self) -> Option<usize> {
        use Act::*;
        let picks = [
            Pick1, Pick2, Pick3, Pick4, Pick5, Pick6, Pick7, Pick8, Pick9,
        ];
        picks.iter().position(|p| *p == self).map(|i| i + 1)
    }
}

/// One key or several in the config file.
#[derive(Clone, Deserialize, Debug)]
#[serde(untagged)]
pub enum Keys {
    One(String),
    Many(Vec<String>),
}

/// What a key press led to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Match {
    Run(Act),
    /// The start of a sequence.
    Pending,
    None,
}

pub struct Keymap {
    /// Sequence of keys, action.
    bindings: Vec<(Vec<String>, Act)>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::new(&BTreeMap::new()).0
    }
}

impl Keymap {
    /// The defaults with the config file's replacements, and what was wrong
    /// with them.
    pub fn new(overrides: &BTreeMap<String, Keys>) -> (Self, Vec<String>) {
        let mut errors: Vec<String> = overrides
            .keys()
            .filter(|name| Act::from_name(name).is_none())
            .map(|name| format!("unknown action in [keys]: {name}"))
            .collect();
        errors.sort();
        let split = |s: &str| -> Vec<String> { s.split_whitespace().map(str::to_owned).collect() };
        let mut bindings = Vec::new();
        for (act, name, keys, ..) in TABLE {
            let keys: Vec<Vec<String>> = match overrides.get(*name) {
                Some(Keys::One(k)) => vec![split(k)],
                Some(Keys::Many(k)) => k.iter().map(|k| split(k)).collect(),
                None => keys.iter().map(|k| split(k)).collect(),
            };
            bindings.extend(
                keys.into_iter()
                    .filter(|k| !k.is_empty())
                    .map(|k| (k, *act)),
            );
        }
        // A rebound key takes its sequence from whatever had it by default.
        let rebound: Vec<(Vec<String>, Act)> = bindings
            .iter()
            .filter(|(_, a)| overrides.contains_key(a.name()))
            .cloned()
            .collect();
        bindings.retain(|(k, a)| {
            !rebound
                .iter()
                .any(|(rk, ra)| rk == k && ra != a && overlap(*a, *ra))
        });
        (Self { bindings }, errors)
    }

    fn applies(act: Act, ctx: Ctx) -> bool {
        let limited = act.row().3;
        limited.is_empty() || limited.contains(&ctx)
    }

    /// What `pressed` (the pending keys and the new one) does in `ctx`. A
    /// binding limited to this context wins over a global one.
    pub fn find(&self, ctx: Ctx, pressed: &[String]) -> Match {
        let mut found: Option<Act> = None;
        let mut pending = false;
        for (keys, act) in &self.bindings {
            if !Self::applies(*act, ctx) || !keys.starts_with(pressed) {
                continue;
            }
            if keys.len() > pressed.len() {
                pending = true;
            } else if found.is_none() || !act.row().3.is_empty() {
                found = Some(*act);
            }
        }
        match (found, pending) {
            (Some(act), _) => Match::Run(act),
            (None, true) => Match::Pending,
            (None, false) => Match::None,
        }
    }

    /// The keys shown beside an action.
    pub fn shown(&self, act: Act) -> String {
        self.bindings
            .iter()
            .find(|(_, a)| *a == act)
            .map(|(k, _)| k.iter().map(|k| pretty(k)).collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    }

    /// The keys of the shortest binding, for menus.
    pub fn shortest(&self, act: Act) -> String {
        self.bindings
            .iter()
            .filter(|(_, a)| *a == act)
            .min_by_key(|(k, _)| k.len())
            .map(|(k, _)| k.iter().map(|k| pretty(k)).collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    }

    /// The next keys after `pending`, for the which-key popup: the key and
    /// either the action it runs or what it leads to.
    pub fn next(&self, ctx: Ctx, pending: &[String]) -> Vec<(String, String)> {
        let mut rows: Vec<(String, Vec<Act>, bool)> = Vec::new();
        // In table order, which is the order actions are declared in.
        for (keys, act) in &self.bindings {
            if !Self::applies(*act, ctx)
                || keys.len() <= pending.len()
                || !keys.starts_with(pending)
            {
                continue;
            }
            let key = pretty(&keys[pending.len()]);
            let deeper = keys.len() > pending.len() + 1;
            match rows.iter_mut().find(|r| r.0 == key) {
                Some(row) => row.1.push(*act),
                None => rows.push((key, vec![*act], deeper)),
            }
        }
        rows.into_iter()
            .map(|(key, acts, deeper)| {
                let label = if !deeper {
                    acts[0].label().to_owned()
                } else {
                    match (pending.len(), key.as_str()) {
                        (1, "c") => "Create...".to_owned(),
                        (1, "k") => "Mark...".to_owned(),
                        (1, "o") => "Agent options...".to_owned(),
                        _ => format!("{}...", acts[0].label()),
                    }
                };
                (key, label)
            })
            .collect()
    }
}

/// Whether two actions can apply at the same time.
fn overlap(a: Act, b: Act) -> bool {
    let (a, b) = (a.row().3, b.row().3);
    a.is_empty() == b.is_empty() && (a.is_empty() || a.iter().any(|c| b.contains(c)))
}

pub fn pretty(key: &str) -> String {
    match key {
        "space" => "Space".into(),
        "enter" => "Enter".into(),
        "escape" => "Esc".into(),
        "tab" => "Tab".into(),
        "backspace" => "Bksp".into(),
        k => k.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn the_table_is_in_enum_order_and_names_are_unique() {
        for (i, (act, name, ..)) in TABLE.iter().enumerate() {
            assert_eq!(*act as usize, i);
            assert_eq!(Act::from_name(name), Some(*act), "{name} is used twice");
        }
    }

    #[test]
    fn no_two_actions_share_keys_in_one_context() {
        let map = Keymap::default();
        for (i, (k, a)) in map.bindings.iter().enumerate() {
            for (k2, a2) in &map.bindings[i + 1..] {
                assert!(!(k == k2 && overlap(*a, *a2)), "{a:?} and {a2:?} on {k:?}");
                // A complete binding cannot also be a prefix.
                let prefix = k.len() != k2.len() && (k.starts_with(k2) || k2.starts_with(k));
                assert!(!prefix, "{a:?} {k:?} and {a2:?} {k2:?}");
            }
        }
    }

    #[test]
    fn sequences_and_contexts() {
        let map = Keymap::default();
        assert_eq!(map.find(Ctx::Tree, &keys("space")), Match::Pending);
        assert_eq!(
            map.find(Ctx::Tree, &keys("space c a")),
            Match::Run(Act::NewAgent)
        );
        assert_eq!(map.find(Ctx::Review, &keys("1")), Match::Run(Act::Tab1));
        assert_eq!(map.find(Ctx::Chat, &keys("1")), Match::Run(Act::Pick1));
        assert_eq!(map.find(Ctx::Note, &keys("i")), Match::Run(Act::EditNote));
        assert_eq!(map.find(Ctx::Tree, &keys("i")), Match::None);
        let next = map.next(Ctx::Tree, &keys("space"));
        assert!(next.contains(&("c".into(), "Create...".into())), "{next:?}");
    }

    #[test]
    fn the_config_file_rebinds() {
        let overrides = BTreeMap::from([
            ("quick_note".to_owned(), Keys::One("Q".into())),
            ("close".to_owned(), Keys::Many(vec!["n".into()])),
            ("nonsense".to_owned(), Keys::One("z".into())),
        ]);
        let (map, errors) = Keymap::new(&overrides);
        assert_eq!(errors, ["unknown action in [keys]: nonsense"]);
        assert_eq!(map.find(Ctx::Tree, &keys("Q")), Match::Run(Act::QuickNote));
        assert_eq!(map.find(Ctx::Tree, &keys("space q")), Match::None);
        // Taking `n` away from "next that needs you".
        assert_eq!(
            map.find(Ctx::Tree, &keys("n")),
            Match::Run(Act::CloseColumn)
        );
    }
}
