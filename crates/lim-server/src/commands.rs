//! What each command does. Everything here runs under the state lock.

use std::path::Path;
use std::sync::Arc;

use lim_proto::*;
use rusqlite::params;

use crate::store::{json, set_agent};
use crate::{
    Inner, Side, State, agent, attachment, config, error, internal, new_id, now, options, review,
    schedule, subtree, terminal,
};

/// What a command leads to: events to store, and work to start once they are.
#[derive(Default)]
pub(crate) struct Outcome {
    pub(crate) events: Vec<Event>,
    pub(crate) side: Vec<Side>,
    pub(crate) after: Vec<After>,
    pub(crate) created: Option<NodeId>,
}

pub(crate) enum After {
    Actor(NodeId, agent::Msg),
    Stop(NodeId),
    Review(review::Job),
    Terminal(NodeId),
    StopTerminal(NodeId),
    /// Forgets what a removed terminal showed.
    ForgetTerminal(NodeId),
    Changes {
        node: NodeId,
        cwd: std::path::PathBuf,
        base: String,
        end: String,
    },
}

/// Ends the snoozes whose time has come.
pub(crate) fn wake(inner: &Arc<Inner>, at: Timestamp) {
    let mut state = inner.state();
    let over = |mark: &Mark| {
        let until = mark.snoozed.and_then(|s| s.until);
        until.is_some_and(|until| until <= at)
    };
    let mut out = Outcome::default();
    for (_, node) in state.replica.walk() {
        if over(&node.mark) {
            let mark = Mark {
                snoozed: None,
                ..node.mark.clone()
            };
            let node = node.id.clone();
            out.events.push(Event::NodeMarked { node, mark });
        }
    }
    if !out.events.is_empty()
        && let Err(e) = finish(inner, &mut state, None, out)
    {
        eprintln!("lim-server: snooze: {}", e.message);
    }
}

/// Stores the outcome and starts its work.
pub(crate) fn finish(
    inner: &Arc<Inner>,
    state: &mut State,
    command: Option<&CommandId>,
    mut outcome: Outcome,
) -> Result<Option<NodeId>, Error> {
    if let Some(id) = command {
        let id = id.clone();
        let result: Result<Option<NodeId>, Error> = Ok(outcome.created.clone());
        outcome.side.push(Box::new(move |db| {
            db.execute(
                "INSERT INTO commands(id, result) VALUES(?,?)",
                params![id.as_str(), json(&result)?],
            )?;
            Ok(())
        }));
    }
    state.commit(outcome.events, command, outcome.side)?;
    for after in outcome.after {
        match after {
            After::Actor(node, msg) => {
                let _ = agent::actor(inner, state, &node).send(msg);
            }
            After::Stop(node) => agent::stop(inner, state, &node),
            After::Terminal(node) => terminal::start(inner, state, &node),
            After::StopTerminal(node) => terminal::stop(inner, state, &node),
            After::ForgetTerminal(node) => terminal::forget(&inner.config.data_dir, &node),
            After::Review(job) => review::spawn(inner, job),
            After::Changes {
                node,
                cwd,
                base,
                end,
            } => review::record_changes(inner, node, cwd, base, end),
        }
    }
    Ok(outcome.created)
}

pub(crate) fn execute(
    inner: &Arc<Inner>,
    id: CommandId,
    command: Command,
    by: Actor,
) -> Result<Option<NodeId>, Error> {
    let mut state = inner.state();
    if let Some(result) = state.store.command_result(&id).map_err(internal)? {
        return result;
    }
    let mut outcome = Outcome::default();
    match run(inner, &mut state, &mut outcome, command, &by) {
        Ok(()) => finish(inner, &mut state, Some(&id), outcome),
        Err(e) => {
            if e.code != ErrorCode::Internal {
                let result: Result<Option<NodeId>, Error> = Err(e.clone());
                state.commit(
                    Vec::new(),
                    None,
                    vec![Box::new(move |db| {
                        db.execute(
                            "INSERT INTO commands(id, result) VALUES(?,?)",
                            params![id.as_str(), json(&result)?],
                        )?;
                        Ok(())
                    })],
                )?;
            }
            Err(e)
        }
    }
}

fn invalid(message: impl Into<String>) -> Error {
    error(ErrorCode::Invalid, message)
}

fn not_found(what: &str) -> Error {
    error(ErrorCode::NotFound, format!("no such {what}"))
}

pub(crate) fn node<'a>(state: &'a State, id: &NodeId) -> Result<&'a Node, Error> {
    state.replica.node(id).ok_or_else(|| not_found("node"))
}

pub(crate) fn agent_info<'a>(state: &'a State, id: &NodeId) -> Result<&'a AgentInfo, Error> {
    node(state, id)?
        .agent()
        .ok_or_else(|| invalid("that node is not an agent"))
}

/// The first line, shortened.
pub(crate) fn headline(text: &str) -> String {
    let line = text
        .lines()
        .map(|l| l.trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("Untitled");
    match line.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_owned(),
    }
}

/// An agent nobody has named yet.
const UNTITLED: &str = "New agent";
const TITLE_CHARS: usize = 48;

/// A short name from a prompt: its first line, cut between words.
fn title_from(prompt: &str) -> String {
    let said: Vec<&str> = prompt
        .lines()
        .filter(|l| attachment_in(l).is_none())
        .collect();
    let line = headline(&said.join("\n"));
    let line = line.trim_end_matches(['.', ':', ',', ';']);
    let Some((end, _)) = line.char_indices().nth(TITLE_CHARS) else {
        return line.to_owned();
    };
    let cut = &line[..end];
    let cut = match cut.rfind(char::is_whitespace) {
        Some(space) if !line[end..].starts_with(char::is_whitespace) => &cut[..space],
        _ => cut,
    };
    format!("{}…", cut.trim_end_matches([' ', '.', ':', ',', ';', '…']))
}

/// Where a line comment is: `path:12`, or `path:12-14`.
pub(crate) fn place(anchor: &Anchor) -> String {
    match anchor {
        Anchor::Line {
            path,
            line,
            end: Some(end),
            ..
        } if end != line => format!("{path}:{line}-{end}"),
        Anchor::Line { path, line, .. } => format!("{path}:{line}"),
        Anchor::Text { .. } | Anchor::Page { .. } => String::new(),
    }
}

/// How a comment is named to the agent that has to answer it.
pub(crate) fn tag(comment: &CommentId) -> String {
    format!("[comment {comment}]")
}

/// Ends every prompt that carries comments.
const HOW_TO_REPLY: &str = "Answer each comment with the `reply_comment` tool of the `lim` \
     MCP server: `comment` is the id after \"comment\" and `text` your answer. What you write \
     in chat does not reach the comment thread.";

/// A thread in full, as an agent is first told it.
fn thread_text(state: &State, comment: &Comment, to: &NodeId) -> Result<String, Error> {
    let title = &node(state, &comment.node)?.title;
    let speaker = |by: &Actor| match by {
        Actor::Agent { node } if node == to => "You".to_owned(),
        Actor::Agent { node } => {
            let title = state.replica.node(node).map_or("", |n| n.title.as_str());
            format!("The agent \"{title}\"")
        }
        _ => "The user".to_owned(),
    };
    let mut text = format!(
        "{}:\n> {}\n\n",
        heading(&comment.id, title, &comment.node, &comment.anchor),
        quoted(comment.anchor.quote())
    );
    if comment.author != Actor::User {
        text.push_str(&format!("{} wrote: ", speaker(&comment.author)));
    }
    text.push_str(&comment.text);
    for reply in &comment.replies {
        text.push_str(&format!(
            "\n\n{} replied: {}",
            speaker(&reply.author),
            reply.text
        ));
    }
    Ok(text)
}

/// The line that names a comment and where it is.
fn heading(comment: &CommentId, title: &str, on: &NodeId, anchor: &Anchor) -> String {
    let tag = tag(comment);
    match anchor {
        Anchor::Line { .. } => format!("{tag} on {} (node {on})", place(anchor)),
        Anchor::Text { .. } | Anchor::Page { .. } => format!("{tag} on \"{title}\" (node {on})"),
    }
}

/// A prompt for an agent: it shows in the transcript at once and is run when
/// the agent is free.
pub(crate) fn prompt(
    state: &State,
    out: &mut Outcome,
    node: &NodeId,
    text: String,
) -> Result<(), Error> {
    prompt_with(state, out, node, text, Vec::new())
}

/// A prompt that carries comments, each with the node it is on. They are
/// queued until its turn starts.
fn prompt_with(
    state: &State,
    out: &mut Outcome,
    node: &NodeId,
    text: String,
    comments: Vec<(NodeId, CommentId)>,
) -> Result<(), Error> {
    let status = agent_info(state, node)?.status.clone();
    if state.replica.is_archived(node) {
        return Err(invalid("that agent is archived"));
    }
    let turn = TurnId::new(new_id());
    out.events.push(Event::ItemAdded {
        node: node.clone(),
        item: Item {
            id: ItemId::new(new_id()),
            turn: Some(turn.clone()),
            at: now(),
            body: ItemBody::Message {
                role: Role::User,
                text: text.clone(),
            },
            job: None,
        },
    });
    if matches!(
        status,
        AgentStatus::Idle | AgentStatus::Failed { .. } | AgentStatus::Interrupted
    ) {
        out.events.push(Event::AgentStatusChanged {
            node: node.clone(),
            status: AgentStatus::Running,
        });
    }
    for (on, comment) in &comments {
        out.events.push(Event::CommentQueued {
            node: on.clone(),
            comment: comment.clone(),
            to: node.clone(),
        });
    }
    out.after.push(After::Actor(
        node.clone(),
        agent::Msg::Prompt(agent::Prompt {
            turn,
            text,
            comments,
        }),
    ));
    Ok(())
}

/// Stops the agents in a subtree that is being archived and closes what they
/// were asking, so that nothing hidden runs or waits.
fn archive_agents(state: &State, out: &mut Outcome, root: &NodeId) {
    for id in subtree(&state.replica, root) {
        let Some(info) = state.replica.node(&id).and_then(|n| n.agent()) else {
            continue;
        };
        if !matches!(
            info.status,
            AgentStatus::Idle | AgentStatus::Failed { .. } | AgentStatus::Interrupted
        ) {
            out.events.push(Event::AgentStatusChanged {
                node: id.clone(),
                status: AgentStatus::Interrupted,
            });
        }
        for ask in state.replica.asks().iter().filter(|a| a.agent == id) {
            out.events.push(Event::AskResolved {
                ask: ask.id.clone(),
                answer: None,
                by: Actor::System,
            });
        }
        out.after.push(After::Stop(id));
    }
}

pub(crate) fn archive(state: &State, out: &mut Outcome, node: NodeId) {
    out.events.extend(schedule::stopped(state, &node));
    archive_agents(state, out, &node);
    stop_terminals(state, out, &node);
    out.events.push(Event::NodeArchived {
        node,
        archived: true,
    });
}

/// Ends the shells in a subtree that is being archived.
fn stop_terminals(state: &State, out: &mut Outcome, root: &NodeId) {
    for id in subtree(&state.replica, root) {
        if let Some(NodeKind::Terminal(info)) = state.replica.node(&id).map(|n| &n.kind)
            && info.status == TerminalStatus::Running
        {
            out.events.push(Event::TerminalStatusChanged {
                node: id.clone(),
                status: TerminalStatus::Exited { code: None },
            });
            out.after.push(After::StopTerminal(id));
        }
    }
}

fn run(
    inner: &Arc<Inner>,
    state: &mut State,
    out: &mut Outcome,
    command: Command,
    by: &Actor,
) -> Result<(), Error> {
    match command {
        Command::Attach { name, data } => {
            attachment::keep(&inner.config.data_dir, &name, &data)?;
        }
        Command::AddNode {
            parent,
            index,
            title,
            node,
        } => add_node(inner, state, out, parent, index, title, node, by)?,
        Command::QuickNote { text } => quick_note(state, out, text, by)?,
        Command::RenameNode { node: id, title } => {
            node(state, &id)?;
            out.events.push(Event::NodeRenamed { node: id, title });
        }
        Command::MoveNode {
            node: id,
            parent,
            index,
        } => {
            node(state, &id)?;
            if let Some(p) = &parent {
                node(state, p)?;
                if subtree(&state.replica, &id).contains(p) {
                    return Err(invalid("a node cannot be moved into itself"));
                }
            }
            out.events.push(Event::NodeMoved {
                node: id,
                parent,
                index,
            });
        }
        Command::RemoveNode { node: id } => {
            node(state, &id)?;
            out.events.extend(schedule::stopped(state, &id));
            for gone in subtree(&state.replica, &id) {
                if state
                    .replica
                    .node(&gone)
                    .is_some_and(|n| n.agent().is_some())
                {
                    out.after.push(After::Stop(gone.clone()));
                }
                if let Some(NodeKind::Terminal(_)) = state.replica.node(&gone).map(|n| &n.kind) {
                    out.after.push(After::StopTerminal(gone.clone()));
                    out.after.push(After::ForgetTerminal(gone));
                }
            }
            out.events.push(Event::NodeRemoved { node: id });
        }
        Command::SetPinned { node: id, pinned } => {
            node(state, &id)?;
            out.events.push(Event::NodePinned { node: id, pinned });
        }
        Command::SetMark { node: id, mark } => {
            node(state, &id)?;
            if mark.emoji.as_deref().is_some_and(|e| !Mark::is_emoji(e)) {
                return Err(invalid("that is not an emoji"));
            }
            out.events.push(Event::NodeMarked { node: id, mark });
        }
        Command::SetArchived { node: id, archived } => {
            node(state, &id)?;
            if archived {
                archive(state, out, id);
            } else {
                out.events.push(Event::NodeArchived { node: id, archived });
            }
        }
        Command::EditNote {
            node: id,
            base_revision,
            markdown,
        } => edit_note(state, out, id, base_revision, markdown, by)?,
        Command::RestartTerminal { node: id } => {
            let NodeKind::Terminal(info) = &node(state, &id)?.kind else {
                return Err(invalid("that node is not a terminal"));
            };
            if info.status == TerminalStatus::Running {
                return Err(error(
                    ErrorCode::Conflict,
                    "the terminal is already running",
                ));
            }
            working_directory(inner, state.replica.start_options(), &info.cwd)?;
            out.events.push(Event::TerminalStatusChanged {
                node: id.clone(),
                status: TerminalStatus::Running,
            });
            out.after.push(After::Terminal(id));
        }
        Command::Prompt { node, text } => {
            if text.trim().is_empty() {
                return Err(invalid("the prompt is empty"));
            }
            prompt(state, out, &node, text.clone())?;
            if state
                .replica
                .node(&node)
                .is_some_and(|n| n.title == UNTITLED)
            {
                let title = title_from(&text);
                out.side.push(set_agent(&node, "auto_title", title.clone()));
                out.events.push(Event::NodeRenamed { node, title });
            }
        }
        Command::MarkSeen { node, turns } => {
            let info = agent_info(state, &node)?;
            // Two devices may both say so.
            if info.seen_turns.is_some_and(|seen| turns > seen) {
                out.events.push(Event::AgentSeen { node, turns });
            }
        }
        Command::Interrupt { node } => {
            if !agent_info(state, &node)?.capabilities_of(inner).interrupt {
                return Err(error(ErrorCode::Unsupported, "the agent cannot be stopped"));
            }
            // Stopped by hand, it stays to be looked at.
            state.leaving.remove(&node);
            out.after.push(After::Actor(node, agent::Msg::Cancel));
        }
        Command::StopJob { node, job } => {
            agent_info(state, &node)?;
            out.after.push(After::Actor(node, agent::Msg::StopJob(job)));
        }
        Command::Resume { node } => {
            let info = agent_info(state, &node)?;
            if !info.capabilities_of(inner).resume {
                return Err(error(ErrorCode::Unsupported, "the agent cannot resume"));
            }
            if !matches!(
                info.status,
                AgentStatus::Idle | AgentStatus::Failed { .. } | AgentStatus::Interrupted
            ) {
                return Err(error(ErrorCode::Conflict, "the agent is already running"));
            }
            out.events.push(Event::AgentStatusChanged {
                node: node.clone(),
                status: AgentStatus::Starting,
            });
            out.after.push(After::Actor(node, agent::Msg::Start));
        }
        Command::SetModel { node, model } => {
            let info = agent_info(state, &node)?;
            if !info.capabilities.models.iter().any(|c| c.id == model) {
                return Err(error(ErrorCode::Unsupported, "the agent has no such model"));
            }
            out.events.push(Event::AgentConfigured {
                node: node.clone(),
                capabilities: info.capabilities.clone(),
                model: Some(model.clone()),
                mode: info.mode.clone(),
                effort: info.effort.clone(),
            });
            out.after
                .push(After::Actor(node, agent::Msg::SetModel(model)));
        }
        Command::SetMode { node, mode } => {
            let info = agent_info(state, &node)?;
            if !info.capabilities.modes.iter().any(|c| c.id == mode) {
                return Err(error(ErrorCode::Unsupported, "the agent has no such mode"));
            }
            out.events.push(Event::AgentConfigured {
                node: node.clone(),
                capabilities: info.capabilities.clone(),
                model: info.model.clone(),
                mode: Some(mode.clone()),
                effort: info.effort.clone(),
            });
            let used = Some((info.harness.id.as_str(), mode.as_str()));
            out.events
                .extend(options::refresh(inner, state, None, None, used));
            out.after
                .push(After::Actor(node, agent::Msg::SetMode(mode)));
        }
        Command::SetDefaults { defaults } => {
            out.events
                .extend(options::set_defaults(inner, state, defaults));
        }
        Command::Answer { ask, answer } => answer_ask(state, out, ask, answer, by)?,
        Command::AddComment {
            node: id,
            anchor,
            text,
            to,
        } => {
            let on = node(state, &id)?;
            // Clients place a comment on a page by the words it shows.
            let page = matches!(&on.kind, NodeKind::Artifact { mime, .. } if mime == "text/html");
            if page && matches!(anchor, Anchor::Text { .. }) {
                return Err(invalid(
                    "comment on a page from the app, on the words it shows",
                ));
            }
            let title = on.title.clone();
            if let Some(to) = &to {
                agent_info(state, to)?;
            }
            let comment = CommentId::new(new_id());
            let question = matches!(anchor, Anchor::Line { .. }) && to.as_ref() == Some(&id);
            let ask = if question {
                "A question about your change. Answer it; do not edit any files.\n\n"
            } else {
                ""
            };
            let message = format!(
                "{ask}{}:\n> {}\n\n{text}\n\n{HOW_TO_REPLY}",
                heading(&comment, &title, &id, &anchor),
                quoted(anchor.quote())
            );
            out.events.push(Event::CommentAdded {
                comment: Comment {
                    id: comment.clone(),
                    node: id.clone(),
                    anchor,
                    author: by.clone(),
                    text,
                    at: now(),
                    replies: Vec::new(),
                    resolved: false,
                    sent: false,
                    delivery: Delivery::Draft,
                    to: to.clone(),
                    resolved_by: None,
                },
            });
            if let Some(to) = to {
                prompt_with(state, out, &to, message, vec![(id, comment)])?;
            }
        }
        Command::ReplyComment {
            node: id,
            comment,
            text,
            to,
        } => reply_comment(state, out, id, comment, text, to, by)?,
        Command::SendComments {
            node: id,
            comments,
            to,
        } => send_comments(state, out, id, comments, to)?,
        Command::ResolveComment { node: id, comment } => {
            resolve_comment(state, out, id, comment, by)?
        }
        Command::ReopenComment { node: id, comment } => {
            if find_comment(state, &id, &comment)?.resolved {
                out.events
                    .push(Event::CommentReopened { node: id, comment });
            }
        }
        Command::OpenReview { node } => review::open(state, out, &node)?,
        Command::DecideReview {
            node,
            verdict,
            note,
            end,
            comments,
        } => decide(state, out, node, verdict, note, end, comments)?,
        Command::SetViewed { node, path, hash } => {
            agent_info(state, &node)?;
            out.events.push(Event::FileViewed { node, path, hash });
        }
        Command::SaveSchedule { schedule } => schedule::save(inner, state, out, schedule)?,
        Command::RemoveSchedule { schedule } => {
            if !state.replica.schedules().iter().any(|s| s.id == schedule) {
                return Err(not_found("schedule"));
            }
            out.events.push(Event::ScheduleRemoved { schedule });
        }
        Command::RunSchedule { schedule } => {
            schedule::run_now(inner, state, out, &schedule, by)?;
        }
    }
    Ok(())
}

trait CapabilitiesOf {
    fn capabilities_of(&self, inner: &Inner) -> Capabilities;
}

impl CapabilitiesOf for AgentInfo {
    /// What the session reported, or before that what its harness expects.
    fn capabilities_of(&self, inner: &Inner) -> Capabilities {
        if self.capabilities != Capabilities::default() {
            return self.capabilities.clone();
        }
        inner
            .harness(&self.harness.id)
            .map(|h| h.capabilities())
            .unwrap_or_default()
    }
}

fn quoted(text: &str) -> String {
    text.replace('\n', "\n> ")
}

fn find_comment(state: &State, node: &NodeId, id: &CommentId) -> Result<Comment, Error> {
    let comments = state.store.comments(node).map_err(internal)?;
    comments
        .into_iter()
        .find(|c| c.id == *id)
        .ok_or_else(|| not_found("comment"))
}

fn reply_comment(
    state: &State,
    out: &mut Outcome,
    id: NodeId,
    comment: CommentId,
    text: String,
    to: Option<NodeId>,
    by: &Actor,
) -> Result<(), Error> {
    let mut found = find_comment(state, &id, &comment)?;
    if let Some(to) = &to {
        agent_info(state, to)?;
    }
    let reply = Reply {
        author: by.clone(),
        text: text.clone(),
        at: now(),
    };
    out.events.push(Event::CommentReplied {
        node: id.clone(),
        comment: comment.clone(),
        reply: reply.clone(),
    });
    let kept = found.to.clone();
    let Some(to) = to.or_else(|| kept.filter(|to| state.replica.node(to).is_some())) else {
        return Ok(());
    };
    // An agent that has not had the thread is told it from the start.
    let message = if state.store.has_received(&comment, &to).map_err(internal)? {
        format!(
            "Reply on {} (node {id}) about \"{}\":\n> {}\n\n{text}",
            tag(&comment),
            quoted(found.anchor.quote()),
            quoted(&found.text)
        )
    } else {
        found.replies.push(reply);
        thread_text(state, &found, &to)?
    };
    let message = format!("{message}\n\n{HOW_TO_REPLY}");
    prompt_with(state, out, &to, message, vec![(id, comment)])
}

fn send_comments(
    state: &State,
    out: &mut Outcome,
    id: NodeId,
    chosen: Vec<CommentId>,
    to: NodeId,
) -> Result<(), Error> {
    agent_info(state, &to)?;
    let title = node(state, &id)?.title.clone();
    let mut threads = state.store.comments(&id).map_err(internal)?;
    threads.retain(|c| chosen.contains(&c.id));
    if threads.is_empty() || chosen.iter().any(|w| threads.iter().all(|c| c.id != *w)) {
        return Err(not_found("comment"));
    }
    if threads.iter().any(|c| c.resolved) {
        return Err(invalid("a resolved comment has to be reopened first"));
    }
    let mut message = format!("Comments on \"{title}\":");
    for thread in &threads {
        message.push_str("\n\n");
        message.push_str(&thread_text(state, thread, &to)?);
    }
    message.push_str("\n\n");
    message.push_str(HOW_TO_REPLY);
    let carried = threads.into_iter().map(|c| (id.clone(), c.id)).collect();
    prompt_with(state, out, &to, message, carried)
}

pub(crate) fn resolve_comment(
    state: &State,
    out: &mut Outcome,
    id: NodeId,
    comment: CommentId,
    by: &Actor,
) -> Result<(), Error> {
    if !find_comment(state, &id, &comment)?.resolved {
        out.events.push(Event::CommentResolved {
            node: id,
            comment,
            by: by.clone(),
        });
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_node(
    inner: &Inner,
    state: &State,
    out: &mut Outcome,
    parent: Option<NodeId>,
    index: Option<usize>,
    title: String,
    new: NewNode,
    by: &Actor,
) -> Result<(), Error> {
    if let Some(p) = &parent {
        node(state, p)?;
    }
    let id = NodeId::new(new_id());
    let mut note = None;
    let mut first_prompt = None;
    let mut start = false;
    let mut title = title.trim().to_owned();
    let kind = match new {
        NewNode::Note { markdown } => {
            note = Some(markdown);
            NodeKind::Note
        }
        NewNode::File { path } => {
            if title.is_empty() {
                title = Path::new(&path)
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            }
            NodeKind::File { path }
        }
        NewNode::Widget(widget) => NodeKind::Widget(widget),
        NewNode::Terminal { cwd, command } => {
            let cwd = terminal_directory(inner, state, parent.as_ref(), &cwd)?;
            let command = command.filter(|c| !c.trim().is_empty());
            if title.is_empty() {
                title = match &command {
                    Some(command) => title_from(command),
                    None => Path::new(&cwd)
                        .file_name()
                        .map_or_else(|| cwd.clone(), |n| n.to_string_lossy().into_owned()),
                };
            }
            out.after.push(After::Terminal(id.clone()));
            NodeKind::Terminal(TerminalInfo {
                cwd,
                command,
                status: TerminalStatus::Running,
            })
        }
        NewNode::Agent(spec) => {
            let harness = harness_id(inner, state.replica.start_options(), &spec.harness)?;
            let harness = inner
                .harness(&harness)
                .ok_or_else(|| invalid(format!("no harness called {harness}")))?;
            let cwd = working_directory(inner, state.replica.start_options(), &spec.cwd)?;
            first_prompt = spec.prompt.filter(|p| !p.trim().is_empty());
            if title.is_empty() || title == UNTITLED {
                title = first_prompt
                    .as_deref()
                    .map_or_else(|| UNTITLED.to_owned(), title_from);
                out.side.push(set_agent(&id, "auto_title", title.clone()));
            }
            start = true;
            let info = harness.info();
            // Unsaid is the user's default; empty is the agent's own.
            let defaults = &state.replica.start_options().defaults;
            let own = defaults.agents.get(&info.id).cloned().unwrap_or_default();
            let pick = |said: Option<String>, default: Option<String>| {
                said.or(default).filter(|v| !v.is_empty())
            };
            let mode = spec.mode.as_deref().filter(|m| !m.is_empty());
            let mode = mode.map(|m| (info.id.as_str(), m));
            out.events
                .extend(options::refresh(inner, state, None, Some(&cwd), mode));
            NodeKind::Agent(Box::new(AgentInfo {
                harness: info,
                cwd,
                status: AgentStatus::Starting,
                capabilities: harness.capabilities(),
                model: pick(spec.model, own.model),
                mode: pick(spec.mode, own.mode),
                effort: pick(spec.effort, own.effort),
                usage: Usage::default(),
                jobs: Vec::new(),
                turns_ended: 0,
                seen_turns: Some(0),
                step: None,
                history: Vec::new(),
            }))
        }
    };
    if title.is_empty() {
        title = headline(note.as_deref().unwrap_or(""));
    }
    out.events.push(Event::NodeAdded {
        node: Node {
            id: id.clone(),
            parent,
            title,
            kind,
            created_at: now(),
            author: agent_of(by),
            pinned: false,
            archived: false,
            mark: Default::default(),
        },
        index,
    });
    if let Some(markdown) = note {
        out.events.push(Event::NoteRevised {
            node: id.clone(),
            note: NoteDoc {
                revision: 1,
                markdown,
            },
            by: by.clone(),
        });
    }
    if start {
        out.after.push(After::Actor(id.clone(), agent::Msg::Start));
    }
    if let Some(text) = first_prompt {
        // The node is not in the replica yet, so this cannot use `prompt`.
        let turn = TurnId::new(new_id());
        out.events.push(Event::ItemAdded {
            node: id.clone(),
            item: Item {
                id: ItemId::new(new_id()),
                turn: Some(turn.clone()),
                at: now(),
                body: ItemBody::Message {
                    role: Role::User,
                    text: text.clone(),
                },
                job: None,
            },
        });
        out.after.push(After::Actor(
            id.clone(),
            agent::Msg::Prompt(agent::Prompt {
                turn,
                text,
                comments: Vec::new(),
            }),
        ));
    }
    out.created = Some(id);
    Ok(())
}

/// Where a new terminal starts: where asked, else where the agent above it
/// works, else the server's default, else home.
fn terminal_directory(
    inner: &Inner,
    state: &State,
    parent: Option<&NodeId>,
    asked: &str,
) -> Result<String, Error> {
    let above = parent.and_then(|p| {
        let path = state.replica.path(p);
        path.iter()
            .rev()
            .find_map(|n| n.agent())
            .map(|a| a.cwd.clone())
    });
    let asked = Some(asked.to_owned())
        .filter(|c| !c.is_empty())
        .or(above)
        .or_else(|| state.replica.start_options().default_cwd.clone())
        .unwrap_or_else(|| "~".into());
    working_directory(inner, state.replica.start_options(), &asked)
}

pub(crate) fn harness_id(
    inner: &Inner,
    start: &StartOptions,
    asked: &str,
) -> Result<String, Error> {
    let settings = &inner.config.settings;
    Some(asked.to_owned())
        .filter(|h| !h.is_empty())
        .or_else(|| start.defaults.harness.clone())
        .or_else(|| settings.default_harness.clone())
        .or_else(|| inner.harnesses.first().map(|h| h.info().id))
        .ok_or_else(|| invalid("no harness is available"))
}

/// An absolute, existing directory.
pub(crate) fn working_directory(
    inner: &Inner,
    start: &StartOptions,
    asked: &str,
) -> Result<String, Error> {
    let asked = Some(asked.to_owned())
        .filter(|c| !c.is_empty())
        .or_else(|| start.default_cwd.clone())
        .or_else(|| inner.config.settings.default_cwd.clone())
        .ok_or_else(|| invalid("no working directory was given and none is configured"))?;
    let path = config::expand(&asked);
    if !path.is_absolute() {
        return Err(invalid("the working directory must be an absolute path"));
    }
    let path = path
        .canonicalize()
        .ok()
        .filter(|p| p.is_dir())
        .ok_or_else(|| invalid(format!("{asked} is not a directory")))?;
    Ok(path.to_string_lossy().into_owned())
}

fn agent_of(by: &Actor) -> Option<NodeId> {
    match by {
        Actor::Agent { node } => Some(node.clone()),
        _ => None,
    }
}

const QUICK_NOTES: &str = "Quick notes";

fn quick_note(state: &State, out: &mut Outcome, text: String, by: &Actor) -> Result<(), Error> {
    if text.trim().is_empty() {
        return Err(invalid("the note is empty"));
    }
    let replica = &state.replica;
    let inbox = replica.children(None).iter().find(|id| {
        replica
            .node(id)
            .is_some_and(|n| !n.archived && n.title == QUICK_NOTES && n.kind == NodeKind::Note)
    });
    let parent = match inbox {
        Some(id) => id.clone(),
        None => {
            let id = NodeId::new(new_id());
            out.events.push(Event::NodeAdded {
                node: Node {
                    id: id.clone(),
                    parent: None,
                    title: QUICK_NOTES.into(),
                    kind: NodeKind::Note,
                    created_at: now(),
                    author: agent_of(by),
                    pinned: false,
                    archived: false,
                    mark: Default::default(),
                },
                index: None,
            });
            id
        }
    };
    let id = NodeId::new(new_id());
    out.events.push(Event::NodeAdded {
        node: Node {
            id: id.clone(),
            parent: Some(parent),
            title: headline(&text),
            kind: NodeKind::Note,
            created_at: now(),
            author: agent_of(by),
            pinned: false,
            archived: false,
            mark: Default::default(),
        },
        index: None,
    });
    out.events.push(Event::NoteRevised {
        node: id.clone(),
        note: NoteDoc {
            revision: 1,
            markdown: text,
        },
        by: by.clone(),
    });
    out.created = Some(id);
    Ok(())
}

pub(crate) fn edit_note(
    state: &State,
    out: &mut Outcome,
    id: NodeId,
    base_revision: u64,
    markdown: String,
    by: &Actor,
) -> Result<(), Error> {
    if node(state, &id)?.kind != NodeKind::Note {
        return Err(invalid("that node has no note"));
    }
    let current = state.store.note(&id).map_err(internal)?;
    let current = current.unwrap_or(NoteDoc {
        revision: 0,
        markdown: String::new(),
    });
    let merged = if base_revision == current.revision {
        markdown
    } else {
        let base = if base_revision == 0 {
            String::new()
        } else {
            state
                .store
                .note_at(&id, base_revision)
                .map_err(internal)?
                .ok_or_else(|| error(ErrorCode::Conflict, "unknown base revision"))?
        };
        diffy::merge(&base, &markdown, &current.markdown).map_err(|_| {
            error(
                ErrorCode::Conflict,
                "the note changed in the same place; reload and try again",
            )
        })?
    };
    if merged != current.markdown {
        out.events.push(Event::NoteRevised {
            node: id,
            note: NoteDoc {
                revision: current.revision + 1,
                markdown: merged,
            },
            by: by.clone(),
        });
    }
    Ok(())
}

fn answer_ask(
    state: &State,
    out: &mut Outcome,
    id: AskId,
    answer: Answer,
    by: &Actor,
) -> Result<(), Error> {
    // Whoever is first wins; the ask is gone for everyone after.
    let ask = state
        .replica
        .asks()
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| error(ErrorCode::Conflict, "that was already answered"))?;
    let fits = match (&ask.kind, &answer) {
        (_, Answer::Cancelled) => true,
        (AskKind::Permission { options, .. }, Answer::Option { id }) => {
            options.iter().any(|o| o.id == *id)
        }
        (AskKind::Question { options, .. }, Answer::Option { id }) => {
            options.iter().any(|o| o.id == *id)
        }
        (AskKind::Question { free_text, .. }, Answer::Text { .. }) => *free_text,
        (AskKind::Permission { .. }, Answer::Text { .. }) => false,
    };
    if !fits {
        return Err(invalid("that is not one of the choices"));
    }
    let node = ask.agent.clone();
    out.events.push(Event::AskResolved {
        ask: id.clone(),
        answer: Some(answer.clone()),
        by: by.clone(),
    });
    let others = state
        .replica
        .asks()
        .iter()
        .any(|a| a.id != id && a.agent == node);
    if !others {
        out.events.push(Event::AgentStatusChanged {
            node: node.clone(),
            status: AgentStatus::Running,
        });
    }
    out.after
        .push(After::Actor(node, agent::Msg::Respond(id, answer)));
    Ok(())
}

fn decide(
    state: &State,
    out: &mut Outcome,
    node: NodeId,
    verdict: Verdict,
    note: Option<String>,
    seen: Option<String>,
    chosen: Option<Vec<CommentId>>,
) -> Result<(), Error> {
    agent_info(state, &node)?;
    let turns = state.store.turns(&node).map_err(internal)?;
    let end = turns
        .iter()
        .rev()
        .find_map(|t| t.end_tree.clone())
        .ok_or_else(|| invalid("there are no changes to decide on"))?;
    if seen.is_some_and(|seen| seen != end) {
        return Err(error(
            ErrorCode::Conflict,
            "the changes moved on since you looked: look again",
        ));
    }
    let row = state.store.agent(&node).map_err(internal)?;
    if row.decided.as_deref() == Some(end.as_str()) {
        return Err(error(
            ErrorCode::Conflict,
            "those changes were already decided",
        ));
    }
    out.events.push(Event::ReviewDecided {
        node: node.clone(),
        verdict,
    });
    out.side.push(set_agent(&node, "decided", end.clone()));
    let mut unsent = state.store.drafts(&node).map_err(internal)?;
    unsent.retain(|c| matches!(c.anchor, Anchor::Line { .. }) && !c.resolved);
    let (send, keep): (Vec<_>, Vec<_>) = unsent
        .into_iter()
        .partition(|c| chosen.as_ref().is_none_or(|ids| ids.contains(&c.id)));
    let mut listed = String::new();
    let mut carried = Vec::new();
    let sends = verdict == Verdict::SentBack || chosen.is_some();
    for comment in send.iter().filter(|_| sends) {
        listed.push_str(&format!(
            "\n\n{} on {}\n> {}\n{}",
            tag(&comment.id),
            place(&comment.anchor),
            quoted(comment.anchor.quote()),
            comment.text
        ));
        // What was added to it since goes too.
        for reply in comment.replies.iter().filter(|r| r.author == Actor::User) {
            listed.push_str(&format!("\n{}", reply.text));
        }
        carried.push((node.clone(), comment.id.clone()));
    }
    match verdict {
        Verdict::Accepted => {
            out.side.push(set_agent(&node, "review_base", end));
            // Accepting with a choice made drops what was not chosen.
            for comment in keep {
                out.events.push(Event::CommentResolved {
                    node: node.clone(),
                    comment: comment.id,
                    by: Actor::User,
                });
            }
            if !listed.is_empty() {
                let message = format!(
                    "I accepted your changes. Some comments to follow up:{listed}\n\n{HOW_TO_REPLY}"
                );
                prompt_with(state, out, &node, message, carried)?;
            }
        }
        Verdict::SentBack => {
            let mut message = String::from("I am sending your changes back.");
            if let Some(note) = note.filter(|n| !n.trim().is_empty()) {
                message.push_str("\n\n");
                message.push_str(&note);
            }
            if !listed.is_empty() {
                message.push_str(&listed);
                message.push_str("\n\n");
                message.push_str(HOW_TO_REPLY);
            }
            prompt_with(state, out, &node, message, carried)?;
        }
    }
    Ok(())
}
