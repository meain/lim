//! A stand-in for the server until stage 1: fake data, and the events a command
//! would cause. It is the only thing here that makes events, and the views only
//! ever see them through the replica. Nothing in here knows about GPUI.

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use lim_core::Replica;
use lim_proto::*;

#[cfg(test)]
thread_local! {
    /// The time for a test that compares what shows it.
    pub static STOPPED: std::cell::Cell<Option<Timestamp>> = const { std::cell::Cell::new(None) };
}

pub fn now() -> Timestamp {
    #[cfg(test)]
    if let Some(stopped) = STOPPED.get() {
        return stopped;
    }
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    Timestamp(since.map_or(0, |d| d.as_millis() as i64))
}

/// Numbers the events and ids it hands out.
#[derive(Default)]
pub struct Fixture {
    seq: u64,
    ids: u64,
}

/// Length of the generated history in the "Add limiter" chat.
pub const LONG_CHAT: usize = 5_000;

const STREAM_REPLY: &str = "Here is what I will do.\n\n1. Read the current bucket code and its **tests**.\n2. Add the refill after an hour, using a fake clock so the test does not sleep.\n3. Run the suite 200 times to check that it is not flaky.\n\n```go\nfunc (b *Bucket) Refill(now time.Time) {\n\telapsed := now.Sub(b.last)\n\tb.tokens = min(b.cap, b.tokens+elapsed.Seconds()*b.rate)\n\tb.last = now\n}\n```\n\nThe refill is gradual rather than all at once, so a workspace that used its 20 invites gets one back every three minutes. Nothing else changes: the API still answers 429 with the number of seconds to wait, and counts stay in the database. I will tell you when the run finishes.";

/// The last turn of each chat, as in the design.
const CHATS: [(&str, [&str; 4]); 7] = [
    (
        "a1",
        [
            "Limit invite sends to 20 per workspace per hour.",
            "I added a token bucket keyed by workspace in **limiter.go**. Counts have to survive a restart, so they need a small table.",
            "Read 6 files, ran 4 commands",
            "The unit tests pass. The last step is the migration that creates **invite_buckets**.",
        ],
    ),
    (
        "a2",
        [
            "Write tests for bursts of invites.",
            "Writing a test that sends 50 invites at once and expects 20 to pass.",
            "Read 3 files",
            "So far the first 20 pass and the rest are rejected. Next, the refill after an hour.",
        ],
    ),
    (
        "a3",
        [
            "The sync test fails about one run in ten. Find out why.",
            "The test waits 100 ms for a goroutine that sometimes takes longer. I can make the clock fake, which removes the wait, or raise the timeout, which only makes failures rarer.",
            "Ran the test 200 times, 19 failures",
            "I recommend the fake clock.",
        ],
    ),
    (
        "a4",
        [
            "Try raising the timeout.",
            "I raised the timeout to 2 seconds. The test still failed 3 times in 200, so this does not fix it.",
            "Ran the test 200 times, 3 failures",
            "Stopping here.",
        ],
    ),
    (
        "a5",
        [
            "Compare event stores for one server and one user.",
            "SQLite in WAL mode is enough for this load and needs no extra process.",
            "Read 6 notes in this branch",
            "I added a note, **Try SQLite**, under this note. Here is a reply for the thread:\n\n```draft https://example.com/thread/42\nWe can keep events in **SQLite**:\n\n- one file, no extra process\n- 100,000 events replay in a second\n\nDetails in [LIM-42](https://example.com/LIM-42). Any objections before Thursday?\n```\n\nShall I make it shorter?",
        ],
    ),
    (
        "a6",
        [
            "Prototype the event log on SQLite.",
            "Creating the append-only table and a replay query.",
            "Ran 2 commands",
            "Replaying 100,000 events takes 180 ms.",
        ],
    ),
    (
        "a9",
        [
            "Free some space on the server.",
            "Old container images take 31 GB.",
            "Ran 5 commands",
            "Removing images unused for 30 days.",
        ],
    ),
];

const MINUTE: i64 = 60_000;

impl Fixture {
    /// What a harness can be asked for with a `/`; OpenCode gives no hints.
    pub fn slash_commands(&self, harness: &str) -> &[SlashCommand] {
        use std::sync::LazyLock;
        fn all(commands: &[(&str, &str, Option<&str>)]) -> Vec<SlashCommand> {
            commands
                .iter()
                .map(|(name, description, hint)| SlashCommand {
                    name: (*name).into(),
                    description: (*description).into(),
                    hint: hint.map(str::to_owned),
                })
                .collect()
        }
        static CLAUDE: LazyLock<Vec<SlashCommand>> = LazyLock::new(|| {
            all(&[
                (
                    "test-and-report",
                    "Run the change and report with proof",
                    Some("what to test"),
                ),
                ("reviewable", "Commit, open a draft PR, wait for CI", None),
                ("commit", "Commit each finished change", None),
                (
                    "release-notes",
                    "Write notes since the last tag",
                    Some("from tag"),
                ),
                ("review", "Review the current diff", Some("pull request")),
                ("compact", "Shorten the conversation", Some("what to keep")),
                ("context", "Show what fills the context window", None),
                (
                    "security-review",
                    "Look for security problems in the pending changes",
                    None,
                ),
                ("init", "Write a CLAUDE.md", None),
            ])
        });
        static OPENCODE: LazyLock<Vec<SlashCommand>> = LazyLock::new(|| {
            all(&[
                ("commit", "Commit each finished change", None),
                ("review", "Review the current diff", None),
                ("compact", "Shorten the conversation", None),
                ("init", "Write an AGENTS.md", None),
            ])
        });
        if harness == "opencode" {
            &OPENCODE
        } else {
            &CLAUDE
        }
    }

    pub fn stamp(&mut self, event: Event) -> Envelope {
        // Stream chunks are not stored, so they take no place in the log.
        let seq = (!matches!(event, Event::TextAppended { .. })).then(|| {
            self.seq += 1;
            Seq(self.seq)
        });
        Envelope::new(seq, now(), event)
    }

    fn id(&mut self) -> String {
        self.ids += 1;
        format!("x{}", self.ids)
    }

    fn item(&mut self, body: ItemBody) -> Item {
        Item {
            id: ItemId::new(self.id()),
            turn: None,
            at: now(),
            body,
            job: None,
        }
    }

    fn user_said(&mut self, node: NodeId, text: impl Into<String>) -> Event {
        let item = self.item(message(Role::User, text));
        Event::ItemAdded { node, item }
    }

    /// What the server would do about a command.
    pub fn execute(&mut self, replica: &Replica, command: Command) -> Vec<Envelope> {
        let events = self.events(replica, command);
        events.into_iter().map(|e| self.stamp(e)).collect()
    }

    fn events(&mut self, replica: &Replica, command: Command) -> Vec<Event> {
        match command {
            Command::Prompt { node, text } => vec![self.user_said(node, text)],
            Command::Answer { ask, answer } => {
                let Some(open) = replica.asks().iter().find(|a| a.id == ask) else {
                    return Vec::new();
                };
                let node = open.agent.clone();
                let Answer::Option { id } = &answer else {
                    return Vec::new();
                };
                let (said, status) = match id.as_str() {
                    "allow" => ("Allowed the migration.", AgentStatus::Running),
                    "deny" => ("Denied the migration.", AgentStatus::Idle),
                    "clock" => ("Use a fake clock.", AgentStatus::Running),
                    _ => ("Use a longer timeout.", AgentStatus::Running),
                };
                vec![
                    Event::AskResolved {
                        ask,
                        answer: Some(answer),
                        by: Actor::User,
                    },
                    Event::AgentStatusChanged {
                        node: node.clone(),
                        status,
                    },
                    self.user_said(node, said),
                ]
            }
            Command::DecideReview {
                node,
                verdict,
                comments,
                ..
            } => {
                let status = match verdict {
                    Verdict::Accepted => AgentStatus::Idle,
                    Verdict::SentBack => AgentStatus::Running,
                };
                let mut events = vec![Event::ReviewDecided {
                    node: node.clone(),
                    verdict,
                }];
                events.extend(replica.ask_of(&node).map(|a| Event::AskResolved {
                    ask: a.id.clone(),
                    answer: None,
                    by: Actor::User,
                }));
                let unsent = replica.content(&node).map_or(&[][..], |c| c.comments());
                for c in unsent.iter().filter(|c| !c.sent && !c.resolved) {
                    let chosen = comments.as_ref().is_none_or(|ids| ids.contains(&c.id));
                    let (node, comment) = (node.clone(), c.id.clone());
                    if chosen && (verdict == Verdict::SentBack || comments.is_some()) {
                        events.push(Event::CommentDelivered { node, comment });
                    } else if verdict == Verdict::Accepted && comments.is_some() {
                        events.push(Event::CommentResolved {
                            node,
                            comment,
                            by: Actor::User,
                        });
                    }
                }
                events.push(Event::AgentStatusChanged { node, status });
                events
            }
            Command::AddComment {
                node,
                anchor,
                text,
                to,
            } => {
                let quote: String = anchor.quote().chars().take(60).collect();
                let comment = Comment {
                    id: CommentId::new(self.id()),
                    node,
                    anchor,
                    author: Actor::User,
                    text: text.clone(),
                    at: now(),
                    replies: Vec::new(),
                    resolved: false,
                    sent: to.is_some(),
                    delivery: match to {
                        Some(_) => Delivery::Delivered,
                        None => Delivery::Draft,
                    },
                    to: to.clone(),
                    resolved_by: None,
                };
                let mut events = vec![Event::CommentAdded { comment }];
                events.extend(to.map(|agent| {
                    self.user_said(agent, format!("Comment on the plan (\"{quote}\"): {text}"))
                }));
                events
            }
            Command::AddNode {
                parent,
                index,
                title,
                node,
            } => self.add_node(parent, index, title, node),
            Command::QuickNote { text } => {
                let title = text.lines().next().unwrap_or_default().to_owned();
                let markdown = text;
                self.add_node(None, None, title, NewNode::Note { markdown })
            }
            Command::RenameNode { node, title } => vec![Event::NodeRenamed { node, title }],
            Command::MoveNode {
                node,
                parent,
                index,
            } => vec![Event::NodeMoved {
                node,
                parent,
                index,
            }],
            Command::RemoveNode { node } => vec![Event::NodeRemoved { node }],
            Command::SetMark { node, mark } => vec![Event::NodeMarked { node, mark }],
            Command::SetPinned { node, pinned } => vec![Event::NodePinned { node, pinned }],
            Command::SetArchived { node, archived } => {
                vec![Event::NodeArchived { node, archived }]
            }
            Command::EditNote {
                node,
                base_revision,
                markdown,
            } => vec![Event::NoteRevised {
                node,
                note: NoteDoc {
                    revision: base_revision + 1,
                    markdown,
                },
                by: Actor::User,
            }],
            Command::Interrupt { node } => vec![Event::AgentStatusChanged {
                node,
                status: AgentStatus::Idle,
            }],
            Command::StopJob { node, job } => {
                let jobs = replica.jobs(&node);
                let mut stopping = vec![job];
                // Jobs are listed after the ones that started them.
                for j in jobs {
                    if j.parent.as_ref().is_some_and(|p| stopping.contains(p)) {
                        stopping.push(j.id.clone());
                    }
                }
                jobs.iter()
                    .filter(|j| j.running() && stopping.contains(&j.id))
                    .map(|j| Event::JobChanged {
                        node: node.clone(),
                        job: Job {
                            state: JobState::Stopped,
                            ended_at: Some(now()),
                            step: None,
                            ..j.clone()
                        },
                    })
                    .collect()
            }
            Command::MarkSeen { node, turns } => vec![Event::AgentSeen { node, turns }],
            Command::Resume { node } => vec![Event::AgentStatusChanged {
                node,
                status: AgentStatus::Running,
            }],
            Command::SetViewed { node, path, hash } => {
                vec![Event::FileViewed { node, path, hash }]
            }
            Command::ResolveComment { node, comment } => {
                vec![Event::CommentResolved {
                    node,
                    comment,
                    by: Actor::User,
                }]
            }
            Command::ReopenComment { node, comment } => {
                vec![Event::CommentReopened { node, comment }]
            }
            Command::ReplyComment {
                node,
                comment,
                text,
                to,
            } => {
                let reply = Reply {
                    author: Actor::User,
                    text,
                    at: now(),
                };
                let mut events = vec![Event::CommentReplied {
                    node: node.clone(),
                    comment: comment.clone(),
                    reply,
                }];
                events.extend(to.into_iter().flat_map(|to| {
                    let (node, comment) = (node.clone(), comment.clone());
                    [
                        Event::CommentQueued {
                            node: node.clone(),
                            comment: comment.clone(),
                            to,
                        },
                        Event::CommentDelivered { node, comment },
                    ]
                }));
                events
            }
            Command::SendComments { node, comments, to } => comments
                .into_iter()
                .flat_map(|comment| {
                    let node = node.clone();
                    [
                        Event::CommentQueued {
                            node: node.clone(),
                            comment: comment.clone(),
                            to: to.clone(),
                        },
                        Event::CommentDelivered { node, comment },
                    ]
                })
                .collect(),
            Command::SaveSchedule { mut schedule } => {
                let old = replica.schedules().iter().find(|s| s.id == schedule.id);
                schedule.runs = old.map(|s| s.runs.clone()).unwrap_or_default();
                vec![Event::ScheduleSaved { schedule }]
            }
            Command::RunSchedule { schedule: id } => {
                let found = replica.schedules().iter().find(|s| s.id == id);
                let ran = found.cloned().map(|mut schedule| {
                    schedule.runs.push(ScheduleRun {
                        agent: None,
                        at: now(),
                        by_hand: true,
                        outcome: Some(RunOutcome::Nothing),
                        summary: Some("The demo runs no agents.".into()),
                        ended_at: Some(now()),
                    });
                    Event::ScheduleSaved { schedule }
                });
                ran.into_iter().collect()
            }
            Command::RemoveSchedule { schedule } => vec![Event::ScheduleRemoved { schedule }],
            // The rest is the server's to do.
            _ => Vec::new(),
        }
    }

    pub fn empty_detail(node: &NodeId) -> NodeDetail {
        NodeDetail {
            node: node.clone(),
            items: Vec::new(),
            more_before: false,
            note: None,
            comments: Vec::new(),
            turns: Vec::new(),
            review: None,
            changes: None,
            viewed: Vec::new(),
        }
    }

    /// What a terminal of the demo shows.
    pub fn screen() -> Screen {
        let run = |col, text: &str, fg: Option<u8>, flags| Run {
            col,
            text: text.into(),
            fg: fg.map(Color::Indexed),
            bg: None,
            flags,
        };
        let line = |runs| Line {
            runs,
            wrapped: false,
        };
        let prompt = |command: &str| {
            line(vec![
                run(0, "~/dev/src/lim", Some(4), style::BOLD),
                run(14, "$", None, 0),
                run(16, command, None, 0),
            ])
        };
        let test = |name: &str| {
            let text = format!("test {name} ...");
            let col = text.len() as u16 + 1;
            line(vec![run(0, &text, None, 0), run(col, "ok", Some(2), 0)])
        };
        let lines = vec![
            prompt("make test"),
            test("state::resume"),
            test("agents::permission_race"),
            line(vec![
                run(0, "warning", Some(3), style::BOLD),
                run(7, ": unused variable", None, 0),
            ]),
            line(vec![
                run(0, "error", Some(1), style::BOLD),
                run(6, "selected", Some(5), style::INVERSE),
                run(15, "underlined", None, style::UNDERLINE),
                run(26, "dim", None, style::DIM),
                run(30, "世", Some(6), style::WIDE),
                run(32, "界", Some(6), style::WIDE),
            ]),
            line(vec![run(0, "┌──────────┬──────┐", None, 0)]),
            line(vec![run(0, "│ passed   │   41 │", None, 0)]),
            line(vec![run(0, "└──────────┴──────┘", None, 0)]),
            prompt(""),
        ];
        Screen {
            rows: 24,
            cols: 80,
            full: true,
            cursor: Some(Cursor {
                row: lines.len() as u16 - 1,
                col: 16,
                shape: CursorShape::Block,
            }),
            lines: (0u16..).zip(lines).collect(),
            modes: Modes::default(),
            history: 40,
        }
    }

    pub fn scrollback() -> Vec<Line> {
        (1..=40)
            .map(|n| Line {
                runs: vec![Run {
                    col: 0,
                    text: format!("earlier line {n}"),
                    fg: None,
                    bg: None,
                    flags: 0,
                }],
                wrapped: false,
            })
            .collect()
    }

    fn add_node(
        &mut self,
        parent: Option<NodeId>,
        index: Option<usize>,
        mut title: String,
        new: NewNode,
    ) -> Vec<Event> {
        let id = NodeId::new(self.id());
        let mut markdown = None;
        let mut prompt = None;
        let kind = match new {
            NewNode::Note { markdown: m } => {
                markdown = Some(m);
                NodeKind::Note
            }
            NewNode::File { path } => NodeKind::File { path },
            NewNode::Widget(w) => NodeKind::Widget(w),
            NewNode::Terminal { cwd, command } => {
                if title.is_empty() {
                    title = command.clone().unwrap_or_else(|| "shell".into());
                }
                NodeKind::Terminal(TerminalInfo {
                    cwd,
                    command,
                    status: TerminalStatus::Running,
                })
            }
            NewNode::Agent(spec) => {
                prompt = spec.prompt;
                if title.is_empty() {
                    title = prompt.clone().unwrap_or_else(|| "New agent".into());
                }
                let mut info = agent(AgentStatus::Running);
                info.cwd = spec.cwd;
                info.usage = Usage::default();
                NodeKind::Agent(Box::new(info))
            }
        };
        let mut events = vec![Event::NodeAdded {
            node: Node {
                id: id.clone(),
                parent,
                title,
                kind,
                created_at: now(),
                author: None,
                pinned: false,
                archived: false,
                mark: Default::default(),
            },
            index,
        }];
        events.extend(markdown.map(|markdown| Event::NoteRevised {
            node: id.clone(),
            note: NoteDoc {
                revision: 1,
                markdown,
            },
            by: Actor::User,
        }));
        events.extend(prompt.map(|p| self.user_said(id, p)));
        events
    }

    /// An agent reply as it would arrive: an empty message, its text a few
    /// characters at a time, and then the whole.
    pub fn reply(&mut self, node: &NodeId) -> Vec<Event> {
        let mut item = self.item(message(Role::Agent, ""));
        let mut events = vec![Event::ItemAdded {
            node: node.clone(),
            item: item.clone(),
        }];
        let mut chars = STREAM_REPLY.chars().peekable();
        while chars.peek().is_some() {
            events.push(Event::TextAppended {
                node: node.clone(),
                item: item.id.clone(),
                text: chars.by_ref().take(6).collect(),
            });
        }
        item.body = message(Role::Agent, STREAM_REPLY);
        events.push(Event::ItemUpdated {
            node: node.clone(),
            item,
        });
        events
    }

    /// The fake world, as a replica fed with the events that would have made it.
    pub fn replica(&mut self) -> Replica {
        let mut replica = Replica::new();
        for event in self.history() {
            let envelope = self.stamp(event);
            replica.apply(&envelope);
        }
        replica
    }

    fn history(&mut self) -> Vec<Event> {
        let now = now();
        let ago = |minutes: i64| Timestamp(now.0 - minutes * MINUTE);
        let mut events = tree(ago);
        for (id, [ask, first, tool, last]) in CHATS {
            let node = NodeId::new(id);
            let mut bodies = Vec::new();
            if id == "a1" {
                bodies.extend((0..LONG_CHAT - 4).map(filler));
            }
            bodies.extend([
                message(Role::User, ask),
                message(Role::Agent, first),
                tool_line(tool),
                message(Role::Agent, last),
            ]);
            events.extend(bodies.into_iter().map(|body| Event::ItemAdded {
                node: node.clone(),
                item: self.item(body),
            }));
        }
        events.extend(plan(ago(30)));
        events.push(Event::NoteRevised {
            node: "research".into(),
            note: NoteDoc {
                revision: 1,
                markdown: RESEARCH.into(),
            },
            by: Actor::User,
        });
        events.push(widget(ago(5)));
        events.extend(page(ago(2)));
        events.extend(document(ago(2)));
        events.extend(review(ago));
        for (i, (prompt, summary, _)) in TURNS.into_iter().enumerate() {
            for body in [message(Role::User, prompt), message(Role::Agent, summary)] {
                let mut item = self.item(body);
                item.turn = Some(TurnId::new(format!("turn-{i}")));
                let node = NodeId::new("a7");
                events.push(Event::ItemAdded { node, item });
            }
        }
        events.extend(asks(ago));
        events.extend(self.jobs(ago));
        events.extend(schedules(ago));
        events
    }

    /// Subagents and commands of the second agent: one inside another, and one
    /// that has finished.
    fn jobs(&mut self, ago: impl Fn(i64) -> Timestamp) -> Vec<Event> {
        use JobKind::{Command, Subagent};
        use JobState::{Done, Running};
        let node = NodeId::new("a2");
        let mut events = Vec::new();
        let rows = [
            (
                "load",
                None,
                Subagent,
                "Check the limiter under load",
                Running,
                6,
            ),
            (
                "cmd",
                Some("load"),
                Command,
                "go test -run Burst -count 200 ./limiter",
                Running,
                3,
            ),
            (
                "docs",
                Some("load"),
                Subagent,
                "Read the rate limit docs",
                Running,
                2,
            ),
            ("lint", None, Command, "golangci-lint run", Done, 8),
        ];
        for (id, parent, kind, title, state, age) in rows {
            let body = match kind {
                Command => ItemBody::Tool(ToolCall {
                    title: title.into(),
                    kind: ToolKind::Execute,
                    status: ToolStatus::Done,
                    content: vec![ToolContent::Command {
                        command: title.into(),
                        exit_code: (state == Done).then_some(0),
                        output: match id {
                            "cmd" => (1..=40)
                                .map(|n| format!("--- PASS: TestBurst/run_{n} (0.02s)"))
                                .collect::<Vec<_>>()
                                .join("\n"),
                            _ => "0 issues.".into(),
                        },
                    }],
                }),
                Subagent => tool_line(format!("Subagent: {title}")),
            };
            let mut line = self.item(body);
            line.job = parent.map(JobId::new);
            let job = Job {
                id: JobId::new(id),
                parent: parent.map(JobId::new),
                kind,
                title: title.into(),
                state,
                step: (id == "docs").then(|| "Reading README.md".into()),
                started_at: ago(age),
                ended_at: (state == Done).then(|| ago(age - 1)),
                item: Some(line.id.clone()),
            };
            events.push(Event::ItemAdded {
                node: node.clone(),
                item: line,
            });
            events.push(Event::JobChanged {
                node: node.clone(),
                job,
            });
            if kind == Subagent {
                let said = [
                    message(Role::User, format!("{title}, and report what you find.")),
                    message(Role::Agent, format!("Looking into it: {title}.")),
                ];
                for body in said {
                    let mut item = self.item(body);
                    item.job = Some(JobId::new(id));
                    events.push(Event::ItemAdded {
                        node: node.clone(),
                        item,
                    });
                }
            }
        }
        events
    }
}

fn message(role: Role, text: impl Into<String>) -> ItemBody {
    ItemBody::Message {
        role,
        text: text.into(),
    }
}

fn tool_line(title: impl Into<String>) -> ItemBody {
    ItemBody::Tool(ToolCall {
        title: title.into(),
        kind: ToolKind::Other,
        status: ToolStatus::Done,
        content: Vec::new(),
    })
}

/// A deterministic mixed-markdown message for the long transcript.
fn filler(i: usize) -> ItemBody {
    const TOPICS: [&str; 7] = [
        "the refill rate",
        "the bucket table",
        "the 429 response",
        "clock skew",
        "the burst test",
        "the retry header",
        "workspace keys",
    ];
    let topic = TOPICS[i * 5 % TOPICS.len()];
    if i.is_multiple_of(6) {
        return message(Role::User, format!("#{i} What about {topic}?"));
    }
    if i % 6 == 3 {
        return tool_line(format!(
            "Read {} files, ran {} commands",
            1 + i % 7,
            1 + i % 4
        ));
    }
    let mut text = format!("#{i} I checked **{topic}** in `limiter.go`. ");
    for k in 0..(i % 4) {
        let other = TOPICS[(i + k) % TOPICS.len()];
        let _ = write!(
            text,
            "It interacts with {other}, so I kept the change small and added a test for it. "
        );
    }
    if i % 11 == 1 {
        text.push_str("\n\n- the first 20 sends pass\n- the 21st is rejected\n- the bucket refills over an hour");
    }
    if i % 17 == 2 {
        text.push_str("\n\n```go\nif !b.Allow(ws) {\n\treturn ErrTooMany\n}\n```");
    }
    if i % 29 == 4 {
        text.push_str("\n\nUnicode check: 日本語のテキスト, café, naïve, ملف, ✓");
    }
    message(Role::Agent, text)
}

/// Depth, id, title, kind, status and age in minutes.
fn tree(ago: impl Fn(i64) -> Timestamp) -> Vec<Event> {
    use AgentStatus::{Idle, Running, Waiting};
    enum K {
        Note,
        File,
        Agent(AgentStatus, i64),
    }
    use K::{Agent, File, Note};
    let failed = AgentStatus::Failed {
        error: "the test still fails".into(),
    };
    let rows = [
        (0, "ship", "Ship invite rate limiting", Note),
        (1, "plan", "Plan", Note),
        (1, "a1", "Add limiter", Agent(Waiting, 4)),
        (1, "a2", "Write burst tests", Agent(Running, 9)),
        (1, "lim", "limiter.go", File),
        (0, "flaky", "Fix flaky sync test", Note),
        (1, "a3", "Find the race", Agent(Waiting, 12)),
        (
            1,
            "a4",
            "Try a longer timeout on the whole sync suite",
            Agent(failed, 60),
        ),
        (0, "research", "Research: event storage", Note),
        (1, "a5", "Compare stores", Agent(Idle, 120)),
        (1, "sqlite", "Try SQLite", Note),
        (2, "a6", "Prototype", Agent(Running, 3)),
        (0, "tel", "Upgrade telemetry SDK", Note),
        (1, "a7", "Upgrade to v3", Agent(Idle, 21)),
        (0, "home", "Home server", Note),
        (1, "a9", "Disk cleanup", Agent(Running, 30)),
    ];
    let mut parents: Vec<NodeId> = Vec::new();
    rows.into_iter()
        .map(|(depth, id, title, kind)| {
            let id = NodeId::new(id);
            parents.truncate(depth);
            let parent = parents.last().cloned();
            parents.push(id.clone());
            let (kind, age) = match kind {
                Note => (NodeKind::Note, 0),
                File => (
                    NodeKind::File {
                        path: "limiter.go".into(),
                    },
                    0,
                ),
                Agent(status, age) => {
                    let mut info = agent(status);
                    (info.step, info.history) = doing(id.as_str(), &ago);
                    (NodeKind::Agent(Box::new(info)), age)
                }
            };
            Event::NodeAdded {
                node: Node {
                    id,
                    parent,
                    title: title.into(),
                    kind,
                    created_at: ago(age),
                    author: None,
                    pinned: false,
                    archived: false,
                    mark: Default::default(),
                },
                index: None,
            }
        })
        .collect()
}

/// What an agent is on, and its last hour.
fn doing(id: &str, ago: impl Fn(i64) -> Timestamp) -> (Option<String>, Vec<Stint>) {
    use Phase::{Failed, Idle, Waiting, Working};
    let (step, past): (_, &[(i64, Phase)]) = match id {
        "a1" => (None, &[(38, Working), (4, Waiting)]),
        "a2" => (
            Some("go test -run Burst ./limiter"),
            &[(26, Working), (14, Idle), (9, Working)],
        ),
        "a3" => (None, &[(59, Working), (12, Waiting)]),
        "a4" => (None, &[(44, Working), (31, Failed)]),
        "a6" => (
            Some("Replaying 100,000 events"),
            &[(33, Working), (24, Idle), (13, Working)],
        ),
        "a7" => (None, &[(57, Working), (21, Idle)]),
        "a9" => (Some("docker system df"), &[(30, Working)]),
        _ => (None, &[]),
    };
    let past = past.iter().map(|&(minutes, phase)| Stint {
        from: ago(minutes),
        phase,
    });
    (step.map(str::to_owned), past.collect())
}

fn agent(status: AgentStatus) -> AgentInfo {
    AgentInfo {
        harness: HarnessRef {
            id: "claude-code".into(),
            label: "Claude Code".into(),
        },
        cwd: "~/src/invites".into(),
        status,
        capabilities: Capabilities::default(),
        model: None,
        mode: None,
        usage: Usage {
            context_used: Some(82_000),
            context_window: Some(200_000),
            cost_usd: Some(1.20),
            ..Usage::default()
        },
        jobs: Vec::new(),
        turns_ended: 0,
        seen_turns: None,
        step: None,
        history: Vec::new(),
        effort: None,
    }
}

/// One with a finding, one whose last run failed, and one that is off.
fn schedules(ago: impl Fn(i64) -> Timestamp) -> Vec<Event> {
    const DAY: i64 = 24 * 60;
    let run = |days: i64, outcome, summary: &str, agent: Option<&str>| ScheduleRun {
        agent: agent.map(NodeId::new),
        at: ago(days * DAY + 90),
        by_hand: false,
        outcome: Some(outcome),
        summary: Some(summary.into()),
        ended_at: Some(ago(days * DAY + 84)),
    };
    let schedule = |id: &str, title: &str, cron: &str, prompt: &str, runs| Schedule {
        id: ScheduleId::new(id),
        parent: None,
        title: title.into(),
        cron: cron.into(),
        agent: StartAgent {
            harness: "claude-code".into(),
            cwd: "~/src/invites".into(),
            prompt: Some(prompt.into()),
            model: None,
            mode: None,
            effort: None,
        },
        enabled: true,
        catch_up: true,
        last_run: None,
        next_run: Some(ago(-22 * 60)),
        runs,
    };
    let quiet = "Read 214 runs. No new flaky tests.";
    let race = "sync_test failed in 3 of 214 runs, always at the clock read.";
    let mut watch: Vec<_> = (4..18)
        .rev()
        .map(|day| match day {
            13 => run(day, RunOutcome::Found, "cache_test timed out twice.", None),
            9 => run(
                day,
                RunOutcome::Failed,
                "~/src/invites is not a directory",
                None,
            ),
            _ => run(day, RunOutcome::Nothing, quiet, None),
        })
        .collect();
    watch.push(run(3, RunOutcome::Found, race, Some("a3")));
    watch.push(run(
        2,
        RunOutcome::SameAsBefore,
        "sync_test, as before.",
        None,
    ));
    watch.push(run(
        1,
        RunOutcome::Skipped,
        "The run before it was still going.",
        None,
    ));
    watch.push(run(0, RunOutcome::Unknown, "", Some("a4")));
    let failed = vec![
        run(
            7,
            RunOutcome::Found,
            "Two updates with security fixes.",
            None,
        ),
        run(0, RunOutcome::Failed, "Claude Code is not logged in.", None),
    ];
    let mut off = schedule(
        "s3",
        "Clean old branches",
        "0 22 * * *",
        "Delete merged branches.",
        Vec::new(),
    );
    off.enabled = false;
    off.next_run = None;
    let look = "Look at yesterday's CI runs. Report tests that failed and then passed.";
    [
        schedule("s1", "Flaky test watch", "30 8 * * 1-5", look, watch),
        schedule(
            "s2",
            "Dependency check",
            "0 9 * * 1",
            "Look for updates.",
            failed,
        ),
        off,
    ]
    .map(|schedule| Event::ScheduleSaved { schedule })
    .into()
}

fn asks(ago: impl Fn(i64) -> Timestamp) -> Vec<Event> {
    let option = |id: &str, label: &str, kind| PermissionOption {
        id: id.into(),
        label: label.into(),
        kind,
    };
    let choice = |id: &str, label: &str| QuestionOption {
        id: id.into(),
        label: label.into(),
    };
    let asks = [
        (
            "a1",
            4,
            AskKind::Permission {
                title: "Run the database migration?".into(),
                detail: Some("goose up  # creates invite_buckets".into()),
                tool: None,
                options: vec![
                    option("allow", "Allow", PermissionKind::AllowOnce),
                    option("deny", "Deny", PermissionKind::RejectOnce),
                ],
            },
        ),
        (
            "a3",
            12,
            AskKind::Question {
                question: "Fake clock, or a longer timeout?".into(),
                options: vec![
                    choice("clock", "Fake clock"),
                    choice("timeout", "Longer timeout"),
                ],
                free_text: false,
            },
        ),
    ];
    asks.into_iter()
        .map(|(agent, age, kind)| Event::AskOpened {
            ask: Ask {
                id: AskId::new(format!("ask-{agent}")),
                agent: agent.into(),
                at: ago(age),
                kind,
            },
        })
        .collect()
}

fn widget(at: Timestamp) -> Event {
    let blocks = vec![
        WidgetBlock::Metric {
            label: "p99 send latency".into(),
            value: "42 ms".into(),
        },
        WidgetBlock::Progress {
            label: "Burst tests".into(),
            value: 0.6,
        },
        WidgetBlock::Table {
            headers: vec!["Requests/s".into(), "Rejected".into(), "p99".into()],
            rows: vec![
                vec!["100".into(), "0".into(), "31 ms".into()],
                vec!["500".into(), "380".into(), "42 ms".into()],
            ],
        },
        WidgetBlock::Buttons {
            buttons: vec![WidgetButton {
                label: "Run the load test again".into(),
                prompt: "Run the load test again.".into(),
            }],
        },
    ];
    Event::NodeAdded {
        node: Node {
            id: "load".into(),
            parent: Some("ship".into()),
            title: "Load test".into(),
            kind: NodeKind::Widget(Widget { blocks }),
            created_at: at,
            author: None,
            pinned: true,
            archived: false,
            mark: Default::default(),
        },
        index: None,
    }
}

/// An HTML page the chat's agent published.
fn page(at: Timestamp) -> [Event; 2] {
    let added = Event::NodeAdded {
        node: Node {
            id: "report".into(),
            parent: Some("a1".into()),
            title: "Burst report".into(),
            kind: NodeKind::Artifact {
                blob: String::new(),
                mime: "text/html".into(),
            },
            created_at: at,
            author: None,
            pinned: false,
            archived: false,
            mark: Default::default(),
        },
        index: None,
    };
    let content = Event::NoteRevised {
        node: "report".into(),
        note: NoteDoc {
            revision: 1,
            markdown: include_str!("fixture/page.html").into(),
        },
        by: Actor::Agent { node: "a1".into() },
    };
    [added, content]
}

/// A markdown document the chat's agent published.
fn document(at: Timestamp) -> [Event; 2] {
    let added = Event::NodeAdded {
        node: Node {
            id: "rollout-plan".into(),
            parent: Some("a1".into()),
            title: "Rollout plan".into(),
            kind: NodeKind::Artifact {
                blob: String::new(),
                mime: "text/markdown".into(),
            },
            created_at: at,
            author: Some("a1".into()),
            pinned: false,
            archived: false,
            mark: Default::default(),
        },
        index: None,
    };
    let content = Event::NoteRevised {
        node: "rollout-plan".into(),
        note: NoteDoc {
            revision: 1,
            markdown: "# Rollout plan\n\nShip the limiter behind a flag, then turn it on for \
                       one workspace in ten.\n\n- [ ] Watch the refused invites for a day\n\
                       - [ ] Raise the share to all of them\n"
                .into(),
        },
        by: Actor::Agent { node: "a1".into() },
    };
    [added, content]
}

/// A note with one of everything.
const RESEARCH: &str = "\
Where to keep events, and what it costs to read them back.

## Compared

| Store | Write 100k | Replay |
|---|---|---|
| SQLite | 0.9 s | 0.4 s |
| Files | 0.3 s | 2.1 s |

1. Write a batch in one transaction
2. Read it back
   - from the start
   - [ ] from a sequence number

> Replay is what people wait for.

```sql
create table events (
  seq integer primary key,
  json text not null
);
```

```mermaid
flowchart LR
  Agent --> Server --> SQLite
```
";

const PLAN_TITLE: &str = "Invite rate limiting";

/// One markdown block per entry, so that comments can be anchored to it.
const PLAN: [&str; 6] = [
    "Limit how fast a workspace can send invites, so a script cannot spam addresses.",
    "Each workspace gets **20 invites an hour**. The bucket refills gradually rather than all at once.",
    "When the limit is hit, the API answers `429` with the number of seconds to wait.",
    "Counts are stored in the database so a restart does not reset them.",
    "## Steps",
    "- [x] add the `invite_buckets` table\n- [ ] check the bucket before sending\n- [ ] test bursts and the refill",
];

/// The plan note and the comment already in its margin.
fn plan(at: Timestamp) -> Vec<Event> {
    let markdown = format!("# {PLAN_TITLE}\n\n{}", PLAN.join("\n\n"));
    let block = lim_core::units::units(&markdown)[2].range.clone();
    let comment = Comment {
        id: "c1".into(),
        node: "plan".into(),
        anchor: Anchor::Text {
            revision: 1,
            start: block.start,
            end: block.end,
            quote: markdown[block].into(),
        },
        author: Actor::User,
        text: "Why per workspace and not per user?".into(),
        at,
        replies: vec![Reply {
            author: Actor::Agent { node: "a1".into() },
            text:
                "One admin invites for the whole team, so a per-user limit is easy to get around."
                    .into(),
            at,
        }],
        resolved: false,
        sent: true,
        delivery: Delivery::Delivered,
        to: Some("a1".into()),
        resolved_by: None,
    };
    vec![
        Event::NoteRevised {
            node: "plan".into(),
            note: NoteDoc {
                revision: 1,
                markdown,
            },
            by: Actor::User,
        },
        Event::CommentAdded { comment },
    ]
}

struct Sample {
    input: &'static str,
    ran: bool,
    /// Prefix, highlighted part, suffix.
    was: [&'static str; 3],
    now: [&'static str; 3],
    /// '+', '-' or ' ' and the line.
    code: &'static [(char, &'static str)],
}

const REVIEW_LEAD: &str =
    "Sending telemetry no longer makes users wait, but events can now be lost at shutdown.";

const EXAMPLES: [Sample; 3] = [
    Sample {
        input: "Telemetry server is down while a user saves a file",
        ran: true,
        was: ["The save ", "waits 30 seconds", ", then succeeds"],
        now: ["The save ", "returns at once", " and the event is queued"],
        code: &[
            (' ', "func (s *Store) Save(f File) error {"),
            ('-', "    s.telemetry.Send(ctx, saved(f))"),
            ('+', "    s.telemetry.Enqueue(saved(f))"),
            (' ', "    return nil"),
            (' ', "}"),
        ],
    },
    Sample {
        input: "100 events in one second",
        ran: true,
        was: ["", "100 requests", ""],
        now: ["", "1 request", " with 100 events"],
        code: &[(
            '+',
            "client := telemetry.New(telemetry.Batch(100, time.Second))",
        )],
    },
    Sample {
        input: "The process is stopped with events still queued",
        ran: false,
        was: ["", "Nothing is queued, so nothing is lost", ""],
        now: ["Queued events are ", "lost after 5 seconds", ""],
        code: &[
            (
                '+',
                "ctx, cancel := context.WithTimeout(ctx, 5*time.Second)",
            ),
            ('+', "defer client.Flush(ctx)"),
        ],
    },
];

/// Title, reason, example index.
const STEPS: [(&str, &str, usize); 3] = [
    (
        "Events can now be lost at shutdown",
        "Look here first. Anything still queued after 5 seconds is dropped.",
        2,
    ),
    (
        "Saving no longer waits for telemetry",
        "This is the point of the upgrade.",
        0,
    ),
    (
        "Events are sent in batches",
        "Fewer requests. A dashboard that counts requests will read lower.",
        1,
    ),
];

const TURNS: [(&str, &str, usize); 3] = [
    (
        "Upgrade the telemetry SDK to v3.",
        "v3 renamed Send to Enqueue and made it return immediately.",
        0,
    ),
    (
        "Do not send one request per event.",
        "Added batching of 100 events or one second.",
        1,
    ),
    (
        "What happens to queued events on exit?",
        "Added a flush with a 5 second limit.",
        2,
    ),
];

fn lines(code: &[(char, &str)]) -> Vec<DiffLine> {
    code.iter()
        .map(|&(sign, text)| DiffLine {
            kind: match sign {
                '+' => LineKind::Add,
                '-' => LineKind::Remove,
                _ => LineKind::Context,
            },
            text: text.into(),
        })
        .collect()
}

/// The file each example is about.
const FILES: [&str; 3] = ["telemetry.go", "client.go", "main.go"];

fn changed(example: usize) -> Vec<FileDiff> {
    vec![FileDiff {
        path: FILES[example].into(),
        old_path: None,
        change: FileChange::Modified,
        hash: format!("example-{example}"),
        hunks: vec![Hunk {
            old_start: 1,
            new_start: 1,
            lines: lines(EXAMPLES[example].code),
        }],
    }]
}

fn marked([prefix, mark, suffix]: [&str; 3]) -> Marked {
    Marked {
        prefix: prefix.into(),
        mark: mark.into(),
        suffix: suffix.into(),
    }
}

/// The turns and the review of the SDK upgrade.
fn review(ago: impl Fn(i64) -> Timestamp) -> Vec<Event> {
    let node = NodeId::new("a7");
    let mut events: Vec<Event> = TURNS
        .iter()
        .enumerate()
        .map(|(i, &(prompt, summary, example))| Event::TurnStarted {
            node: node.clone(),
            turn: Turn {
                id: TurnId::new(format!("turn-{i}")),
                prompt: prompt.into(),
                summary: Some(summary.into()),
                started_at: ago(57 - 12 * i as i64),
                ended_at: Some(ago(48 - 12 * i as i64)),
                files: changed(example),
                shared_with: Vec::new(),
            },
        })
        .collect();
    let doc = ReviewDoc {
        title: "Review: telemetry SDK".into(),
        diff_hash: "fixture".into(),
        lead: REVIEW_LEAD.into(),
        examples: EXAMPLES
            .iter()
            .map(|e| Example {
                input: e.input.into(),
                evidence: if e.ran {
                    Evidence::Tested {
                        command: "fixture-run".into(),
                    }
                } else {
                    Evidence::Inferred
                },
                before: marked(e.was),
                after: marked(e.now),
                code: lines(e.code),
            })
            .collect(),
        unchanged: vec!["The events sent and their fields are the same.".into()],
        unsure: vec!["Whether 5 seconds is enough on a slow network.".into()],
        steps: STEPS
            .iter()
            .map(|&(title, reason, example)| Step {
                title: title.into(),
                reason: reason.into(),
                files: changed(example),
            })
            .collect(),
    };
    events.push(Event::ChangesChanged {
        node: node.clone(),
        changes: Changes {
            end: "fixture".into(),
            files: (0..FILES.len()).flat_map(changed).collect(),
        },
    });
    events.push(Event::ReviewChanged {
        node,
        progress: ReviewProgress::Ready { doc: Box::new(doc) },
    });
    events
}
