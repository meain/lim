//! One agent process and the connection to it.

use std::collections::{HashMap, VecDeque};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{Agent, Client, ConnectTo, JsonRpcNotification, Lines};
use lim_proto::{
    Answer, AskId, AskKind, Capabilities, Choice, Item, ItemBody, Job, JobId, JobKind, JobState,
    PermissionKind, PermissionOption, QuestionOption, Role, SlashCommand, Timestamp, ToolStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot};

use super::{AcpConfig, Direction, Mapper, process};
use crate::{Error, HarnessEvent, Image, SessionSpec, Sink, StopReason};

const STARTUP: Duration = Duration::from_secs(90);

pub(super) enum Command {
    Prompt(String, Vec<Image>),
    Cancel,
    SetModel(String),
    SetMode(String),
    StopJob(JobId),
    Shutdown,
}

pub(super) struct State {
    pub exited: bool,
    pub busy: bool,
    pub asks: HashMap<AskId, oneshot::Sender<Answer>>,
    mapper: Mapper,
    /// History being replayed by `session/load` is not reported again.
    replaying: bool,
    cancelling: bool,
    /// Something was heard since the last prompt.
    heard: bool,
    next_ask: u64,
    /// Input and output tokens of the turn that is ending.
    turn_tokens: Option<(u64, u64)>,
    session: String,
    /// Where to list sessions for their titles, if that is how they are read.
    list_titles: Option<PathBuf>,
    capabilities: Capabilities,
    model: Option<Selector>,
    mode: Option<Selector>,
    effort: Option<Selector>,
    /// The subagents, by their session id.
    lanes: HashMap<String, Lane>,
    held: Option<Held>,
    /// The process group of the agent.
    group: Option<i32>,
}

/// One subagent.
struct Lane {
    mapper: Mapper,
    job: Job,
    /// The session that started it.
    parent: String,
    /// The line about it in that session's transcript, when the line is Lim's
    /// to update rather than a tool call of the agent's.
    line: Option<Item>,
    /// The agent goes on by itself once it has ended. One that does not is
    /// stopped by closing its session.
    follows: bool,
}

impl Lane {
    /// Whether the turn has to wait for it.
    fn holds(&self) -> bool {
        self.follows && self.job.running()
    }
}

/// OpenCode's updates about its subagents' sessions.
#[derive(Clone, Debug, Serialize, Deserialize, JsonRpcNotification)]
#[notification(method = "opencode/session/child_update")]
#[serde(rename_all = "camelCase")]
pub(super) struct ChildUpdate {
    root_session_id: String,
    child_session_id: String,
    parent_session_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    update: Option<Value>,
}

/// A turn whose prompt is answered while subagents still run. The agent goes on
/// by itself when they finish, and that is part of the turn.
struct Held {
    reason: StopReason,
    /// Since the last thing that happened.
    quiet: Instant,
    /// The agent has started on what a subagent reported.
    resumed: bool,
}

/// How long a held turn waits, with no subagent left, for the agent to speak,
/// and how long it may then go silent.
const FOLLOW_UP: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(120);

/// How much of a background command's output is shown.
const TAIL: u64 = 4096;

/// The current value of a model or mode setting.
#[derive(Clone)]
struct Selector {
    /// `None` for a mode set with `session/set_mode`.
    option: Option<acp::SessionConfigId>,
    current: String,
}

pub(super) struct Shared {
    state: Mutex<State>,
    sink: Sink,
}

impl Shared {
    pub fn new(sink: Sink) -> Self {
        Self {
            state: Mutex::new(State {
                exited: false,
                busy: false,
                asks: HashMap::new(),
                mapper: Mapper::new(),
                replaying: false,
                cancelling: false,
                heard: false,
                next_ask: 0,
                turn_tokens: None,
                session: String::new(),
                list_titles: None,
                capabilities: Capabilities::default(),
                model: None,
                mode: None,
                effort: None,
                lanes: HashMap::new(),
                held: None,
                group: None,
            }),
            sink,
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Refuses a model or mode the agent is known not to have.
    pub fn check_choice(
        &self,
        id: &str,
        choices: impl Fn(&Capabilities) -> &Vec<Choice>,
    ) -> Result<(), Error> {
        let state = self.lock();
        if state.exited {
            return Err(Error::Exited);
        }
        if state.session.is_empty() {
            return Ok(());
        }
        match choices(&state.capabilities) {
            known if known.is_empty() => Err(Error::Unsupported),
            known if known.iter().any(|c| c.id == id) => Ok(()),
            _ => Err(Error::Other(format!("the agent does not offer {id}"))),
        }
    }

    /// Events are sent with the state locked, so that they keep their order.
    fn emit(&self, events: impl IntoIterator<Item = HarnessEvent>) {
        events.into_iter().for_each(|e| (self.sink)(e));
    }

    fn ready(&self, state: &State) {
        self.emit([HarnessEvent::Ready {
            session: state.session.clone(),
            capabilities: state.capabilities.clone(),
            model: state.model.as_ref().map(|s| s.current.clone()),
            mode: state.mode.as_ref().map(|s| s.current.clone()),
            effort: state.effort.as_ref().map(|s| s.current.clone()),
        }]);
    }

    /// Both adapters put a turn's token counts on the prompt response, which
    /// the protocol crate's types leave out. Seen before the response is
    /// handled, so the counts are there when the turn ends.
    fn meter(&self, line: &str) {
        if !line.contains("\"stopReason\"") {
            return;
        }
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let usage = &message["result"]["usage"];
        let count = |name: &str| usage[name].as_u64().unwrap_or(0);
        if usage.is_object() {
            let input =
                count("inputTokens") + count("cachedReadTokens") + count("cachedWriteTokens");
            self.lock().turn_tokens = Some((input, count("outputTokens")));
        }
    }

    fn update(&self, session: &str, update: acp::SessionUpdate) {
        let mut state = self.lock();
        let child = !state.session.is_empty() && session != state.session;
        match update {
            acp::SessionUpdate::SubagentUpdate(update) if !state.replaying => {
                self.subagent(&mut state, session, update)
            }
            update if child => {
                if !state.replaying {
                    self.child_update(&mut state, session, update);
                }
            }
            acp::SessionUpdate::ConfigOptionUpdate(update) => {
                if apply_options(&mut state, &update.config_options) {
                    self.ready(&state);
                }
            }
            acp::SessionUpdate::CurrentModeUpdate(update) => {
                let mode = update.current_mode_id.0.to_string();
                if let Some(selector) = &mut state.mode
                    && selector.current != mode
                {
                    selector.current = mode;
                    self.ready(&state);
                }
            }
            acp::SessionUpdate::SessionInfoUpdate(update) => {
                if let Some(title) = update.title.value() {
                    self.emit([HarnessEvent::Title(title.clone())]);
                }
            }
            // Before what a replay hides: this is about now, not the past.
            acp::SessionUpdate::AvailableCommandsUpdate(update) => {
                let commands = update
                    .available_commands
                    .into_iter()
                    .map(slash_command)
                    .collect();
                self.emit([HarnessEvent::SlashCommands(commands)]);
            }
            _ if state.replaying => {}
            // The copy of what was said to or by a subagent; its own session
            // has it too.
            acp::SessionUpdate::SessionMessage(_) => {}
            update => {
                state.heard = true;
                // Claude Code says where a turn it started itself came from once
                // that turn is over.
                let over = matches!(
                    &update,
                    acp::SessionUpdate::UsageUpdate(u)
                        if u.meta.as_ref().is_some_and(|m| m.contains_key("_claude/origin"))
                );
                let speaks = !matches!(&update, acp::SessionUpdate::UsageUpdate(_));
                let events = state.mapper.apply(update);
                self.emit(events);
                self.find_commands(&mut state);
                let working = state.lanes.values().any(Lane::holds);
                if let Some(held) = &mut state.held {
                    held.quiet = Instant::now();
                    held.resumed |= speaks;
                    if over && !working {
                        let reason = held.reason;
                        self.end_turn(&mut state, reason);
                    }
                }
            }
        }
    }

    /// An update of a subagent's own session.
    fn child_update(&self, state: &mut State, session: &str, update: acp::SessionUpdate) {
        // What it asks of a subagent of its own starts that one's transcript,
        // and in this one would read as something it said.
        if let acp::SessionUpdate::SessionMessage(message) = &update
            && let Some(to) = message.recipient_session_id.value()
            && state
                .lanes
                .get(to.0.as_ref())
                .is_some_and(|child| child.parent == session)
        {
            return;
        }
        let Some(lane) = state.lanes.get_mut(session) else {
            return;
        };
        let events = match update {
            acp::SessionUpdate::SessionMessage(message) => {
                let to_it = message
                    .recipient_session_id
                    .value()
                    .is_some_and(|id| id.0.as_ref() == session);
                let role = if to_it { Role::User } else { Role::Agent };
                let text: Vec<_> = message
                    .content
                    .value()
                    .into_iter()
                    .flatten()
                    .filter_map(|block| match block {
                        acp::ContentBlock::Text(t) => Some(t.text.as_str()),
                        _ => None,
                    })
                    .collect();
                lane.mapper.message(role, text.join("\n"))
            }
            // The meters and settings are the agent's own.
            acp::SessionUpdate::UsageUpdate(_) => Vec::new(),
            update => lane.mapper.apply(update),
        };
        let step = events.iter().rev().find_map(|event| match event {
            HarnessEvent::ItemStarted(item) | HarnessEvent::ItemUpdated(item) => match &item.body {
                ItemBody::Tool(call) => Some(call.title.clone()),
                _ => None,
            },
            _ => None,
        });
        let moved = step.filter(|s| lane.job.step.as_ref() != Some(s)).map(|s| {
            lane.job.step = Some(s);
            HarnessEvent::Job(lane.job.clone())
        });
        self.emit(events.into_iter().chain(moved));
        self.find_commands(state);
    }

    /// Makes jobs of the commands left running whose processes can be found.
    /// One that cannot be is left as the tool call it was.
    fn find_commands(&self, state: &mut State) {
        let State {
            mapper,
            lanes,
            group,
            ..
        } = state;
        let mappers = std::iter::once(mapper).chain(lanes.values_mut().map(|l| &mut l.mapper));
        let mut mappers: Vec<_> = mappers.collect();
        let unfound: Vec<_> = mappers
            .iter_mut()
            .enumerate()
            .flat_map(|(n, m)| m.take_unfound().into_iter().map(move |u| (n, u)))
            .collect();
        let Some(agent) = group.filter(|_| !unfound.is_empty()) else {
            return;
        };
        let processes = process::snapshot();
        let mut events = Vec::new();
        for (n, unfound) in unfound {
            let taken: Vec<_> = mappers
                .iter()
                .flat_map(|m| m.shells().map(|(_, shell)| shell.clone()))
                .collect();
            let shell = process::find_shell(&processes, agent, &unfound.command, &taken);
            if let Some(shell) = shell {
                events.extend(mappers[n].found(unfound, shell));
            }
        }
        self.emit(events);
    }

    /// Ends the commands that are followed by their process, before the agent
    /// goes and they can no longer be told to be its own.
    fn stop_shells(&self) {
        let (group, shells) = {
            let state = self.lock();
            let mappers =
                std::iter::once(&state.mapper).chain(state.lanes.values().map(|l| &l.mapper));
            let shells: Vec<_> = mappers
                .flat_map(|m| m.shells().map(|(_, shell)| shell.clone()))
                .collect();
            (state.group, shells)
        };
        if let Some(agent) = group {
            for shell in shells {
                process::stop_shell(&shell, agent);
            }
        }
    }

    /// An update from OpenCode about a subagent.
    fn opencode_child(&self, update: ChildUpdate) {
        let mut state = self.lock();
        if state.replaying || update.root_session_id != state.session {
            return;
        }
        let id = update.child_session_id;
        let status = match update.status.as_deref() {
            Some("created" | "running") => Some(JobState::Running),
            Some("completed") => Some(JobState::Done),
            Some("failed") => Some(JobState::Failed),
            Some("interrupted") => Some(JobState::Stopped),
            _ => None,
        };
        let title = update.title.unwrap_or_else(|| "Subagent".into());
        let new = !state.lanes.contains_key(&id);
        // A finished one can be given more to do.
        let again = state.lanes.get(&id).is_some_and(|l| !l.job.running())
            && status == Some(JobState::Running);
        if new || again {
            self.open_child(&mut state, &id, &update.parent_session_id, &title);
        }
        if update.kind == "status" {
            let Some(new) = status else { return };
            let Some(lane) = state.lanes.get_mut(&id) else {
                return;
            };
            if lane.job.state == new {
                return;
            }
            lane.job.state = new;
            lane.job.ended_at = (new != JobState::Running).then(now);
            let mut out = Vec::new();
            if new != JobState::Running {
                lane.job.step = None;
                out.extend(lane.mapper.end_turn());
                if let Some(message) = update.error.as_ref().and_then(|e| e["message"].as_str()) {
                    out.extend(lane.mapper.say(message.to_owned()));
                }
            }
            out.push(HarnessEvent::Job(lane.job.clone()));
            self.emit(out);
        } else if let Some(mut inner) = update.update {
            // Titles say whose they are, which the transcript already does.
            if let Some(rest) = inner["title"]
                .as_str()
                .and_then(|t| t.strip_prefix(&format!("{title}: ")))
            {
                inner["title"] = rest.into();
            }
            if let Ok(inner) = serde_json::from_value::<acp::SessionUpdate>(inner) {
                self.child_update(&mut state, &id, inner);
            }
        }
    }

    /// Gives an OpenCode subagent its job and transcript, and starts that with
    /// what it was asked.
    fn open_child(&self, state: &mut State, id: &str, parent: &str, title: &str) {
        let mut out = Vec::new();
        let from = state.lanes.get(parent).map(|l| l.job.id.clone());
        let known = state.lanes.contains_key(id);
        let mapper = match state.lanes.get_mut(parent) {
            Some(lane) => &mut lane.mapper,
            None => &mut state.mapper,
        };
        let launch = mapper.claim_subagent(title, &mut out);
        let (item, line, prompt) = match launch {
            Some((item, prompt)) => (item, None, Some(prompt)),
            // Given more to do: it keeps the line it has.
            None if known => return,
            None => {
                let line = mapper.line(format!("Subagent: {title}"), &mut out);
                (line.id.clone(), Some(line), None)
            }
        };
        if let Some(lane) = state.lanes.get_mut(id) {
            if let Some(prompt) = prompt {
                out.extend(lane.mapper.message(Role::User, prompt));
            }
            self.emit(out);
            return;
        }
        let job_id = JobId::new(id);
        let job = Job {
            id: job_id.clone(),
            parent: from,
            kind: JobKind::Subagent,
            title: title.to_owned(),
            state: JobState::Running,
            step: None,
            started_at: now(),
            ended_at: None,
            item: Some(item),
        };
        out.push(HarnessEvent::Job(job.clone()));
        let mut mapper = Mapper::for_job(job_id);
        if let Some(prompt) = prompt {
            out.extend(mapper.message(Role::User, prompt));
        }
        state.lanes.insert(
            id.to_owned(),
            Lane {
                mapper,
                job,
                parent: parent.to_owned(),
                line,
                follows: false,
            },
        );
        self.emit(out);
    }

    /// A subagent announced, or a change in what it is doing. `parent` is the
    /// session that started it.
    fn subagent(&self, state: &mut State, parent: &str, update: acp::SubagentUpdate) {
        let id = update.session_id.0.to_string();
        let mut out = Vec::new();
        if !state.lanes.contains_key(&id) {
            let title = update
                .title
                .value()
                .cloned()
                .unwrap_or_else(|| "Subagent".into());
            let job_id = JobId::new(id.clone());
            let from = state.lanes.get(parent).map(|l| l.job.id.clone());
            let mapper = match state.lanes.get_mut(parent) {
                Some(lane) => &mut lane.mapper,
                None => &mut state.mapper,
            };
            let line = mapper.line(format!("Subagent: {title}"), &mut out);
            let job = Job {
                id: job_id.clone(),
                parent: from,
                kind: JobKind::Subagent,
                title,
                state: JobState::Running,
                step: None,
                started_at: now(),
                ended_at: None,
                item: Some(line.id.clone()),
            };
            out.push(HarnessEvent::Job(job.clone()));
            state.lanes.insert(
                id.clone(),
                Lane {
                    mapper: Mapper::for_job(job_id),
                    job,
                    parent: parent.to_owned(),
                    line: Some(line),
                    follows: true,
                },
            );
        }
        let now_doing = match update.state.value() {
            Some(acp::StateUpdate::Idle(idle)) => Some(match &idle.stop_reason {
                Some(acp::IdleStopReason::Cancelled) => JobState::Stopped,
                None | Some(acp::IdleStopReason::EndTurn) => JobState::Done,
                _ => JobState::Failed,
            }),
            Some(acp::StateUpdate::Running(_) | acp::StateUpdate::RequiresAction(_)) => {
                Some(JobState::Running)
            }
            _ => None,
        };
        if let Some(new) = now_doing
            && let Some(lane) = state.lanes.get_mut(&id)
            && lane.job.state != new
        {
            lane.job.state = new;
            lane.job.ended_at = (new != JobState::Running).then(now);
            if new != JobState::Running {
                lane.job.step = None;
                out.extend(lane.mapper.end_turn());
            }
            if let Some(line) = &mut lane.line {
                if let ItemBody::Tool(call) = &mut line.body {
                    call.status = match new {
                        JobState::Running => ToolStatus::Running,
                        JobState::Done => ToolStatus::Done,
                        JobState::Failed | JobState::Stopped => ToolStatus::Failed,
                    };
                }
                out.push(HarnessEvent::ItemUpdated(line.clone()));
            }
            out.push(HarnessEvent::Job(lane.job.clone()));
            // The agent is told of its own subagents, and answers.
            if lane.parent == state.session
                && let Some(held) = &mut state.held
            {
                held.quiet = Instant::now();
                held.resumed = false;
            }
        }
        self.emit(out);
    }

    /// Looks after what runs beside the turn: reads what background commands
    /// have written, and ends a held turn that nothing more will come of.
    fn tick(&self, read: bool) {
        let mut state = self.lock();
        if read {
            let mut events = Vec::new();
            let State { mapper, lanes, .. } = &mut *state;
            for mapper in std::iter::once(mapper).chain(lanes.values_mut().map(|l| &mut l.mapper)) {
                let written: Vec<_> = mapper
                    .running()
                    .filter_map(|(key, _, path)| Some((key.to_owned(), tail(path?)?)))
                    .collect();
                for (key, text) in written {
                    events.extend(mapper.set_output(&key, text));
                }
            }
            // Read above first, so that the last of its output is kept.
            if mapper_shells(&state) {
                let processes = process::snapshot();
                let State { mapper, lanes, .. } = &mut *state;
                for mapper in
                    std::iter::once(mapper).chain(lanes.values_mut().map(|l| &mut l.mapper))
                {
                    let gone: Vec<_> = mapper
                        .shells()
                        .filter(|(_, shell)| !process::alive(&processes, shell))
                        .map(|(key, _)| key.to_owned())
                        .collect();
                    for key in gone {
                        // How it ended is not known.
                        events.extend(mapper.finish(&key, JobState::Done));
                    }
                }
            }
            self.emit(events);
        }
        let Some(held) = &state.held else { return };
        let limit = if held.resumed { SILENCE } else { FOLLOW_UP };
        if held.quiet.elapsed() > limit && !state.lanes.values().any(Lane::holds) {
            let reason = held.reason;
            self.end_turn(&mut state, reason);
        }
    }

    /// Ends the turn, unless subagents are still at work.
    fn answered(&self, state: &mut State, reason: StopReason) {
        if reason == StopReason::Done && state.lanes.values().any(Lane::holds) {
            state.held = Some(Held {
                reason,
                quiet: Instant::now(),
                resumed: false,
            });
        } else {
            self.end_turn(state, reason);
        }
    }

    /// The session is over, and what it had running with it.
    fn lose_jobs(&self, state: &mut State) {
        let State { mapper, lanes, .. } = &mut *state;
        let mut events = Vec::new();
        for mapper in std::iter::once(mapper).chain(lanes.values_mut().map(|l| &mut l.mapper)) {
            let keys: Vec<_> = mapper.running().map(|(key, ..)| key.to_owned()).collect();
            for key in keys {
                events.extend(mapper.finish(&key, JobState::Stopped));
            }
        }
        for lane in lanes.values_mut().filter(|l| l.job.running()) {
            lane.job.state = JobState::Stopped;
            lane.job.ended_at = Some(now());
            events.push(HarnessEvent::Job(lane.job.clone()));
        }
        self.emit(events);
    }

    /// Opens an ask and returns where its answer will come.
    fn ask(&self, state: &mut State, kind: AskKind) -> oneshot::Receiver<Answer> {
        state.next_ask += 1;
        let id = AskId::new(format!("ask-{}", state.next_ask));
        let (reply, answer) = oneshot::channel();
        state.asks.insert(id.clone(), reply);
        self.emit([HarnessEvent::Ask { id, kind }]);
        answer
    }

    fn withdraw_asks(&self, state: &mut State) {
        let ids: Vec<_> = state.asks.drain().map(|(id, _)| id).collect();
        self.emit(ids.into_iter().map(|id| HarnessEvent::AskWithdrawn { id }));
    }

    fn end_turn(&self, state: &mut State, reason: StopReason) {
        self.withdraw_asks(state);
        let mut events = state.mapper.end_turn();
        if let Some((input, output)) = state.turn_tokens.take() {
            events.push(state.mapper.add_tokens(input, output));
        }
        self.emit(events);
        state.busy = false;
        state.cancelling = false;
        state.held = None;
        self.emit([HarnessEvent::TurnEnded { reason }]);
    }

    fn exit(&self, error: Option<String>) {
        let mut state = self.lock();
        if state.exited {
            return;
        }
        self.withdraw_asks(&mut state);
        let events = state.mapper.end_turn();
        self.emit(events);
        self.lose_jobs(&mut state);
        state.exited = true;
        state.busy = false;
        self.emit([HarnessEvent::Exited { error }]);
    }
}

/// Whether any command is followed by its process.
fn mapper_shells(state: &State) -> bool {
    std::iter::once(&state.mapper)
        .chain(state.lanes.values().map(|l| &l.mapper))
        .any(|m| m.shells().next().is_some())
}

/// Stops a subagent through its session.
fn stop_subagent(
    cx: &ConnectionTo<Agent>,
    session: &str,
    follows: bool,
) -> Result<(), agent_client_protocol::Error> {
    let session = acp::SessionId::new(session.to_owned());
    if follows {
        return cx.send_notification(acp::CancelNotification::new(session));
    }
    // OpenCode ignores a cancel for a subagent. The status that follows says
    // how it went.
    cx.send_request(acp::CloseSessionRequest::new(session))
        .on_receiving_result(async move |_| Ok(()))
}

fn slash_command(command: acp::AvailableCommand) -> SlashCommand {
    let hint = match command.input {
        Some(acp::AvailableCommandInput::Unstructured(input)) => Some(input.hint),
        _ => None,
    };
    SlashCommand {
        name: command.name,
        description: command.description,
        hint: hint.filter(|h| !h.is_empty()),
    }
}

fn choices(options: &acp::SessionConfigSelectOptions) -> Vec<Choice> {
    let choice = |o: &acp::SessionConfigSelectOption| Choice {
        id: o.value.0.to_string(),
        label: o.name.clone(),
    };
    match options {
        acp::SessionConfigSelectOptions::Ungrouped(options) => options.iter().map(choice).collect(),
        acp::SessionConfigSelectOptions::Grouped(groups) => {
            groups.iter().flat_map(|g| &g.options).map(choice).collect()
        }
        _ => Vec::new(),
    }
}

/// Takes the model and mode selectors. Says whether anything changed.
fn apply_options(state: &mut State, options: &[acp::SessionConfigOption]) -> bool {
    let mut changed = false;
    for option in options {
        let acp::SessionConfigKind::Select(select) = &option.kind else {
            continue;
        };
        let id = option.id.0.as_ref();
        let (slot, known) = match &option.category {
            Some(acp::SessionConfigOptionCategory::Model) => {
                (&mut state.model, &mut state.capabilities.models)
            }
            Some(acp::SessionConfigOptionCategory::Mode) => {
                (&mut state.mode, &mut state.capabilities.modes)
            }
            Some(acp::SessionConfigOptionCategory::ThoughtLevel) => {
                (&mut state.effort, &mut state.capabilities.efforts)
            }
            None if id == "model" => (&mut state.model, &mut state.capabilities.models),
            None if id == "mode" => (&mut state.mode, &mut state.capabilities.modes),
            _ => continue,
        };
        let current = select.current_value.0.to_string();
        let new = choices(&select.options);
        changed |= *known != new || slot.as_ref().is_none_or(|s| s.current != current);
        *known = new;
        *slot = Some(Selector {
            option: Some(option.id.clone()),
            current,
        });
    }
    changed
}

/// The older way of offering modes, used when there is no config option for them.
fn apply_modes(state: &mut State, modes: Option<acp::SessionModeState>) {
    if state.mode.is_some() {
        return;
    }
    if let Some(modes) = modes {
        state.capabilities.modes = modes
            .available_modes
            .iter()
            .map(|m| Choice {
                id: m.id.0.to_string(),
                label: m.name.clone(),
            })
            .collect();
        state.mode = Some(Selector {
            option: None,
            current: modes.current_mode_id.0.to_string(),
        });
    }
}

pub(super) struct Process {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    /// The last lines of stderr, to explain a death.
    stderr: Arc<Mutex<VecDeque<String>>>,
}

pub(super) fn spawn(config: &AcpConfig, spec: &SessionSpec) -> Result<Process, Error> {
    let command = config.resolve().ok_or_else(|| {
        Error::Other(format!(
            "`{}` was not found: {}",
            config.command.display(),
            config.install_hint
        ))
    })?;
    let mut process = tokio::process::Command::new(&command);
    process
        .args(&config.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Its own group, so that what it starts is stopped with it.
        .process_group(0)
        .kill_on_drop(true);
    // Set when Lim itself was started from inside Claude Code; an agent is not
    // a child of that session.
    for name in [
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_CHILD_SESSION",
    ] {
        process.env_remove(name);
    }
    process.envs(config.env.iter().map(|(k, v)| (k, v)));
    let mut child = process
        .spawn()
        .map_err(|e| Error::Other(format!("could not run {}: {e}", command.display())))?;
    let stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let errors = child.stderr.take().expect("piped");
    let stderr = Arc::new(Mutex::new(VecDeque::new()));
    let tail = stderr.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(errors).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
            if tail.len() == 20 {
                tail.pop_front();
            }
            tail.push_back(line);
        }
    });
    Ok(Process {
        child,
        stdin,
        stdout,
        stderr,
    })
}

fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        // SAFETY: only signals the group this driver made for its own child.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
}

pub(super) async fn run(
    config: AcpConfig,
    spec: SessionSpec,
    process: Process,
    shared: Arc<Shared>,
    commands: mpsc::UnboundedReceiver<Command>,
) {
    let Process {
        mut child,
        stdin,
        stdout,
        stderr,
    } = process;
    let pid = child.id();
    shared.lock().group = pid.and_then(|p| i32::try_from(p).ok());

    let tap = config.tap.clone();
    let outgoing = futures::sink::unfold(stdin, move |mut stdin, line: String| {
        if let Some(tap) = &tap {
            tap(Direction::ToAgent, &line);
        }
        async move {
            stdin.write_all(line.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await?;
            Ok::<_, std::io::Error>(stdin)
        }
    });
    let tap = config.tap.clone();
    let meters = shared.clone();
    let incoming = futures::stream::unfold(BufReader::new(stdout).lines(), move |mut lines| {
        let tap = tap.clone();
        let meters = meters.clone();
        async move {
            let line = lines.next_line().await.transpose()?;
            if let Ok(line) = &line {
                if let Some(tap) = &tap {
                    tap(Direction::FromAgent, line);
                }
                meters.meter(line);
            }
            Some((line, lines))
        }
    });
    let transport = Lines::new(Box::pin(outgoing), Box::pin(incoming));

    let session = serve(&config, spec, transport, shared.clone(), commands);
    tokio::pin!(session);
    let error = tokio::select! {
        result = &mut session => match result {
            Ok(()) => None,
            Err(error) => Some(describe(&config, &error)),
        },
        status = child.wait() => {
            // Let what it wrote before dying be read.
            let result = tokio::time::timeout(Duration::from_secs(1), &mut session).await;
            let status = status.map_or_else(|e| e.to_string(), |s| s.to_string());
            Some(match result {
                Ok(Err(error)) if error.code == auth_required() => config.login_hint.clone(),
                _ => format!("{} stopped: {status}", config.label),
            })
        }
    };
    // The connection is gone, which closes the agent's stdin.
    if tokio::time::timeout(Duration::from_secs(2), child.wait())
        .await
        .is_err()
    {
        let _ = child.start_kill();
    }
    kill_group(pid);
    let _ = child.wait().await;
    let error = error.map(|error| {
        let tail = stderr.lock().unwrap_or_else(|e| e.into_inner());
        match tail.iter().rev().take(5).rev().cloned().collect::<Vec<_>>() {
            // A missing login needs no log beside it.
            tail if tail.is_empty() || error == config.login_hint => error,
            tail => format!("{error}\n{}", tail.join("\n")),
        }
    });
    shared.exit(error);
}

fn auth_required() -> agent_client_protocol::ErrorCode {
    agent_client_protocol::Error::auth_required().code
}

fn describe(config: &AcpConfig, error: &agent_client_protocol::Error) -> String {
    if error.code == auth_required() {
        return config.login_hint.clone();
    }
    match &error.data {
        Some(data) => format!("{}: {} ({data})", config.label, error.message),
        None => format!("{}: {}", config.label, error.message),
    }
}

/// Speaks ACP over `transport` until told to stop or the connection fails.
async fn serve(
    config: &AcpConfig,
    spec: SessionSpec,
    transport: impl ConnectTo<Client> + 'static,
    shared: Arc<Shared>,
    mut commands: mpsc::UnboundedReceiver<Command>,
) -> Result<(), agent_client_protocol::Error> {
    let updates = shared.clone();
    let children = shared.clone();
    let permissions = shared.clone();
    let elicitations = shared.clone();
    Client
        .v1()
        .name("lim")
        .on_receive_notification(
            async move |notification: acp::SessionNotification, _cx| {
                updates.update(&notification.session_id.0, notification.update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |update: ChildUpdate, _cx| {
                children.opencode_child(update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: acp::RequestPermissionRequest,
                        responder,
                        cx: ConnectionTo<Agent>| {
                let answer = permission(&permissions, request);
                cx.spawn(async move {
                    let outcome = match answer.await {
                        Ok(Answer::Option { id }) => acp::RequestPermissionOutcome::Selected(
                            acp::SelectedPermissionOutcome::new(id),
                        ),
                        _ => acp::RequestPermissionOutcome::Cancelled,
                    };
                    responder.respond(acp::RequestPermissionResponse::new(outcome))
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: acp::CreateElicitationRequest,
                        responder,
                        cx: ConnectionTo<Agent>| {
                let shared = elicitations.clone();
                // Opened here, so the first question keeps its place among the updates.
                let form = Form::open(&shared, request);
                cx.spawn(async move {
                    let action = match form {
                        Some(form) => form.answer(&shared).await,
                        None => acp::ElicitationAction::Decline,
                    };
                    responder.respond(acp::CreateElicitationResponse::new(action))
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async |cx: ConnectionTo<Agent>| {
            // Calls made meanwhile are kept for when the session is up.
            let mut queued = VecDeque::new();
            let started = tokio::time::timeout(STARTUP, open(config, &spec, &cx, &shared));
            tokio::pin!(started);
            let id = loop {
                tokio::select! {
                    started = &mut started => break started.map_err(|_| {
                        agent_client_protocol::Error::internal_error()
                            .data("it did not start in time")
                    })??,
                    command = commands.recv() => match command {
                        None | Some(Command::Shutdown) => return Ok(()),
                        Some(Command::Cancel) => {
                            queued.retain(|c| !matches!(c, Command::Prompt(..)));
                            let mut state = shared.lock();
                            if state.busy {
                                shared.end_turn(&mut state, StopReason::Cancelled);
                            }
                        }
                        Some(command) => queued.push_back(command),
                    },
                }
            };
            let mut ticks = tokio::time::interval(Duration::from_secs(1));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut count = 0u64;
            loop {
                let command = match queued.pop_front() {
                    Some(command) => command,
                    None => tokio::select! {
                        command = commands.recv() => command.unwrap_or(Command::Shutdown),
                        () = cx.incoming_closed() => {
                            return Err(agent_client_protocol::Error::internal_error()
                                .data("the connection closed"));
                        }
                        _ = ticks.tick() => {
                            count += 1;
                            shared.tick(count.is_multiple_of(2));
                            continue;
                        }
                    },
                };
                match command {
                    Command::Shutdown => {
                        let shared = shared.clone();
                        let _ = tokio::task::spawn_blocking(move || shared.stop_shells()).await;
                        return Ok(());
                    }
                    Command::Prompt(text, images) => {
                        prompt(config, &cx, &shared, &id, text, images)?
                    }
                    Command::Cancel => {
                        let mut state = shared.lock();
                        if state.busy {
                            state.cancelling = true;
                            cx.send_notification(acp::CancelNotification::new(id.clone()))?;
                            for (child, lane) in &state.lanes {
                                if lane.job.running() {
                                    stop_subagent(&cx, child, lane.follows)?;
                                }
                            }
                            shared.withdraw_asks(&mut state);
                            // No prompt is open to answer for a held turn.
                            if state.held.is_some() {
                                shared.end_turn(&mut state, StopReason::Cancelled);
                            }
                        }
                    }
                    Command::StopJob(job) => stop_job(&cx, &shared, &job)?,
                    Command::SetModel(model) => set(&cx, &shared, &id, Setting::Model, model),
                    Command::SetMode(mode) => set(&cx, &shared, &id, Setting::Mode, mode),
                }
            }
        })
        .await
}

/// `initialize`, then a new or an earlier session.
async fn open(
    config: &AcpConfig,
    spec: &SessionSpec,
    cx: &ConnectionTo<Agent>,
    shared: &Arc<Shared>,
) -> Result<acp::SessionId, agent_client_protocol::Error> {
    let mut client = acp::ClientCapabilities::new();
    if !config.client_meta.is_empty() {
        client = client.meta(config.client_meta.clone());
    }
    if config.subagents {
        client = client.subagents(acp::SubagentCapabilities::new());
    }
    if config.questions {
        client = client.elicitation(
            acp::ElicitationCapabilities::new().form(acp::ElicitationFormCapabilities::new()),
        );
    }
    let initialized = cx
        .send_request(
            acp::InitializeRequest::new(ProtocolVersion::V1)
                .client_capabilities(client)
                .client_info(acp::Implementation::new("lim", env!("CARGO_PKG_VERSION"))),
        )
        .block_task()
        .await?;
    let agent = initialized.agent_capabilities;
    let can_resume = agent.session_capabilities.resume.is_some();
    {
        let mut state = shared.lock();
        state.capabilities = config.capabilities();
        state.capabilities.resume = can_resume || agent.load_session;
        state.capabilities.images = agent.prompt_capabilities.image;
        if config.title_from_list && agent.session_capabilities.list.is_some() {
            state.list_titles = Some(spec.cwd.clone());
        }
    }

    let mcp: Vec<acp::McpServer> = spec
        .mcp
        .iter()
        .map(|server| {
            let env = server
                .env
                .iter()
                .map(|(k, v)| acp::EnvVariable::new(k, v))
                .collect();
            acp::McpServer::Stdio(
                acp::McpServerStdio::new(&server.name, &server.command)
                    .args(server.args.clone())
                    .env(env),
            )
        })
        .collect();
    let meta = (!config.session_meta.is_empty()).then(|| config.session_meta.clone());

    let (id, modes, options) = match &spec.resume {
        None => {
            let response = cx
                .send_request(
                    acp::NewSessionRequest::new(&spec.cwd)
                        .mcp_servers(mcp)
                        .meta(meta),
                )
                .block_task()
                .await?;
            (response.session_id, response.modes, response.config_options)
        }
        Some(id) if can_resume => {
            let id = acp::SessionId::new(id.clone());
            let response = cx
                .send_request(
                    acp::ResumeSessionRequest::new(id.clone(), &spec.cwd)
                        .mcp_servers(mcp)
                        .meta(meta),
                )
                .block_task()
                .await?;
            (id, response.modes, response.config_options)
        }
        Some(id) if agent.load_session => {
            let id = acp::SessionId::new(id.clone());
            shared.lock().replaying = true;
            let response = cx
                .send_request(
                    acp::LoadSessionRequest::new(id.clone(), &spec.cwd)
                        .mcp_servers(mcp)
                        .meta(meta),
                )
                .block_task()
                .await?;
            (id, response.modes, response.config_options)
        }
        Some(_) => {
            return Err(agent_client_protocol::Error::internal_error()
                .data("the agent cannot resume a session"));
        }
    };

    {
        let mut state = shared.lock();
        state.replaying = false;
        state.session = id.0.to_string();
        apply_options(&mut state, options.as_deref().unwrap_or_default());
        apply_modes(&mut state, modes);
    }
    // The model first: it can change which modes and efforts there are.
    for (setting, wanted) in [
        (Setting::Model, &spec.model),
        (Setting::Mode, &spec.mode),
        (Setting::Effort, &spec.effort),
    ] {
        let Some(wanted) = wanted else { continue };
        if let Err(error) = select(cx, shared, &id, setting, wanted).await {
            let mut state = shared.lock();
            let events = state.mapper.say(format!("Could not use {wanted}: {error}"));
            shared.emit(events);
        }
    }
    shared.ready(&shared.lock());
    Ok(id)
}

#[derive(Clone, Copy)]
enum Setting {
    Model,
    Mode,
    Effort,
}

/// Sets the model, mode or effort, and records what the agent says it is now.
async fn select(
    cx: &ConnectionTo<Agent>,
    shared: &Shared,
    id: &acp::SessionId,
    setting: Setting,
    value: &str,
) -> Result<(), String> {
    let selector = {
        let state = shared.lock();
        let (selector, known) = match setting {
            Setting::Model => (&state.model, &state.capabilities.models),
            Setting::Mode => (&state.mode, &state.capabilities.modes),
            Setting::Effort => (&state.effort, &state.capabilities.efforts),
        };
        if !known.iter().any(|c| c.id == value) {
            return Err("the agent does not offer it".into());
        }
        selector.clone().ok_or("the agent has no such setting")?
    };
    match selector.option {
        Some(option) => {
            let response = cx
                .send_request(acp::SetSessionConfigOptionRequest::new(
                    id.clone(),
                    option,
                    acp::SessionConfigValueId::new(value.to_owned()),
                ))
                .block_task()
                .await
                .map_err(|e| e.message)?;
            apply_options(&mut shared.lock(), &response.config_options);
        }
        None => {
            cx.send_request(acp::SetSessionModeRequest::new(
                id.clone(),
                value.to_owned(),
            ))
            .block_task()
            .await
            .map_err(|e| e.message)?;
            if let Some(mode) = &mut shared.lock().mode {
                mode.current = value.to_owned();
            }
        }
    }
    Ok(())
}

/// Stops a subagent through its session, or a command through its process.
fn stop_job(
    cx: &ConnectionTo<Agent>,
    shared: &Arc<Shared>,
    job: &JobId,
) -> Result<(), agent_client_protocol::Error> {
    let mut state = shared.lock();
    if let Some((session, lane)) = state.lanes.iter().find(|(_, l)| l.job.id == *job) {
        if lane.follows {
            // The adapter stops those under it too.
            if lane.job.running() {
                stop_subagent(cx, session, true)?;
            }
        } else {
            for (session, lane) in &state.lanes {
                if lane.job.running() && under(&state.lanes, &lane.job, job) {
                    stop_subagent(cx, session, false)?;
                }
            }
        }
        return Ok(());
    }
    let mappers = std::iter::once(&state.mapper).chain(state.lanes.values().map(|l| &l.mapper));
    let command = mappers
        .flat_map(Mapper::running)
        .find(|(_, id, _)| *id == job)
        .map(|(key, _, output)| (key.to_owned(), output.map(PathBuf::from)));
    let Some((key, output)) = command else {
        return Ok(());
    };
    // Its exit can be reported before the kill has returned.
    let State { mapper, lanes, .. } = &mut *state;
    for mapper in std::iter::once(mapper).chain(lanes.values_mut().map(|l| &mut l.mapper)) {
        mapper.stopping(&key, true);
    }
    let found = std::iter::once(&state.mapper)
        .chain(state.lanes.values().map(|l| &l.mapper))
        .flat_map(Mapper::shells)
        .find(|(k, _)| *k == key)
        .map(|(_, shell)| shell.clone());
    let (group, shared) = (state.group, shared.clone());
    drop(state);
    // Waits for the processes to go, so not here.
    tokio::task::spawn_blocking(move || {
        let stopped = match found {
            Some(shell) => group.is_some_and(|agent| process::stop_shell(&shell, agent)),
            None => output.is_some_and(|path| process::stop_writers(&path, group)),
        };
        let mut state = shared.lock();
        let State { mapper, lanes, .. } = &mut *state;
        let mut events = Vec::new();
        for mapper in std::iter::once(mapper).chain(lanes.values_mut().map(|l| &mut l.mapper)) {
            if stopped {
                events.extend(mapper.finish(&key, JobState::Stopped));
            } else {
                mapper.stopping(&key, false);
            }
        }
        if !stopped {
            events.extend(
                state
                    .mapper
                    .say("Could not find that command to stop it.".into()),
            );
        }
        shared.emit(events);
    });
    Ok(())
}

/// Whether `job` is `top` or was started under it.
fn under(lanes: &HashMap<String, Lane>, job: &Job, top: &JobId) -> bool {
    job.id == *top
        || job.parent.as_ref().is_some_and(|parent| {
            lanes
                .values()
                .any(|l| l.job.id == *parent && under(lanes, &l.job, top))
        })
}

/// The last of what a command wrote, from the start of a line.
fn tail(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .ok()?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let whole = match text.split_once('\n') {
        Some((_, rest)) if length > TAIL => rest,
        _ => &text,
    };
    Some(whole.to_owned())
}

fn now() -> Timestamp {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Timestamp(since.as_millis() as i64)
}

/// [`select`] while the session runs.
fn set(
    cx: &ConnectionTo<Agent>,
    shared: &Arc<Shared>,
    id: &acp::SessionId,
    setting: Setting,
    value: String,
) {
    let (inner, shared, id) = (cx.clone(), shared.clone(), id.clone());
    let _ = cx.spawn(async move {
        let result = select(&inner, &shared, &id, setting, &value).await;
        let mut state = shared.lock();
        if let Err(error) = result {
            let events = state.mapper.say(format!("Could not use {value}: {error}"));
            shared.emit(events);
        }
        shared.ready(&state);
        Ok(())
    });
}

fn prompt(
    config: &AcpConfig,
    cx: &ConnectionTo<Agent>,
    shared: &Arc<Shared>,
    id: &acp::SessionId,
    text: String,
    images: Vec<Image>,
) -> Result<(), agent_client_protocol::Error> {
    let shared = shared.clone();
    let label = config.label.clone();
    let hint = config.login_hint.clone();
    let fatal = config.login_is_fatal;
    let (connection, session) = (cx.clone(), id.clone());
    let slash = text.starts_with('/');
    let takes_images = {
        let mut state = shared.lock();
        state.heard = false;
        state.capabilities.images
    };
    let mut content = vec![acp::ContentBlock::Text(acp::TextContent::new(text))];
    if takes_images {
        content.extend(
            images
                .into_iter()
                .map(|i| acp::ContentBlock::Image(acp::ImageContent::new(i.data, i.mime))),
        );
    }
    cx.send_request(acp::PromptRequest::new(id.clone(), content))
        // Runs after every update sent before the response.
        .on_receiving_result(async move |result| {
            let mut state = shared.lock();
            let reason = match result {
                Ok(response) => match response.stop_reason {
                    acp::StopReason::Cancelled => StopReason::Cancelled,
                    acp::StopReason::MaxTokens | acp::StopReason::MaxTurnRequests => {
                        StopReason::MaxTokens
                    }
                    acp::StopReason::Refusal => StopReason::Refused,
                    _ => StopReason::Done,
                },
                Err(_) if state.cancelling => StopReason::Cancelled,
                // Ends the connection, and with it the session.
                Err(error) if error.code == auth_required() && fatal => {
                    return Err(error.data(hint));
                }
                Err(error) if error.code == auth_required() => {
                    let events = state.mapper.say(hint);
                    shared.emit(events);
                    StopReason::Done
                }
                Err(error) => {
                    let detail = error.data.map(|d| format!(" ({d})")).unwrap_or_default();
                    let events = state.mapper.say(format!(
                        "{label} could not finish the turn: {}{detail}",
                        error.message
                    ));
                    shared.emit(events);
                    StopReason::Done
                }
            };
            // OpenCode 2.2.5 runs a command after it has ended the turn, and never
            // sends what comes of it.
            if slash && !state.heard && reason == StopReason::Done {
                let events = state.mapper.say(format!(
                    "{label} ended the turn without saying anything. It may still be \
                 running the command, but does not report its answer to Lim."
                ));
                shared.emit(events);
            }
            shared.answered(&mut state, reason);
            if let Some(cwd) = state.list_titles.clone() {
                drop(state);
                read_title(&connection, &shared, session, cwd)?;
            }
            Ok(())
        })
}

/// Looks the session up in `session/list` and reports its title.
fn read_title(
    cx: &ConnectionTo<Agent>,
    shared: &Arc<Shared>,
    id: acp::SessionId,
    cwd: PathBuf,
) -> Result<(), agent_client_protocol::Error> {
    let shared = shared.clone();
    cx.send_request(acp::ListSessionsRequest::new().cwd(cwd))
        // A title is not worth ending the session over.
        .on_receiving_result(async move |result| {
            let found = result
                .ok()
                .and_then(|list| list.sessions.into_iter().find(|s| s.session_id == id));
            if let Some(title) = found.and_then(|s| s.title)
                && !is_placeholder(&title)
            {
                let _state = shared.lock();
                shared.emit([HarnessEvent::Title(title)]);
            }
            Ok(())
        })
}

/// OpenCode's name for a session it has not titled yet.
fn is_placeholder(title: &str) -> bool {
    ["New session - ", "Child session - "]
        .iter()
        .filter_map(|prefix| title.strip_prefix(prefix))
        .any(|at| at.starts_with(|c: char| c.is_ascii_digit()) && at.ends_with('Z'))
}

fn permission(
    shared: &Shared,
    request: acp::RequestPermissionRequest,
) -> oneshot::Receiver<Answer> {
    let mut state = shared.lock();
    let key = request.tool_call.tool_call_id.0.to_string();
    // OpenCode asks on the agent's session and says whose call it is.
    let child = request
        .tool_call
        .meta
        .as_ref()
        .and_then(|m| m.get("opencode/child-session"))
        .and_then(|c| c["id"].as_str())
        .map(str::to_owned);
    let State { mapper, lanes, .. } = &mut *state;
    let mapper = match lanes.get_mut(child.as_deref().unwrap_or(&request.session_id.0)) {
        Some(lane) => &mut lane.mapper,
        None => mapper,
    };
    let (item, call, events) = mapper.ensure_tool(request.tool_call);
    let input = mapper.tool_input(&key).cloned();
    // A permission is asked about the command, not what it is said to do.
    let title = mapper.tool_title(&key).unwrap_or(call.title);
    shared.emit(events);
    let detail = input.as_ref().and_then(|input| {
        [
            "command",
            "file_path",
            "filePath",
            "path",
            "filepath",
            "url",
        ]
        .iter()
        .find_map(|k| input[*k].as_str())
        .map(str::to_owned)
    });
    let options = request
        .options
        .into_iter()
        .map(|option| PermissionOption {
            id: option.option_id.0.to_string(),
            label: option.name,
            kind: match option.kind {
                acp::PermissionOptionKind::AllowOnce => PermissionKind::AllowOnce,
                acp::PermissionOptionKind::AllowAlways => PermissionKind::AllowAlways,
                acp::PermissionOptionKind::RejectAlways => PermissionKind::RejectAlways,
                _ => PermissionKind::RejectOnce,
            },
        })
        .collect();
    let kind = AskKind::Permission {
        title,
        detail,
        tool: Some(item),
        options,
    };
    shared.ask(&mut state, kind)
}

/// One question of an elicitation form.
struct Field {
    key: String,
    /// Where a typed reply goes, when not into `key`.
    other: Option<String>,
    question: String,
    options: Vec<QuestionOption>,
    /// The JSON type of the value.
    kind: &'static str,
}

/// A form, asked one field at a time.
struct Form {
    fields: VecDeque<Field>,
    first: oneshot::Receiver<Answer>,
}

fn field(key: &str, property: &Value, message: &str) -> Field {
    let kind = match property["type"].as_str() {
        Some("boolean") => "boolean",
        Some("array") => "array",
        Some("integer") => "integer",
        Some("number") => "number",
        _ => "string",
    };
    let items = &property["items"];
    let titled = [&property["oneOf"], &items["anyOf"], &items["oneOf"]];
    let plain = [&property["enum"], &items["enum"]];
    let mut options: Vec<QuestionOption> = titled
        .iter()
        .find_map(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let id = o["const"].as_str()?.to_owned();
            let label = o["title"].as_str().unwrap_or(&id).to_owned();
            Some(QuestionOption { id, label })
        })
        .collect();
    if options.is_empty() {
        options = plain
            .iter()
            .find_map(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|v| QuestionOption {
                id: v.into(),
                label: v.into(),
            })
            .collect();
    }
    if options.is_empty() && kind == "boolean" {
        options = [("true", "Yes"), ("false", "No")]
            .map(|(id, label)| QuestionOption {
                id: id.into(),
                label: label.into(),
            })
            .into();
    }
    let question = property["description"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| message.to_owned());
    Field {
        key: key.to_owned(),
        other: None,
        question,
        options,
        kind,
    }
}

fn fields(schema: &Value, message: &str) -> VecDeque<Field> {
    let Some(properties) = schema["properties"].as_object() else {
        return VecDeque::new();
    };
    let companion = |key: &str| {
        key.strip_suffix("_custom")
            .is_some_and(|base| properties.contains_key(base))
    };
    properties
        .iter()
        .filter(|(key, _)| !companion(key))
        .map(|(key, property)| {
            let mut field = field(key, property, message);
            let other = format!("{key}_custom");
            field.other = properties.contains_key(&other).then_some(other);
            field
        })
        .collect()
}

fn question(field: &Field) -> AskKind {
    AskKind::Question {
        question: field.question.clone(),
        options: field.options.clone(),
        free_text: field.other.is_some() || field.options.is_empty(),
    }
}

impl Form {
    fn open(shared: &Shared, request: acp::CreateElicitationRequest) -> Option<Self> {
        let request = serde_json::to_value(request).ok()?;
        let message = request["message"].as_str().unwrap_or_default();
        let fields = fields(&request["requestedSchema"], message);
        let first = shared.ask(&mut shared.lock(), question(fields.front()?));
        Some(Self { fields, first })
    }

    async fn answer(mut self, shared: &Shared) -> acp::ElicitationAction {
        let mut content = serde_json::Map::new();
        let mut answer = self.first.await;
        while let Some(field) = self.fields.pop_front() {
            match answer {
                Ok(Answer::Option { id }) => {
                    let value = match field.kind {
                        "boolean" => json!(id == "true"),
                        "array" => json!([id]),
                        _ => json!(id),
                    };
                    content.insert(field.key, value);
                }
                Ok(Answer::Text { text }) => {
                    let (key, value) = match (field.other, field.kind) {
                        (Some(other), _) => (other, json!(text)),
                        (None, "array") => (field.key, json!([text])),
                        (None, "integer") => (field.key, json!(text.trim().parse::<i64>().ok())),
                        (None, "number") => (field.key, json!(text.trim().parse::<f64>().ok())),
                        (None, "boolean") => (field.key, json!(text.trim() == "true")),
                        (None, _) => (field.key, json!(text)),
                    };
                    if !value.is_null() {
                        content.insert(key, value);
                    }
                }
                _ => return acp::ElicitationAction::Cancel,
            }
            let Some(next) = self.fields.front() else {
                break;
            };
            let opened = shared.ask(&mut shared.lock(), question(next));
            answer = opened.await;
        }
        serde_json::from_value(json!({ "action": "accept", "content": content }))
            .map(|r: acp::CreateElicitationResponse| r.action)
            .unwrap_or(acp::ElicitationAction::Cancel)
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;
    use futures::channel::mpsc as lines;

    use super::*;

    struct Peer {
        from_lim: lines::UnboundedReceiver<String>,
        to_lim: lines::UnboundedSender<std::io::Result<String>>,
    }

    impl Peer {
        async fn read(&mut self, method: &str) -> Value {
            let line = self.from_lim.next().await.expect("a line");
            let message: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(message["method"].as_str(), Some(method), "{line}");
            message
        }

        async fn answer(&mut self, id: &Value) -> Value {
            let line = self.from_lim.next().await.expect("a line");
            let message: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(&message["id"], id, "{line}");
            message["result"].clone()
        }

        fn send(&self, mut message: Value) {
            message["jsonrpc"] = json!("2.0");
            self.to_lim.unbounded_send(Ok(message.to_string())).unwrap();
        }

        fn reply(&self, request: &Value, result: Value) {
            self.send(json!({ "id": request["id"], "result": result }));
        }
    }

    async fn next(events: &mut mpsc::UnboundedReceiver<HarnessEvent>) -> HarnessEvent {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("in time")
            .expect("an event")
    }

    async fn ask(events: &mut mpsc::UnboundedReceiver<HarnessEvent>) -> (AskId, AskKind) {
        loop {
            if let HarnessEvent::Ask { id, kind } = next(events).await {
                return (id, kind);
            }
        }
    }

    fn reply(shared: &Shared, id: &AskId, answer: Answer) {
        shared.lock().asks.remove(id).unwrap().send(answer).unwrap();
    }

    #[tokio::test]
    async fn permissions_questions_and_cancel() {
        let (to_peer, from_lim) = lines::unbounded::<String>();
        let (to_lim, from_peer) = lines::unbounded();
        let mut peer = Peer { from_lim, to_lim };
        let (send, mut events) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared::new(Arc::new(move |e| {
            let _ = send.send(e);
        })));
        let (commands, receiver) = mpsc::unbounded_channel();
        let outgoing = futures::sink::unfold(to_peer, |to_peer, line: String| async move {
            to_peer.unbounded_send(line).unwrap();
            Ok::<_, std::io::Error>(to_peer)
        });
        let spec = SessionSpec {
            cwd: "/repo".into(),
            resume: None,
            model: None,
            mode: None,
            mcp: Vec::new(),
            effort: None,
        };
        let state = shared.clone();
        let task = tokio::spawn(async move {
            let transport = Lines::new(Box::pin(outgoing), from_peer);
            serve(&AcpConfig::claude(), spec, transport, state, receiver).await
        });

        // Sent before the session is up, so it waits.
        shared.lock().busy = true;
        commands
            .send(Command::Prompt("go".into(), Vec::new()))
            .unwrap();
        let initialize = peer.read("initialize").await;
        assert!(initialize["params"]["clientCapabilities"]["elicitation"]["form"].is_object());
        peer.reply(
            &initialize,
            json!({ "protocolVersion": 1, "agentCapabilities": {} }),
        );
        let new = peer.read("session/new").await;
        peer.reply(&new, json!({ "sessionId": "s" }));
        assert!(matches!(
            next(&mut events).await,
            HarnessEvent::Ready { .. }
        ));
        let prompt = peer.read("session/prompt").await;

        peer.send(
            json!({ "id": 7, "method": "session/request_permission", "params": {
                "sessionId": "s",
                "toolCall": { "toolCallId": "t", "title": "rm x", "kind": "execute",
                              "rawInput": { "command": "rm x" } },
                "options": [{ "optionId": "yes", "name": "Yes", "kind": "allow_once" }],
            }}),
        );
        let (id, kind) = ask(&mut events).await;
        let AskKind::Permission { detail, tool, .. } = kind else {
            panic!("{kind:?}")
        };
        assert_eq!(detail.as_deref(), Some("rm x"));
        assert!(tool.is_some());
        reply(&shared, &id, Answer::Option { id: "yes".into() });
        let outcome = peer.answer(&json!(7)).await;
        assert_eq!(
            outcome["outcome"],
            json!({ "outcome": "selected", "optionId": "yes" })
        );

        let pick = |name: &str| {
            json!({ "type": "string", "description": name,
            "oneOf": [{ "const": "a", "title": "A" }] })
        };
        peer.send(json!({ "id": 8, "method": "elicitation/create", "params": {
            "sessionId": "s", "mode": "form", "message": "Two questions",
            "requestedSchema": { "type": "object", "properties": {
                "question_0": pick("First?"),
                "question_0_custom": { "type": "string" },
                "question_1": pick("Second?"),
            }},
        }}));
        let (id, kind) = ask(&mut events).await;
        let AskKind::Question {
            question,
            free_text,
            ..
        } = kind
        else {
            panic!("{kind:?}")
        };
        assert_eq!((question.as_str(), free_text), ("First?", true));
        reply(
            &shared,
            &id,
            Answer::Text {
                text: "mine".into(),
            },
        );
        let (id, _) = ask(&mut events).await;
        reply(&shared, &id, Answer::Option { id: "a".into() });
        let response = peer.answer(&json!(8)).await;
        assert_eq!(response["action"], "accept");
        assert_eq!(
            response["content"],
            json!({ "question_0_custom": "mine", "question_1": "a" })
        );

        // Cancelling withdraws what is open and answers it.
        peer.send(
            json!({ "id": 9, "method": "session/request_permission", "params": {
                "sessionId": "s", "toolCall": { "toolCallId": "u" },
                "options": [{ "optionId": "yes", "name": "Yes", "kind": "allow_once" }],
            }}),
        );
        let (id, _) = ask(&mut events).await;
        commands.send(Command::Cancel).unwrap();
        let cancel = peer.read("session/cancel").await;
        assert_eq!(cancel["params"]["sessionId"], "s");
        assert_eq!(
            peer.answer(&json!(9)).await["outcome"]["outcome"],
            "cancelled"
        );
        peer.reply(
            &prompt,
            json!({ "stopReason": "cancelled",
            "usage": { "inputTokens": 1, "outputTokens": 2, "totalTokens": 3 } }),
        );
        let mut withdrawn = false;
        loop {
            match next(&mut events).await {
                HarnessEvent::AskWithdrawn { id: gone } => withdrawn |= gone == id,
                HarnessEvent::TurnEnded { reason } => {
                    assert_eq!(reason, StopReason::Cancelled);
                    break;
                }
                _ => {}
            }
        }
        assert!(withdrawn);
        commands.send(Command::Shutdown).unwrap();
        task.await.unwrap().unwrap();
    }

    #[test]
    fn titles_come_from_updates_but_not_placeholders() {
        let (send, mut events) = mpsc::unbounded_channel();
        let shared = Shared::new(Arc::new(move |e| {
            let _ = send.send(e);
        }));
        for update in [
            json!({ "sessionUpdate": "session_info_update", "_meta": {} }),
            json!({ "sessionUpdate": "session_info_update", "title": "Fix it" }),
        ] {
            shared.update("", serde_json::from_value(update).unwrap());
        }
        assert!(matches!(events.try_recv(), Ok(HarnessEvent::Title(t)) if t == "Fix it"));
        assert!(events.try_recv().is_err());
        assert!(is_placeholder("New session - 2026-12-30T04:11:22.496Z"));
        assert!(!is_placeholder("New session - naming"));
    }
}

#[cfg(test)]
mod job_tests {
    use super::*;

    /// Session updates recorded from `claude-agent-acp`: a subagent in the
    /// background, which starts one of its own.
    const RECORDED: &str = include_str!("../../tests/fixtures/subagents.jsonl");
    /// The same, with the outer one cancelled.
    const CANCELLED: &str = include_str!("../../tests/fixtures/subagents-cancel.jsonl");

    type Log = Arc<Mutex<Vec<HarnessEvent>>>;

    /// Feeds the recording through, looking after each line.
    fn replay(
        recording: &str,
        mut after: impl FnMut(&Value, &[HarnessEvent]),
    ) -> Vec<HarnessEvent> {
        let log = Log::default();
        let seen = log.clone();
        let shared = Shared::new(Arc::new(move |e| seen.lock().unwrap().push(e)));
        shared.lock().busy = true;
        for line in recording.lines() {
            let value: Value = serde_json::from_str(line).unwrap();
            if value["answered"] == true {
                shared.answered(&mut shared.lock(), StopReason::Done);
                shared.lock().busy = true;
            } else if value["child"].is_object() {
                shared.opencode_child(serde_json::from_value(value["child"].clone()).unwrap());
            } else {
                let n: acp::SessionNotification = serde_json::from_value(value.clone()).unwrap();
                let id = n.session_id.0.to_string();
                if shared.lock().session.is_empty() {
                    shared.lock().session = id.clone();
                }
                shared.update(&id, n.update);
            }
            after(&value, &log.lock().unwrap());
        }
        log.lock().unwrap().clone()
    }

    /// The last word on each job, in the order they appeared.
    fn jobs(events: &[HarnessEvent]) -> Vec<Job> {
        let mut jobs = Vec::new();
        for event in events {
            if let HarnessEvent::Job(job) = event {
                lim_proto::put_job(&mut jobs, job);
            }
        }
        jobs
    }

    #[test]
    fn slash_commands_are_heard_while_history_is_replayed() {
        let log = Log::default();
        let seen = log.clone();
        let shared = Shared::new(Arc::new(move |e| seen.lock().unwrap().push(e)));
        shared.lock().replaying = true;
        let update = json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                { "name": "review", "description": "Review it", "input": { "hint": "what" } },
                { "name": "init", "description": "Set up", "input": null },
            ],
        });
        shared.update("s", serde_json::from_value(update).unwrap());
        let slash = |name: &str, description: &str, hint: Option<&str>| SlashCommand {
            name: name.into(),
            description: description.into(),
            hint: hint.map(str::to_owned),
        };
        assert_eq!(
            *log.lock().unwrap(),
            [HarnessEvent::SlashCommands(vec![
                slash("review", "Review it", Some("what")),
                slash("init", "Set up", None),
            ])]
        );
    }

    fn ended(events: &[HarnessEvent]) -> bool {
        events
            .iter()
            .any(|e| matches!(e, HarnessEvent::TurnEnded { .. }))
    }

    #[test]
    fn a_turn_lasts_until_its_subagents_have_been_heard_out() {
        let mut ends = Vec::new();
        let events = replay(RECORDED, |line, events| {
            ends.push((line.clone(), ended(events)))
        });
        // Not at the prompt's answer, nor when the subagents finish, but once
        // the agent has replied to what they reported.
        let first = ends.iter().position(|(_, ended)| *ended).unwrap();
        assert_eq!(ends[first].0["update"]["sessionUpdate"], "usage_update");

        let jobs = jobs(&events);
        let [outer, inner] = &jobs[..] else {
            panic!("{jobs:?}")
        };
        assert_eq!(outer.title, "Logging test probe");
        assert_eq!(inner.title, "inner probe");
        assert_eq!(inner.parent.as_ref(), Some(&outer.id));
        assert!(jobs.iter().all(|j| j.state == JobState::Done));
    }

    #[test]
    fn a_prompt_is_only_in_the_transcript_of_the_one_it_was_given_to() {
        let events = replay(RECORDED, |_, _| {});
        let messages: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::ItemStarted(item) => match &item.body {
                    ItemBody::Message { role, text } => Some((*role, text)),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let asked = "Run the Bash command `echo inner-probe` and reply done.";
        let with_it: Vec<_> = messages.iter().filter(|(_, t)| *t == asked).collect();
        assert_eq!(with_it, [&(Role::User, &asked.to_owned())]);
    }

    #[test]
    fn what_a_subagent_says_and_runs_is_in_its_own_transcript() {
        let events = replay(RECORDED, |_, _| {});
        let outer = jobs(&events)[0].id.clone();
        let items: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                HarnessEvent::ItemStarted(item) => Some(item),
                _ => None,
            })
            .collect();
        let lane = |job: Option<&JobId>| {
            items
                .iter()
                .filter(|i| i.job.as_ref() == job)
                .map(|i| i.body.text().to_owned())
                .collect::<Vec<_>>()
        };
        let inside = lane(Some(&outer));
        assert!(
            inside[0].starts_with("First write the sentence"),
            "{inside:?}"
        );
        assert!(
            inside.contains(&"Sleep for 20 seconds".to_owned()),
            "{inside:?}"
        );
        assert!(
            inside.contains(&"Subagent: inner probe".to_owned()),
            "{inside:?}"
        );
        // The agent's own has only the line saying it started one, and what it
        // said itself.
        let own = lane(None);
        assert_eq!(own[0], "Subagent: Logging test probe");
        assert!(!own.iter().any(|t| t.contains("Sleep for 20")), "{own:?}");
    }

    #[test]
    fn a_cancelled_subagent_takes_those_under_it() {
        let jobs = jobs(&replay(CANCELLED, |_, _| {}));
        assert_eq!(jobs.len(), 2);
        assert!(
            jobs.iter().all(|j| j.state == JobState::Stopped),
            "{jobs:?}"
        );
    }

    /// Recorded from `opencode acp`: a subagent, then one with another in it.
    const OPENCODE: &str = include_str!("../../tests/fixtures/opencode-subagents.jsonl");
    const OPENCODE_BACKGROUND: &str =
        include_str!("../../tests/fixtures/opencode-subagents-background.jsonl");
    const OPENCODE_CANCELLED: &str =
        include_str!("../../tests/fixtures/opencode-subagents-cancel.jsonl");

    /// What was started in the transcript of `job`, or in the agent's own.
    fn said(events: &[HarnessEvent], job: Option<&JobId>) -> Vec<String> {
        let mut items: Vec<Item> = Vec::new();
        for event in events {
            if let HarnessEvent::ItemStarted(item) | HarnessEvent::ItemUpdated(item) = event
                && item.job.as_ref() == job
            {
                match items.iter_mut().find(|i| i.id == item.id) {
                    Some(old) => *old = item.clone(),
                    None => items.push(item.clone()),
                }
            }
        }
        items
            .iter()
            .map(|i| match &i.body {
                ItemBody::Tool(call) => call.title.clone(),
                body => body.text().to_owned(),
            })
            .collect()
    }

    #[test]
    fn opencode_subagents_have_their_own_transcripts() {
        let events = replay(OPENCODE, |_, _| {});
        let jobs = jobs(&events);
        let [note, outer, inner] = &jobs[..] else {
            panic!("{jobs:?}")
        };
        assert_eq!(
            [&note.title, &outer.title, &inner.title],
            ["read note", "outer", "inner"]
        );
        assert_eq!(inner.parent.as_ref(), Some(&outer.id));
        assert!(jobs.iter().all(|j| j.state == JobState::Done), "{jobs:?}");

        let inside = said(&events, Some(&note.id));
        assert!(inside[0].starts_with("Read note.txt, then"), "{inside:?}");
        assert!(inside.contains(&"sleep 5".to_owned()), "{inside:?}");
        assert_eq!(inside.last().unwrap(), "pelican");
        // The agent's own has the call that started each, and nothing they said.
        let own = said(&events, None);
        assert!(own.contains(&"Subagent: read note".to_owned()), "{own:?}");
        assert!(!own.contains(&"sleep 5".to_owned()), "{own:?}");
        assert!(!own.contains(&"Subagent: inner".to_owned()), "{own:?}");
        let under = said(&events, Some(&outer.id));
        assert!(under.contains(&"Subagent: inner".to_owned()), "{under:?}");
        // The line a job points at is that call.
        let line = note.item.as_ref().unwrap();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, HarnessEvent::ItemUpdated(i)
            if i.id == *line && i.job.is_none()))
        );
    }

    #[test]
    fn a_turn_does_not_wait_for_opencode_background_subagents() {
        let mut at_end = None;
        let events = replay(OPENCODE_BACKGROUND, |_, events| {
            if at_end.is_none() && ended(events) {
                at_end = Some(jobs(events));
            }
        });
        assert_eq!(at_end.unwrap()[0].state, JobState::Running);
        assert_eq!(jobs(&events)[0].state, JobState::Done);
    }

    #[test]
    fn an_interrupted_opencode_subagent_is_stopped() {
        let jobs = jobs(&replay(OPENCODE_CANCELLED, |_, _| {}));
        assert_eq!(jobs.len(), 2);
        assert!(
            jobs.iter().all(|j| j.state == JobState::Stopped),
            "{jobs:?}"
        );
    }

    /// A command of OpenCode's is followed by its process, here one of ours.
    #[test]
    fn an_opencode_background_command_is_followed_by_its_process() {
        use std::os::unix::process::CommandExt as _;
        let log = Log::default();
        let seen = log.clone();
        let shared = Arc::new(Shared::new(Arc::new(move |e| seen.lock().unwrap().push(e))));
        shared.lock().group = i32::try_from(std::process::id()).ok();
        shared.lock().session = "s".into();
        let output = std::env::temp_dir().join(format!("lim-oc-{}.out", std::process::id()));
        std::fs::write(&output, "serving\n").unwrap();
        let start = |command: &str| {
            std::process::Command::new("sh")
                .args(["-c", command])
                .stdout(Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let launch = |id: &str, command: &str| {
            let text = format!(
                "Command moved.\nOutput is streaming to: {}",
                output.display()
            );
            for update in [
                json!({ "sessionUpdate": "tool_call", "toolCallId": id, "title": command,
                    "kind": "execute", "status": "in_progress",
                    "rawInput": { "command": command, "background": true } }),
                json!({ "sessionUpdate": "tool_call_update", "toolCallId": id,
                    "status": "completed",
                    "content": [{ "type": "content",
                        "content": { "type": "text", "text": text } }] }),
            ] {
                shared.update("s", serde_json::from_value(update).unwrap());
            }
        };
        let states = || {
            let jobs = jobs(&log.lock().unwrap());
            jobs.iter().map(|j| j.state).collect::<Vec<_>>()
        };

        let mut short = start("sleep 1; echo short");
        launch("t1", "sleep 1; echo short");
        // Nothing runs this one, so it is not shown as a job.
        launch("t2", "sleep 71; echo nothing");
        assert_eq!(states(), [JobState::Running]);
        shared.tick(true);
        assert!(log.lock().unwrap().iter().any(|e| matches!(e,
            HarnessEvent::ItemUpdated(Item { body: ItemBody::Tool(call), .. })
                if matches!(&call.content[..], [lim_proto::ToolContent::Command { output, .. }]
                    if output.contains("serving")))));
        short.wait().unwrap();
        shared.tick(true);
        assert_eq!(states(), [JobState::Done]);

        let mut long = start("sleep 72; echo long");
        std::thread::sleep(Duration::from_millis(200));
        launch("t3", "sleep 72; echo long");
        shared.stop_shells();
        assert!(!long.wait().unwrap().success());
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn a_background_command_runs_until_its_terminal_exits() {
        let mut mapper = Mapper::new();
        let update =
            |value: Value| -> acp::SessionUpdate { serde_json::from_value(value).unwrap() };
        let mut events = mapper.apply(update(json!({
            "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "sleep 60",
            "kind": "execute", "status": "pending",
            "rawInput": {"command": "sleep 60", "run_in_background": true},
        })));
        assert!(jobs(&events).is_empty());
        events.extend(mapper.apply(update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "t1",
            "_meta": {"claudeCode": {"toolName": "Bash", "toolResponse": {
                "backgroundTaskId": "b1", "backgroundOutputPath": "/tmp/b1.output"}}},
        }))));
        events.extend(mapper.apply(update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
        }))));
        events.extend(mapper.end_turn());
        assert_eq!(jobs(&events)[0].state, JobState::Running);
        let path = mapper.running().next().and_then(|(.., path)| path);
        assert_eq!(path, Some(Path::new("/tmp/b1.output")));

        events.extend(mapper.apply(update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "t1",
            "_meta": {"terminal_exit": {"terminal_id": "t1", "exit_code": null}},
        }))));
        assert_eq!(jobs(&events)[0].state, JobState::Done);
        assert_eq!(mapper.running().count(), 0);
    }

    /// For its own commands the result comes first and the note after it.
    #[test]
    fn a_note_after_the_result_is_not_the_output() {
        let mut mapper = Mapper::for_job("s1".into());
        let update =
            |value: Value| -> acp::SessionUpdate { serde_json::from_value(value).unwrap() };
        let mut events = mapper.apply(update(json!({
            "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "sleep 9",
            "kind": "execute", "status": "pending",
            "rawInput": {"command": "sleep 9", "run_in_background": true},
        })));
        events.extend(mapper.apply(update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "t1",
            "_meta": {"claudeCode": {"toolResponse": {"backgroundTaskId": "b3",
                "backgroundOutputPath": "/tmp/b3.output"}}},
        }))));
        events.extend(mapper.apply(update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "t1",
            "_meta": {"terminal_output": {"data": "Command running in background with ID: b3."}},
        }))));
        assert!(matches!(events.iter().rev().find_map(|e| match e {
            HarnessEvent::ItemUpdated(item) => Some(&item.body),
            _ => None,
        }), Some(ItemBody::Tool(call)) if matches!(&call.content[..],
            [lim_proto::ToolContent::Command { output, .. }] if output.is_empty())));
    }

    /// Claude Code sends no structured result for a subagent's commands.
    #[test]
    fn a_background_command_is_also_known_by_its_result_text() {
        let mut mapper = Mapper::for_job("s1".into());
        let update =
            |value: Value| -> acp::SessionUpdate { serde_json::from_value(value).unwrap() };
        let mut events = mapper.apply(update(json!({
            "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "make", "kind": "execute",
            "status": "pending",
            "rawInput": {"command": "make", "run_in_background": true},
        })));
        events.extend(mapper.apply(update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
            "_meta": {"terminal_output": {"data": "Command running in background with ID: b2. \
                Output is being written to: /tmp/b2.output. You will be notified."}},
        }))));
        assert_eq!(jobs(&events)[0].parent, Some("s1".into()));
        let path = mapper.running().next().and_then(|(.., path)| path);
        assert_eq!(path, Some(Path::new("/tmp/b2.output")));
        // The note to the model is not its output.
        assert!(matches!(events.iter().rev().find_map(|e| match e {
            HarnessEvent::ItemUpdated(item) => Some(&item.body),
            _ => None,
        }), Some(ItemBody::Tool(call)) if matches!(&call.content[..],
            [lim_proto::ToolContent::Command { output, .. }] if output.is_empty())));
    }
}
