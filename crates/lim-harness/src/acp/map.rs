//! ACP session updates as harness events. No IO.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use agent_client_protocol::v1::schema as acp;
use lim_proto::{
    DiffLine, FileChange, FileDiff, Hunk, Item, ItemBody, ItemId, LineKind, Role, Timestamp,
    ToolCall, ToolContent, ToolKind, ToolStatus, Usage,
};
use serde_json::Value;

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
        }
    }

    fn item(&mut self, body: ItemBody) -> Item {
        self.next += 1;
        Item {
            id: ItemId::new(format!("{:x}-{}", self.run, self.next)),
            turn: None,
            at: now(),
            body,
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
        };
        terminal(&mut tool, meta.as_ref());
        tool.item.body = ItemBody::Tool(render(&tool));
        out.push(HarnessEvent::ItemStarted(tool.item.clone()));
        self.tools.insert(key, tool);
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
    if let Some(data) = meta.get("terminal_output").and_then(|o| o["data"].as_str()) {
        tool.output = data.to_owned();
    }
    if let Some(data) = meta
        .get("terminal_output_delta")
        .and_then(|o| o["data"].as_str())
    {
        tool.output.push_str(data);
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
    let command = call
        .raw_input
        .as_ref()
        .and_then(|input| input["command"].as_str());
    match command {
        Some(command) if call.kind == acp::ToolKind::Execute => {
            let raw = call.raw_output.as_ref();
            let output = if !tool.output.is_empty() {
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
        title: call.title.clone(),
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
