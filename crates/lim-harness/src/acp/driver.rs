//! One agent process and the connection to it.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema as acp;
use agent_client_protocol::{Agent, Client, ConnectTo, Lines};
use lim_proto::{
    Answer, AskId, AskKind, Capabilities, Choice, PermissionKind, PermissionOption, QuestionOption,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot};

use super::{AcpConfig, Direction, Mapper};
use crate::{Error, HarnessEvent, SessionSpec, Sink, StopReason};

const STARTUP: Duration = Duration::from_secs(90);

pub(super) enum Command {
    Prompt(String),
    Cancel,
    SetModel(String),
    SetMode(String),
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
    next_ask: u64,
    /// Input and output tokens of the turn that is ending.
    turn_tokens: Option<(u64, u64)>,
    session: String,
    /// Where to list sessions for their titles, if that is how they are read.
    list_titles: Option<PathBuf>,
    capabilities: Capabilities,
    model: Option<Selector>,
    mode: Option<Selector>,
}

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
                next_ask: 0,
                turn_tokens: None,
                session: String::new(),
                list_titles: None,
                capabilities: Capabilities::default(),
                model: None,
                mode: None,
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

    fn update(&self, update: acp::SessionUpdate) {
        let mut state = self.lock();
        match update {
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
            _ if state.replaying => {}
            update => {
                let events = state.mapper.apply(update);
                self.emit(events);
            }
        }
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
        state.exited = true;
        state.busy = false;
        self.emit([HarnessEvent::Exited { error }]);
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
    let permissions = shared.clone();
    let elicitations = shared.clone();
    Client
        .v1()
        .name("lim")
        .on_receive_notification(
            async move |notification: acp::SessionNotification, _cx| {
                updates.update(notification.update);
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
                            queued.retain(|c| !matches!(c, Command::Prompt(_)));
                            let mut state = shared.lock();
                            if state.busy {
                                shared.end_turn(&mut state, StopReason::Cancelled);
                            }
                        }
                        Some(command) => queued.push_back(command),
                    },
                }
            };
            loop {
                let command = match queued.pop_front() {
                    Some(command) => command,
                    None => tokio::select! {
                        command = commands.recv() => command.unwrap_or(Command::Shutdown),
                        () = cx.incoming_closed() => {
                            return Err(agent_client_protocol::Error::internal_error()
                                .data("the connection closed"));
                        }
                    },
                };
                match command {
                    Command::Shutdown => return Ok(()),
                    Command::Prompt(text) => prompt(config, &cx, &shared, &id, text)?,
                    Command::Cancel => {
                        let mut state = shared.lock();
                        if state.busy {
                            state.cancelling = true;
                            cx.send_notification(acp::CancelNotification::new(id.clone()))?;
                            shared.withdraw_asks(&mut state);
                        }
                    }
                    Command::SetModel(model) => set(&cx, &shared, &id, true, model),
                    Command::SetMode(mode) => set(&cx, &shared, &id, false, mode),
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
    // The model first: it can change which modes there are.
    for (is_model, wanted) in [(true, &spec.model), (false, &spec.mode)] {
        let Some(wanted) = wanted else { continue };
        if let Err(error) = select(cx, shared, &id, is_model, wanted).await {
            let mut state = shared.lock();
            let events = state.mapper.say(format!("Could not use {wanted}: {error}"));
            shared.emit(events);
        }
    }
    shared.ready(&shared.lock());
    Ok(id)
}

/// Sets the model or the mode, and records what the agent says it is now.
async fn select(
    cx: &ConnectionTo<Agent>,
    shared: &Shared,
    id: &acp::SessionId,
    is_model: bool,
    value: &str,
) -> Result<(), String> {
    let selector = {
        let state = shared.lock();
        let (selector, known) = if is_model {
            (&state.model, &state.capabilities.models)
        } else {
            (&state.mode, &state.capabilities.modes)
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

/// [`select`] while the session runs.
fn set(
    cx: &ConnectionTo<Agent>,
    shared: &Arc<Shared>,
    id: &acp::SessionId,
    is_model: bool,
    value: String,
) {
    let (inner, shared, id) = (cx.clone(), shared.clone(), id.clone());
    let _ = cx.spawn(async move {
        let result = select(&inner, &shared, &id, is_model, &value).await;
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
) -> Result<(), agent_client_protocol::Error> {
    let shared = shared.clone();
    let label = config.label.clone();
    let hint = config.login_hint.clone();
    let fatal = config.login_is_fatal;
    let (connection, session) = (cx.clone(), id.clone());
    cx.send_request(acp::PromptRequest::new(
        id.clone(),
        vec![acp::ContentBlock::Text(acp::TextContent::new(text))],
    ))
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
            Err(error) if error.code == auth_required() && fatal => return Err(error.data(hint)),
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
        shared.end_turn(&mut state, reason);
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
    let (item, call, events) = state.mapper.ensure_tool(request.tool_call);
    shared.emit(events);
    let detail = state.mapper.tool_input(&key).and_then(|input| {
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
        title: call.title,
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
        };
        let state = shared.clone();
        let task = tokio::spawn(async move {
            let transport = Lines::new(Box::pin(outgoing), from_peer);
            serve(&AcpConfig::claude(), spec, transport, state, receiver).await
        });

        // Sent before the session is up, so it waits.
        shared.lock().busy = true;
        commands.send(Command::Prompt("go".into())).unwrap();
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
            shared.update(serde_json::from_value(update).unwrap());
        }
        assert!(matches!(events.try_recv(), Ok(HarnessEvent::Title(t)) if t == "Fix it"));
        assert!(events.try_recv().is_err());
        assert!(is_placeholder("New session - 2026-12-30T04:11:22.496Z"));
        assert!(!is_placeholder("New session - naming"));
    }
}
