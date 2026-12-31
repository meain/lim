//! A snapshot plus the events after it equals replaying everything.

use lim_core::Replica;
use lim_proto::*;

/// xorshift, so that runs are repeatable without a dependency.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

fn node(id: NodeId, parent: Option<NodeId>, kind: usize) -> Node {
    let kind = match kind {
        0 | 1 => NodeKind::Note,
        2 => NodeKind::Widget(Widget::default()),
        4 => NodeKind::Terminal(TerminalInfo {
            cwd: "/tmp".into(),
            command: None,
            status: TerminalStatus::Running,
        }),
        _ => NodeKind::Agent(Box::new(AgentInfo {
            harness: HarnessRef {
                id: "fake".into(),
                label: "Fake".into(),
            },
            cwd: "/tmp".into(),
            status: AgentStatus::Idle,
            capabilities: Capabilities::default(),
            model: None,
            mode: None,
            usage: Usage::default(),
            jobs: Vec::new(),
            turns_ended: 0,
            seen_turns: None,
            step: None,
            history: Vec::new(),
            effort: None,
        })),
    };
    Node {
        id,
        parent,
        title: "node".into(),
        kind,
        created_at: Timestamp(0),
        author: None,
        pinned: false,
        archived: false,
        mark: Default::default(),
    }
}

/// Any event about a small pool of ids, so that they often hit something.
fn event(rng: &mut Rng) -> Event {
    let n = NodeId::new(format!("n{}", rng.below(8)));
    let other = (rng.below(3) > 0).then(|| NodeId::new(format!("n{}", rng.below(8))));
    let index = (rng.below(2) == 0).then(|| rng.below(3));
    let item = ItemId::new(format!("i{}", rng.below(5)));
    let ask = AskId::new(format!("q{}", rng.below(4)));
    let comment = CommentId::new(format!("c{}", rng.below(3)));
    let turn = TurnId::new(format!("t{}", rng.below(3)));
    let schedule = ScheduleId::new(format!("s{}", rng.below(2)));
    let text = format!("x{}", rng.below(100));
    let message = |id| Item {
        id,
        turn: None,
        at: Timestamp(1),
        body: ItemBody::Message {
            role: Role::Agent,
            text: text.clone(),
        },
        job: None,
    };
    match rng.below(31) {
        0..=3 => Event::NodeAdded {
            node: node(n, other, rng.below(6)),
            index,
        },
        4 => Event::NodeMoved {
            node: n,
            parent: other,
            index,
        },
        5 if rng.below(3) == 0 => Event::NodeRemoved { node: n },
        5 => Event::NodeRenamed {
            node: n,
            title: text,
        },
        6 => Event::NodePinned {
            node: n,
            pinned: true,
        },
        8 if rng.below(2) == 0 => Event::AgentStepped {
            node: n,
            step: text,
        },
        8 => Event::AgentStatusChanged {
            node: n,
            status: [
                AgentStatus::Running,
                AgentStatus::Running,
                AgentStatus::Waiting,
                AgentStatus::Idle,
            ][rng.below(4)]
            .clone(),
        },
        27 => Event::TerminalStatusChanged {
            node: n,
            status: TerminalStatus::Lost,
        },
        9 => Event::UsageUpdated {
            node: n,
            usage: Usage {
                cost_usd: Some(1.5),
                ..Usage::default()
            },
        },
        10 => Event::AskOpened {
            ask: Ask {
                id: ask,
                agent: n,
                at: Timestamp(1),
                kind: AskKind::Question {
                    question: text,
                    options: Vec::new(),
                    free_text: true,
                },
            },
        },
        11 => Event::AskResolved {
            ask,
            answer: None,
            by: Actor::User,
        },
        12 => Event::ItemAdded {
            node: n,
            item: message(item),
        },
        13 => Event::ItemUpdated {
            node: n,
            item: message(item),
        },
        14 => Event::TextAppended {
            node: n,
            item,
            text,
        },
        15 => Event::NoteRevised {
            node: n,
            note: NoteDoc {
                revision: 1,
                markdown: text,
            },
            by: Actor::User,
        },
        16 => Event::CommentAdded {
            comment: Comment {
                id: comment,
                node: n,
                anchor: Anchor::Line {
                    path: "a".into(),
                    line: 1,
                    quote: text.clone(),
                    side: None,
                    end: None,
                },
                author: Actor::User,
                text,
                at: Timestamp(1),
                replies: vec![],
                resolved: false,
                sent: false,
                delivery: Delivery::Draft,
                to: None,
                resolved_by: None,
            },
        },
        17 => Event::CommentReplied {
            node: n,
            comment,
            reply: Reply {
                author: Actor::System,
                text,
                at: Timestamp(2),
            },
        },
        18 => Event::CommentResolved {
            node: n,
            comment,
            by: Actor::User,
        },
        30 => Event::CommentReopened { node: n, comment },
        19 => Event::TurnStarted {
            node: n,
            turn: Turn {
                id: turn,
                prompt: text,
                summary: None,
                started_at: Timestamp(1),
                ended_at: None,
                files: vec![],
                shared_with: vec![],
            },
        },
        20 => Event::TurnFinished {
            node: n,
            turn,
            summary: Some(text),
            files: vec![],
        },
        21 => Event::ReviewChanged {
            node: n,
            progress: ReviewProgress::Failed { error: text },
        },
        22 => Event::ReviewDecided {
            node: n,
            verdict: Verdict::Accepted,
        },
        23 => Event::ChangesChanged {
            node: n,
            changes: Changes {
                end: text,
                files: vec![],
            },
        },
        24 => Event::FileViewed {
            node: n,
            path: "a".into(),
            hash: (rng.below(2) == 0).then_some(text),
        },
        25 => Event::CommentDelivered { node: n, comment },
        28 => Event::CommentQueued {
            node: n,
            comment,
            to: NodeId::new("n1"),
        },
        29 => Event::CommentReturned { node: n, comment },
        _ if rng.below(2) == 0 => Event::ScheduleRemoved { schedule },
        _ => Event::ScheduleSaved {
            schedule: Schedule {
                id: schedule,
                parent: None,
                title: text,
                cron: "0 9 * * *".into(),
                agent: StartAgent {
                    harness: "fake".into(),
                    cwd: "/tmp".into(),
                    prompt: None,
                    model: None,
                    mode: None,
                    effort: None,
                },
                enabled: true,
                catch_up: true,
                last_run: None,
                next_run: None,
                runs: Vec::new(),
            },
        },
    }
}

fn log(seed: u64, len: usize) -> Vec<Envelope> {
    let mut rng = Rng(seed);
    let mut seq = 0;
    (0..len)
        .map(|i| {
            let event = event(&mut rng);
            let stored = !matches!(event, Event::TextAppended { .. });
            let seq = stored.then(|| {
                seq += 1;
                Seq(seq)
            });
            Envelope::new(seq, Timestamp(i as i64), event)
        })
        .collect()
}

fn replay(mut replica: Replica, log: &[Envelope]) -> Replica {
    for envelope in log {
        replica.apply(envelope);
    }
    replica
}

#[test]
fn snapshot_plus_tail_equals_full_replay() {
    let subscribed: Vec<NodeId> = (0..8).map(|i| NodeId::new(format!("n{i}"))).collect();
    for seed in 1..=200 {
        let log = log(seed, 250);
        let full = replay(Replica::new(), &log);
        for cut in (0..=log.len()).step_by(7) {
            let snapshot = replay(Replica::new(), &log[..cut]).snapshot(&subscribed);
            let json = serde_json::to_string(&snapshot).unwrap();
            let start = Replica::from_snapshot(serde_json::from_str(&json).unwrap());
            assert_eq!(
                replay(start, &log[cut..]),
                full,
                "seed {seed}, cut at {cut}"
            );
        }
    }
}

#[test]
fn an_agent_remembers_its_last_hour_and_what_it_is_doing() {
    let id = NodeId::new("a");
    let mut replica = Replica::new();
    let mut seq = 0;
    let mut at = |minute: i64, event| {
        seq += 1;
        replica.apply(&Envelope::new(
            Some(Seq(seq)),
            Timestamp(minute * 60_000),
            event,
        ));
        replica.node(&id).unwrap().agent().unwrap().clone()
    };
    let status = |status| Event::AgentStatusChanged {
        node: id.clone(),
        status,
    };
    let step = |step: &str| Event::AgentStepped {
        node: id.clone(),
        step: step.into(),
    };
    at(
        0,
        Event::NodeAdded {
            node: node(id.clone(), None, 5),
            index: None,
        },
    );
    assert_eq!(at(0, step("too early")).step, None);
    at(1, status(AgentStatus::Running));
    at(2, status(AgentStatus::Waiting));
    // No change of phase, so nothing to add.
    at(3, status(AgentStatus::Waiting));
    at(4, status(AgentStatus::Running));
    assert_eq!(at(5, step("Read a")).step.as_deref(), Some("Read a"));
    let done = at(6, status(AgentStatus::Idle));
    assert_eq!((done.step, done.history.len()), (None, 4));
    // An hour before is 65: it was idle by then, and nothing older is kept.
    let later = at(70, status(AgentStatus::Running)).history;
    let phases: Vec<_> = later.iter().map(|s| s.phase).collect();
    assert_eq!(phases, [Phase::Idle, Phase::Working]);
    for minute in 0..400 {
        let next = [AgentStatus::Waiting, AgentStatus::Running][minute % 2].clone();
        assert!(at(71, status(next)).history.len() <= 120);
    }
}

#[test]
fn every_event_survives_json() {
    for envelope in log(7, 2000) {
        let json = serde_json::to_string(&envelope).unwrap();
        assert_eq!(
            serde_json::from_str::<Envelope>(&json).unwrap(),
            envelope,
            "{json}"
        );
    }
}

#[test]
fn stored_events_apply_once_and_unknown_ones_are_ignored() {
    let log = log(3, 300);
    let once = replay(Replica::new(), &log);
    let stored: Vec<_> = log.iter().filter(|e| e.seq.is_some()).cloned().collect();
    let again = replay(once.clone(), &stored);
    assert_eq!(again, once);
    let newer: Event = serde_json::from_str(r#"{"type":"invented_later","x":1}"#).unwrap();
    assert_eq!(newer, Event::Unknown);
}

/// What is kept from content is thrown away by its version alone.
#[test]
fn the_version_tells_when_anything_but_the_transcript_changed() {
    let mut kept = 0;
    for seed in 1..40 {
        let mut replica = Replica::new();
        let mut rest = std::collections::HashMap::new();
        for envelope in log(seed, 300) {
            replica.apply(&envelope);
            let nodes: Vec<NodeId> = replica.walk().map(|(_, n)| n.id.clone()).collect();
            for id in nodes {
                let Some(content) = replica.content(&id) else {
                    continue;
                };
                let mut detail = replica.detail(&id).unwrap();
                detail.items.clear();
                let now = (content.version(), detail);
                if let Some(before) = rest.insert(id, now.clone()) {
                    assert!(before.0 != now.0 || before.1 == now.1, "{envelope:?}");
                    kept += usize::from(before.0 == now.0);
                }
            }
        }
    }
    assert!(kept > 0);
}

#[test]
fn a_comment_goes_to_whoever_the_last_one_did() {
    let id = |id: &str| NodeId::new(id);
    let mut replica = Replica::default();
    let mut seq = 0;
    let mut apply = |replica: &mut Replica, event| {
        seq += 1;
        replica.apply(&Envelope::new(Some(Seq(seq)), Timestamp(0), event));
    };
    // 0 is a note and 3 an agent, going by `node`.
    let add = |name: &str, parent: Option<&str>, kind, author: Option<&str>| {
        let mut node = node(id(name), parent.map(id), kind);
        node.author = author.map(id);
        Event::NodeAdded { node, index: None }
    };
    apply(&mut replica, add("top", None, 0, None));
    apply(&mut replica, add("plan", Some("top"), 0, None));
    assert_eq!(replica.default_recipient(&id("plan")), None);
    apply(&mut replica, add("beside", Some("top"), 3, None));
    assert_eq!(replica.default_recipient(&id("plan")), Some(id("beside")));
    apply(&mut replica, add("under", Some("plan"), 3, None));
    assert_eq!(replica.default_recipient(&id("plan")), Some(id("under")));
    apply(&mut replica, add("writer", None, 3, None));
    apply(&mut replica, add("made", Some("plan"), 0, Some("writer")));
    assert_eq!(replica.default_recipient(&id("made")), Some(id("writer")));
    for (to, expected) in [(Some("beside"), Some("beside")), (None, None)] {
        let comment = Comment {
            id: CommentId::new(format!("{to:?}")),
            node: id("made"),
            anchor: Anchor::Text {
                revision: 1,
                start: 0,
                end: 1,
                quote: "a".into(),
            },
            author: Actor::User,
            text: "?".into(),
            at: Timestamp(1),
            replies: vec![],
            resolved: false,
            sent: false,
            delivery: Delivery::Draft,
            to: to.map(id),
            resolved_by: None,
        };
        apply(&mut replica, Event::CommentAdded { comment });
        assert_eq!(replica.default_recipient(&id("made")), expected.map(id));
    }
}
