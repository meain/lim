//! What the commands print.

use lim_client::Replica;
use lim_proto::*;
use serde_json::json;

/// Enough of an id to name a node by.
const SHORT: usize = 8;

fn short(id: &str) -> &str {
    id.get(..SHORT).unwrap_or(id)
}

fn kind(node: &Node) -> &'static str {
    match &node.kind {
        NodeKind::Note => "note",
        NodeKind::Agent(_) => "agent",
        NodeKind::File { .. } => "file",
        NodeKind::Artifact { .. } => "artifact",
        NodeKind::Widget(_) => "widget",
        NodeKind::Terminal(_) => "terminal",
    }
}

fn status(status: &AgentStatus) -> &'static str {
    match status {
        AgentStatus::Starting => "starting",
        AgentStatus::Idle => "idle",
        AgentStatus::Running => "running",
        AgentStatus::Waiting => "waiting",
        AgentStatus::Failed { .. } => "failed",
        AgentStatus::Interrupted => "interrupted",
    }
}

pub fn schedule_line(s: &Schedule) -> String {
    let on = if s.enabled { "on" } else { "off" };
    let skips = if s.catch_up { "" } else { "  skips missed" };
    format!(
        "{}  {on:<3}  {:<14}  {}{skips}",
        short(s.id.as_str()),
        s.cron,
        s.title
    )
}

pub fn schedule(s: &Schedule) -> String {
    let agent = &s.agent;
    let own = |v: &Option<String>| v.clone().unwrap_or_else(|| "the agent's own".into());
    let lines = [
        schedule_line(s),
        format!("harness: {}", agent.harness),
        format!("folder: {}", agent.cwd),
        format!("model: {}", own(&agent.model)),
        format!("mode: {}", own(&agent.mode)),
        format!("effort: {}", own(&agent.effort)),
        String::new(),
        agent.prompt.clone().unwrap_or_default(),
    ];
    lines.join("\n")
}

pub fn job(job: &Job) -> String {
    let state = format!("{:?}", job.state).to_lowercase();
    format!("{}  {state:<8} {}", short(job.id.as_str()), job.title)
}

pub fn comment(comment: &Comment) -> String {
    let resolved = if comment.resolved { "  (resolved)" } else { "" };
    let mut text = format!(
        "{}  on \"{}\"{resolved}\n    {}",
        short(comment.id.as_str()),
        comment.anchor.quote(),
        comment.text
    );
    for reply in &comment.replies {
        text += &format!("\n      > {}", reply.text);
    }
    text
}

pub fn review(doc: &ReviewDoc) -> String {
    let mut lines = vec![doc.lead.clone()];
    for e in &doc.examples {
        let whole = |m: &Marked| format!("{}{}{}", m.prefix, m.mark, m.suffix);
        lines.push(format!(
            "\n{}\n  before: {}\n  after:  {}",
            e.input,
            whole(&e.before),
            whole(&e.after)
        ));
    }
    for (head, list) in [
        ("Unchanged", &doc.unchanged),
        ("Not sure about", &doc.unsure),
    ] {
        if !list.is_empty() {
            lines.push(format!("\n{head}:\n  {}", list.join("\n  ")));
        }
    }
    lines.join("\n")
}

pub fn tree(replica: &Replica, root: Option<&NodeId>, archived: bool, json: bool) -> String {
    let base = root.map_or(0, |id| replica.path(id).len().saturating_sub(1));
    let rows = replica.walk().filter(|(_, node)| {
        (archived || !replica.is_archived(&node.id))
            && root.is_none_or(|root| replica.path(&node.id).iter().any(|n| n.id == *root))
    });
    if json {
        return json!(rows.map(|(_, node)| node).collect::<Vec<_>>()).to_string();
    }
    let lines: Vec<String> = rows
        .map(|(depth, node)| {
            let indent = "  ".repeat(depth.saturating_sub(base));
            let mut line = format!(
                "{}  {:8}  {indent}{}",
                short(node.id.as_str()),
                kind(node),
                node.title
            );
            if let Some(agent) = node.agent() {
                line += &format!("  [{}]", status(&agent.status));
            }
            if replica.is_archived(&node.id) {
                line += "  (archived)";
            }
            if node.mark.snoozed.is_some() {
                line += "  (snoozed)";
            }
            if node.mark.done {
                line += "  (done)";
            }
            line
        })
        .collect();
    lines.join("\n")
}

/// A node whose content is loaded.
pub fn node(replica: &Replica, id: &NodeId, json: bool) -> String {
    if json {
        return json!({"node": replica.node(id), "detail": replica.detail(id)}).to_string();
    }
    let Some(node) = replica.node(id) else {
        return String::new();
    };
    match &node.kind {
        NodeKind::Agent(_) => transcript(replica.items(id)),
        NodeKind::File { path } => path.clone(),
        _ => match replica.note(id) {
            Some(note) => note.markdown.clone(),
            None => format!("{}: {} has no text to show", kind(node), short(id.as_str())),
        },
    }
}

fn transcript(items: &[Item]) -> String {
    let parts: Vec<String> = items
        .iter()
        // A subagent's items are not part of the agent's chat.
        .filter(|item| item.job.is_none())
        .filter_map(|item| match &item.body {
            ItemBody::Message {
                role: Role::User,
                text,
            } => Some(format!("> {}", text.replace('\n', "\n> "))),
            ItemBody::Message { text, .. } => Some(text.clone()),
            ItemBody::Tool(call) => Some(format!("[{}]", call.title)),
            ItemBody::Thought { .. } => None,
        })
        .collect();
    parts.join("\n\n")
}

/// The last thing the agent said in `turn`, or at all.
pub fn said(replica: &Replica, node: &NodeId, turn: Option<&TurnId>) -> Option<String> {
    replica.items(node).iter().rev().find_map(|item| {
        let wanted = item.job.is_none() && (turn.is_none() || item.turn.as_ref() == turn);
        match &item.body {
            ItemBody::Message {
                role: Role::Agent,
                text,
            } if wanted => Some(text.clone()),
            _ => None,
        }
    })
}

/// An ask, with what may be answered.
pub fn ask(replica: &Replica, ask: &Ask) -> String {
    let agent = replica.node(&ask.agent).map_or("", |n| n.title.as_str());
    let mut text = format!("{}  {agent}: {}", short(ask.id.as_str()), ask.kind.title());
    let labels: Vec<&str> = match &ask.kind {
        AskKind::Permission {
            detail, options, ..
        } => {
            if let Some(detail) = detail {
                text += &format!("\n    {}", detail.replace('\n', "\n    "));
            }
            options.iter().map(|o| o.label.as_str()).collect()
        }
        AskKind::Question { options, .. } => options.iter().map(|o| o.label.as_str()).collect(),
    };
    for (n, label) in labels.iter().enumerate() {
        text += &format!("\n    {}. {label}", n + 1);
    }
    text
}
