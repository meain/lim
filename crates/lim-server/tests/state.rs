//! Tree, notes, commands, restarts and the socket.

mod common;

use common::*;
use lim_core::Replica;
use lim_harness::fake::Step;
use lim_proto::*;
use lim_server::Server;

#[test]
fn stored_tasks_become_notes() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let open = note(&server, None, "open");
    let ticked = note(&server, None, "ticked");
    server.shutdown();

    let db = rusqlite::Connection::open(w.data().join("lim.db")).unwrap();
    for (id, done) in [(&open, false), (&ticked, true)] {
        db.execute(
            "UPDATE nodes SET json = json_set(json, '$.kind.type', 'task',
                 '$.kind.done', json(?)) WHERE id = ?",
            [done.to_string().as_str(), id.as_str()],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE events SET payload = json_set(payload, '$.node.kind.type', 'task',
             '$.node.kind.done', json('false')) WHERE json_extract(payload, '$.type') = 'node_added'",
        [],
    )
    .unwrap();
    drop(db);

    let (server, _) = w.open(Vec::new());
    let replica = server.replica();
    for (id, emoji) in [(&open, None), (&ticked, Some("\u{2705}"))] {
        let node = replica.node(id).unwrap();
        assert_eq!(node.kind, NodeKind::Note);
        assert_eq!(node.mark.emoji.as_deref(), emoji);
    }
    let db = rusqlite::Connection::open(w.data().join("lim.db")).unwrap();
    let left: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM events WHERE payload LIKE '%\"task\"%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn the_tree_and_notes_survive_a_restart() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let a = note(&server, None, "a");
    let b = note(&server, None, "b");
    let milk = add(
        &server,
        Some(&a),
        "",
        NewNode::Note {
            markdown: "# Buy milk\n\nmore".into(),
        },
    );
    let c = note(&server, Some(&a), "c");
    run(
        &server,
        Command::MoveNode {
            node: b.clone(),
            parent: Some(a.clone()),
            index: Some(0),
        },
    );
    run(
        &server,
        Command::SetPinned {
            node: c.clone(),
            pinned: true,
        },
    );
    run(
        &server,
        Command::SetMark {
            node: c.clone(),
            mark: Mark {
                done: false,
                color: Some(MarkColor::Teal),
                emoji: None,
                snoozed: None,
            },
        },
    );
    run(
        &server,
        Command::RenameNode {
            node: c.clone(),
            title: "see".into(),
        },
    );
    let into_itself = Command::MoveNode {
        node: a.clone(),
        parent: Some(c.clone()),
        index: None,
    };
    assert_eq!(fail(&server, into_itself), ErrorCode::Invalid);
    assert_eq!(
        fail(&server, Command::RemoveNode { node: "no".into() }),
        ErrorCode::NotFound
    );

    let quick = run(
        &server,
        Command::QuickNote {
            text: "remember this".into(),
        },
    )
    .unwrap();
    run(
        &server,
        Command::QuickNote {
            text: "and this".into(),
        },
    );
    let replica = server.replica();
    assert_eq!(replica.children(None).len(), 2, "one Quick notes node");
    assert_eq!(replica.node(&milk).unwrap().title, "Buy milk");
    assert_eq!(
        replica.children(Some(&a)),
        [b.clone(), milk.clone(), c.clone()]
    );
    let before = replica.snapshot([]);
    server.shutdown();

    let (server, _) = w.open(Vec::new());
    assert_eq!(server.replica().snapshot([]), before);
    assert_eq!(
        detail(&server, &quick).note.unwrap().markdown,
        "remember this"
    );

    run(&server, Command::RemoveNode { node: a.clone() });
    assert!(server.replica().node(&c).is_none());
    assert!(server.detail(&milk).unwrap().is_none());
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert_eq!(server.replica().children(None).len(), 1);
}

#[test]
fn note_edits_merge_or_conflict() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let n = add(
        &server,
        None,
        "n",
        NewNode::Note {
            markdown: "one\n\ntwo\n\nthree\n".into(),
        },
    );
    let edit = |base, text: &str| Command::EditNote {
        node: n.clone(),
        base_revision: base,
        markdown: text.into(),
    };
    run(&server, edit(1, "ONE\n\ntwo\n\nthree\n"));
    run(&server, edit(1, "one\n\ntwo\n\nTHREE\n"));
    let doc = detail(&server, &n).note.unwrap();
    assert_eq!(
        (doc.revision, doc.markdown.as_str()),
        (3, "ONE\n\ntwo\n\nTHREE\n")
    );
    assert_eq!(
        fail(&server, edit(1, "uno\n\ntwo\n\nthree\n")),
        ErrorCode::Conflict
    );
    assert_eq!(fail(&server, edit(99, "x")), ErrorCode::Conflict);
}

#[test]
fn a_command_is_applied_once() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let add = Command::QuickNote {
        text: "once".into(),
    };
    let ok = id();
    let first = server
        .execute(ok.clone(), add.clone(), Actor::User)
        .unwrap();
    let bad = id();
    let missing = Command::RemoveNode { node: "no".into() };
    let refused = server.execute(bad.clone(), missing, Actor::User);
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert_eq!(server.execute(ok, add.clone(), Actor::User), Ok(first));
    // The remembered result, not a second run.
    assert_eq!(server.execute(bad, add, Actor::User), refused);
    assert_eq!(server.replica().walk().count(), 2);
}

#[test]
fn two_servers_cannot_share_a_data_dir() {
    let w = world();
    let (_server, _) = w.open(Vec::new());
    let second = Server::open(w.config(), Vec::new());
    assert_eq!(second.err().map(|e| e.code), Some(ErrorCode::Conflict));
}

#[test]
fn a_bad_token_or_version_is_refused() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let net = server.start_net().unwrap();
    for (protocol, token, code) in [
        (PROTOCOL_VERSION, "wrong", ErrorCode::Unauthorized),
        (99, TOKEN, ErrorCode::Version),
    ] {
        let mut client = Client::raw(
            &net,
            Hello {
                protocol,
                token: token.into(),
                client: "test".into(),
                last_seq: None,
            },
        );
        match client.next() {
            ServerFrame::Refused { error } => assert_eq!(error.code, code),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_client_resumes_from_the_last_event_it_saw() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let net = server.start_net().unwrap();
    let mut client = Client::connect(&net, None);
    assert!(matches!(
        client.next(),
        ServerFrame::Welcome { resumed: false, .. }
    ));
    let mut replica = Replica::from_snapshot(client.snapshot());
    assert_eq!(replica.harnesses()[0].id, "fake");
    drop(client);

    let a = note(&server, None, "while away");
    note(&server, Some(&a), "child");
    let mut client = Client::connect(&net, Some(replica.seq()));
    assert!(matches!(
        client.next(),
        ServerFrame::Welcome { resumed: true, .. }
    ));
    let head = server.replica().seq();
    while replica.node(&a).is_none() || replica.children(Some(&a)).is_empty() {
        match client.next() {
            ServerFrame::Event { envelope } => {
                assert!(!matches!(envelope.event, Event::NoteRevised { .. }));
                replica.apply(&envelope);
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(replica.seq() <= head);
    assert_eq!(
        replica.snapshot([]).nodes,
        server.replica().snapshot([]).nodes
    );

    // A position from another log gets a snapshot instead.
    let mut client = Client::connect(&net, Some(Seq(10_000)));
    assert!(matches!(
        client.next(),
        ServerFrame::Welcome { resumed: false, .. }
    ));
    assert_eq!(client.snapshot().nodes.len(), 2);
}

#[test]
fn content_goes_to_subscribers_and_streams_in_chunks() {
    let w = world();
    let chunks: Vec<String> = (0..500).map(|i| format!("{i} ")).collect();
    let (server, _) = w.open(vec![vec![Step::Say(chunks.clone())]]);
    let net = server.start_net().unwrap();
    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);

    let mut client = Client::connect(&net, None);
    let mut replica = Replica::from_snapshot(client.snapshot());
    client.send(ClientFrame::Subscribe { node: node.clone() });
    replica.load(client.find(|f| match f {
        ServerFrame::Detail { detail } => Some(*detail),
        _ => None,
    }));
    let sent = client.command(Command::Prompt {
        node: node.clone(),
        text: "go".into(),
    });
    let mut appends = 0;
    let mut done = false;
    let mut finished = false;
    while !(done && finished) {
        match client.next() {
            ServerFrame::Event { envelope } => {
                appends += usize::from(matches!(envelope.event, Event::TextAppended { .. }));
                finished |= matches!(
                    envelope.event,
                    Event::AgentStatusChanged {
                        status: AgentStatus::Idle,
                        ..
                    }
                );
                replica.apply(&envelope);
            }
            ServerFrame::Done { command, .. } => done = command == sent,
            other => panic!("{other:?}"),
        }
    }
    assert!(appends > 0 && appends < chunks.len(), "{appends} appends");
    assert_eq!(replica.items(&node), detail(&server, &node).items);
    assert_eq!(replica.items(&node)[1].body.text(), chunks.concat());
}

#[test]
fn older_items_are_paged_in() {
    let w = world();
    let turn = (0..150).map(|i| say(&format!("m{i}"))).collect();
    let (server, _) = w.open(vec![turn]);
    let net = server.start_net().unwrap();
    let node = agent(&server, &w.work, Some("go"));
    turns(&server, &node, 1);
    let newest = detail(&server, &node);
    assert_eq!((newest.items.len(), newest.more_before), (100, true));

    let mut client = Client::connect(&net, None);
    client.send(ClientFrame::Page {
        node: node.clone(),
        before: newest.items[0].id.clone(),
        limit: 100,
    });
    let (items, more) = client.find(|f| match f {
        ServerFrame::Page {
            items, more_before, ..
        } => Some((items, more_before)),
        _ => None,
    });
    assert_eq!((items.len(), more), (51, false));
    assert_eq!(items[0].body.text(), "go");
    assert_eq!(items[50].body.text(), "m49");
}

#[test]
fn schedules_start_agents_when_due() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let schedule = |cron: &str| Schedule {
        id: "nightly".into(),
        parent: None,
        title: "Nightly".into(),
        cron: cron.into(),
        agent: StartAgent {
            harness: "fake".into(),
            cwd: w.work.to_string_lossy().into_owned(),
            prompt: Some("tidy".into()),
            model: None,
            mode: None,
            effort: None,
        },
        enabled: true,
        catch_up: true,
        last_run: None,
        next_run: None,
        runs: Vec::new(),
    };
    let bad = Command::SaveSchedule {
        schedule: schedule("every day"),
    };
    assert_eq!(fail(&server, bad), ErrorCode::Invalid);
    run(
        &server,
        Command::SaveSchedule {
            schedule: schedule("0 3 * * *"),
        },
    );
    let due = server.replica().schedules()[0].next_run.unwrap();
    server.tick(Timestamp(due.0 - 1));
    assert!(server.replica().children(None).is_empty());
    server.tick(due);
    server.tick(due);
    let replica = server.replica();
    assert_eq!(replica.children(None).len(), 1);
    assert_eq!(replica.schedules()[0].last_run, Some(due));
    assert!(replica.schedules()[0].next_run.unwrap() > due);
    let node = replica.children(None)[0].clone();
    turns(&server, &node, 1);
    assert_eq!(harness.specs.lock().unwrap().len(), 1);
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert_eq!(server.replica().schedules().len(), 1);
}

#[test]
fn clients_learn_what_can_be_started() {
    let w = world();
    let mut config = w.config();
    config.settings.default_cwd = Some("~".into());
    config.settings.directories = vec!["/srv/code".into()];
    config.unavailable = [("missing".to_owned(), "not installed".to_owned())].into();
    let fake = |id| std::sync::Arc::new(Named(id)) as std::sync::Arc<dyn lim_harness::Harness>;
    let server = Server::open(config.clone(), vec![fake("fake"), fake("missing")]).unwrap();
    let net = server.start_net().unwrap();
    let mut client = Client::connect(&net, None);
    let mut replica = Replica::from_snapshot(client.snapshot());
    let options = replica.start_options().clone();
    let ids: Vec<_> = options.harnesses.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["fake", "missing"]);
    assert_eq!(
        options.harnesses[1].unavailable.as_deref(),
        Some("not installed")
    );
    assert_eq!(options.default_cwd.as_deref(), Some("~"));
    assert_eq!(options.directories, ["/srv/code"]);
    assert!(options.recent.is_empty());

    let node = agent(&server, &w.work, None);
    wait_status(&server, &node, AgentStatus::Idle);
    while replica.start_options().recent.is_empty()
        || replica.start_options().harnesses[0].models.is_empty()
    {
        if let ServerFrame::Event { envelope } = client.next() {
            replica.apply(&envelope);
        }
    }
    let learned = replica.start_options().clone();
    assert_eq!(learned.recent, [w.work.to_string_lossy()]);
    assert_eq!(learned.harnesses[0].models[0].id, "m1");
    server.shutdown();
    let server = Server::open(config, vec![fake("fake"), fake("missing")]).unwrap();
    assert_eq!(server.replica().start_options(), &learned, "remembered");
}

/// A fake harness under another name, which reports a model once up.
struct Named(&'static str);

impl lim_harness::Harness for Named {
    fn info(&self) -> HarnessRef {
        HarnessRef {
            id: self.0.into(),
            label: self.0.into(),
        }
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn start(
        &self,
        _: lim_harness::SessionSpec,
        sink: lim_harness::Sink,
    ) -> Result<Box<dyn lim_harness::Session>, lim_harness::Error> {
        sink(lim_harness::HarnessEvent::Ready {
            session: "s".into(),
            capabilities: Capabilities {
                models: vec![Choice {
                    id: "m1".into(),
                    label: "M1".into(),
                }],
                ..Capabilities::default()
            },
            model: None,
            mode: None,
            effort: None,
        });
        Ok(Box::new(Quiet))
    }
}

/// Its sessions never come up.
struct Broken;

impl lim_harness::Harness for Broken {
    fn info(&self) -> HarnessRef {
        Named("fake").info()
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
    fn start(
        &self,
        _: lim_harness::SessionSpec,
        _: lim_harness::Sink,
    ) -> Result<Box<dyn lim_harness::Session>, lim_harness::Error> {
        Err(lim_harness::Error::Unsupported)
    }
}

struct Quiet;

impl lim_harness::Session for Quiet {
    fn prompt(&mut self, _: &str) -> Result<(), lim_harness::Error> {
        Ok(())
    }
    fn respond(&mut self, _: &AskId, _: Answer) -> Result<(), lim_harness::Error> {
        Ok(())
    }
    fn cancel(&mut self) -> Result<(), lim_harness::Error> {
        Ok(())
    }
}

#[test]
fn what_was_read_on_one_device_is_read_on_all() {
    let w = world();
    let (server, _) = w.open(vec![vec![say("one")], vec![say("two")]]);
    let node = agent(&server, &w.work, Some("hi"));
    let info = |server: &Server| {
        let replica = server.replica();
        replica.node(&node).unwrap().agent().unwrap().clone()
    };
    turns(&server, &node, 1);
    assert!(info(&server).unread());
    let seen = |turns| Command::MarkSeen {
        node: node.clone(),
        turns,
    };
    run(&server, seen(1));
    assert!(!info(&server).unread());
    prompt(&server, &node, "more");
    turns(&server, &node, 2);
    assert!(info(&server).unread());
    // A device that is behind, or ahead of what there is, changes nothing.
    run(&server, seen(1));
    assert!(info(&server).unread());
    run(&server, seen(9));
    assert_eq!(info(&server).seen_turns, Some(2));
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert!(!info(&server).unread());
}

#[test]
fn an_agent_that_never_starts_is_unread() {
    let w = world();
    let harness = std::sync::Arc::new(Broken);
    let server = Server::open(w.config(), vec![harness]).unwrap();
    let node = agent(&server, &w.work, Some("hi"));
    until("it to fail", || {
        matches!(status(&server, &node), AgentStatus::Failed { .. }).then_some(())
    });
    let replica = server.replica();
    let info = replica.node(&node).unwrap().agent().unwrap();
    assert!(info.unread());
}

#[test]
fn the_mode_last_chosen_is_remembered_by_harness() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    add(
        &server,
        None,
        "Agent",
        NewNode::Agent(StartAgent {
            harness: "fake".into(),
            cwd: w.work.to_string_lossy().into_owned(),
            prompt: None,
            model: None,
            mode: Some("auto".into()),
            effort: None,
        }),
    );
    let last = |server: &Server| {
        let replica = server.replica();
        replica.start_options().harnesses[0].last_mode.clone()
    };
    assert_eq!(last(&server).as_deref(), Some("auto"));
    // One started without saying leaves it.
    agent(&server, &w.work, None);
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert_eq!(last(&server).as_deref(), Some("auto"));
}

#[test]
fn defaults_fill_what_a_new_agent_leaves_unsaid() {
    let w = world();
    let (server, harness) = w.open(Vec::new());
    let cwd = w.work.to_string_lossy().into_owned();
    let own = AgentDefaults {
        model: Some("big".into()),
        mode: Some("auto".into()),
        effort: Some("high".into()),
    };
    let defaults = Defaults {
        cwd: Some(cwd.clone()),
        agents: [("fake".to_owned(), own)].into(),
        ..Defaults::default()
    };
    run(
        &server,
        Command::SetDefaults {
            defaults: defaults.clone(),
        },
    );
    let start = |model: Option<&str>| {
        let node = add(
            &server,
            None,
            "Agent",
            NewNode::Agent(StartAgent {
                harness: String::new(),
                cwd: String::new(),
                prompt: None,
                model: model.map(Into::into),
                mode: None,
                effort: None,
            }),
        );
        let replica = server.replica();
        replica.node(&node).unwrap().agent().unwrap().clone()
    };
    let unsaid = start(None);
    assert_eq!(unsaid.cwd, cwd);
    assert_eq!(unsaid.model.as_deref(), Some("big"));
    assert_eq!(unsaid.mode.as_deref(), Some("auto"));
    assert_eq!(unsaid.effort.as_deref(), Some("high"));
    assert_eq!(start(Some("small")).model.as_deref(), Some("small"));
    assert_eq!(start(Some("")).model, None, "the agent's own");
    until("the sessions to start", || {
        (harness.specs.lock().unwrap().len() == 3).then_some(())
    });
    server.shutdown();
    let (server, _) = w.open(Vec::new());
    assert_eq!(server.replica().start_options().defaults, defaults);
}

#[test]
fn a_snooze_ends_when_its_time_comes() {
    let w = world();
    let (server, _) = w.open(Vec::new());
    let a = note(&server, None, "a");
    let b = note(&server, Some(&a), "b");
    let snoozed = |until| Command::SetMark {
        node: b.clone(),
        mark: Mark {
            snoozed: Some(Snooze { until }),
            ..Mark::default()
        },
    };
    let asleep = |server: &Server| server.replica().is_snoozed(&b);
    run(&server, snoozed(None));
    server.tick(Timestamp(i64::MAX));
    assert!(asleep(&server), "only by hand");
    run(&server, snoozed(Some(Timestamp(5_000_000_000_000))));
    server.tick(Timestamp(4_999_999_999_999));
    assert!(asleep(&server));
    server.tick(Timestamp(5_000_000_000_000));
    assert!(!asleep(&server));
}
