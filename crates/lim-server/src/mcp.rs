//! MCP for agents. `lim-server mcp` is a stdio shim; it forwards tool calls,
//! with its session's token, to a loopback port of the server, which enforces
//! what an agent may touch: it reads the tree, edits any note, comments on
//! notes and artifacts, and otherwise writes under its own node.

use std::io::{BufRead, BufReader, Read as _, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;

use lim_proto::*;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::commands::{self, After, Outcome};
use crate::{
    Inner, State, config, git, internal, new_id, now, private_dir, review, schedule, subtree,
    terminal,
};

/// What a token allows.
pub(crate) enum Grant {
    Agent { node: NodeId },
    Review(Box<Review>),
}

pub(crate) struct Review {
    pub(crate) hash: String,
    pub(crate) files: Vec<FileDiff>,
    pub(crate) commands: Vec<ItemId>,
    pub(crate) submitted: Option<ReviewDoc>,
}

/// Also how much of a `.html` file node is read.
pub(crate) const MAX_ARTIFACT: u64 = 20 << 20;
/// One line of JSON, with room for an artifact sent inline and escaped.
const MAX_REQUEST: u64 = 2 * MAX_ARTIFACT + (1 << 20);
/// How deep agents may start agents, and how many one may have.
const MAX_AGENT_DEPTH: usize = 3;
const MAX_CHILD_AGENTS: usize = 10;
/// What every agent is told on connecting, beside the tool descriptions.
const INSTRUCTIONS: &str = "Widgets are live views: change one in place instead of posting \
another. To show new state, call post_widget with the widget's node id (returned when it \
was posted, and listed by read_tree). Keep its title stable and put what changes in the \
blocks. Post a second widget only for a different subject, with new: true.

When you write something for the user to send elsewhere, such as a reply, an email or a post, \
put just that text in a fenced block whose language is draft, followed by the https link of \
the thread if you know it: ```draft https://example.com/thread. Write it in markdown; the user \
can copy it formatted. Use four backticks if it has a code block in it.";

#[derive(Deserialize)]
struct Request {
    token: String,
    /// `None` lists the tools.
    tool: Option<String>,
    #[serde(default)]
    arguments: Value,
}

pub(crate) fn serve(inner: Weak<Inner>, listener: TcpListener) -> JoinHandle<()> {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Some(inner) = inner.upgrade() else { break };
            if inner.stopping() {
                break;
            }
            let Ok(stream) = stream else { continue };
            std::thread::spawn(move || {
                if let Err(e) = answer(&inner, stream) {
                    eprintln!("lim-server: mcp: {e}");
                }
            });
        }
    })
}

fn answer(inner: &Arc<Inner>, mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10)))?;
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_REQUEST)).read_line(&mut line)?;
    let reply = match serde_json::from_str::<Request>(&line) {
        Ok(r) => handle(inner, &r.token, r.tool.as_deref(), r.arguments),
        Err(e) => Err(e.to_string()),
    };
    let reply = match reply {
        Ok(v) => json!({ "ok": v }),
        Err(e) => json!({ "error": e }),
    };
    writeln!(stream, "{reply}")
}

fn handle(
    inner: &Arc<Inner>,
    token: &str,
    tool: Option<&str>,
    args: Value,
) -> Result<Value, String> {
    let mut state = inner.state();
    let node = match state.grants.get_mut(token) {
        None => return Err("this session is no longer known to Lim".into()),
        Some(Grant::Review(review)) => {
            return match tool {
                None => Ok(json!([tool_spec(
                    "submit_review",
                    "Submit the behaviour review.",
                    review::schema()
                )])),
                Some("submit_review") => {
                    review.submitted = Some(review::check(review, args)?);
                    Ok(json!("Review received."))
                }
                Some(other) => Err(format!("unknown tool {other}")),
            };
        }
        Some(Grant::Agent { node }) => node.clone(),
    };
    match tool {
        None => Ok(agent_tools(schedule::is_run(&state, &node))),
        Some(tool) => call(inner, &mut state, &node, tool, args),
    }
}

fn tool_spec(name: &str, description: &str, schema: Value) -> Value {
    json!({"name": name, "description": description, "inputSchema": schema})
}

fn schema(required: &[&str], properties: Value) -> Value {
    json!({"type": "object", "properties": properties, "required": required,
        "additionalProperties": false})
}

/// `run` is for an agent that a schedule started.
fn agent_tools(run: bool) -> Value {
    let text = json!({"type": "string"});
    let node = json!({"type": "string", "description": "node id from read_tree"});
    let mut tools = json!([
        tool_spec(
            "read_tree",
            "The whole Lim tree, with node ids. Yours is marked.",
            schema(&[], json!({}))
        ),
        tool_spec(
            "read_node",
            "A node's note with its open comment threads, the recent messages of an agent, \
            or the last lines of a terminal.",
            schema(&["node"], json!({"node": node}))
        ),
        tool_spec(
            "add_node",
            "Add a note under your own node (or a node below it).",
            schema(
                &["kind", "title"],
                json!({"kind": {"enum": ["note"]}, "title": text,
                "markdown": text, "parent": node})
            )
        ),
        tool_spec(
            "edit_node",
            "Change the title or markdown of any note, or the title of a node below your own. \
            color and emoji mark a row in the tree so that the user notices it; these two \
            work on your own node, those below it and the notes you live under. \
            Editing markdown needs the revision from read_node.",
            schema(
                &["node"],
                json!({"node": node, "title": text, "markdown": text,
                "base_revision": {"type": "integer"},
                "color": {"type": "string",
                "enum": ["red", "green", "purple", "teal", "pink", "none"]},
                "emoji": {"type": "string",
                "description": "stands in for the row's icon; empty takes it off"}})
            )
        ),
        tool_spec(
            "post_widget",
            "Show a widget under your node, or update one you posted. \
            To update, pass its node id; the blocks replace all of the old ones. \
            Without node, a widget of yours with the same title is updated. \
            While you have a widget, another title is refused unless new is true. \
            Blocks: {type: markdown, text}, {type: table, headers, rows}, {type: metric, label, value}, \
            {type: progress, label, value: 0..1}, {type: buttons, buttons: [{label, prompt}]}.",
            schema(
                &["title", "blocks"],
                json!({"title": text, "blocks": {"type": "array",
                "items": {"type": "object"}},
                "node": {"type": "string", "description": "the widget to update"},
                "new": {"type": "boolean", "description":
                "post a separate widget for a different subject"},
                "pinned": {"type": "boolean",
                "description": "also show on the dashboard"}})
            )
        ),
        tool_spec(
            "add_artifact",
            "Keep a text document you produced under your node (or a node below it). \
            Whenever you make something for the user to review (mock-ups, plans, reports), \
            add it here without being asked, even if you also saved it as a file. \
            Publish HTML pages (mock-ups, reports, dashboards) this way, with mime text/html: \
            the user sees them rendered, with JavaScript, and they may load from https URLs. \
            Frames and http are blocked. Give either content or path.",
            schema(
                &["title"],
                json!({"title": text, "content": text,
                "path": {"type": "string", "description":
                "file to read instead of content, under your working directory or a temp directory"},
                "mime": {"type": "string", "description":
                "a text/ type; guessed from the path or content if left out"},
                "parent": node})
            )
        ),
        tool_spec(
            "update_artifact",
            "Replace the content of an artifact below your own node, or of one you were sent \
            a comment on. Give either content or path.",
            schema(
                &["node"],
                json!({"node": node, "title": text, "content": text,
                "path": {"type": "string"}})
            )
        ),
        tool_spec(
            "start_agent",
            "Start another agent under your node with a prompt.",
            schema(
                &["prompt"],
                json!({"prompt": text, "title": text,
                "harness": text, "cwd": text})
            )
        ),
        tool_spec(
            "reply_comment",
            "Reply in the thread of a comment you were sent or started. \
            Chat messages do not reach it.",
            schema(
                &["comment", "text"],
                json!({"comment": {"type": "string",
                "description": "the id in [comment <id>]"}, "text": text})
            )
        ),
        tool_spec(
            "add_comment",
            "Start a comment thread on some text of a note or artifact, such as a question \
            for the user. Their reply is sent to you.",
            schema(
                &["node", "quote", "text"],
                json!({"node": node,
                "quote": {"type": "string",
                "description": "the text to comment on, exactly as it is there"},
                "text": text})
            )
        ),
        tool_spec(
            "resolve_comment",
            "Resolve a comment thread once it is dealt with.",
            schema(
                &["comment"],
                json!({"comment": {"type": "string",
                "description": "the id in [comment <id>], or from read_node"}})
            )
        ),
        tool_spec(
            "archive_self",
            "Archive yourself once your turn ends, when the user or your instructions ask for it. \
            Your row and all under it, notes included, leave the tree. You stay if a message \
            is waiting for you or an agent under you is still at work.",
            schema(&[], json!({}))
        ),
        tool_spec(
            "message_agent",
            "Send a message to another agent.",
            schema(&["node", "text"], json!({"node": node, "text": text}))
        ),
    ]);
    if run && let Some(tools) = tools.as_array_mut() {
        tools.push(tool_spec(
            "finish_run",
            "Say what came of this scheduled run, once, when everything else is done. \
            found: there is something new for the user to read. \
            same as before: what the last run found is still so and nothing else is. \
            nothing: there is nothing to report. \
            The last two are put away without bothering the user.",
            schema(
                &["outcome", "summary"],
                json!({"outcome": {"enum": ["found", "same as before", "nothing"]},
                "summary": {"type": "string", "description": "one line for the list of runs"}}),
            ),
        ));
    }
    tools
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
#[derive(Default)]
struct Args {
    node: Option<NodeId>,
    parent: Option<NodeId>,
    kind: Option<String>,
    title: Option<String>,
    markdown: Option<String>,
    base_revision: Option<u64>,
    color: Option<String>,
    emoji: Option<String>,
    blocks: Option<Vec<WidgetBlock>>,
    pinned: Option<bool>,
    new: Option<bool>,
    content: Option<String>,
    path: Option<String>,
    mime: Option<String>,
    prompt: Option<String>,
    harness: Option<String>,
    cwd: Option<String>,
    text: Option<String>,
    comment: Option<CommentId>,
    quote: Option<String>,
    outcome: Option<String>,
    summary: Option<String>,
}

fn need<T>(value: Option<T>, name: &str) -> Result<T, String> {
    value.ok_or_else(|| format!("{name} is required"))
}

/// `target` is below `own`, or is `own` when `or_self`.
fn under(state: &State, own: &NodeId, target: &NodeId, or_self: bool) -> Result<(), String> {
    if state.replica.node(target).is_none() {
        return Err("no such node".into());
    }
    if subtree(&state.replica, own).contains(target) && (or_self || target != own) {
        Ok(())
    } else {
        Err("you may only write below your own node".into())
    }
}

/// The widget a post without a node id is meant for. `None` if the agent has
/// none, and an error if it has some but none by this title, so that a lost id
/// or a reworded title does not leave a duplicate.
fn same_widget(state: &State, own: &NodeId, title: &str) -> Result<Option<NodeId>, String> {
    // Those of agents it started are theirs.
    let mine: Vec<&Node> = state
        .replica
        .live()
        .map(|(_, node)| node)
        .filter(|node| matches!(node.kind, NodeKind::Widget(_)))
        .filter(|node| {
            let path = state.replica.path(&node.id);
            let owner = path.iter().rev().find(|n| n.agent().is_some());
            owner.is_some_and(|n| n.id == *own)
        })
        .collect();
    if let Some(node) = mine.iter().find(|node| node.title == title) {
        return Ok(Some(node.id.clone()));
    }
    if mine.is_empty() {
        return Ok(None);
    }
    let list: Vec<String> = mine
        .iter()
        .map(|node| format!("{} \"{}\"", node.id, node.title))
        .collect();
    Err(format!(
        "you already have a widget: {}. Pass its id as node to update it, \
        or new: true if this is a different subject",
        list.join(", ")
    ))
}

fn call(
    inner: &Arc<Inner>,
    state: &mut State,
    own: &NodeId,
    tool: &str,
    args: Value,
) -> Result<Value, String> {
    let args = match args {
        Value::Null => Args::default(),
        v => serde_json::from_value::<Args>(v).map_err(|e| e.to_string())?,
    };
    let by = Actor::Agent { node: own.clone() };
    let fail = |e: Error| e.message;
    let mut out = Outcome::default();
    let reply = match tool {
        "read_tree" => return Ok(json!(tree(state, own))),
        "read_node" => return read_node(inner, state, &need(args.node, "node")?).map_err(fail),
        "add_node" => {
            let parent = args.parent.unwrap_or_else(|| own.clone());
            under(state, own, &parent, true)?;
            let markdown = args.markdown.unwrap_or_default();
            let new = match need(args.kind, "kind")?.as_str() {
                "note" => NewNode::Note { markdown },
                other => return Err(format!("cannot add a {other}")),
            };
            let title = need(args.title, "title")?;
            commands::add_node(inner, state, &mut out, Some(parent), None, title, new, &by)
                .map_err(fail)?;
            "Added"
        }
        "edit_node" => {
            let node = need(args.node, "node")?;
            let marking = args.color.is_some() || args.emoji.is_some();
            let only_mark = marking && args.title.is_none() && args.markdown.is_none();
            let is_note = commands::node(state, &node).map_err(fail)?.kind == NodeKind::Note;
            let above = is_note && state.replica.path(own).iter().any(|n| n.id == node);
            // Any note may be written in; the rest, and marks, stay close by.
            if !above && (marking || !is_note) {
                under(state, own, &node, only_mark)?;
            }
            if marking {
                let mut mark = commands::node(state, &node).map_err(fail)?.mark.clone();
                if let Some(color) = args.color {
                    mark.color = match color.as_str() {
                        "none" => None,
                        name => Some(
                            MarkColor::ALL
                                .into_iter()
                                .find(|c| c.name() == name)
                                .ok_or_else(|| format!("no such color: {name}"))?,
                        ),
                    };
                }
                if let Some(emoji) = args.emoji {
                    if !emoji.is_empty() && !Mark::is_emoji(&emoji) {
                        return Err("that is not an emoji".into());
                    }
                    mark.emoji = Some(emoji).filter(|e| !e.is_empty());
                }
                out.events.push(Event::NodeMarked {
                    node: node.clone(),
                    mark,
                });
            }
            if let Some(title) = args.title {
                out.events.push(Event::NodeRenamed {
                    node: node.clone(),
                    title,
                });
            }
            if let Some(markdown) = args.markdown {
                let base = need(args.base_revision, "base_revision")?;
                commands::edit_note(state, &mut out, node, base, markdown, &by).map_err(fail)?;
            }
            "Changed"
        }
        "post_widget" => {
            let widget = Widget {
                blocks: need(args.blocks, "blocks")?,
            };
            if widget.blocks.contains(&WidgetBlock::Unknown) {
                return Err("unknown block type".into());
            }
            let title = need(args.title, "title")?;
            let new = args.new.unwrap_or(false);
            let target = match args.node {
                Some(_) if new => return Err("give either node or new".into()),
                Some(node) => {
                    under(state, own, &node, false)?;
                    if !matches!(
                        state.replica.node(&node).map(|n| &n.kind),
                        Some(NodeKind::Widget(_))
                    ) {
                        return Err("that node is not a widget".into());
                    }
                    Some(node)
                }
                None if new => None,
                None => same_widget(state, own, &title)?,
            };
            let (node, done) = match target {
                Some(node) => {
                    if commands::node(state, &node).map_err(fail)?.title != title {
                        out.events.push(Event::NodeRenamed {
                            node: node.clone(),
                            title,
                        });
                    }
                    out.events.push(Event::WidgetUpdated {
                        node: node.clone(),
                        widget,
                    });
                    out.created = Some(node.clone());
                    (node, "Updated")
                }
                None => {
                    let new = NewNode::Widget(widget);
                    let parent = Some(own.clone());
                    commands::add_node(inner, state, &mut out, parent, None, title, new, &by)
                        .map_err(fail)?;
                    (out.created.clone().expect("add_node sets it"), "Posted")
                }
            };
            if let Some(pinned) = args.pinned {
                out.events.push(Event::NodePinned { node, pinned });
            }
            done
        }
        "add_artifact" => {
            let title = need(args.title, "title")?;
            let parent = args.parent.unwrap_or_else(|| own.clone());
            under(state, own, &parent, true)?;
            if !matches!(
                state.replica.node(&parent).map(|n| &n.kind),
                Some(NodeKind::Note | NodeKind::Agent(_))
            ) {
                return Err("that node cannot hold others".into());
            }
            let guessed = args.path.as_deref().map(mime_of_path);
            let content = artifact_content(state, own, args.content, args.path.as_deref())?;
            let mime = args
                .mime
                .unwrap_or_else(|| guessed.unwrap_or_else(|| mime_of_content(&content)).into());
            if !mime.starts_with("text/") {
                return Err("only text artifacts can be added".into());
            }
            let blob = git::hex(&Sha256::digest(content.as_bytes()));
            let dir = inner.config.data_dir.join("blobs");
            private_dir(&dir)
                .and_then(|()| std::fs::write(dir.join(&blob), &content))
                .map_err(|e| e.to_string())?;
            let id = NodeId::new(new_id());
            out.events.push(Event::NodeAdded {
                node: Node {
                    id: id.clone(),
                    parent: Some(parent),
                    title,
                    kind: NodeKind::Artifact { blob, mime },
                    created_at: now(),
                    author: Some(own.clone()),
                    pinned: false,
                    archived: false,
                    mark: Default::default(),
                },
                index: None,
            });
            // The content comes with a subscription, like a note's.
            out.events.push(Event::NoteRevised {
                node: id.clone(),
                note: NoteDoc {
                    revision: 1,
                    markdown: content,
                },
                by: by.clone(),
            });
            out.created = Some(id);
            "Added"
        }
        "update_artifact" => {
            let node = need(args.node, "node")?;
            if !sent_a_thread(state, &node, own)? {
                under(state, own, &node, false)?;
            }
            if !matches!(
                state.replica.node(&node).map(|n| &n.kind),
                Some(NodeKind::Artifact { .. })
            ) {
                return Err("that node is not an artifact".into());
            }
            let content = artifact_content(state, own, args.content, args.path.as_deref())?;
            if let Some(title) = args.title {
                out.events.push(Event::NodeRenamed {
                    node: node.clone(),
                    title,
                });
            }
            let current = state.store.note(&node).map_err(|e| e.to_string())?;
            if current.as_ref().is_none_or(|n| n.markdown != content) {
                out.events.push(Event::NoteRevised {
                    node,
                    note: NoteDoc {
                        revision: current.map_or(0, |n| n.revision) + 1,
                        markdown: content,
                    },
                    by: by.clone(),
                });
            }
            "Updated"
        }
        "start_agent" => {
            let depth = state
                .replica
                .path(own)
                .iter()
                .filter_map(|n| n.agent())
                .count();
            let children = subtree(&state.replica, own)
                .iter()
                .filter(|id| {
                    *id != own && state.replica.node(id).is_some_and(|n| n.agent().is_some())
                })
                .count();
            if depth >= MAX_AGENT_DEPTH || children >= MAX_CHILD_AGENTS {
                return Err("too many agents started by agents".into());
            }
            let me = commands::agent_info(state, own).map_err(fail)?;
            let harness = args.harness.unwrap_or_else(|| me.harness.id.clone());
            // The parent's settings mean nothing to another harness.
            let defaults = &state.replica.start_options().defaults;
            let inherit = !defaults.spawned_use_defaults && harness == me.harness.id;
            let parents = |value: &Option<String>| value.clone().filter(|_| inherit);
            let new = NewNode::Agent(StartAgent {
                harness,
                cwd: args.cwd.unwrap_or_else(|| me.cwd.clone()),
                prompt: Some(need(args.prompt, "prompt")?),
                model: parents(&me.model),
                mode: parents(&me.mode),
                effort: parents(&me.effort),
            });
            let title = args.title.unwrap_or_default();
            commands::add_node(
                inner,
                state,
                &mut out,
                Some(own.clone()),
                None,
                title,
                new,
                &by,
            )
            .map_err(fail)?;
            "Started"
        }
        "reply_comment" => {
            let comment = need(args.comment, "comment")?;
            let text = need(args.text, "text")?;
            if text.trim().is_empty() {
                return Err("text is empty".into());
            }
            let node = state
                .store
                .delivered_to(&comment, own)
                .map_err(|e| e.to_string())?
                .ok_or("no comment with that id was sent to you")?;
            out.events.push(Event::CommentReplied {
                node,
                comment,
                reply: Reply {
                    author: by.clone(),
                    text,
                    at: now(),
                },
            });
            "Replied"
        }
        "add_comment" => {
            let node = need(args.node, "node")?;
            let text = need(args.text, "text")?;
            if text.trim().is_empty() {
                return Err("text is empty".into());
            }
            let anchor = anchor(state, &node, need(args.quote, "quote")?)?;
            let comment = CommentId::new(new_id());
            out.events.push(Event::CommentAdded {
                comment: Comment {
                    id: comment.clone(),
                    node,
                    anchor,
                    author: by.clone(),
                    text,
                    at: now(),
                    replies: Vec::new(),
                    resolved: false,
                    sent: true,
                    delivery: Delivery::Delivered,
                    to: Some(own.clone()),
                    resolved_by: None,
                },
            });
            commands::finish(inner, state, None, out).map_err(fail)?;
            return Ok(json!(format!("Commented: {comment}")));
        }
        "resolve_comment" => {
            let comment = need(args.comment, "comment")?;
            let node = state
                .store
                .comment_node(&comment)
                .map_err(|e| e.to_string())?
                .ok_or("no such comment")?;
            commands::resolve_comment(state, &mut out, node, comment, &by).map_err(fail)?;
            "Resolved"
        }
        "finish_run" => {
            let outcome = need(args.outcome, "outcome")?;
            let summary = need(args.summary, "summary")?;
            out.events
                .push(schedule::report(state, own, &outcome, &summary)?);
            "Recorded. End your turn."
        }
        // Not now: archiving stops the agent, and it has yet to say so.
        "archive_self" => {
            state.leaving.insert(own.clone());
            "You will be archived when this turn ends. End your turn."
        }
        "message_agent" => {
            let node = need(args.node, "node")?;
            if node == *own {
                return Err("that is you".into());
            }
            let text = need(args.text, "text")?;
            let from = state.replica.node(own).map_or("", |n| n.title.as_str());
            let text = format!("Message from the agent \"{from}\" ({own}):\n\n{text}");
            commands::prompt(state, &mut out, &node, text).map_err(fail)?;
            debug_assert!(out.after.iter().any(|a| matches!(a, After::Actor(..))));
            "Sent"
        }
        other => return Err(format!("unknown tool {other}")),
    };
    let created = commands::finish(inner, state, None, out).map_err(fail)?;
    Ok(match created {
        Some(id) => json!(format!("{reply}: {id}")),
        None => json!(reply),
    })
}

/// Whether the user has sent `agent` a thread on `node`. One it started itself
/// counts once the user has replied.
fn sent_a_thread(state: &State, node: &NodeId, agent: &NodeId) -> Result<bool, String> {
    let failed = |e: rusqlite::Error| e.to_string();
    for comment in state.store.comments(node).map_err(failed)? {
        let own = comment.author
            == Actor::Agent {
                node: agent.clone(),
            };
        let theirs = !own || comment.replies.iter().any(|r| r.author == Actor::User);
        if theirs
            && state
                .store
                .has_received(&comment.id, agent)
                .map_err(failed)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How much of the text around a quote on a page is kept.
const AROUND: usize = 32;

/// Where `quote` is in a note or artifact.
fn anchor(state: &State, node: &NodeId, quote: String) -> Result<Anchor, String> {
    let page = match state.replica.node(node).map(|n| &n.kind) {
        Some(NodeKind::Note) => false,
        Some(NodeKind::Artifact { mime, .. }) if mime.starts_with("text/") => mime == "text/html",
        Some(_) => return Err("comments go on notes and artifacts".into()),
        None => return Err("no such node".into()),
    };
    let missing = "the quoted text is not in it";
    let doc = state.store.note(node).map_err(|e| e.to_string())?;
    let doc = doc.ok_or(missing)?;
    if quote.trim().is_empty() {
        return Err("quote is empty".into());
    }
    if !page {
        let start = doc.markdown.find(&quote).ok_or(missing)?;
        return Ok(Anchor::Text {
            revision: doc.revision,
            start,
            end: start + quote.len(),
            quote,
        });
    }
    let text = page_text(&doc.markdown);
    let quote = quote.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = text.find(&quote).ok_or(missing)?;
    let before: Vec<char> = text[..start].chars().rev().take(AROUND).collect();
    Ok(Anchor::Page {
        revision: doc.revision,
        prefix: before.into_iter().rev().collect(),
        suffix: text[start + quote.len()..].chars().take(AROUND).collect(),
        quote,
    })
}

/// Roughly what a reader sees of a page: without tags, scripts and styles, and
/// with runs of space as one.
fn page_text(html: &str) -> String {
    const BLOCKS: [&str; 12] = [
        "p", "div", "li", "br", "tr", "td", "th", "h1", "h2", "h3", "h4", "pre",
    ];
    let mut text = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        rest = &rest[open..];
        let name: String = rest[1..]
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        if BLOCKS.contains(&name.as_str()) {
            text.push(' ');
        }
        let skipped = match name.as_str() {
            "script" | "style" if !rest.starts_with("</") => {
                let end = format!("</{name}");
                let found = rest.to_ascii_lowercase().find(&end);
                found.unwrap_or(rest.len())
            }
            _ => 0,
        };
        rest = &rest[skipped..];
        rest = rest.find('>').map_or("", |at| &rest[at + 1..]);
    }
    text.push_str(rest);
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The threads that are not resolved, as `read_node` gives them.
fn threads(state: &State, comments: &[Comment]) -> Vec<Value> {
    let name = |by: &Actor| match by {
        Actor::Agent { node } => {
            let title = state.replica.node(node).map_or("", |n| n.title.as_str());
            format!("agent \"{title}\" ({node})")
        }
        Actor::User => "user".into(),
        Actor::System => "system".into(),
    };
    let open = comments.iter().filter(|c| !c.resolved);
    open.map(|c| {
        let replies: Vec<_> = c
            .replies
            .iter()
            .map(|r| json!({"by": name(&r.author), "text": r.text}))
            .collect();
        let mut thread = json!({
            "comment": c.id,
            "quote": c.anchor.quote(),
            "by": name(&c.author),
            "text": c.text,
            "replies": replies,
            "state": c.state(),
        });
        if matches!(c.anchor, Anchor::Line { .. }) {
            thread["line"] = json!(commands::place(&c.anchor));
        }
        thread
    })
    .collect()
}

fn mime_of_path(path: &str) -> &'static str {
    let extension = Path::new(path).extension().and_then(|e| e.to_str());
    match extension.map(str::to_ascii_lowercase).as_deref() {
        Some("html" | "htm") => "text/html",
        Some("md" | "markdown") => "text/markdown",
        _ => "text/plain",
    }
}

fn mime_of_content(content: &str) -> &'static str {
    let start: String = content.trim_start().chars().take(14).collect();
    let start = start.to_ascii_lowercase();
    if start.starts_with("<!doctype html") || start.starts_with("<html") {
        "text/html"
    } else {
        "text/markdown"
    }
}

/// The text of an artifact, given inline or as a file. A file is read only from
/// where the agent works or keeps scratch files, as the server's own reach is
/// wider than what a harness may allow its agent.
fn artifact_content(
    state: &State,
    own: &NodeId,
    content: Option<String>,
    path: Option<&str>,
) -> Result<String, String> {
    let too_big = || format!("artifacts are limited to {} bytes", MAX_ARTIFACT);
    let path = match (content, path) {
        (Some(content), None) if content.len() as u64 > MAX_ARTIFACT => return Err(too_big()),
        (Some(content), None) => return Ok(content),
        (None, Some(path)) => path,
        _ => return Err("give either content or path".into()),
    };
    let info = commands::agent_info(state, own).map_err(|e| e.message)?;
    let cwd = PathBuf::from(&info.cwd);
    let failed = |e: std::io::Error| format!("{path}: {e}");
    let file = cwd
        .join(config::expand(path))
        .canonicalize()
        .map_err(failed)?;
    let allowed = [cwd, std::env::temp_dir(), PathBuf::from("/tmp")]
        .iter()
        .filter_map(|dir| dir.canonicalize().ok())
        .any(|dir| file.starts_with(dir));
    if !allowed {
        return Err("path must be under your working directory or a temp directory".into());
    }
    let meta = std::fs::metadata(&file).map_err(failed)?;
    if !meta.is_file() {
        return Err(format!("{path}: not a regular file"));
    }
    if meta.len() > MAX_ARTIFACT {
        return Err(too_big());
    }
    std::fs::read_to_string(&file).map_err(failed)
}

fn tree(state: &State, own: &NodeId) -> String {
    let mut text = String::new();
    for (depth, node) in state.replica.live() {
        let kind = match &node.kind {
            NodeKind::Note => "note".into(),
            NodeKind::Agent(a) => format!("agent, {:?}", a.status),
            NodeKind::File { path } => format!("file {path}"),
            NodeKind::Artifact { mime, .. } => format!("artifact {mime}"),
            NodeKind::Widget(_) => "widget".into(),
            NodeKind::Terminal(t) => format!("terminal in {}, {:?}", t.cwd, t.status),
        };
        let you = if node.id == *own { " (you)" } else { "" };
        let color = node.mark.color.map(MarkColor::name);
        let marks: Vec<_> = node
            .mark
            .emoji
            .as_deref()
            .into_iter()
            .chain(color)
            .chain(node.mark.done.then_some("done"))
            .chain(node.mark.snoozed.map(|_| "snoozed"))
            .collect();
        let marked = match marks.is_empty() {
            true => String::new(),
            false => format!(" marked {}", marks.join(" ")),
        };
        text.push_str(&format!(
            "{}- {} [{kind}] id={}{marked}{you}\n",
            "  ".repeat(depth),
            node.title,
            node.id
        ));
    }
    text
}

/// What `read_node` gives of a terminal.
const TERMINAL_LINES: usize = 200;

fn read_node(inner: &Inner, state: &mut State, id: &NodeId) -> Result<Value, Error> {
    let node = commands::node(state, id)?.clone();
    let detail = state.detail(id)?.ok_or_else(|| internal("gone"))?;
    let messages: Vec<String> = detail
        .items
        .iter()
        .rev()
        .filter_map(|i| match &i.body {
            ItemBody::Message { role, text } => Some(format!("{role:?}: {text}")),
            _ => None,
        })
        .take(10)
        .collect();
    let widget = match &node.kind {
        NodeKind::Widget(w) => Some(w),
        _ => None,
    };
    if let NodeKind::Terminal(info) = &node.kind {
        return Ok(json!({
            "title": node.title,
            "terminal": info,
            "output": terminal::text(inner, state, id, TERMINAL_LINES),
        }));
    }
    Ok(json!({
        "title": node.title,
        "note": detail.note,
        "recent_messages": messages.into_iter().rev().collect::<Vec<_>>(),
        "widget": widget,
        "comments": threads(state, &detail.comments),
    }))
}

/// Calls the server from the shim side.
fn ask_server(addr: &str, token: &str, tool: Option<&str>, args: &Value) -> Result<Value, String> {
    let mut stream = TcpStream::connect(addr).map_err(|e| format!("Lim is not running: {e}"))?;
    let request = json!({"token": token, "tool": tool, "arguments": args});
    writeln!(stream, "{request}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let mut reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    match reply.get("error").and_then(Value::as_str) {
        Some(e) => Err(e.to_owned()),
        None => Ok(reply["ok"].take()),
    }
}

/// Calls a tool as a model would, for the scripted agents.
pub(crate) fn use_tool(addr: &str, token: &str, tool: &str, args: &Value) -> Result<(), String> {
    ask_server(addr, token, Some(tool), args).map(drop)
}

/// `lim-server mcp`: MCP over stdio, one JSON-RPC message a line.
pub fn run_shim(input: impl BufRead, mut output: impl Write) -> Result<(), String> {
    let var = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let (addr, token) = (var("LIM_MCP_ADDR")?, var("LIM_MCP_TOKEN")?);
    for line in input.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // Notifications get no reply.
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
            continue;
        };
        let params = &message["params"];
        let result = match message["method"].as_str() {
            Some("initialize") => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "lim", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })),
            Some("ping") => Ok(json!({})),
            Some("tools/list") => {
                ask_server(&addr, &token, None, &Value::Null).map(|t| json!({"tools": t}))
            }
            Some("tools/call") => {
                let name = params["name"].as_str().unwrap_or_default();
                let (text, is_error) =
                    match ask_server(&addr, &token, Some(name), &params["arguments"]) {
                        Ok(Value::String(s)) => (s, false),
                        Ok(v) => (v.to_string(), false),
                        Err(e) => (e, true),
                    };
                Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
            }
            _ => Err("method not found".to_owned()),
        };
        let reply = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": e}}),
        };
        writeln!(output, "{reply}").map_err(|e| e.to_string())?;
        output.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}
