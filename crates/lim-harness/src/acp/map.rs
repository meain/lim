//! ACP session updates as harness events. No IO.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_client_protocol::v1::schema as acp;
use lim_proto::{
    DiffLine, FileChange, FileDiff, Hunk, Item, ItemBody, ItemId, Job, JobId, JobKind, JobState,
    LineKind, Role, Timestamp, ToolCall, ToolContent, ToolKind, ToolStatus, Usage,
};
use serde_json::Value;

use super::process::Shell;
use crate::HarnessEvent;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
    Message,
    Thought,
}

struct Open {
    stream: Stream,
    message: Option<String>,
    item: Item,
    text: String,
}

struct Tool {
    item: Item,
    call: acp::ToolCall,
    output: String,
    exit_code: Option<i32>,
    /// Shown in place of the agent's title.
    label: Option<String>,
    /// A subagent has been matched to this call.
    claimed: bool,
    /// Left running: its output is what its file says, not what the call said
    /// on starting it.
    background: bool,
    order: u64,
}

/// Turns the updates of one session into events.
pub struct Mapper {
    /// Keeps item ids apart from those of an earlier run of the same session.
    run: u128,
    next: u64,
    open: Option<Open>,
    tools: HashMap<String, Tool>,
    plan: Option<Item>,
    usage: Usage,
    /// The subagent this is the transcript of.
    job: Option<JobId>,
    /// Background commands, by tool call id.
    commands: HashMap<String, Command>,
    /// Commands whose process has yet to be found.
    unfound: Vec<Unfound>,
}

/// A command left running that reports nothing more, so it is followed by its
/// process.
pub(super) struct Unfound {
    pub key: String,
    pub command: String,
    output: Option<PathBuf>,
}

/// A command left running in the background.
struct Command {
    job: Job,
    /// The file it writes to.
    output: Option<PathBuf>,
    /// It is being stopped, so however it ends, it was stopped.
    stopping: bool,
    /// Its process, where the agent reports no exit.
    shell: Option<Shell>,
}

fn now() -> Timestamp {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Timestamp(since.as_millis() as i64)
}

impl Default for Mapper {
    fn default() -> Self {
        Self::new()
    }
}

impl Mapper {
    pub fn new() -> Self {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            run: since.as_micros(),
            next: 0,
            open: None,
            tools: HashMap::new(),
            plan: None,
            usage: Usage::default(),
            job: None,
            commands: HashMap::new(),
            unfound: Vec::new(),
        }
    }

    /// For the transcript of a subagent.
    pub fn for_job(job: JobId) -> Self {
        Self {
            job: Some(job),
            ..Self::new()
        }
    }

    /// Adds a line about something that goes on elsewhere, such as a subagent.
    pub fn line(&mut self, title: String, out: &mut Vec<HarnessEvent>) -> Item {
        self.close(out);
        let item = self.item(ItemBody::Tool(ToolCall {
            title,
            kind: ToolKind::Other,
            status: ToolStatus::Running,
            content: Vec::new(),
        }));
        out.push(HarnessEvent::ItemStarted(item.clone()));
        item
    }

    /// A whole message, such as what a subagent was asked.
    pub fn message(&mut self, role: Role, text: String) -> Vec<HarnessEvent> {
        let mut out = Vec::new();
        self.close(&mut out);
        let item = self.item(ItemBody::Message { role, text });
        out.push(HarnessEvent::ItemStarted(item.clone()));
        out.push(HarnessEvent::ItemUpdated(item));
        out
    }

    /// Matches a subagent to the call that started it, by its description:
    /// the line about it and what it was asked.
    pub(super) fn claim_subagent(
        &mut self,
        description: &str,
        out: &mut Vec<HarnessEvent>,
    ) -> Option<(ItemId, String)> {
        let tool = self
            .tools
            .values_mut()
            .filter(|t| !t.claimed)
            .filter(|t| {
                let input = t.call.raw_input.as_ref();
                input.is_some_and(|i| i["description"] == description && i["prompt"].is_string())
            })
            // Those under way first, in the order they were made.
            .min_by_key(|t| (t.call.status != acp::ToolCallStatus::InProgress, t.order))?;
        tool.claimed = true;
        tool.label = Some(format!("Subagent: {description}"));
        tool.item.body = ItemBody::Tool(render(tool));
        out.push(HarnessEvent::ItemUpdated(tool.item.clone()));
        let prompt = tool.call.raw_input.as_ref()?["prompt"].as_str()?;
        Some((tool.item.id.clone(), prompt.to_owned()))
    }

    pub(super) fn take_unfound(&mut self) -> Vec<Unfound> {
        std::mem::take(&mut self.unfound)
    }

    /// Drops what the call said on starting a command, a note to the model,
    /// now that the file it writes to is known.
    fn quiet(&mut self, key: &str, out: &mut Vec<HarnessEvent>) {
        if let Some(tool) = self.tools.get_mut(key)
            && !tool.background
        {
            tool.background = true;
            tool.output.clear();
            tool.item.body = ItemBody::Tool(render(tool));
            out.push(HarnessEvent::ItemUpdated(tool.item.clone()));
        }
    }

    /// Makes a job of a command whose process has been found.
    pub(super) fn found(&mut self, unfound: Unfound, shell: Shell) -> Vec<HarnessEvent> {
        let Some(tool) = self.tools.get(&unfound.key) else {
            return Vec::new();
        };
        let job = self.command(&unfound.key, &unfound.command, tool.item.id.clone());
        let mut events = vec![HarnessEvent::Job(job.clone())];
        self.quiet(&unfound.key, &mut events);
        self.commands.insert(
            unfound.key,
            Command {
                job,
                output: unfound.output,
                stopping: false,
                shell: Some(shell),
            },
        );
        events
    }

    /// The running commands that are followed by their process.
    pub(super) fn shells(&self) -> impl Iterator<Item = (&str, &Shell)> {
        self.commands
            .iter()
            .filter(|(_, c)| c.job.running())
            .filter_map(|(key, c)| Some((key.as_str(), c.shell.as_ref()?)))
    }

    fn command(&self, key: &str, title: &str, item: ItemId) -> Job {
        Job {
            id: JobId::new(key),
            parent: self.job.clone(),
            kind: JobKind::Command,
            title: title.to_owned(),
            state: JobState::Running,
            step: None,
            started_at: now(),
            ended_at: None,
            item: Some(item),
        }
    }

    /// The background commands still running, with their output files.
    pub(super) fn running(&self) -> impl Iterator<Item = (&str, &JobId, Option<&Path>)> {
        self.commands
            .iter()
            .filter(|(_, c)| c.job.running())
            .map(|(key, c)| (key.as_str(), &c.job.id, c.output.as_deref()))
    }

    /// Takes what a background command has written so far.
    pub(super) fn set_output(&mut self, key: &str, text: String) -> Vec<HarnessEvent> {
        let mut out = Vec::new();
        if let Some(tool) = self.tools.get_mut(key)
            && tool.output != text
            && !text.is_empty()
        {
            tool.output = text;
            tool.item.body = ItemBody::Tool(render(tool));
            out.push(HarnessEvent::ItemUpdated(tool.item.clone()));
        }
        out
    }

    /// Says that a command is being stopped, or that it could not be.
    pub(super) fn stopping(&mut self, key: &str, stopping: bool) {
        if let Some(command) = self.commands.get_mut(key) {
            command.stopping = stopping;
        }
    }

    /// Records how a background command ended. Only the first end counts.
    pub(super) fn finish(&mut self, key: &str, state: JobState) -> Vec<HarnessEvent> {
        match self.commands.get_mut(key) {
            Some(command) if command.job.running() => {
                command.job.state = if command.stopping {
                    JobState::Stopped
                } else {
                    state
                };
                command.job.ended_at = Some(now());
                vec![HarnessEvent::Job(command.job.clone())]
            }
            _ => Vec::new(),
        }
    }

    /// Notices a command that went to the background, and its end. The tool
    /// call itself completes as soon as the command is under way.
    fn background(&mut self, key: &str, meta: Option<&acp::Meta>, out: &mut Vec<HarnessEvent>) {
        let Some(tool) = self.tools.get(key) else {
            return;
        };
        if let Some(command) = self.commands.get_mut(key) {
            let found = match command.output {
                Some(_) => false,
                None => {
                    command.output = output_file(meta, &tool.output);
                    command.output.is_some()
                }
            };
            if let Some(exit) = meta.and_then(|m| m.get("terminal_exit")) {
                let state = match exit["exit_code"].as_i64() {
                    Some(0) | None => JobState::Done,
                    Some(_) => JobState::Failed,
                };
                out.extend(self.finish(key, state));
            }
            if found {
                self.quiet(key, out);
            }
            return;
        }
        let input = tool.call.raw_input.as_ref();
        // OpenCode: the call completes saying where the output goes.
        if input.is_some_and(|i| i["background"] == true)
            && tool.call.status == acp::ToolCallStatus::Completed
            && let Some(command) = input.and_then(|i| i["command"].as_str())
            && let Some(output) = streaming_to(&tool.call)
        {
            if !self.unfound.iter().any(|u| u.key == key) {
                self.unfound.push(Unfound {
                    key: key.to_owned(),
                    command: command.to_owned(),
                    output: Some(output),
                });
            }
            return;
        }
        let response = meta.and_then(|m| m.get("claudeCode"));
        let named = response.is_some_and(|c| c["toolResponse"]["backgroundTaskId"].is_string());
        // A subagent's results carry no such id, so go by what was asked for.
        let asked = input.is_some_and(|i| i["run_in_background"] == true)
            && tool.call.status == acp::ToolCallStatus::Completed;
        let Some(title) = input.and_then(|i| i["command"].as_str()) else {
            return;
        };
        if !named && !asked {
            return;
        }
        let job = self.command(key, title, tool.item.id.clone());
        let output = output_file(meta, &tool.output);
        out.push(HarnessEvent::Job(job.clone()));
        if output.is_some() {
            self.quiet(key, out);
        }
        self.commands.insert(
            key.to_owned(),
            Command {
                job,
                output,
                stopping: false,
                shell: None,
            },
        );
    }

    fn item(&mut self, body: ItemBody) -> Item {
        self.next += 1;
        let lane = self.job.as_ref().map_or("", JobId::as_str);
        Item {
            id: ItemId::new(format!("{:x}-{lane}{}", self.run, self.next)),
            turn: None,
            at: now(),
            body,
            job: self.job.clone(),
        }
    }

    pub fn apply(&mut self, update: acp::SessionUpdate) -> Vec<HarnessEvent> {
        let mut out = Vec::new();
        match update {
            acp::SessionUpdate::AgentMessageChunk(chunk) => {
                self.chunk(Stream::Message, chunk, &mut out)
            }
            acp::SessionUpdate::AgentThoughtChunk(chunk) => {
                self.chunk(Stream::Thought, chunk, &mut out)
            }
            acp::SessionUpdate::ToolCall(call) => {
                self.close(&mut out);
                self.tool(call, &mut out);
            }
            acp::SessionUpdate::ToolCallUpdate(update) => self.tool_update(update, &mut out),
            acp::SessionUpdate::Plan(plan) => {
                self.close(&mut out);
                self.plan(plan, &mut out);
            }
            acp::SessionUpdate::UsageUpdate(update) => {
                let before = self.usage.clone();
                self.usage.context_used = Some(update.used);
                self.usage.context_window = Some(update.size);
                if let Some(cost) = update.cost
                    && cost.currency == "USD"
                {
                    self.usage.cost_usd = Some(cost.amount);
                }
                if self.usage != before {
                    out.push(HarnessEvent::Usage(self.usage.clone()));
                }
            }
            _ => {}
        }
        out
    }

    /// Finishes whatever is still streaming.
    pub fn end_turn(&mut self) -> Vec<HarnessEvent> {
        let mut out = Vec::new();
        self.close(&mut out);
        for tool in self.tools.values_mut() {
            let running = matches!(
                tool.call.status,
                acp::ToolCallStatus::Pending | acp::ToolCallStatus::InProgress
            );
            if running {
                tool.call.status = acp::ToolCallStatus::Failed;
                tool.item.body = ItemBody::Tool(render(tool));
                out.push(HarnessEvent::ItemUpdated(tool.item.clone()));
            }
        }
        self.plan = None;
        out
    }

    /// Adds a finished turn's tokens to the session's totals.
    pub(super) fn add_tokens(&mut self, input: u64, output: u64) -> HarnessEvent {
        *self.usage.input_tokens.get_or_insert(0) += input;
        *self.usage.output_tokens.get_or_insert(0) += output;
        HarnessEvent::Usage(self.usage.clone())
    }

    /// A message of Lim's own in the transcript, such as why a turn failed.
    pub fn say(&mut self, text: String) -> Vec<HarnessEvent> {
        let mut out = Vec::new();
        self.close(&mut out);
        let item = self.item(ItemBody::Message {
            role: Role::Agent,
            text,
        });
        out.push(HarnessEvent::ItemStarted(item.clone()));
        out.push(HarnessEvent::ItemUpdated(item));
        out
    }

    /// The item and title of a tool call, reporting it first if it is new.
    pub(super) fn ensure_tool(
        &mut self,
        mut update: acp::ToolCallUpdate,
    ) -> (ItemId, ToolCall, Vec<HarnessEvent>) {
        // A permission request calls a tool pending that may already be running.
        if self.tools.contains_key(update.tool_call_id.0.as_ref()) {
            update.fields.status = None;
        }
        let key = update.tool_call_id.0.to_string();
        let mut out = Vec::new();
        self.tool_update(update, &mut out);
        let tool = &self.tools[&key];
        (tool.item.id.clone(), render(tool), out)
    }

    /// The agent's own title of a call: for a command, the command itself.
    pub(super) fn tool_title(&self, id: &str) -> Option<String> {
        self.tools.get(id).map(|tool| tool.call.title.clone())
    }

    pub(super) fn tool_input(&self, id: &str) -> Option<&Value> {
        self.tools.get(id)?.call.raw_input.as_ref()
    }

    fn chunk(&mut self, stream: Stream, chunk: acp::ContentChunk, out: &mut Vec<HarnessEvent>) {
        let acp::ContentBlock::Text(content) = chunk.content else {
            return;
        };
        let message = chunk.message_id.map(|id| id.0.to_string());
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.stream != stream || open.message != message)
        {
            self.close(out);
        }
        if self.open.is_none() {
            if content.text.is_empty() {
                return;
            }
            let item = self.item(body(stream, String::new()));
            out.push(HarnessEvent::ItemStarted(item.clone()));
            self.open = Some(Open {
                stream,
                message,
                item,
                text: String::new(),
            });
        }
        let open = self.open.as_mut().expect("opened above");
        open.text.push_str(&content.text);
        out.push(HarnessEvent::TextDelta {
            item: open.item.id.clone(),
            text: content.text,
        });
    }

    fn close(&mut self, out: &mut Vec<HarnessEvent>) {
        if let Some(mut open) = self.open.take() {
            open.item.body = body(open.stream, open.text);
            out.push(HarnessEvent::ItemUpdated(open.item));
        }
    }

    fn tool(&mut self, call: acp::ToolCall, out: &mut Vec<HarnessEvent>) {
        let key = call.tool_call_id.0.to_string();
        let meta = call.meta.clone();
        if let Some(tool) = self.tools.get_mut(&key) {
            tool.call = call;
            terminal(tool, meta.as_ref());
            tool.item.body = ItemBody::Tool(render(tool));
            out.push(HarnessEvent::ItemUpdated(tool.item.clone()));
            self.background(&key, meta.as_ref(), out);
            return;
        }
        let mut tool = Tool {
            item: self.item(ItemBody::Message {
                role: Role::Agent,
                text: String::new(),
            }),
            call,
            output: String::new(),
            exit_code: None,
            label: None,
            claimed: false,
            background: false,
            order: self.next,
        };
        terminal(&mut tool, meta.as_ref());
        tool.item.body = ItemBody::Tool(render(&tool));
        out.push(HarnessEvent::ItemStarted(tool.item.clone()));
        self.tools.insert(key.clone(), tool);
        self.background(&key, meta.as_ref(), out);
    }

    fn tool_update(&mut self, update: acp::ToolCallUpdate, out: &mut Vec<HarnessEvent>) {
        let key = update.tool_call_id.0.to_string();
        let Some(tool) = self.tools.get_mut(&key) else {
            self.close(out);
            let mut call = acp::ToolCall::new(update.tool_call_id, "Tool");
            call.update(update.fields);
            call.meta = update.meta;
            return self.tool(call, out);
        };
        let before = render(tool);
        tool.call.update(update.fields);
        terminal(tool, update.meta.as_ref());
        let after = render(tool);
        if before != after {
            tool.item.body = ItemBody::Tool(after);
            out.push(HarnessEvent::ItemUpdated(tool.item.clone()));
        }
        self.background(&key, update.meta.as_ref(), out);
    }

    fn plan(&mut self, plan: acp::Plan, out: &mut Vec<HarnessEvent>) {
        let done = plan
            .entries
            .iter()
            .all(|e| e.status == acp::PlanEntryStatus::Completed);
        let text = plan
            .entries
            .iter()
            .map(|e| {
                let mark = match e.status {
                    acp::PlanEntryStatus::Completed => "x",
                    acp::PlanEntryStatus::InProgress => "-",
                    _ => " ",
                };
                format!("- [{mark}] {}", e.content)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let body = ItemBody::Tool(ToolCall {
            title: "Plan".into(),
            kind: ToolKind::Other,
            status: if done {
                ToolStatus::Done
            } else {
                ToolStatus::Running
            },
            content: vec![ToolContent::Text { text }],
        });
        match &mut self.plan {
            Some(item) => {
                item.body = body;
                out.push(HarnessEvent::ItemUpdated(item.clone()));
            }
            None => {
                let item = self.item(body);
                out.push(HarnessEvent::ItemStarted(item.clone()));
                self.plan = Some(item);
            }
        }
    }
}

/// Where OpenCode says a command it left running writes.
fn streaming_to(call: &acp::ToolCall) -> Option<PathBuf> {
    call.content.iter().find_map(|part| {
        let acp::ToolCallContent::Content(part) = part else {
            return None;
        };
        let acp::ContentBlock::Text(t) = &part.content else {
            return None;
        };
        let (_, rest) = t.text.split_once("Output is streaming to: ")?;
        Some(rest.lines().next()?.trim().into())
    })
}

/// Where a background command writes, from its result or the text of it.
fn output_file(meta: Option<&acp::Meta>, text: &str) -> Option<PathBuf> {
    let response = meta.and_then(|m| m.get("claudeCode"));
    if let Some(path) = response.and_then(|c| c["toolResponse"]["backgroundOutputPath"].as_str()) {
        return Some(path.into());
    }
    let (_, rest) = text.split_once("Output is being written to: ")?;
    let end = rest.find(".output")? + ".output".len();
    Some(rest[..end].into())
}

fn body(stream: Stream, text: String) -> ItemBody {
    match stream {
        Stream::Message => ItemBody::Message {
            role: Role::Agent,
            text,
        },
        Stream::Thought => ItemBody::Thought { text },
    }
}

/// Command output sent beside the tool call, in `_meta`.
fn terminal(tool: &mut Tool, meta: Option<&acp::Meta>) {
    let Some(meta) = meta else { return };
    // A background command's output is read from its file. What the call
    // still says is the note to the model, which can follow the result.
    if !tool.background {
        if let Some(data) = meta.get("terminal_output").and_then(|o| o["data"].as_str()) {
            tool.output = data.to_owned();
        }
        if let Some(data) = meta
            .get("terminal_output_delta")
            .and_then(|o| o["data"].as_str())
        {
            tool.output.push_str(data);
        }
    }
    if let Some(code) = meta
        .get("terminal_exit")
        .and_then(|e| e["exit_code"].as_i64())
    {
        tool.exit_code = i32::try_from(code).ok();
    }
}

fn kind(kind: acp::ToolKind) -> ToolKind {
    match kind {
        acp::ToolKind::Read => ToolKind::Read,
        acp::ToolKind::Edit | acp::ToolKind::Delete | acp::ToolKind::Move => ToolKind::Edit,
        acp::ToolKind::Execute => ToolKind::Execute,
        acp::ToolKind::Search => ToolKind::Search,
        acp::ToolKind::Fetch => ToolKind::Fetch,
        _ => ToolKind::Other,
    }
}

fn render(tool: &Tool) -> ToolCall {
    let call = &tool.call;
    let status = match call.status {
        acp::ToolCallStatus::Pending => ToolStatus::Pending,
        acp::ToolCallStatus::InProgress => ToolStatus::Running,
        acp::ToolCallStatus::Completed => ToolStatus::Done,
        _ => ToolStatus::Failed,
    };
    let mut content = Vec::new();
    let mut text = String::new();
    for part in &call.content {
        match part {
            acp::ToolCallContent::Content(part) => {
                if let acp::ContentBlock::Text(t) = &part.content {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&t.text);
                }
            }
            acp::ToolCallContent::Diff(diff) => content.push(ToolContent::Diff(file_diff(diff))),
            _ => {}
        }
    }
    let input = |key: &str| {
        call.raw_input
            .as_ref()
            .and_then(|input| input[key].as_str())
    };
    let command = input("command").filter(|_| call.kind == acp::ToolKind::Execute);
    // What the agent says a command is for, which reads better than the command.
    let about = command
        .and_then(|_| input("description"))
        .filter(|about| !about.trim().is_empty());
    // Claude's adapter also sends it as the call's content, which is not output.
    if about == Some(text.as_str()) {
        text.clear();
    }
    match command {
        Some(command) => {
            let raw = call.raw_output.as_ref();
            let output = if tool.background || !tool.output.is_empty() {
                tool.output.clone()
            } else if !text.is_empty() {
                text
            } else {
                raw.and_then(|o| o["output"].as_str().or_else(|| o.as_str()))
                    .unwrap_or_default()
                    .to_owned()
            };
            // OpenCode puts the exit code in the raw output.
            let exit_code = tool.exit_code.or_else(|| {
                let code = raw.and_then(|o| o["metadata"]["exit"].as_i64().or(o["exit"].as_i64()));
                code.and_then(|c| i32::try_from(c).ok())
            });
            content.push(ToolContent::Command {
                command: command.to_owned(),
                exit_code,
                output,
            });
        }
        _ if !text.is_empty() => content.push(ToolContent::Text { text }),
        _ => {}
    }
    ToolCall {
        title: tool
            .label
            .clone()
            .or_else(|| about.map(str::to_owned))
            .unwrap_or_else(|| call.title.clone()),
        kind: kind(call.kind),
        status,
        content,
    }
}

fn file_diff(diff: &acp::Diff) -> FileDiff {
    let old = diff.old_text.as_deref().unwrap_or_default();
    let changes = similar::TextDiff::from_lines(old, &diff.new_text);
    let hunks = changes
        .grouped_ops(3)
        .iter()
        .map(|group| Hunk {
            old_start: group
                .first()
                .map_or(0, |op| op.old_range().start as u32 + 1),
            new_start: group
                .first()
                .map_or(0, |op| op.new_range().start as u32 + 1),
            lines: group
                .iter()
                .flat_map(|op| changes.iter_changes(op))
                .map(|change| DiffLine {
                    kind: match change.tag() {
                        similar::ChangeTag::Equal => LineKind::Context,
                        similar::ChangeTag::Insert => LineKind::Add,
                        similar::ChangeTag::Delete => LineKind::Remove,
                    },
                    text: change.value().trim_end_matches('\n').to_owned(),
                })
                .collect(),
        })
        .collect();
    FileDiff {
        hash: String::new(),
        path: diff.path.to_string_lossy().into_owned(),
        old_path: None,
        change: if diff.old_text.is_none() {
            FileChange::Added
        } else {
            FileChange::Modified
        },
        hunks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_described_command_is_named_by_its_description() {
        let call = json!({
            "sessionUpdate": "tool_call", "toolCallId": "t", "title": "cargo test",
            "kind": "execute", "status": "in_progress",
            "rawInput": { "command": "cargo test", "description": "Run the tests" },
            "content": [{ "type": "content",
                "content": { "type": "text", "text": "Run the tests" } }],
        });
        let mut mapper = Mapper::new();
        let events = mapper.apply(serde_json::from_value(call).unwrap());
        let Some(HarnessEvent::ItemStarted(item)) = events.first() else {
            panic!("{events:?}");
        };
        let ItemBody::Tool(call) = &item.body else {
            panic!("{item:?}");
        };
        assert_eq!(call.title, "Run the tests");
        assert_eq!(
            call.content,
            [ToolContent::Command {
                command: "cargo test".into(),
                exit_code: None,
                output: String::new(),
            }]
        );
        assert_eq!(mapper.tool_title("t").as_deref(), Some("cargo test"));
    }
}
