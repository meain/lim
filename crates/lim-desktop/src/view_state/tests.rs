use super::comments::{self, Recipient};
use super::*;
use crate::fixture::{Fixture, LONG_CHAT};

fn col(node: &str, view: View) -> Col {
    Col {
        node: node.into(),
        view,
    }
}

/// The view over the fixture, with no window.
struct Sim {
    view: ViewState,
    replica: Replica,
    fixture: Fixture,
    keymap: Keymap,
    sent: Vec<Command>,
    toasts: Vec<String>,
    ticked: usize,
}

impl Sim {
    fn new() -> Self {
        let mut fixture = Fixture::default();
        let replica = fixture.replica();
        let mut view = ViewState::new();
        view.cols = vec![
            col("a1", View::Main),
            col("plan", View::Main),
            col("a7", View::Review),
        ];
        view.closed = HashSet::from(["home".into()]);
        Sim {
            view,
            replica,
            fixture,
            keymap: Keymap::default(),
            sent: Vec::new(),
            toasts: Vec::new(),
            ticked: 0,
        }
    }

    fn run(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Toast(t) => self.toasts.push(t),
                Effect::Tick(node, task) => {
                    self.ticked += 1;
                    let note = self.replica.note(&node).unwrap();
                    let command = Command::EditNote {
                        node,
                        base_revision: note.revision,
                        markdown: lim_core::units::tick(&note.markdown, task),
                    };
                    for envelope in self.fixture.execute(&self.replica, command) {
                        self.replica.apply(&envelope);
                    }
                }
                Effect::Send { command, open } => {
                    self.sent.push((*command).clone());
                    for envelope in self.fixture.execute(&self.replica, *command) {
                        self.replica.apply(&envelope);
                        if open && let lim_proto::Event::NodeAdded { node, .. } = &envelope.event {
                            self.view.show(node.id.clone());
                        }
                    }
                    self.view.clamp(&self.replica);
                }
                _ => {}
            }
        }
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split_whitespace() {
            let effects = self.view.press(key, &self.replica, &self.keymap);
            self.run(effects.unwrap_or_default());
        }
    }

    /// Types into the overlay and presses Enter.
    fn enter(&mut self, text: &str) {
        let overlay = self.view.overlay.as_mut().expect("an overlay");
        overlay.set_query(text);
        let effects = self.view.submit(&self.replica, &self.keymap);
        self.run(effects);
    }

    fn status(&self, id: &str) -> AgentStatus {
        let node = self.replica.node(&id.into()).unwrap();
        node.agent().unwrap().status.clone()
    }

    fn focused(&self) -> String {
        self.view.focused_id(&self.replica).unwrap().to_string()
    }

    fn cols(&self) -> Vec<&str> {
        self.view.cols.iter().map(|c| c.node.as_str()).collect()
    }

    fn node(&self, title: &str) -> &Node {
        let found = self.replica.walk().find(|(_, n)| n.title == title);
        found.expect("a node with that title").1
    }
}

#[test]
fn approve_then_answer() {
    let mut s = Sim::new();
    s.press("enter y");
    assert_eq!(s.status("a1"), AgentStatus::Running);
    s.view.act = None;
    s.view.cur = 0;
    s.press("enter 1");
    assert_eq!(s.status("a3"), AgentStatus::Running);
    assert!(s.replica.asks().is_empty());
}

#[test]
fn a_change_is_sent_back_with_a_note_and_line_comments() {
    let mut s = Sim::new();
    s.view.act = Some(2);
    s.press("2 j c");
    let Some(Writing::Line { line, ref path, .. }) = s.view.writing else {
        panic!("{:?}", s.view.writing);
    };
    assert_eq!((path.as_str(), line), ("main.go", 2));
    let effects = s.view.add_comment("keep the flush", false, &s.replica);
    s.run(effects);
    assert!(matches!(
        s.sent.last(),
        Some(Command::AddComment { to: None, .. })
    ));
    s.press("x");
    s.enter("Flush on exit");
    assert!(matches!(
        s.sent.last(),
        Some(Command::DecideReview { verdict: Verdict::SentBack, note: Some(n), .. })
            if n == "Flush on exit"
    ));
    assert_eq!(s.status("a7"), AgentStatus::Running);
}

#[test]
fn collapse_parent_and_expand() {
    let mut s = Sim::new();
    s.view.act = None;
    s.press("j j");
    assert_eq!(s.focused(), "ship");
    let rows = s.view.visible(&s.replica).len();
    s.press("h");
    assert_eq!(s.view.visible(&s.replica).len(), rows - 7);
    s.press("l");
    assert_eq!(s.view.visible(&s.replica).len(), rows);
    // h on a leaf goes to its parent.
    s.press("j h");
    assert_eq!(s.focused(), "ship");
}

#[test]
fn chat_and_review_of_one_agent_are_two_columns() {
    let mut s = Sim::new();
    s.view.show("a7".into());
    assert_eq!(s.view.cols.len(), 4);
    s.view.show_view("a7".into(), View::Review);
    assert_eq!((s.view.cols.len(), s.view.act), (4, Some(2)));
}

#[test]
fn a_column_opens_beside_the_focused_one_and_q_closes() {
    let mut s = Sim::new();
    s.view.act = Some(0);
    s.view.show("a9".into());
    assert_eq!(s.cols(), ["a1", "a9", "plan", "a7"]);
    s.press("q q");
    assert_eq!((s.cols(), s.view.act), (vec!["a1", "a7"], Some(1)));
}

#[test]
fn from_the_tree_a_column_opens_beside_the_one_left() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.view.focus_tree();
    s.view.show("a9".into());
    assert_eq!(s.cols(), ["a1", "plan", "a9", "a7"]);
}

#[test]
fn angle_brackets_move_the_focused_column() {
    let mut s = Sim::new();
    s.press(">");
    assert_eq!(s.cols(), ["a1", "plan", "a7"], "the tree has no column");
    s.press("L > >");
    assert_eq!((s.cols(), s.view.act), (vec!["plan", "a7", "a1"], Some(2)));
    s.press("> <");
    assert_eq!((s.cols(), s.view.act), (vec!["plan", "a1", "a7"], Some(1)));
}

#[test]
fn next_needing_you_cycles() {
    let mut s = Sim::new();
    s.view.cols.clear();
    s.view.act = None;
    s.press("n");
    assert_eq!(s.focused(), "a1");
    s.press("n");
    assert_eq!(s.focused(), "a3");
    s.press("N");
    assert_eq!(s.focused(), "a1");
}

#[test]
fn a_leader_sequence_waits_and_escape_drops_it() {
    let mut s = Sim::new();
    s.press("space c");
    assert_eq!(s.view.pending, ["space", "c"]);
    s.press("escape");
    assert!(s.view.pending.is_empty());
    assert_eq!(s.view.act, None, "escape only dropped the sequence");
}

#[test]
fn create_rename_move_and_delete() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.put_cursor(&"flaky".into(), &s.replica);
    s.press("space c n");
    s.enter("");
    assert!(s.view.overlay.is_some(), "a title is required");
    s.enter("Write it down");
    let id = s.node("Write it down").id.clone();
    assert_eq!(s.node("Write it down").parent, Some("flaky".into()));
    assert_eq!(s.view.active().map(|c| &c.node), Some(&id));

    s.press("R");
    assert_eq!(s.view.overlay.as_ref().unwrap().query, "Write it down");
    s.enter("Notes");
    assert_eq!(s.replica.node(&id).unwrap().title, "Notes");

    s.press("space m");
    s.enter("research: event");
    assert_eq!(s.node("Notes").parent, Some("research".into()));

    s.press("space D");
    let effects = s.view.submit(&s.replica, &s.keymap);
    s.run(effects);
    assert!(s.replica.node(&id).is_some(), "the default is to keep it");
    s.press("space D");
    s.enter("delete");
    assert!(s.replica.node(&id).is_none());
}

#[test]
fn starting_an_agent_asks_harness_directory_and_message() {
    let mut s = Sim::new();
    s.view.start = crate::backend::Demo::start_options();
    s.view.act = None;
    s.view.put_cursor(&"a1".into(), &s.replica);
    s.view.start.defaults.ask_all = true;
    s.press("space c a");
    s.enter("open");
    assert!(matches!(
        s.view.overlay.as_ref().unwrap().kind,
        Kind::Dir(_)
    ));
    s.enter("/tmp/work");
    s.enter("Fix the build");
    let Some(Command::AddNode {
        parent,
        node: NewNode::Agent(agent),
        ..
    }) = s.sent.last()
    else {
        panic!("{:?}", s.sent);
    };
    // Inside the agent the cursor was on.
    assert_eq!(parent, &Some("a1".into()));
    assert_eq!(
        (agent.harness.as_str(), agent.cwd.as_str()),
        ("opencode", "/tmp/work")
    );
    assert_eq!(agent.prompt.as_deref(), Some("Fix the build"));
}

#[test]
fn agents_hold_nodes_made_or_moved_by_hand() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.closed.clear();

    // A new note goes inside the agent, and comments on it go to that agent,
    // not to a sub-agent beside the note.
    s.view.put_cursor(&"a1".into(), &s.replica);
    s.press("space c n");
    s.enter("Findings");
    let note = s.node("Findings").id.clone();
    assert_eq!(s.node("Findings").parent, Some("a1".into()));
    s.view.act = None;

    // "Move to..." offers agents.
    s.view.put_cursor(&"a2".into(), &s.replica);
    s.press("space m");
    s.enter("Add limiter");
    assert_eq!(
        s.replica.node(&"a2".into()).unwrap().parent,
        Some("a1".into())
    );
    assert_eq!(s.replica.default_recipient(&note), Some("a1".into()));

    // So does dropping a row on one.
    let effects = s
        .view
        .drop_node("a3".into(), &"a2".into(), Place::Inside, &s.replica);
    s.run(effects);
    assert_eq!(
        s.replica.node(&"a3".into()).unwrap().parent,
        Some("a2".into())
    );

    // But not into its own subtree.
    let effects = s
        .view
        .drop_node("a1".into(), &"a3".into(), Place::Inside, &s.replica);
    assert!(effects.is_empty());
}

#[test]
fn a_schedule_needs_five_cron_fields() {
    let mut s = Sim::new();
    s.press("space c s");
    s.enter("Triage");
    s.enter("nine o'clock");
    assert!(matches!(
        s.view.overlay.as_ref().unwrap().kind,
        Kind::Cron(_)
    ));
    s.enter("30 8 * * 1-5");
    s.enter("");
    s.enter("/tmp");
    s.enter("Triage the inbox");
    let last = |s: &Sim| s.replica.schedules().last().unwrap().clone();
    assert_eq!(last(&s).cron, "30 8 * * 1-5");
    // The window opens on it, and turns it off.
    s.press("o");
    assert!(!last(&s).enabled);
    // A change asks for one thing, and keeps the rest.
    s.press("e");
    s.enter("name");
    s.enter("Morning triage");
    let changed = last(&s);
    assert_eq!(changed.title, "Morning triage");
    assert_eq!(changed.agent.prompt.as_deref(), Some("Triage the inbox"));
    assert!(!changed.enabled);
    // Without a prompt there would be nothing to do.
    s.press("e");
    s.enter("what");
    s.enter("");
    assert!(matches!(
        s.view.overlay.as_ref().unwrap().kind,
        Kind::Prompt(_)
    ));
}

#[test]
fn a_run_opens_its_agent_even_when_archived() {
    let mut s = Sim::new();
    let node = NodeId::new("a4");
    let archive = Command::SetArchived {
        node: node.clone(),
        archived: true,
    };
    s.run(vec![send(archive)]);
    s.press("space s");
    // The newest run is chosen; the one before it was skipped.
    s.press("h enter");
    assert_eq!(s.toasts.last().unwrap(), "That run was skipped");
    s.press("l enter");
    assert!(s.view.schedules.is_none());
    s.view.clamp(&s.replica);
    assert_eq!(s.focused(), "a4");
    // Its column goes when it is closed, and does not come back.
    s.press("space s r");
    assert!(matches!(s.sent.last(), Some(Command::RunSchedule { .. })));
    s.press("j");
    let picked = s.view.schedules.as_ref().unwrap();
    assert_eq!(
        picked.schedule(&s.replica).unwrap().title,
        "Dependency check"
    );
    let effects = s.view.remove_schedule(&s.replica);
    s.run(effects);
    assert_eq!(s.replica.schedules().len(), 2);
}

#[test]
fn the_mode_last_used_is_offered_first() {
    let mut s = Sim::new();
    s.view.start = crate::backend::Demo::start_options();
    s.view.start.defaults.ask_all = true;
    s.press("space c a");
    s.enter("claude");
    s.enter("/tmp");
    s.enter("Opus");
    let overlay = s.view.overlay.as_ref().unwrap();
    assert!(matches!(overlay.kind, Kind::Mode(_)));
    assert_eq!(overlay.selected().unwrap().value, "auto");
    let effects = s.view.submit(&s.replica, &s.keymap);
    s.run(effects);
    s.enter("High");
    s.enter("go");
    let Some(Command::AddNode {
        node: NewNode::Agent(agent),
        ..
    }) = s.sent.last()
    else {
        panic!("{:?}", s.sent.last());
    };
    assert_eq!(agent.mode.as_deref(), Some("auto"));
}

#[test]
fn palette_runs_an_action() {
    let mut s = Sim::new();
    s.view.act = None;
    s.press("space space");
    s.enter("quick");
    s.enter("Buy milk");
    assert_eq!(
        s.sent.last(),
        Some(&Command::QuickNote {
            text: "Buy milk".into()
        })
    );
}

#[test]
fn an_agents_thread_marks_a_note_that_is_not_looked_at() {
    let mut s = Sim::new();
    s.view.act = Some(0);
    s.view.commented("plan".into());
    assert!(s.view.unseen.contains("plan"));
    s.view.unseen.clear();
    s.view.act = Some(1);
    s.view.commented("plan".into());
    assert!(s.view.unseen.is_empty());
}

#[test]
fn comment_on_a_paragraph_goes_to_the_agent_beside_it() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("j j c");
    let Some(Writing::Block { node, anchor, .. }) = &s.view.writing else {
        panic!("{:?}", s.view.writing);
    };
    assert_eq!(*node, "plan".into());
    assert!(anchor.quote().starts_with("Each workspace"), "{anchor:?}");
    let effects = s.view.add_comment("shorter window?", false, &s.replica);
    s.run(effects);
    let comments = s.replica.content(&"plan".into()).unwrap().comments();
    assert_eq!(comments.len(), 2);
    assert_eq!(s.replica.items(&"a1".into()).len(), LONG_CHAT + 1);
    s.press("v");
    let comments = s.replica.content(&"plan".into()).unwrap().comments();
    assert!(comments.iter().any(|c| c.resolved));
}

#[test]
fn agents_at_the_top_are_beside_a_note_there() {
    let mut s = Sim::new();
    let mut agent = s.replica.node(&"a1".into()).unwrap().clone();
    agent.id = "top".into();
    agent.parent = None;
    let added = Event::NodeAdded {
        node: agent,
        index: None,
    };
    apply(&mut s, added);
    let near = comments::nearby(&s.replica, &"flaky".into());
    // After its own, as a note further down lists them.
    assert_eq!(near, ["a3".into(), "a4".into(), "top".into()]);
}

#[test]
fn the_recipient_is_picked_in_the_box() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("j j c");
    let choices = s.view.box_choices(&s.replica);
    let first = s.view.picker().unwrap().to.clone();
    assert_eq!(choices[0].to, first);
    assert_eq!(choices.last().unwrap().to, Recipient::Nobody);
    s.view.picker().unwrap().step(&choices, false);
    assert_eq!(s.view.picker().unwrap().to, Recipient::Nobody);
    let effects = s.view.add_comment("later", false, &s.replica);
    let Some(Effect::Send { command, .. }) = effects.first() else {
        panic!("{effects:?}");
    };
    assert!(matches!(**command, Command::AddComment { to: None, .. }));
}

#[test]
fn a_new_agent_is_given_the_comment_and_giving_up_keeps_it() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("j j c");
    s.view.picker().unwrap().to = Recipient::New;
    let effects = s.view.add_comment("why?", false, &s.replica);
    s.run(effects);
    assert!(s.view.overlay.is_some());
    let effects = s.view.close_overlay();
    assert!(
        matches!(&effects[..], [Effect::RestoreComment(text)] if text == "why?"),
        "{effects:?}"
    );
    assert!(matches!(s.view.writing, Some(Writing::Block { .. })));
}

#[test]
fn threads_on_one_paragraph_are_answered_and_resolved_apart() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("j j c");
    let effects = s.view.add_comment("and per user?", false, &s.replica);
    s.run(effects);
    let at = |s: &Sim| s.view.comment_at_cursor(&s.replica).map(|c| c.text.clone());
    assert_eq!(
        at(&s).as_deref(),
        Some("Why per workspace and not per user?")
    );
    s.press("}");
    assert_eq!(at(&s).as_deref(), Some("and per user?"));
    s.press("r");
    assert!(matches!(s.view.writing, Some(Writing::Reply { .. })));
    let effects = s.view.add_comment("still there?", false, &s.replica);
    s.run(effects);
    let replies = |s: &Sim| -> Vec<usize> {
        let comments = s.replica.content(&"plan".into()).unwrap().comments();
        comments.iter().map(|c| c.replies.len()).collect()
    };
    assert_eq!(replies(&s), [1, 1]);
    s.press("v");
    let resolved = |s: &Sim| -> Vec<bool> {
        let comments = s.replica.content(&"plan".into()).unwrap().comments();
        comments.iter().map(|c| c.resolved).collect()
    };
    assert_eq!(resolved(&s), [false, true]);
    // Shown again, it is listed under the note and can be reopened.
    s.press("z }");
    assert_eq!(at(&s).as_deref(), Some("and per user?"));
    s.press("v");
    assert_eq!(resolved(&s), [false, false]);
}

#[test]
fn drafts_go_to_an_agent_in_one_prompt() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    for text in ["one", "two"] {
        s.press("j c");
        s.view.picker().unwrap().to = Recipient::Nobody;
        let effects = s.view.add_comment(text, false, &s.replica);
        s.run(effects);
    }
    s.press("S");
    assert_eq!(s.view.bar_open(), Some(&"plan".into()));
    let effects = s.view.send_drafts(&s.replica, "plan".into());
    let Some(Effect::Send { command, .. }) = effects.first() else {
        panic!("{effects:?}");
    };
    assert!(matches!(
        &**command,
        Command::SendComments { comments, .. } if comments.len() == 2
    ));
    s.run(effects);
    assert!(comments::drafts(&s.replica, &"plan".into()).is_empty());
}

#[test]
fn a_comment_is_about_the_words_selected() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("j j");
    let markdown = s.replica.note(&"plan".into()).unwrap().markdown.clone();
    let start = markdown.find("20 invites").unwrap();
    s.view.phrase = Some(Phrase {
        node: "plan".into(),
        unit: 2,
        start,
        quote: "20 invites".into(),
    });
    s.press("c");
    let Some(Writing::Block { anchor, .. }) = &s.view.writing else {
        panic!("{:?}", s.view.writing);
    };
    assert_eq!(anchor.quote(), "20 invites");
    // The next one, with nothing selected, is about the whole paragraph.
    s.view.writing = None;
    s.press("c");
    let Some(Writing::Block { anchor, .. }) = &s.view.writing else {
        panic!("{:?}", s.view.writing);
    };
    assert!(anchor.quote().starts_with("Each workspace"));
}

#[test]
fn a_step_is_ticked_and_a_comment_on_lost_text_stays_reachable() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("t");
    assert_eq!(s.replica.note(&"plan".into()).unwrap().revision, 1);
    s.press("j j j j j j j t");
    assert_eq!(s.ticked, 1);
    let note = s.replica.note(&"plan".into()).unwrap();
    assert!(note.markdown.contains("- [x] check the bucket"));
    assert!(note.markdown.contains("- [ ] test bursts"));
    // The text of the comment goes: it is the last stop.
    let markdown = note.markdown.replace("**20 invites an hour**", "a few");
    s.run(vec![Effect::Send {
        command: Box::new(Command::EditNote {
            node: "plan".into(),
            base_revision: 2,
            markdown,
        }),
        open: false,
    }]);
    s.press("j j j j j v");
    let comments = s.replica.content(&"plan".into()).unwrap().comments();
    assert!(comments.iter().all(|c| c.resolved));
}

#[test]
fn widget_buttons_talk_to_the_agent_beside_it() {
    let mut s = Sim::new();
    s.press("space d");
    assert!(s.view.dashboard);
    assert_eq!(s.focused(), "load");
    s.press("1");
    assert!(matches!(
        s.sent.last(),
        Some(Command::Prompt { node, text })
            if node.as_str() == "a1" && text == "Run the load test again."
    ));
    s.press("escape");
    assert!(!s.view.dashboard);
}

#[test]
fn a_typed_message_answers_a_question_that_takes_text() {
    let mut s = Sim::new();
    let ask = AskOpened::free_text(&mut s);
    let effects = ViewState::submit_message("a9".into(), " the third ", &s.replica);
    assert!(matches!(
        &effects[..],
        [Effect::Send { command, .. }]
            if **command == Command::Answer { ask, answer: Answer::Text { text: "the third".into() } }
    ));
}

struct AskOpened;

impl AskOpened {
    fn free_text(s: &mut Sim) -> AskId {
        let ask = Ask {
            id: "q".into(),
            agent: "a9".into(),
            at: Timestamp(0),
            kind: AskKind::Question {
                question: "Which?".into(),
                options: Vec::new(),
                free_text: true,
            },
        };
        let envelope = s.fixture.stamp(Event::AskOpened { ask });
        s.replica.apply(&envelope);
        "q".into()
    }
}

#[test]
fn removed_nodes_leave_their_columns() {
    let mut s = Sim::new();
    s.view.act = Some(2);
    s.run(vec![Effect::Send {
        command: Box::new(Command::RemoveNode {
            node: "ship".into(),
        }),
        open: false,
    }]);
    assert_eq!(s.cols(), ["a7"]);
    assert_eq!(s.view.act, Some(0));
}

#[test]
fn a_long_directory_keeps_its_end() {
    use super::short_path;
    assert_eq!(short_path("/home/a/src/lim", "/home/a"), "~/src/lim");
    assert_eq!(short_path("/home/abc", "/home/a"), "/home/abc");
    let long = format!("/{}/one/two/three", "x".repeat(60));
    assert_eq!(short_path(&long, ""), ".../one/two/three");
}

#[test]
fn archived_rows_hide_and_show_where_they_were() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.closed.clear();
    let rows = |s: &Sim| -> Vec<(usize, NodeId)> {
        let rows = s.view.visible(&s.replica);
        rows.iter().map(|(d, n)| (*d, n.id.clone())).collect()
    };
    let all = rows(&s);
    s.view.put_cursor(&"ship".into(), &s.replica);
    s.press("space A");
    if s.view.overlay.is_some() {
        s.enter("archive");
    }
    assert!(
        s.replica.node(&"ship".into()).is_some(),
        "nothing is deleted"
    );
    assert!(rows(&s).len() < all.len());
    assert!(s.view.cols.iter().all(|c| !s.replica.is_archived(&c.node)));
    s.press("space Z");
    assert_eq!(rows(&s), all);
    // The same key on the archived row brings it back.
    s.view.put_cursor(&"ship".into(), &s.replica);
    s.press("space A");
    assert!(!s.replica.is_archived(&"ship".into()));
    s.press("space Z");
    assert_eq!(rows(&s), all);
}

#[test]
fn an_archived_node_opens_only_while_archived_rows_show() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.closed.clear();
    s.view.put_cursor(&"plan".into(), &s.replica);
    s.press("space A");
    assert!(!s.cols().contains(&"plan"));
    s.press("space Z");
    s.view.put_cursor(&"plan".into(), &s.replica);
    s.press("enter");
    s.view.clamp(&s.replica);
    assert!(s.cols().contains(&"plan"));
    s.view.act = None;
    s.press("space Z");
    assert!(!s.cols().contains(&"plan"));
}

#[test]
fn a_dropped_row_goes_above_below_or_inside() {
    let mut s = Sim::new();
    s.view.closed.clear();
    let kids = |s: &Sim, id: &str| s.replica.children(Some(&id.into())).to_vec();
    let first = kids(&s, "ship")[0].clone();
    let last = kids(&s, "ship").last().unwrap().clone();
    let effects = s
        .view
        .drop_node(last.clone(), &first, Place::Above, &s.replica);
    s.run(effects);
    assert_eq!(kids(&s, "ship")[..2], [last.clone(), first.clone()]);
    let effects = s
        .view
        .drop_node(last.clone(), &first, Place::Below, &s.replica);
    s.run(effects);
    assert_eq!(kids(&s, "ship")[..2], [first, last.clone()]);
    let effects = s
        .view
        .drop_node(last.clone(), &"research".into(), Place::Inside, &s.replica);
    s.run(effects);
    assert!(kids(&s, "research").contains(&last));
    // Never into its own subtree.
    let effects = s.view.drop_node(
        "ship".into(),
        &kids(&s, "ship")[0],
        Place::Inside,
        &s.replica,
    );
    assert!(effects.is_empty());
}

/// The review of the fixture's agent, on its changes tab.
fn reviewing() -> Sim {
    let mut s = Sim::new();
    s.view.act = Some(2);
    s.press("2");
    s
}

/// The path and new line number under the diff cursor.
fn here(s: &Sim) -> (String, Option<u32>) {
    let col = col("a7", View::Review);
    let doc = s.view.doc(&s.replica, &col);
    let stop = doc.resolve(s.view.state(&col).at.as_ref());
    let path = doc.files[doc.file_at(stop).unwrap()].path.clone();
    (path, doc.line_at(stop).and_then(|l| l.new))
}

fn apply(s: &mut Sim, event: Event) {
    let envelope = s.fixture.stamp(event);
    s.replica.apply(&envelope);
}

/// One modified file with a change at line 10 and another at line 30, out of 40.
fn two_hunks(end: &str) -> Event {
    let line = |kind, text: &str| DiffLine {
        kind,
        text: text.into(),
    };
    let hunk = |at: u32, new: &str| Hunk {
        old_start: at - 3,
        new_start: at - 3,
        lines: (at - 3..at)
            .map(|n| line(LineKind::Context, &format!("line {n}")))
            .chain([
                line(LineKind::Remove, "let limit = 100;"),
                line(LineKind::Add, new),
            ])
            .chain((at + 1..at + 4).map(|n| line(LineKind::Context, &format!("line {n}"))))
            .collect(),
    };
    Event::ChangesChanged {
        node: "a7".into(),
        changes: Changes {
            end: end.into(),
            files: vec![FileDiff {
                path: "limit.rs".into(),
                old_path: None,
                change: FileChange::Modified,
                hunks: vec![hunk(10, "let limit = 20;"), hunk(30, "let limit = 5;")],
                hash: end.into(),
            }],
        },
    }
}

#[test]
fn the_diff_is_one_document_moved_through_by_change_file_and_step() {
    let mut s = reviewing();
    // Steps in the walkthrough's order.
    assert_eq!(here(&s), ("main.go".into(), Some(1)));
    s.press("J");
    assert_eq!(here(&s).0, "telemetry.go");
    s.press("J");
    assert_eq!(here(&s).0, "client.go");
    s.press("J");
    assert_eq!(here(&s).0, "client.go", "there is no fourth file");
    s.press("K");
    assert_eq!(here(&s).0, "telemetry.go");
    s.press(",");
    assert_eq!(here(&s).0, "main.go");
    s.press(".");
    assert_eq!(here(&s).0, "telemetry.go");
    s.press("g ]");
    // The first change of main.go is at its first line, so this is the next.
    assert_eq!(here(&s).0, "telemetry.go");
    s.press("[");
    assert_eq!(here(&s).0, "main.go");
    s.press("G");
    assert_eq!(here(&s).0, "client.go");
}

#[test]
fn marking_a_file_viewed_folds_it_and_goes_to_the_next() {
    let mut s = reviewing();
    s.press("m");
    assert!(matches!(
        s.sent.last(),
        Some(Command::SetViewed { path, hash: Some(_), .. }) if path == "main.go"
    ));
    assert_eq!(here(&s).0, "telemetry.go");
    let doc = s.view.doc(&s.replica, &col("a7", View::Review));
    assert!(doc.files[0].viewed && doc.files[0].folded);
    // Its header can still be reached, unfolded and unmarked.
    s.press("K");
    assert_eq!(here(&s), ("main.go".into(), None));
    s.press("z");
    s.press("j");
    assert_eq!(here(&s).0, "main.go");
    s.press("m");
    assert!(matches!(
        s.sent.last(),
        Some(Command::SetViewed { hash: None, .. })
    ));
}

#[test]
fn a_mark_lapses_when_the_file_changes() {
    let mut s = reviewing();
    apply(&mut s, two_hunks("one"));
    s.press("m");
    let col = col("a7", View::Review);
    assert!(s.view.doc(&s.replica, &col).files[0].viewed);
    apply(&mut s, two_hunks("two"));
    assert!(!s.view.doc(&s.replica, &col).files[0].viewed);
}

#[test]
fn a_selection_is_commented_as_a_range_and_can_be_asked_now() {
    let mut s = reviewing();
    s.press("j V k c");
    let effects = s.view.add_comment("why both?", false, &s.replica);
    s.run(effects);
    let Some(Command::AddComment {
        anchor: Anchor::Line {
            line, end, quote, ..
        },
        to: None,
        ..
    }) = s.sent.last()
    else {
        panic!("{:?}", s.sent.last());
    };
    assert_eq!((*line, *end, quote.lines().count()), (1, Some(2), 2));
    // The selection is gone, and the cursor finds the comment from either end.
    assert!(s.view.state(&col("a7", View::Review)).mark.is_none());
    assert!(s.view.comment_at_cursor(&s.replica).is_some());
    s.press("j");
    assert!(s.view.comment_at_cursor(&s.replica).is_some());
    s.press("g }");
    assert!(s.view.comment_at_cursor(&s.replica).is_some());

    s.press("G a");
    let effects = s.view.add_comment("why?", false, &s.replica);
    s.run(effects);
    assert!(matches!(
        s.sent.last(),
        Some(Command::AddComment { to: Some(to), .. }) if to.as_str() == "a7"
    ));
}

#[test]
fn escape_drops_a_selection_before_leaving_the_column() {
    let mut s = reviewing();
    s.press("V escape");
    assert_eq!(s.view.act, Some(2));
    s.press("escape");
    assert_eq!(s.view.act, None);
}

#[test]
fn send_back_sends_only_the_ticked_comments() {
    let mut s = reviewing();
    for text in ["keep", "nit"] {
        s.press("c");
        let effects = s.view.add_comment(text, false, &s.replica);
        s.run(effects);
        s.press("j");
    }
    s.press("x");
    let overlay = s.view.overlay.as_mut().unwrap();
    assert_eq!(overlay.items.len(), 2);
    overlay.step(true);
    overlay.tick();
    s.enter("two things");
    let Some(Command::DecideReview {
        comments: Some(ids),
        end: Some(end),
        ..
    }) = s.sent.last()
    else {
        panic!("{:?}", s.sent.last());
    };
    assert_eq!((ids.len(), end.as_str()), (1, "fixture"));
    let left = diff::unsent(&s.replica, &"a7".into());
    assert_eq!(left.iter().map(|c| &*c.text).collect::<Vec<_>>(), ["nit"]);
}

#[test]
fn accepting_with_unsent_comments_asks_what_to_do_with_them() {
    let mut s = reviewing();
    s.press("c");
    let effects = s.view.add_comment("later", false, &s.replica);
    s.run(effects);
    s.press("y");
    let items = &s.view.overlay.as_ref().expect("asked").items;
    assert_eq!(items.len(), 3);
    s.view.overlay.as_mut().unwrap().step(true);
    s.enter("");
    assert!(matches!(
        s.sent.last(),
        Some(Command::DecideReview { verdict: Verdict::Accepted, comments: Some(c), .. })
            if c.is_empty()
    ));
    assert!(diff::line_comments(&s.replica, &"a7".into()).is_empty());
}

#[test]
fn changes_that_moved_are_not_accepted_unseen() {
    let mut s = reviewing();
    apply(&mut s, two_hunks("one"));
    s.press("j");
    apply(&mut s, two_hunks("two"));
    let col = col("a7", View::Review);
    assert!(s.view.moved_on(&col, &s.replica));
    s.press("y");
    assert!(
        s.sent
            .iter()
            .all(|c| !matches!(c, Command::DecideReview { .. }))
    );
    assert!(s.toasts.last().unwrap().contains("moved"));
    s.press("y");
    assert!(matches!(
        s.sent.last(),
        Some(Command::DecideReview { end: Some(end), .. }) if end == "two"
    ));
}

#[test]
fn hidden_lines_open_once_the_file_is_read() {
    let mut s = reviewing();
    apply(&mut s, two_hunks("one"));
    let col = col("a7", View::Review);
    let gaps = |s: &Sim| {
        let doc = s.view.doc(&s.replica, &col);
        let rows = doc.rows.iter();
        rows.filter_map(|r| match r {
            diff::Row::Gap { hidden, .. } => Some(*hidden),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    // Above the first change, between the two, and whatever is below.
    assert_eq!(gaps(&s), [Some(6), Some(13), None]);
    s.press("] o");
    let file: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
    s.replica
        .put_file(&"a7".into(), "limit.rs".into(), "one", file);
    assert_eq!(gaps(&s), [Some(13), Some(7)]);
    // The cursor stayed on the line it was on.
    assert_eq!(here(&s), ("limit.rs".into(), None));
}

#[test]
fn a_comment_on_a_line_that_changed_is_listed_as_outdated() {
    let mut s = reviewing();
    apply(&mut s, two_hunks("one"));
    s.press("] j c");
    let effects = s.view.add_comment("too low", false, &s.replica);
    s.run(effects);
    let col = col("a7", View::Review);
    assert!(s.view.doc(&s.replica, &col).outdated.is_empty());
    let Event::ChangesChanged { node, mut changes } = two_hunks("two") else {
        unreachable!()
    };
    changes.files[0].hunks[0].lines[4].text = "let limit = 50;".into();
    apply(&mut s, Event::ChangesChanged { node, changes });
    let doc = s.view.doc(&s.replica, &col);
    assert_eq!(doc.outdated.len(), 1);
    // It can still be reached and resolved.
    s.press("g k k k {");
    s.press("v");
    assert!(matches!(
        s.sent.last(),
        Some(Command::ResolveComment { .. })
    ));
}

#[test]
fn the_finder_jumps_to_a_file() {
    let mut s = reviewing();
    s.press("f");
    s.enter("client");
    assert_eq!(here(&s).0, "client.go");
}

#[test]
fn a_diff_of_thousands_of_lines_is_whole() {
    let mut s = reviewing();
    let lines = (0..5_000)
        .map(|n| DiffLine {
            kind: LineKind::Add,
            text: format!("line {n}"),
        })
        .collect();
    apply(
        &mut s,
        Event::ChangesChanged {
            node: "a7".into(),
            changes: Changes {
                end: "big".into(),
                files: vec![FileDiff {
                    path: "big.rs".into(),
                    old_path: None,
                    change: FileChange::Added,
                    hunks: vec![Hunk {
                        old_start: 0,
                        new_start: 1,
                        lines,
                    }],
                    hash: "big".into(),
                }],
            },
        },
    );
    s.press("G");
    assert_eq!(here(&s), ("big.rs".into(), Some(5_000)));
}

#[test]
fn a_page_has_its_own_keys_and_reads_as_source_on_request() {
    let mut s = Sim::new();
    s.view.show("report".into());
    let col = col("report", View::Main);
    assert_eq!(column_kind(&s.replica, &col), ColumnKind::Page);
    assert_eq!(s.view.ctx(&s.replica), Ctx::Page);

    s.press("s");
    assert!(s.view.state(&col).source);
    s.press("s");
    assert!(!s.view.state(&col).source);

    let mut press = |key| s.view.press(key, &s.replica, &s.keymap).unwrap();
    assert_eq!(press("r"), vec![Effect::ReloadPage(col.clone())]);
    assert_eq!(press("b"), vec![Effect::OpenInBrowser(col.clone())]);
    assert_eq!(press("G"), vec![Effect::ScrollEnd(true)]);
    assert_eq!(press("j"), vec![Effect::Scroll(60.)]);

    // There is no editor for a page.
    let effects = s.view.press("e", &s.replica, &s.keymap);
    assert!(!matches!(effects.as_deref(), Some([Effect::Write(..)])));
}

#[test]
fn a_markdown_artifact_takes_comments_and_is_not_written_in() {
    let mut s = Sim::new();
    s.view.show("rollout-plan".into());
    let col = col("rollout-plan", View::Main);
    assert_eq!(column_kind(&s.replica, &col), ColumnKind::Note);
    for key in ["e", "enter"] {
        let effects = s.view.press(key, &s.replica, &s.keymap);
        assert!(!matches!(effects.as_deref(), Some([Effect::Write(..)])));
    }
    s.press("j c");
    s.view.picker().unwrap().to = Recipient::Nobody;
    let effects = s.view.add_comment("which workspaces?", false, &s.replica);
    s.run(effects);
    let node = "rollout-plan".into();
    assert_eq!(comments::drafts(&s.replica, &node).len(), 1);
    s.press("v");
    assert!(comments::drafts(&s.replica, &node).is_empty());
    // Its checkboxes are the publisher's.
    s.press("j space");
    assert_eq!(s.ticked, 0);
}

#[test]
fn marking_keeps_colour_and_emoji_apart_until_cleared() {
    let mut sim = Sim::new();
    let id = sim.focused();
    let mark = |sim: &Sim| sim.replica.node(&id.as_str().into()).unwrap().mark.clone();

    sim.press("space k g");
    assert_eq!(mark(&sim).color, Some(lim_proto::MarkColor::Green));
    sim.press("space k e");
    sim.enter("fire");
    assert_eq!(mark(&sim).emoji.as_deref(), Some("\u{1f525}"));
    // One that is not offered, over the old one.
    sim.press("space k e");
    sim.enter("\u{1f989}");
    assert_eq!(mark(&sim).emoji.as_deref(), Some("\u{1f989}"));
    assert_eq!(mark(&sim).color, Some(lim_proto::MarkColor::Green));
    // A word that names none leaves the box open.
    sim.press("space k e");
    sim.enter("urgent");
    assert!(sim.view.overlay.is_some());
    assert_eq!(mark(&sim).emoji.as_deref(), Some("\u{1f989}"));
    sim.press("escape");
    sim.press("space k x");
    assert!(mark(&sim).is_empty());
}

#[test]
fn the_tree_follows_the_focused_column() {
    let mut s = Sim::new();
    let marked = |s: &Sim| s.view.items(&s.replica)[s.view.cur].to_string();
    for (i, node) in [(0, "a1"), (1, "plan"), (2, "a7")] {
        s.view.act = Some(i);
        s.view.follow(&s.replica);
        assert_eq!(marked(&s), node);
    }
    // A column inside a folded node is unfolded to.
    s.view.closed = s.replica.path(&"a1".into())[..1]
        .iter()
        .map(|n| n.id.clone())
        .collect();
    s.view.act = Some(0);
    assert!(s.view.follow(&s.replica));
    assert_eq!(marked(&s), "a1");
    // Folding it again leaves it folded, with the parent marked.
    let parent = s
        .replica
        .node(&"a1".into())
        .unwrap()
        .parent
        .clone()
        .unwrap();
    s.view.closed.insert(parent.clone());
    assert!(!s.view.follow(&s.replica));
    assert_eq!(marked(&s), parent.to_string());
}

#[test]
fn a_new_node_or_a_finished_turn_is_unseen_until_opened() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.notice(&s.replica);
    assert!(s.view.unseen.is_empty(), "the first look is the baseline");

    let status = |s: &mut Sim, status| {
        let node = "a1".into();
        let event = lim_proto::Event::AgentStatusChanged { node, status };
        let envelope = s.fixture.stamp(event);
        s.replica.apply(&envelope);
        s.view.notice(&s.replica);
    };
    status(&mut s, AgentStatus::Running);
    assert!(s.view.unseen.is_empty());
    status(&mut s, AgentStatus::Idle);
    assert!(s.view.unseen.contains("a1"));
    s.view.show("a1".into());
    let command = s.view.look(&s.replica).unwrap();
    assert!(s.view.unseen.is_empty());
    // Until the server has it, the agent still counts as unread there.
    s.view.notice(&s.replica);
    assert!(s.view.unseen.is_empty());
    s.run(vec![send(command)]);
    assert!(
        !s.replica
            .node(&"a1".into())
            .unwrap()
            .agent()
            .unwrap()
            .unread()
    );

    // Nothing is marked while it is being looked at.
    status(&mut s, AgentStatus::Running);
    status(&mut s, AgentStatus::Idle);
    assert!(s.view.look(&s.replica).is_some());
    assert!(s.view.look(&s.replica).is_none());

    // Read on another device, it is read here.
    s.view.act = None;
    status(&mut s, AgentStatus::Running);
    status(&mut s, AgentStatus::Idle);
    assert!(s.view.unseen.contains("a1"));
    let (node, turns) = ("a1".into(), 3);
    s.run(vec![send(Command::MarkSeen { node, turns })]);
    s.view.notice(&s.replica);
    assert!(s.view.unseen.is_empty());

    s.run(vec![send(Command::QuickNote { text: "hm".into() })]);
    s.view.notice(&s.replica);
    assert!(!s.view.unseen.is_empty());
}

#[test]
fn only_what_a_key_changed_is_drawn_again() {
    let mut s = Sim::new();
    let some = |tree, columns: &[Col]| Changed::Some {
        tree,
        columns: columns.to_vec(),
    };
    let (chat, plan) = (col("a1", View::Main), col("plan", View::Main));
    s.view.act = Some(0);
    let mut after = |keys: &str| {
        let before = s.view.clone();
        s.press(keys);
        s.view.changed_since(&before)
    };
    assert_eq!(after("k"), some(false, &[]), "a chat scrolls");
    assert_eq!(after("l"), some(true, &[chat.clone(), plan.clone()]));
    assert_eq!(after("j"), some(false, std::slice::from_ref(&plan)));
    assert_eq!(after("d"), Changed::All, "details show in every column");
    assert_eq!(after("q"), Changed::All);
}

#[test]
fn a_diff_is_built_again_only_when_it_changed() {
    let mut s = reviewing();
    let review = col("a7", View::Review);
    let doc = |s: &Sim| s.view.doc(&s.replica, &review);
    let first = doc(&s);
    s.press("j");
    assert!(Rc::ptr_eq(&first, &doc(&s)), "the cursor is not part of it");
    s.press("z");
    let folded = doc(&s);
    assert_ne!(first.rows, folded.rows);
    let (path, hash) = (first.files[0].path.clone(), first.files[0].hash.clone());
    apply(
        &mut s,
        Event::FileViewed {
            node: "a7".into(),
            path,
            hash: Some(hash),
        },
    );
    assert!(!Rc::ptr_eq(&folded, &doc(&s)));
}

#[test]
fn starting_asks_for_the_folder_and_message_only() {
    let mut s = Sim::new();
    s.view.start = crate::backend::Demo::start_options();
    s.view.start.defaults.agents.insert(
        "claude-code".into(),
        lim_proto::AgentDefaults {
            model: Some("opus".into()),
            ..Default::default()
        },
    );
    s.press("space c a");
    s.enter("/tmp");
    // A chip keeps the message, and Escape brings it back.
    s.view.overlay.as_mut().unwrap().set_query("Fix it");
    let effects = s.view.open_chip(1);
    s.run(effects);
    let effects = s.view.close_overlay();
    s.run(effects);
    assert_eq!(s.view.overlay.as_ref().unwrap().query, "Fix it");
    let effects = s.view.open_chip(3);
    s.run(effects);
    s.enter("high");
    s.enter("Fix it");
    let Some(Command::AddNode {
        node: NewNode::Agent(agent),
        ..
    }) = s.sent.last()
    else {
        panic!("{:?}", s.sent.last());
    };
    assert_eq!(agent.harness, "claude-code");
    assert_eq!(agent.model.as_deref(), Some("opus"));
    assert_eq!(agent.mode.as_deref(), Some("auto"));
    assert_eq!(agent.effort.as_deref(), Some("high"));
}

#[test]
fn settings_are_changed_from_their_window() {
    let mut s = Sim::new();
    s.view.start = crate::backend::Demo::start_options();
    s.view.act = None;
    s.press("space ,");
    // Ask me, then the agent.
    s.press("l");
    assert!(s.view.start.defaults.ask_all);
    s.press("j l");
    assert_eq!(s.view.start.defaults.harness.as_deref(), Some("opencode"));
    assert!(matches!(s.sent.last(), Some(Command::SetDefaults { .. })));
    s.press("j enter");
    s.enter("/srv/code");
    assert_eq!(s.view.start.defaults.cwd.as_deref(), Some("/srv/code"));
    s.press("j enter");
    s.enter("Sonnet");
    let claude = &s.view.start.defaults.agents["claude-code"];
    assert_eq!(claude.model.as_deref(), Some("sonnet"));
    s.press("escape");
    assert!(s.view.settings.is_none());
}

#[test]
fn find_jumps_between_matches_and_unfolds_to_them() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.open_find(&s.replica);
    s.view.find_typed("RESEARCH stor", &s.replica);
    let on = |s: &Sim| s.view.focused_id(&s.replica).unwrap();
    assert_eq!(on(&s), "research".into());
    assert_eq!(s.view.find_count(&s.replica), (Some(1), 1));

    // Inside a folded row.
    s.view.closed = s.replica.walk().map(|(_, n)| n.id.clone()).collect();
    s.view.find_typed("e", &s.replica);
    let (first, total) = (on(&s), s.view.find_count(&s.replica).1);
    assert!(total > 1);
    for _ in 0..total {
        s.view.find_step(true, &s.replica);
        assert!(s.view.find_count(&s.replica).0.is_some());
    }
    assert_eq!(on(&s), first);

    s.view.find_typed("no such row", &s.replica);
    assert_eq!(s.view.find_count(&s.replica), (None, 0));
}

#[test]
#[allow(clippy::single_range_in_vec_init)]
fn hits_need_every_word_and_merge() {
    use find::hits;
    assert_eq!(hits("Ship v1", "v1 shi"), Some(vec![0..3, 5..7]));
    assert_eq!(hits("aaa", "aa a"), Some(vec![0..3]));
    assert_eq!(hits("Ship v1", "ship v2"), None);
    assert_eq!(hits("İstanbul", "i"), Some(vec![0..2]));
    assert_eq!(hits("Ship", "  "), None);
}

#[test]
fn archiving_what_runs_is_asked_about_and_undone_with_u() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.closed.clear();
    let rows = s.view.visible(&s.replica);
    let running = rows
        .iter()
        .find(|(_, n)| n.agent().is_some_and(|a| a.status == AgentStatus::Running));
    let id = running.expect("an agent at work").1.id.clone();
    s.view.put_cursor(&id, &s.replica);
    s.press("space A");
    assert!(matches!(
        s.view.overlay.as_ref().unwrap().kind,
        Kind::Archive(_)
    ));
    assert!(!s.replica.is_archived(&id));
    s.enter("archive");
    assert!(s.replica.is_archived(&id));
    s.press("u");
    assert!(!s.replica.is_archived(&id));
    s.press("u");
    assert_eq!(s.toasts.last().unwrap(), "Nothing to undo");
}

#[test]
fn done_is_toggled_and_outlives_other_marks() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.closed.clear();
    let id = NodeId::new("plan");
    s.view.put_cursor(&id, &s.replica);
    let mark = |s: &Sim| s.replica.node(&"plan".into()).unwrap().mark.clone();
    s.press("space k d");
    assert!(mark(&s).done);
    s.press("space k r");
    assert!(mark(&s).done && mark(&s).color.is_some());
    s.press("space k x");
    assert!(mark(&s).done && mark(&s).color.is_none());
    assert!(!s.replica.is_archived(&id), "it stays in the tree");
    s.press("space k d");
    assert!(!mark(&s).done);
}

#[test]
fn a_snoozed_row_leaves_the_tree_and_comes_back_as_new() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.closed.clear();
    let id = NodeId::new("plan");
    s.view.notice(&s.replica);
    s.view.put_cursor(&id, &s.replica);
    let listed = |s: &Sim| s.view.visible(&s.replica).iter().any(|(_, n)| n.id == id);
    assert!(listed(&s));
    // For an hour, the first choice.
    s.press("space k s");
    s.enter("");
    assert!(!listed(&s) && s.replica.is_snoozed(&id));
    s.view.notice(&s.replica);
    s.press("space k z");
    assert!(
        s.view.items(&s.replica).contains(&id),
        "listed under the tree"
    );
    s.view.put_cursor(&id, &s.replica);
    s.press("space k s");
    assert!(listed(&s), "woken");
    s.view.notice(&s.replica);
    s.view.notice(&s.replica);
    assert!(s.view.unseen.contains(&id));
}

#[test]
fn a_note_on_terminal_output_goes_to_the_picked_agent_as_a_message() {
    let mut s = Sim::new();
    let node = NodeId::new("plan");
    let out = "$ go test\n```\nFAIL".to_string();
    let effects = s.view.quote_output(&s.replica, node, out);
    assert_eq!(effects, [Effect::FocusComment]);
    let choices = s.view.box_choices(&s.replica);
    assert!(choices.iter().all(|c| c.to != Recipient::Nobody));
    assert_eq!(s.view.picker().unwrap().to, choices[0].to);
    let effects = s.view.add_comment("why?", false, &s.replica);
    let Some(Effect::Send { command, .. }) = effects.first() else {
        panic!("{effects:?}");
    };
    let Command::Prompt { node, text } = &**command else {
        panic!("{command:?}");
    };
    assert_eq!(Recipient::Agent(node.clone()), choices[0].to);
    assert!(
        text.ends_with("\n````\n$ go test\n```\nFAIL\n````\n\nwhy?"),
        "{text}"
    );
}
