//! One thread per agent. It owns the session, takes the server's requests and
//! the harness's events from one queue, and does the slow work (starting the
//! session, snapshots) without holding the state lock.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use lim_harness::{HarnessEvent, McpServer, Session, SessionSpec, Sink, StopReason};
use lim_proto::*;

use crate::store::set_agent;
use crate::{
    ActorHandle, Inner, Side, State, attachment, commands, git, mcp, new_id, now, options, schedule,
};

pub(crate) enum Msg {
    /// Bring the session up, resuming the earlier one if there was one.
    Start,
    Prompt(Prompt),
    Cancel,
    Respond(AskId, Answer),
    SetModel(String),
    SetMode(String),
    StopJob(JobId),
    Harness(u64, Box<HarnessEvent>),
    Shutdown,
}

pub(crate) struct Prompt {
    pub(crate) turn: TurnId,
    pub(crate) text: String,
    /// The comments it carries, each with the node it is on.
    pub(crate) comments: Vec<(NodeId, CommentId)>,
}

/// The queue of an agent's thread, started if needed.
pub(crate) fn actor(inner: &Arc<Inner>, state: &mut State, node: &NodeId) -> Sender<Msg> {
    if let Some(handle) = state.actors.get(node) {
        return handle.tx.clone();
    }
    let (tx, rx) = channel();
    let actor = Actor_ {
        inner: inner.clone(),
        node: node.clone(),
        tx: tx.clone(),
        session: None,
        epoch: 0,
        token: None,
        turn: None,
        queue: VecDeque::new(),
        asks: HashMap::new(),
    };
    let thread = std::thread::spawn(move || actor.run(rx));
    state.actors.insert(
        node.clone(),
        ActorHandle {
            tx: tx.clone(),
            thread: Some(thread),
        },
    );
    tx
}

/// Ends the agent of a removed node.
pub(crate) fn stop(inner: &Inner, state: &mut State, node: &NodeId) {
    state.live.retain(|_, (n, _)| n != node);
    state.reviewing.remove(node);
    if let Some(mut handle) = state.actors.remove(node) {
        let _ = handle.tx.send(Msg::Shutdown);
        if let Some(thread) = handle.thread.take() {
            inner.keep(thread);
        }
    }
}

struct Active {
    id: TurnId,
    start_tree: Option<String>,
}

struct Actor_ {
    inner: Arc<Inner>,
    node: NodeId,
    tx: Sender<Msg>,
    session: Option<Box<dyn Session>>,
    /// Tells the events of one session from those of an earlier one.
    epoch: u64,
    token: Option<String>,
    turn: Option<Active>,
    queue: VecDeque<Prompt>,
    /// Lim's ask ids to the session's.
    asks: HashMap<AskId, AskId>,
}

impl Actor_ {
    fn run(mut self, rx: Receiver<Msg>) {
        while let Ok(msg) = rx.recv() {
            if self.inner.stopping() {
                break;
            }
            match msg {
                Msg::Shutdown => break,
                Msg::Start => {
                    self.ensure_session();
                }
                Msg::Prompt(prompt) => {
                    if self.turn.is_some() {
                        self.queue.push_back(prompt);
                    } else {
                        self.begin(prompt);
                    }
                }
                Msg::Cancel => self.cancel(),
                Msg::Respond(ask, answer) => self.respond(&ask, answer),
                Msg::SetModel(model) => {
                    if let Some(s) = self.session.as_mut()
                        && let Err(e) = s.set_model(&model)
                    {
                        eprintln!("lim-server: {}: {e}", self.node);
                    }
                }
                Msg::SetMode(mode) => {
                    if let Some(s) = self.session.as_mut()
                        && let Err(e) = s.set_mode(&mode)
                    {
                        eprintln!("lim-server: {}: {e}", self.node);
                    }
                }
                Msg::StopJob(job) => {
                    if let Some(s) = self.session.as_mut()
                        && let Err(e) = s.stop_job(&job)
                    {
                        eprintln!("lim-server: {}: {e}", self.node);
                    }
                }
                Msg::Harness(epoch, event) => {
                    if epoch == self.epoch && self.session.is_some() {
                        self.on_event(*event);
                    }
                }
            }
        }
        // Removed or archived: what waited is not going to run.
        self.drop_queue();
        if let Some(mut session) = self.session.take()
            && !self.inner.stopping()
        {
            let _ = session.cancel();
            // What it ran goes with it, and it can no longer say so.
            let mut state = self.inner.state();
            let events = lost_jobs(&state, &self.node);
            self.commit(&mut state, events, Vec::new());
        }
        self.revoke();
    }

    fn info(&self) -> Option<AgentInfo> {
        let state = self.inner.state();
        state.replica.node(&self.node)?.agent().cloned()
    }

    /// Stores events unless the agent has been removed.
    fn commit(&self, state: &mut State, events: Vec<Event>, side: Vec<Side>) {
        if state.replica.node(&self.node).is_none() || self.inner.stopping() {
            return;
        }
        if let Err(e) = state.commit(events, None, side) {
            eprintln!("lim-server: {}: {}", self.node, e.message);
        }
    }

    fn status(&self, status: AgentStatus) -> Event {
        Event::AgentStatusChanged {
            node: self.node.clone(),
            status,
        }
    }

    fn revoke(&mut self) {
        if let Some(token) = self.token.take() {
            self.inner.state().grants.remove(&token);
        }
    }

    fn ensure_session(&mut self) -> bool {
        if self.session.is_some() {
            // A resume of a live session has nothing to do.
            let mut state = self.inner.state();
            let starting = state
                .replica
                .node(&self.node)
                .and_then(Node::agent)
                .is_some_and(|a| a.status == AgentStatus::Starting);
            if starting && self.turn.is_none() {
                let event = self.status(AgentStatus::Idle);
                self.commit(&mut state, vec![event], Vec::new());
            }
            return true;
        }
        let Some(info) = self.info() else {
            return false;
        };
        match self.start(info) {
            Ok(session) => {
                self.session = Some(session);
                true
            }
            Err(error) => {
                self.revoke();
                let mut state = self.inner.state();
                let event = self.status(AgentStatus::Failed { error });
                self.commit(&mut state, vec![event], Vec::new());
                false
            }
        }
    }

    fn start(&mut self, info: AgentInfo) -> Result<Box<dyn Session>, String> {
        let harness = self
            .inner
            .harness(&info.harness.id)
            .ok_or_else(|| format!("{} is not available", info.harness.label))?;
        self.epoch = u64::from_le_bytes(
            uuid::Uuid::new_v4().as_bytes()[..8]
                .try_into()
                .expect("eight bytes"),
        );
        let token = new_id();
        let resume = {
            let mut state = self.inner.state();
            state.grants.insert(
                token.clone(),
                mcp::Grant::Agent {
                    node: self.node.clone(),
                },
            );
            state.store.agent(&self.node).map_err(|e| e.to_string())?
        };
        self.token = Some(token.clone());
        let (tx, epoch) = (self.tx.clone(), self.epoch);
        let sink: Sink = Arc::new(move |event| {
            let _ = tx.send(Msg::Harness(epoch, Box::new(event)));
        });
        let spec = SessionSpec {
            cwd: PathBuf::from(&info.cwd),
            resume: resume.session.filter(|_| harness.capabilities().resume),
            model: info.model,
            mode: info.mode,
            effort: info.effort,
            mcp: vec![mcp_server(&self.inner, &token)],
        };
        harness.start(spec, sink).map_err(|e| e.to_string())
    }

    /// Makes drafts again of comments whose prompt will not run.
    fn give_back(&self, comments: &[(NodeId, CommentId)]) {
        if comments.is_empty() || self.inner.stopping() {
            return;
        }
        let mut state = self.inner.state();
        // Not those handed to another agent since.
        let events = comments
            .iter()
            .filter(|(_, id)| {
                let to = state.store.comment_target(id).ok().flatten();
                to.as_ref() == Some(&self.node)
            })
            .map(|(node, comment)| Event::CommentReturned {
                node: node.clone(),
                comment: comment.clone(),
            })
            .collect();
        // Not `self.commit`: the agent may be gone, and the comments not.
        if let Err(e) = state.commit(events, None, Vec::new()) {
            eprintln!("lim-server: {}: {}", self.node, e.message);
        }
    }

    fn drop_queue(&mut self) {
        let dropped: Vec<_> = self.queue.drain(..).flat_map(|p| p.comments).collect();
        self.give_back(&dropped);
    }

    fn begin(&mut self, prompt: Prompt) {
        let Some(info) = self.info() else {
            self.give_back(&prompt.comments);
            return;
        };
        let cwd = PathBuf::from(&info.cwd);
        // A session changes nothing before its prompt, so neither the start of
        // one nor the snapshot has to wait for the other.
        let (up, snapshot) = std::thread::scope(|s| {
            let inner = self.inner.clone();
            let snapshot = s.spawn({
                let cwd = &cwd;
                move || git::snapshot(&inner, cwd)
            });
            (self.ensure_session(), snapshot.join())
        });
        if !up {
            // Comments do not wait for an agent that may never start.
            let mut lost = prompt.comments;
            self.queue.retain(|p| {
                lost.extend(p.comments.iter().cloned());
                p.comments.is_empty()
            });
            self.give_back(&lost);
            let mut state = self.inner.state();
            let info = state.replica.node(&self.node).and_then(Node::agent);
            let error = match info.map(|a| &a.status) {
                Some(AgentStatus::Failed { error }) => error.clone(),
                _ => "It did not start.".into(),
            };
            let ended = schedule::ended(&state, &self.node, Some(error));
            let events = ended.map(|(event, _)| event).into_iter().collect();
            self.commit(&mut state, events, Vec::new());
            return;
        }
        // Again: starting the session may have changed it.
        let Some(info) = self.info() else { return };
        let snapshot = snapshot.unwrap_or_else(|_| Err("the snapshot panicked".into()));
        let start_tree = match snapshot {
            Ok(tree) => Some(tree),
            Err(e) => {
                eprintln!("lim-server: {}: no snapshot: {e}", self.node);
                None
            }
        };
        {
            let mut state = self.inner.state();
            let (mut events, shared_with) = shared(&state, &self.node, &cwd);
            events.push(Event::TurnStarted {
                node: self.node.clone(),
                turn: Turn {
                    id: prompt.turn.clone(),
                    prompt: prompt.text.clone(),
                    summary: None,
                    started_at: now(),
                    ended_at: None,
                    files: Vec::new(),
                    shared_with,
                },
            });
            if info.status != AgentStatus::Running {
                events.push(self.status(AgentStatus::Running));
            }
            for (node, comment) in &prompt.comments {
                let to = state.store.comment_target(comment).ok().flatten();
                if to.as_ref() != Some(&self.node) {
                    continue;
                }
                let (node, comment) = (node.clone(), comment.clone());
                let again = self
                    .queue
                    .iter()
                    .any(|p| p.comments.iter().any(|(_, c)| *c == comment));
                events.push(Event::CommentDelivered {
                    node: node.clone(),
                    comment: comment.clone(),
                });
                // A later prompt of the thread still waits.
                if again {
                    events.push(Event::CommentQueued {
                        node,
                        comment,
                        to: self.node.clone(),
                    });
                }
            }
            let mut side: Vec<Side> = Vec::new();
            if let Some(tree) = start_tree.clone() {
                let turn = prompt.turn.clone();
                side.push(Box::new(move |db| {
                    db.execute(
                        "UPDATE turns SET start_tree = ? WHERE id = ?",
                        [tree.as_str(), turn.as_str()],
                    )?;
                    Ok(())
                }));
            }
            self.commit(&mut state, events, side);
        }
        self.turn = Some(Active {
            id: prompt.turn,
            start_tree,
        });
        let session = self.session.as_mut().expect("ensured above");
        let (text, images) = attachment::resolve(&self.inner.config.data_dir, &prompt.text);
        if let Err(e) = session.prompt_with(&text, &images) {
            self.session = None;
            self.revoke();
            self.give_back(&prompt.comments);
            self.end(Some(e.to_string()));
        }
    }

    fn respond(&mut self, ask: &AskId, answer: Answer) {
        let (Some(theirs), Some(session)) = (self.asks.remove(ask), self.session.as_mut()) else {
            return;
        };
        let Err(e) = session.respond(&theirs, answer) else {
            return;
        };
        eprintln!("lim-server: {}: answer not taken: {e}", self.node);
        // It would wait for ever for what it will not hear: end it, to be resumed.
        self.session = None;
        self.asks.clear();
        self.revoke();
        let error = format!("The answer did not reach the agent: {e}");
        if self.turn.is_some() {
            self.end(Some(error));
        } else {
            let mut state = self.inner.state();
            let mut events = vec![self.status(AgentStatus::Failed { error })];
            withdraw(&state, &self.node, &mut events);
            self.commit(&mut state, events, Vec::new());
        }
    }

    fn cancel(&mut self) {
        self.drop_queue();
        match self.session.as_mut() {
            Some(session) if self.turn.is_some() => {
                if let Err(e) = session.cancel() {
                    eprintln!("lim-server: {}: {e}", self.node);
                }
            }
            _ => {
                let mut state = self.inner.state();
                let event = self.status(AgentStatus::Idle);
                self.commit(&mut state, vec![event], Vec::new());
            }
        }
    }

    fn global(&self, id: &str) -> String {
        format!("{}.{:x}.{id}", self.node, self.epoch)
    }

    fn on_event(&mut self, event: HarnessEvent) {
        match event {
            HarnessEvent::Ready {
                session,
                capabilities,
                model,
                mode,
                effort,
            } => {
                let mut state = self.inner.state();
                let Some(info) = state.replica.node(&self.node).and_then(Node::agent) else {
                    return;
                };
                let learned = options::refresh(
                    &self.inner,
                    &state,
                    Some((&info.harness.id, &capabilities)),
                    None,
                    None,
                );
                let mut events = vec![Event::AgentConfigured {
                    node: self.node.clone(),
                    capabilities,
                    model: model.or_else(|| info.model.clone()),
                    mode: mode.or_else(|| info.mode.clone()),
                    effort: effort.or_else(|| info.effort.clone()),
                }];
                if info.status == AgentStatus::Starting && self.turn.is_none() {
                    events.push(self.status(AgentStatus::Idle));
                }
                events.extend(learned);
                let side = vec![set_agent(&self.node, "session", session)];
                self.commit(&mut state, events, side);
            }
            HarnessEvent::Title(title) => self.retitle(&title),
            HarnessEvent::SlashCommands(commands) => {
                let mut state = self.inner.state();
                let Some(info) = state.replica.node(&self.node).and_then(Node::agent) else {
                    return;
                };
                let (harness, cwd) = (info.harness.id.clone(), info.cwd.clone());
                state.learn_slash_commands(&harness, &cwd, &commands);
            }
            HarnessEvent::Job(mut job) => {
                job.item = job.item.map(|i| ItemId::new(self.global(i.as_str())));
                let mut state = self.inner.state();
                // A job that moves on keeps the time it started.
                let jobs = state.replica.jobs(&self.node);
                if let Some(known) = jobs.iter().find(|j| j.id == job.id) {
                    job.started_at = known.started_at;
                    job.item = known.item.clone();
                }
                let node = self.node.clone();
                self.commit(
                    &mut state,
                    vec![Event::JobChanged { node, job }],
                    Vec::new(),
                );
            }
            HarnessEvent::ItemStarted(item) => self.item(item, true),
            HarnessEvent::ItemUpdated(item) => self.item(item, false),
            HarnessEvent::TextDelta { item, text } => {
                let id = ItemId::new(self.global(item.as_str()));
                let mut state = self.inner.state();
                if !state.live.contains_key(&id) {
                    let Ok(Some(found)) = state.store.item(&id) else {
                        return;
                    };
                    state.live.insert(id.clone(), (self.node.clone(), found));
                }
                if let Some((_, live)) = state.live.get_mut(&id)
                    && let ItemBody::Message { text: t, .. } | ItemBody::Thought { text: t } =
                        &mut live.body
                {
                    t.push_str(&text);
                    state.append_text(&self.node, &id, &text);
                }
            }
            HarnessEvent::Ask { id, kind } => {
                let ours = AskId::new(self.global(id.as_str()));
                self.asks.insert(ours.clone(), id);
                let mut state = self.inner.state();
                let events = vec![
                    Event::AskOpened {
                        ask: Ask {
                            id: ours,
                            agent: self.node.clone(),
                            at: now(),
                            kind,
                        },
                    },
                    self.status(AgentStatus::Waiting),
                ];
                self.commit(&mut state, events, Vec::new());
            }
            HarnessEvent::AskWithdrawn { id } => {
                let ours = AskId::new(self.global(id.as_str()));
                self.asks.remove(&ours);
                let mut state = self.inner.state();
                if state.replica.asks().iter().any(|a| a.id == ours) {
                    let mut events = vec![Event::AskResolved {
                        ask: ours,
                        answer: None,
                        by: Actor::System,
                    }];
                    if self.turn.is_some() && self.asks.is_empty() {
                        events.push(self.status(AgentStatus::Running));
                    }
                    self.commit(&mut state, events, Vec::new());
                }
            }
            HarnessEvent::Usage(usage) => {
                let mut state = self.inner.state();
                let event = Event::UsageUpdated {
                    node: self.node.clone(),
                    usage,
                };
                self.commit(&mut state, vec![event], Vec::new());
            }
            HarnessEvent::TurnEnded { reason } => {
                if self.turn.is_some() {
                    let note = match reason {
                        StopReason::Done | StopReason::Cancelled => None,
                        StopReason::MaxTokens => Some("Stopped: out of context or tokens."),
                        StopReason::Refused => Some("The model refused."),
                    };
                    if let Some(note) = note {
                        let item = Item {
                            id: ItemId::new(new_id()),
                            turn: self.turn.as_ref().map(|t| t.id.clone()),
                            at: now(),
                            body: ItemBody::Message {
                                role: Role::Agent,
                                text: note.into(),
                            },
                            job: None,
                        };
                        let mut state = self.inner.state();
                        let event = Event::ItemAdded {
                            node: self.node.clone(),
                            item,
                        };
                        self.commit(&mut state, vec![event], Vec::new());
                    }
                    self.end(None);
                }
            }
            HarnessEvent::Exited { error } => {
                self.session = None;
                self.revoke();
                if self.turn.is_some() {
                    self.end(error);
                } else {
                    let mut state = self.inner.state();
                    let status = match error {
                        Some(error) => AgentStatus::Failed { error },
                        None => AgentStatus::Idle,
                    };
                    let event = self.status(status);
                    self.commit(&mut state, vec![event], Vec::new());
                }
            }
        }
    }

    /// Takes the agent's title, unless someone has named the node since.
    fn retitle(&mut self, title: &str) {
        if title.trim().is_empty() {
            return;
        }
        let title = commands::headline(title);
        let mut state = self.inner.state();
        let Ok(row) = state.store.agent(&self.node) else {
            return;
        };
        let Some(node) = state.replica.node(&self.node) else {
            return;
        };
        if row.auto_title.as_ref() != Some(&node.title) || node.title == title {
            return;
        }
        let side = vec![set_agent(&self.node, "auto_title", title.clone())];
        let event = Event::NodeRenamed {
            node: self.node.clone(),
            title,
        };
        self.commit(&mut state, vec![event], side);
    }

    fn item(&mut self, mut item: Item, started: bool) {
        item.id = ItemId::new(self.global(item.id.as_str()));
        item.turn = self.turn.as_ref().map(|t| t.id.clone());
        let mut state = self.inner.state();
        let known = match state.live.get(&item.id) {
            Some((_, old)) => Some(old.clone()),
            None => state.store.item(&item.id).ok().flatten(),
        };
        item.at = known.as_ref().map_or_else(now, |k| k.at);
        if let Some(k) = known {
            item.turn = k.turn;
        }
        let streams = matches!(
            item.body,
            ItemBody::Message { .. } | ItemBody::Thought { .. }
        );
        // Text queued before this must reach clients before it does.
        state.flush();
        if started && streams {
            state
                .live
                .insert(item.id.clone(), (self.node.clone(), item.clone()));
        } else {
            state.live.remove(&item.id);
        }
        let node = self.node.clone();
        let step = self.turn.as_ref().and_then(|_| step(&item, started));
        let event = if started {
            Event::ItemAdded { node, item }
        } else {
            Event::ItemUpdated { node, item }
        };
        let mut events = vec![event];
        let info = state.replica.node(&self.node).and_then(Node::agent);
        if let Some(step) = step
            && info.is_some_and(|a| a.step.as_ref() != Some(&step))
        {
            events.push(Event::AgentStepped {
                node: self.node.clone(),
                step,
            });
        }
        self.commit(&mut state, events, Vec::new());
    }

    /// Closes the turn: diff, inbox, status, and the next queued prompt.
    fn end(&mut self, error: Option<String>) {
        let Some(turn) = self.turn.take() else { return };
        self.asks.clear();
        if let Some(info) = self.info() {
            let mut state = self.inner.state();
            let events = close_items(&mut state, &self.node);
            self.commit(&mut state, events, Vec::new());
            drop(state);
            let (end_tree, files) = changes(
                &self.inner,
                &self.node,
                Path::new(&info.cwd),
                turn.start_tree.as_deref(),
            );
            let base = review_base(&self.inner.state(), &self.node);
            let review = end_tree.as_deref().and_then(|end| {
                let base = base?;
                // Nothing accepted since this turn began: its diff is the one.
                if Some(&base) == turn.start_tree.as_ref() {
                    let (end, files) = (end.to_owned(), files.clone());
                    return Some(Changes { end, files });
                }
                up_for_review(&self.inner, Path::new(&info.cwd), base, end)
            });
            let mut state = self.inner.state();
            let mut events = Vec::new();
            let said = last_message(&state, &self.node, &turn.id);
            let mut side = finished(
                &self.node,
                &turn.id,
                said.as_deref(),
                files,
                end_tree,
                &mut events,
            );
            withdraw(&state, &self.node, &mut events);
            events.extend(review.map(|changes| Event::ChangesChanged {
                node: self.node.clone(),
                changes,
            }));
            let failed = error.is_some();
            let run = schedule::ended(&state, &self.node, error.clone());
            events.push(self.status(match error {
                Some(error) => AgentStatus::Failed { error },
                None => AgentStatus::Idle,
            }));
            let quiet = run.as_ref().is_some_and(|(_, outcome)| outcome.quiet());
            events.extend(run.map(|(event, _)| event));
            self.commit(&mut state, events, std::mem::take(&mut side));
            // A turn that failed is there to be seen.
            let asked = state.leaving.remove(&self.node) && !failed;
            // Not when `finish_run` or `archive_self` is called: archiving
            // stops the agent.
            if (quiet || asked) && self.queue.is_empty() && !schedule::wanted(&state, &self.node) {
                schedule::put_away(&self.inner, &mut state, &self.node);
            }
        }
        if let Some(next) = self.queue.pop_front() {
            self.begin(next);
        }
    }
}

pub(crate) fn mcp_server(inner: &Inner, token: &str) -> McpServer {
    let command = inner
        .config
        .mcp_command
        .clone()
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| "lim-server".into());
    McpServer {
        name: "lim".into(),
        command,
        args: vec!["mcp".into()],
        env: vec![
            ("LIM_MCP_ADDR".into(), inner.mcp_addr.to_string()),
            ("LIM_MCP_TOKEN".into(), token.into()),
        ],
    }
}

/// What an agent is doing, going by the item it is on.
fn step(item: &Item, started: bool) -> Option<String> {
    if item.job.is_some() {
        return None;
    }
    match &item.body {
        ItemBody::Tool(call)
            if matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
                && !call.title.trim().is_empty() =>
        {
            Some(commands::headline(&call.title))
        }
        ItemBody::Thought { .. } if started => Some("Thinking".into()),
        ItemBody::Message {
            role: Role::Agent, ..
        } if started => Some("Replying".into()),
        _ => None,
    }
}

/// Other agents mid-turn in the same directory, and the events that add this
/// one to their turns.
fn shared(state: &State, node: &NodeId, cwd: &Path) -> (Vec<Event>, Vec<NodeId>) {
    let mut events = Vec::new();
    let mut with = Vec::new();
    for (_, other) in state.replica.walk() {
        let Some(info) = other.agent() else { continue };
        let theirs = Path::new(&info.cwd);
        if other.id == *node || !(theirs.starts_with(cwd) || cwd.starts_with(theirs)) {
            continue;
        }
        let Ok(turns) = state.store.turns(&other.id) else {
            continue;
        };
        let Some(mut turn) = turns.into_iter().next_back().map(|t| t.turn) else {
            continue;
        };
        if turn.ended_at.is_none() {
            with.push(other.id.clone());
            if !turn.shared_with.contains(node) {
                turn.shared_with.push(node.clone());
                events.push(Event::TurnStarted {
                    node: other.id.clone(),
                    turn,
                });
            }
        }
    }
    (events, with)
}

/// Where the review of an agent's changes starts: the last accept, else its
/// first turn.
pub(crate) fn review_base(state: &State, node: &NodeId) -> Option<String> {
    let accepted = state.store.agent(node).ok()?.review_base;
    accepted.or_else(|| {
        let turns = state.store.turns(node).ok()?;
        turns.into_iter().find_map(|t| t.start_tree)
    })
}

/// The changes between `base` and `end`; `None` if they cannot be read.
pub(crate) fn up_for_review(inner: &Inner, cwd: &Path, base: String, end: &str) -> Option<Changes> {
    match git::diff(inner, cwd, &base, end) {
        Ok(files) => Some(Changes {
            end: end.to_owned(),
            files,
        }),
        Err(e) => {
            eprintln!("lim-server: no diff of {}: {e}", cwd.display());
            None
        }
    }
}

/// The end snapshot of a turn and what changed since its start.
fn changes(
    inner: &Inner,
    node: &NodeId,
    cwd: &Path,
    start: Option<&str>,
) -> (Option<String>, Vec<FileDiff>) {
    let Some(start) = start else {
        return (None, Vec::new());
    };
    let result = git::snapshot(inner, cwd)
        .and_then(|end| git::diff(inner, cwd, start, &end).map(|files| (end, files)));
    match result {
        Ok((end, files)) => (Some(end), files),
        Err(e) => {
            eprintln!("lim-server: {node}: no diff: {e}");
            (None, Vec::new())
        }
    }
}

/// `TurnFinished`, first in `events`, and the end tree to record.
fn finished(
    node: &NodeId,
    turn: &TurnId,
    said: Option<&str>,
    files: Vec<FileDiff>,
    end_tree: Option<String>,
    events: &mut Vec<Event>,
) -> Vec<Side> {
    events.push(Event::TurnFinished {
        node: node.clone(),
        turn: turn.clone(),
        summary: said.map(commands::headline),
        files,
    });
    let turn = turn.clone();
    match end_tree {
        None => Vec::new(),
        Some(tree) => vec![Box::new(move |db| {
            db.execute(
                "UPDATE turns SET end_tree = ? WHERE id = ?",
                [tree.as_str(), turn.as_str()],
            )?;
            Ok(())
        })],
    }
}

/// Resolves the permissions and questions an agent can no longer hear about.
fn withdraw(state: &State, node: &NodeId, events: &mut Vec<Event>) {
    for ask in state.replica.asks() {
        if ask.agent == *node {
            events.push(Event::AskResolved {
                ask: ask.id.clone(),
                answer: None,
                by: Actor::System,
            });
        }
    }
}

/// Enough of the transcript to hold the turn that is ending.
fn recent(state: &State, node: &NodeId) -> Vec<Item> {
    let page = state.store.page(node, None, 500);
    page.map(|(items, _)| items).unwrap_or_default()
}

/// Stores what was streamed and fails tool calls that will never finish.
fn close_items(state: &mut State, node: &NodeId) -> Vec<Event> {
    state.flush();
    let mut events = Vec::new();
    for mut item in recent(state, node) {
        let mut changed = false;
        if let Some((_, live)) = state.live.remove(&item.id) {
            changed = live != item;
            item = live;
        }
        if let ItemBody::Tool(call) = &mut item.body
            && matches!(call.status, ToolStatus::Pending | ToolStatus::Running)
        {
            call.status = ToolStatus::Failed;
            changed = true;
        }
        if changed {
            events.push(Event::ItemUpdated {
                node: node.clone(),
                item,
            });
        }
    }
    events
}

fn last_message(state: &State, node: &NodeId, turn: &TurnId) -> Option<String> {
    recent(state, node)
        .into_iter()
        .rev()
        .find_map(|item| match item.body {
            ItemBody::Message {
                role: Role::Agent,
                text,
            } if item.turn.as_ref() == Some(turn) && item.job.is_none() && !text.is_empty() => {
                Some(text)
            }
            _ => None,
        })
}

/// Marks what an agent had running as stopped.
fn lost_jobs(state: &State, node: &NodeId) -> Vec<Event> {
    let running = state.replica.jobs(node).iter().filter(|j| j.running());
    running
        .map(|job| {
            let mut job = job.clone();
            job.state = JobState::Stopped;
            job.step = None;
            job.ended_at = Some(now());
            Event::JobChanged {
                node: node.clone(),
                job,
            }
        })
        .collect()
}

/// After a restart: nothing is running, so say so, and close what was open.
pub(crate) fn recover(inner: &Arc<Inner>) -> Result<(), Error> {
    let agents: Vec<(NodeId, AgentInfo)> = {
        let state = inner.state();
        state
            .replica
            .walk()
            .filter_map(|(_, n)| Some((n.id.clone(), n.agent()?.clone())))
            .collect()
    };
    for (node, info) in agents {
        let open: Vec<_> = {
            let state = inner.state();
            let turns = state.store.turns(&node).map_err(crate::internal)?;
            turns
                .into_iter()
                .filter(|t| t.turn.ended_at.is_none())
                .collect()
        };
        let busy = matches!(
            info.status,
            AgentStatus::Starting | AgentStatus::Running | AgentStatus::Waiting
        );
        if !busy && open.is_empty() {
            let mut state = inner.state();
            let events = lost_jobs(&state, &node);
            state.commit(events, None, Vec::new())?;
            continue;
        }
        let mut closed = Vec::new();
        for row in open {
            let (end, files) = changes(
                inner,
                &node,
                Path::new(&info.cwd),
                row.start_tree.as_deref(),
            );
            closed.push((row.turn.id, end, files));
        }
        let last = closed.iter().rev().find_map(|(_, end, _)| end.clone());
        let base = review_base(&inner.state(), &node);
        let review = last
            .zip(base)
            .and_then(|(end, base)| up_for_review(inner, Path::new(&info.cwd), base, &end));
        let mut state = inner.state();
        let mut events = close_items(&mut state, &node);
        let mut side = Vec::new();
        for (turn, end, files) in closed {
            let said = last_message(&state, &node, &turn);
            side.extend(finished(
                &node,
                &turn,
                said.as_deref(),
                files,
                end,
                &mut events,
            ));
        }
        withdraw(&state, &node, &mut events);
        events.extend(lost_jobs(&state, &node));
        events.extend(review.map(|changes| Event::ChangesChanged {
            node: node.clone(),
            changes,
        }));
        events.push(Event::AgentStatusChanged {
            node: node.clone(),
            status: AgentStatus::Interrupted,
        });
        state.commit(events, None, side)?;
    }
    schedule::recover(inner)?;
    let mut state = inner.state();
    // The queues did not outlive the server.
    let queued = state.store.queued_comments().map_err(crate::internal)?;
    let events = queued
        .into_iter()
        .map(|(node, comment)| Event::CommentReturned { node, comment })
        .collect();
    state.commit(events, None, Vec::new())?;
    let stale = state.store.generating().map_err(crate::internal)?;
    let events = stale
        .into_iter()
        .map(|node| Event::ReviewChanged {
            node,
            progress: ReviewProgress::Failed {
                error: "the server stopped while writing the review".into(),
            },
        })
        .collect();
    state.commit(events, None, Vec::new())
}
