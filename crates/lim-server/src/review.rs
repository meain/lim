//! The behaviour review: a one-shot session gets the diff, the task and the
//! recorded command results, and submits through the `submit_review` tool.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use lim_harness::{HarnessEvent, SessionSpec, Sink};
use lim_proto::*;
use rusqlite::params;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::commands::{self, After, Outcome};
use crate::store::json;
use crate::{Inner, State, agent, error, git, internal, mcp, new_id};

const TIMEOUT: Duration = Duration::from_secs(600);
const MAX_PROMPT_DIFF: usize = 120_000;
/// Characters and items a review may use. The lead is asked to be 120 long and
/// taken a little longer.
const MAX_LEAD: usize = 120;
const LEAD_SLACK: usize = 20;
const MAX_POINT: usize = 100;
const MAX_UNSURE: usize = 3;
const MAX_UNCHANGED: usize = 2;

pub(crate) struct Job {
    node: NodeId,
    hash: String,
    base: String,
    end: String,
    cwd: PathBuf,
    harness: String,
    model: Option<String>,
}

/// `OpenReview`: nothing to do if the review matches the changes, the cached one
/// if there is one, and otherwise a new one.
pub(crate) fn open(state: &mut State, out: &mut Outcome, node: &NodeId) -> Result<(), Error> {
    let info = commands::agent_info(state, node)?.clone();
    let turns = state.store.turns(node).map_err(internal)?;
    let row = state.store.agent(node).map_err(internal)?;
    let end = turns.iter().rev().find_map(|t| t.end_tree.clone());
    // Agents from before changes were recorded, or a turn whose diff failed.
    if let Some(end) = &end
        && state
            .store
            .changes(node)
            .map_err(internal)?
            .is_none_or(|c| c.end != *end)
        && let Some(base) = agent::review_base(state, node)
    {
        out.after.push(After::Changes {
            node: node.clone(),
            cwd: PathBuf::from(&info.cwd),
            base,
            end: end.clone(),
        });
    }
    // Since the last accept, or since the first turn.
    let first = turns.iter().find_map(|t| t.start_tree.clone());
    let base = row.review_base.or(first);
    let (Some(base), Some(end)) = (base, end) else {
        return Err(error(ErrorCode::Invalid, "there is nothing to review"));
    };
    if base == end {
        return Err(error(ErrorCode::Invalid, "there is nothing to review"));
    }
    let hash = git::hex(&Sha256::digest(format!("{base}..{end}")));
    let current = state.store.review(node).map_err(internal)?;
    match current.map(|r| r.progress) {
        Some(ReviewProgress::Ready { doc }) if doc.diff_hash == hash => return Ok(()),
        _ => {}
    }
    if state.reviewing.get(node) == Some(&hash) {
        return Ok(());
    }
    let change = |progress| Event::ReviewChanged {
        node: node.clone(),
        progress,
    };
    out.events.push(change(ReviewProgress::Generating));
    if let Some(doc) = state.store.cached_review(&hash).map_err(internal)? {
        out.events
            .extend(commands::review_summary(state, node, &doc.lead));
        out.events
            .push(change(ReviewProgress::Ready { doc: Box::new(doc) }));
        state.reviewing.remove(node);
        return Ok(());
    }
    state.reviewing.insert(node.clone(), hash.clone());
    out.after.push(After::Review(Job {
        node: node.clone(),
        hash,
        base,
        end,
        cwd: PathBuf::from(&info.cwd),
        harness: info.harness.id,
        model: info.model,
    }));
    Ok(())
}

/// Records what is up for review, off the state lock.
pub(crate) fn record_changes(
    inner: &Arc<Inner>,
    node: NodeId,
    cwd: PathBuf,
    base: String,
    end: String,
) {
    let owner = inner.clone();
    owner.keep(std::thread::spawn({
        let inner = inner.clone();
        move || {
            let Some(changes) = agent::up_for_review(&inner, &cwd, base, &end) else {
                return;
            };
            let mut state = inner.state();
            // A turn may have ended meanwhile and recorded newer ones.
            let latest = state.store.turns(&node).ok();
            let latest = latest.and_then(|t| t.into_iter().rev().find_map(|t| t.end_tree));
            if inner.stopping() || latest.as_deref() != Some(end.as_str()) {
                return;
            }
            let event = Event::ChangesChanged { node, changes };
            if let Err(e) = state.commit(vec![event], None, Vec::new()) {
                eprintln!("lim-server: changes: {}", e.message);
            }
        }
    }));
}

pub(crate) fn spawn(inner: &Arc<Inner>, job: Job) {
    let owner = inner.clone();
    owner.keep(std::thread::spawn({
        let inner = inner.clone();
        move || {
            let result = generate(&inner, &job);
            if inner.stopping() {
                return;
            }
            let mut state = inner.state();
            // A newer review of this node has replaced this one.
            if state.reviewing.get(&job.node) != Some(&job.hash) {
                return;
            }
            state.reviewing.remove(&job.node);
            let mut side: Vec<crate::Side> = Vec::new();
            let mut events = Vec::new();
            let progress = match result {
                Ok(doc) => {
                    events = commands::review_summary(&state, &job.node, &doc.lead);
                    let (hash, cached) = (job.hash.clone(), doc.clone());
                    side.push(Box::new(move |db| {
                        db.execute(
                            "INSERT OR REPLACE INTO review_cache(hash, json) VALUES(?,?)",
                            params![hash, json(&cached)?],
                        )?;
                        Ok(())
                    }));
                    ReviewProgress::Ready { doc: Box::new(doc) }
                }
                Err(error) => ReviewProgress::Failed { error },
            };
            events.push(Event::ReviewChanged {
                node: job.node.clone(),
                progress,
            });
            if let Err(e) = state.commit(events, None, side) {
                eprintln!("lim-server: review: {}", e.message);
            }
        }
    }));
}

fn generate(inner: &Arc<Inner>, job: &Job) -> Result<ReviewDoc, String> {
    let files = git::diff(inner, &job.cwd, &job.base, &job.end)?;
    if files.is_empty() {
        return Err("there is nothing to review".into());
    }
    let id = inner
        .config
        .settings
        .review_harness
        .clone()
        .unwrap_or_else(|| job.harness.clone());
    let harness = inner
        .harness(&id)
        .ok_or_else(|| format!("{id} is not available"))?;
    let settings = &inner.config.settings;
    let model = settings
        .review_model
        .clone()
        .or_else(|| job.model.clone().filter(|_| id == job.harness));
    // A reviewer must ask before acting, whatever the user's own default.
    let mode = inner
        .state()
        .replica
        .start_options()
        .harnesses
        .iter()
        .find(|h| h.id == id && h.modes.iter().any(|m| m.id == "default"))
        .map(|_| "default".to_owned());
    let token = new_id();
    let prompt = {
        let mut state = inner.state();
        let items = state.store.items(&job.node).map_err(|e| e.to_string())?;
        let commands = recorded_commands(&items);
        let prompt = prompt(&state, &job.node, &files, &items);
        state.grants.insert(
            token.clone(),
            mcp::Grant::Review(Box::new(mcp::Review {
                hash: job.hash.clone(),
                files,
                commands,
                submitted: None,
            })),
        );
        prompt
    };
    let run = || -> Result<(), String> {
        let (tx, rx) = channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tx.send(event);
        });
        let spec = SessionSpec {
            cwd: Path::new(&job.cwd).to_owned(),
            resume: None,
            model,
            mode,
            mcp: vec![agent::mcp_server(inner, &token)],
        };
        let mut session = harness.start(spec, sink).map_err(|e| e.to_string())?;
        session.prompt(&prompt).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + TIMEOUT;
        // The reviewer's last words explain a review that never came.
        let mut said = String::new();
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                // The reviewer only reads: refuse whatever needs permission,
                // except handing in the review.
                Ok(HarnessEvent::Ask { id, kind }) => {
                    session
                        .respond(&id, reviewer_answer(&kind))
                        .map_err(|e| e.to_string())?;
                }
                Ok(HarnessEvent::ItemStarted(item) | HarnessEvent::ItemUpdated(item)) => {
                    if let ItemBody::Message { text, .. } = item.body {
                        said = text;
                    }
                }
                Ok(HarnessEvent::TextDelta { text, .. }) => said.push_str(&text),
                Ok(HarnessEvent::TurnEnded { .. }) => break,
                Ok(HarnessEvent::Exited { error }) => {
                    return error.map_or(Ok(()), Err);
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    if inner.stopping() || Instant::now() > deadline {
                        let _ = session.cancel();
                        return Err("the review took too long".into());
                    }
                }
            }
        }
        match said.trim() {
            "" => Ok(()),
            said => Err(format!(
                "the reviewer did not submit a review; it said: {}",
                cut(said, 500)
            )),
        }
    };
    let ran = run();
    let submitted = match inner.state().grants.remove(&token) {
        Some(mcp::Grant::Review(review)) => review.submitted,
        _ => None,
    };
    match submitted {
        Some(doc) => Ok(doc),
        None => Err(ran
            .err()
            .unwrap_or_else(|| "the reviewer did not submit a review".into())),
    }
}

fn reviewer_answer(kind: &AskKind) -> Answer {
    let AskKind::Permission { title, options, .. } = kind else {
        return Answer::Cancelled;
    };
    let submitting = title.contains("submit_review");
    options
        .iter()
        .find(|o| {
            if submitting {
                o.kind == PermissionKind::AllowOnce
            } else {
                o.kind == PermissionKind::RejectOnce
            }
        })
        .map_or(Answer::Cancelled, |o| Answer::Option { id: o.id.clone() })
}

/// Item ids of tool calls with a recorded command result.
fn recorded_commands(items: &[Item]) -> Vec<ItemId> {
    items
        .iter()
        .filter(|item| {
            matches!(&item.body, ItemBody::Tool(call) if call.content.iter().any(|c| {
                matches!(c, ToolContent::Command { exit_code: Some(_), .. })
            }))
        })
        .map(|item| item.id.clone())
        .collect()
}

fn cut(text: &str, at: usize) -> &str {
    let mut end = at.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn prompt(state: &State, node: &NodeId, files: &[FileDiff], items: &[Item]) -> String {
    let mut text = String::from(
        "Review a change for the person who asked for it. Do not edit anything. \
         Call the `submit_review` tool of the `lim` MCP server exactly once. Be \
         terse: they read this in seconds.\n\
         - `lead`: one sentence, at most 120 characters, saying only how behaviour \
         changed. Good: \"Invites over 20 an hour are now rejected.\"\n\
         - `examples`: concrete inputs with what happens before and after, the \
         differing part in `mark`. Mark one \"tested\" only when a recorded command \
         below shows it, citing its id; otherwise \"inferred\", and do not say so \
         anywhere else.\n\
         - `unsure`: at most 3 short real risks in the change itself. Usually empty.\n\
         - `unchanged`: at most 2 short behaviours a reader might fear changed. May \
         be empty.\n\
         - `steps`: the walkthrough, riskiest first, one short reason each.\n\
         Never mention the diff, the repository state, tools, commands you lack, or \
         what you did or did not check.\n",
    );
    // The task or note this work hangs under.
    let path = state.replica.path(node);
    let task = path
        .iter()
        .rev()
        .skip(1)
        .find(|n| matches!(n.kind, NodeKind::Task { .. } | NodeKind::Note));
    if let Some(task) = task {
        text.push_str(&format!("\n## Task: {}\n", task.title));
        if let Ok(Some(note)) = state.store.note(&task.id) {
            text.push_str(cut(&note.markdown, 10_000));
            text.push('\n');
        }
    }
    text.push_str("\n## What was asked\n");
    for item in items {
        if let ItemBody::Message {
            role: Role::User,
            text: said,
        } = &item.body
        {
            text.push_str(&format!("- {}\n", cut(said, 2_000)));
        }
    }
    text.push_str("\n## Recorded commands\n");
    let commands = items.iter().filter_map(|item| match &item.body {
        ItemBody::Tool(call) => call.content.iter().find_map(|c| match c {
            ToolContent::Command {
                command,
                exit_code: Some(code),
                output,
            } => Some((&item.id, command, code, output)),
            _ => None,
        }),
        _ => None,
    });
    let mut recorded: Vec<_> = commands.collect();
    recorded.drain(..recorded.len().saturating_sub(20));
    for (id, command, code, output) in recorded {
        let tail = output.len().saturating_sub(2_000);
        let tail = (tail..output.len()).find(|i| output.is_char_boundary(*i));
        text.push_str(&format!(
            "- id `{id}`: `{command}` exited {code}\n```\n{}\n```\n",
            &output[tail.unwrap_or(0)..]
        ));
    }
    text.push_str("\n## Diff\n```diff\n");
    let mut diff = String::new();
    for file in files {
        diff.push_str(&format!("--- {}\n", file.path));
        for hunk in &file.hunks {
            diff.push_str(&format!("@@ -{} +{} @@\n", hunk.old_start, hunk.new_start));
            for line in &hunk.lines {
                diff.push(match line.kind {
                    LineKind::Add => '+',
                    LineKind::Remove => '-',
                    LineKind::Context => ' ',
                });
                diff.push_str(&line.text);
                diff.push('\n');
            }
        }
    }
    text.push_str(cut(&diff, MAX_PROMPT_DIFF));
    text.push_str("```\n");
    text
}

/// The arguments of `submit_review`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    title: String,
    lead: String,
    examples: Vec<SubmittedExample>,
    unchanged: Vec<String>,
    unsure: Vec<String>,
    steps: Vec<SubmittedStep>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmittedExample {
    input: String,
    evidence: Evidence,
    before: SubmittedMarked,
    after: SubmittedMarked,
    /// Diff lines, each starting with `+`, `-` or a space.
    code: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmittedMarked {
    prefix: String,
    mark: String,
    suffix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmittedStep {
    title: String,
    reason: String,
    /// Paths from the diff; the server fills in their hunks.
    files: Vec<String>,
}

pub(crate) fn schema() -> serde_json::Value {
    let text = serde_json::json!({"type": "string"});
    let list = serde_json::json!({"type": "array", "items": {"type": "string"}});
    let points = |count: usize| {
        serde_json::json!({"type": "array", "maxItems": count,
            "items": {"type": "string", "maxLength": MAX_POINT}})
    };
    let object = |properties: serde_json::Value| {
        let required: Vec<&String> = properties.as_object().expect("object").keys().collect();
        serde_json::json!({"type": "object", "additionalProperties": false,
            "required": required, "properties": properties})
    };
    let marked = object(serde_json::json!({"prefix": text, "mark": text, "suffix": text}));
    let example = object(serde_json::json!({
        "input": text,
        "evidence": {"type": "object", "required": ["type"], "properties": {
            "type": {"enum": ["tested", "inferred"]},
            "command": {"type": "string", "description": "id of a recorded command; needed for tested"}}},
        "before": marked, "after": marked, "code": list,
    }));
    let step = object(serde_json::json!({"title": text, "reason": text, "files": list}));
    object(serde_json::json!({
        "title": text,
        "lead": {"type": "string", "maxLength": MAX_LEAD,
            "description": "One sentence: how behaviour changed, nothing else."},
        "examples": {"type": "array", "items": example},
        "unchanged": points(MAX_UNCHANGED), "unsure": points(MAX_UNSURE),
        "steps": {"type": "array", "items": step},
    }))
}

/// Drops the remarks about the review itself that a model tends to add.
fn points(points: Vec<String>) -> Vec<String> {
    const ABOUT_THE_REVIEW: [&str; 9] = [
        "the diff",
        "recorded command",
        "git status",
        "inferred",
        "i did not",
        "i could not",
        "i cannot",
        "i have not",
        "i was not",
    ];
    points
        .into_iter()
        .filter(|point| {
            let lower = point.to_lowercase();
            !lower.trim().is_empty() && !ABOUT_THE_REVIEW.iter().any(|a| lower.contains(a))
        })
        .collect()
}

/// Says everything that is too long at once, so that one more try fixes it.
fn brief(lead: &str, unsure: &[String], unchanged: &[String]) -> Result<(), String> {
    let mut wrong = Vec::new();
    let lead = lead.trim();
    let mut sentences = lead.split(['.', '!', '?']).skip(1);
    let another = sentences.any(|rest| {
        let next = rest.trim_start();
        next.len() < rest.len() && next.starts_with(char::is_uppercase)
    });
    if lead.is_empty() || another || lead.contains('\n') {
        wrong.push("`lead` must be exactly one sentence".to_owned());
    }
    if lead.chars().count() > MAX_LEAD + LEAD_SLACK {
        wrong.push(format!("`lead` is over {MAX_LEAD} characters"));
    }
    for (name, list, most) in [
        ("unsure", unsure, MAX_UNSURE),
        ("unchanged", unchanged, MAX_UNCHANGED),
    ] {
        if list.len() > most {
            wrong.push(format!("`{name}` has more than {most} items"));
        }
        if list.iter().any(|p| p.chars().count() > MAX_POINT) {
            wrong.push(format!("`{name}` has an item over {MAX_POINT} characters"));
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(format!("too wordy, submit again: {}", wrong.join("; ")))
    }
}

/// Checks a submission against the diff and the recorded commands.
pub(crate) fn check(review: &mcp::Review, args: serde_json::Value) -> Result<ReviewDoc, String> {
    let s: Submission = serde_json::from_value(args).map_err(|e| e.to_string())?;
    let unsure = points(s.unsure);
    let unchanged = points(s.unchanged);
    brief(&s.lead, &unsure, &unchanged)?;
    let marked = |m: SubmittedMarked| Marked {
        prefix: m.prefix,
        mark: m.mark,
        suffix: m.suffix,
    };
    let examples = s
        .examples
        .into_iter()
        .map(|e| Example {
            input: e.input,
            evidence: match e.evidence {
                Evidence::Tested { command } if review.commands.contains(&command) => {
                    Evidence::Tested { command }
                }
                _ => Evidence::Inferred,
            },
            before: marked(e.before),
            after: marked(e.after),
            code: e
                .code
                .into_iter()
                .map(|line| {
                    let kind = match line.as_bytes().first() {
                        Some(b'+') => LineKind::Add,
                        Some(b'-') => LineKind::Remove,
                        _ => LineKind::Context,
                    };
                    let text = line.strip_prefix(['+', '-', ' ']).unwrap_or(&line);
                    DiffLine {
                        kind,
                        text: text.to_owned(),
                    }
                })
                .collect(),
        })
        .collect();
    let mut steps = Vec::new();
    for step in s.steps {
        let mut files = Vec::new();
        for path in step.files {
            let file = review.files.iter().find(|f| f.path == path);
            files.push(
                file.ok_or_else(|| format!("{path} is not in the diff"))?
                    .clone(),
            );
        }
        steps.push(Step {
            title: step.title,
            reason: step.reason,
            files,
        });
    }
    // Nothing changed may be missing from the walkthrough.
    let missed: Vec<FileDiff> = review
        .files
        .iter()
        .filter(|f| {
            !steps
                .iter()
                .any(|s| s.files.iter().any(|g| g.path == f.path))
        })
        .cloned()
        .collect();
    if !missed.is_empty() {
        steps.push(Step {
            title: "Other changes".into(),
            reason: "Not covered by the steps above.".into(),
            files: missed,
        });
    }
    Ok(ReviewDoc {
        title: s.title,
        diff_hash: review.hash.clone(),
        lead: s.lead,
        examples,
        unchanged,
        unsure,
        steps,
    })
}
