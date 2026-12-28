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
        }
    }

    fn run(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Toast(t) => self.toasts.push(t),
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
    assert_eq!(s.replica.asks().len(), 1);
}

#[test]
fn a_change_is_sent_back_with_a_note_and_line_comments() {
    let mut s = Sim::new();
    s.view.act = Some(2);
    s.press("2 j c");
    let Some(Writing::Line { line, ref path, .. }) = s.view.writing else {
        panic!("{:?}", s.view.writing);
    };
    assert_eq!((path.as_str(), line), ("telemetry.go", 2));
    let effects = s.view.add_comment("keep the flush", &s.replica);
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
    s.press("j j j");
    assert_eq!(s.focused(), "ship");
    let rows = s.view.visible(&s.replica).len();
    s.press("h");
    assert_eq!(s.view.visible(&s.replica).len(), rows - 5);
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
fn opening_appends_and_q_closes() {
    let mut s = Sim::new();
    s.view.act = Some(0);
    s.view.show("a9".into());
    assert_eq!(s.cols(), ["a1", "plan", "a7", "a9"]);
    s.press("q q");
    assert_eq!((s.cols(), s.view.act), (vec!["a1", "plan"], Some(1)));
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
fn next_needing_you_cycles_and_opens_reviews_as_reviews() {
    let mut s = Sim::new();
    s.view.cols.clear();
    s.view.act = None;
    s.press("n");
    assert_eq!(s.focused(), "a1");
    s.press("n n");
    assert_eq!(s.view.active(), Some(&col("a7", View::Review)));
    s.press("N");
    assert_eq!(s.focused(), "a3");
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
    s.press("space c t");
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

    s.press("t");
    assert_eq!(s.node("Notes").kind, NodeKind::Task { done: true });

    s.press("space m");
    s.enter("research: event");
    assert_eq!(s.node("Notes").parent, Some("research".into()));

    s.press("D");
    let effects = s.view.submit(&s.replica, &s.keymap);
    s.run(effects);
    assert!(s.replica.node(&id).is_some(), "the default is to keep it");
    s.press("D");
    s.enter("delete");
    assert!(s.replica.node(&id).is_none());
}

#[test]
fn starting_an_agent_asks_harness_directory_and_message() {
    let mut s = Sim::new();
    s.view.start = crate::backend::Demo::start_options();
    s.view.act = None;
    s.view.put_cursor(&"a1".into(), &s.replica);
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
    // Beside the agent the cursor was on, not under it.
    assert_eq!(parent, &Some("ship".into()));
    assert_eq!(
        (agent.harness.as_str(), agent.cwd.as_str()),
        ("opencode", "/tmp/work")
    );
    assert_eq!(agent.prompt.as_deref(), Some("Fix the build"));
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
    let schedules = s.replica.schedules();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0].cron, "30 8 * * 1-5");
    // The list turns it off.
    s.press("space s");
    s.enter("triage");
    assert!(!s.replica.schedules()[0].enabled);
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
fn a_quick_note_can_be_made_a_task() {
    let mut s = Sim::new();
    s.press("space q");
    s.enter("Buy milk");
    let id = s.node("Buy milk").id.clone();
    s.view.show(id);
    s.press("t");
    assert_eq!(s.node("Buy milk").kind, NodeKind::Task { done: false });
    assert_eq!(
        s.replica
            .walk()
            .filter(|(_, n)| n.title == "Buy milk")
            .count(),
        1
    );
}

#[test]
fn comment_on_a_paragraph_goes_to_the_agent_beside_it() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("j c");
    assert_eq!(
        s.view.writing,
        Some(Writing::Block {
            node: "plan".into(),
            block: 1
        })
    );
    let effects = s.view.add_comment("shorter window?", &s.replica);
    s.run(effects);
    let comments = s.replica.content(&"plan".into()).unwrap().comments();
    assert_eq!(comments.len(), 2);
    assert_eq!(s.replica.items(&"a1".into()).len(), LONG_CHAT + 1);
    s.press("v");
    let comments = s.replica.content(&"plan".into()).unwrap().comments();
    assert!(comments.iter().any(|c| c.resolved));
}

#[test]
fn editing_sends_the_revision_it_started_from() {
    let mut s = Sim::new();
    s.view.act = Some(1);
    s.press("e");
    assert_eq!(s.view.editing, Some(("plan".into(), 1)));
    let effects = s.view.save_edit("# New\n\ntext", &s.replica);
    s.run(effects);
    assert_eq!(s.replica.note(&"plan".into()).unwrap().revision, 2);
    assert!(s.view.editing.is_none());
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
fn diff_lines_are_numbered() {
    let file = FileDiff {
        path: "a".into(),
        old_path: None,
        change: FileChange::Modified,
        hunks: vec![Hunk {
            old_start: 10,
            new_start: 20,
            lines: [LineKind::Context, LineKind::Remove, LineKind::Add]
                .map(|kind| DiffLine {
                    kind,
                    text: String::new(),
                })
                .into(),
        }],
    };
    let numbers: Vec<_> = code_lines([&file]).iter().map(|l| l.line).collect();
    assert_eq!(numbers, [20, 11, 21]);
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
fn archive_hides_a_subtree_and_restore_brings_it_back() {
    let mut s = Sim::new();
    s.view.act = None;
    s.view.closed.clear();
    s.view.put_cursor(&"ship".into(), &s.replica);
    let rows = s.view.visible(&s.replica).len();
    s.press("A");
    assert!(
        s.replica.node(&"ship".into()).is_some(),
        "nothing is deleted"
    );
    assert!(s.view.visible(&s.replica).len() < rows);
    assert!(s.view.cols.iter().all(|c| !s.replica.is_archived(&c.node)));
    s.press("space Z");
    s.enter("");
    assert_eq!(s.view.visible(&s.replica).len(), rows);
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
