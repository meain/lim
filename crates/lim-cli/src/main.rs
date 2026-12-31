//! Lim from the command line: another client of the server, like the apps.

mod args;
mod link;
mod manage;
mod print;

use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use lim_proto::*;
use serde_json::json;

use args::{Args, USAGE};
use link::{Link, Outcome};

/// The agent is waiting for an answer.
const WAITING: u8 = 2;

/// Set by the server for itself, so that the agents it starts inherit it.
const IN_AGENT: &str = "LIM_AGENT";

fn main() -> ExitCode {
    // Asked before parsing, so that a mistake in the arguments is JSON too.
    let json = std::env::args()
        .take_while(|a| a != "--")
        .any(|a| a == "--json");
    match args::parse(std::env::args().skip(1)).and_then(run) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            if json {
                eprintln!("{}", json!({"error": e}));
            } else {
                eprintln!("lim-cli: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> Result<u8, String> {
    let words: Vec<&str> = args.words.iter().map(String::as_str).collect();
    let Some((&command, rest)) = words.split_first() else {
        out(USAGE);
        return Ok(0);
    };
    match (command, rest) {
        ("help", _) => out(USAGE),
        ("version", [version]) => out(version),
        ("tree", [] | [_]) => return tree(&args, rest.first().copied()),
        ("show", [name]) => return show(&args, name),
        ("start", [prompt]) => return start(&args, prompt),
        ("send", [name, text]) => return send(&args, name, text),
        ("wait", [name]) => return wait(&args, name),
        ("stop", [name]) => return stop(&args, name),
        ("note", [text]) => return note(&args, text),
        ("inbox", []) => return inbox(&args),
        ("answer", [ask]) => return answer(&args, ask, None),
        ("answer", [ask, option]) => return answer(&args, ask, Some(option)),
        ("stop", [name, job]) => return manage::stop_job(&args, name, job),
        ("archive", [name]) => return manage::archive(&args, name, true),
        ("restore", [name]) => return manage::archive(&args, name, false),
        ("done", [name]) => return manage::set_done(&args, name, true),
        ("undone", [name]) => return manage::set_done(&args, name, false),
        ("snooze", [name]) => return manage::snooze(&args, name, None),
        ("snooze", [name, hours]) => return manage::snooze(&args, name, Some(hours)),
        ("wake", [name]) => return manage::wake(&args, name),
        ("pin", [name]) => return manage::pin(&args, name, true),
        ("unpin", [name]) => return manage::pin(&args, name, false),
        ("mark", [name]) => return manage::mark(&args, name),
        ("rename", [name, title]) => return manage::rename(&args, name, title),
        ("move", [name]) => return manage::move_node(&args, name, None),
        ("move", [name, parent]) => return manage::move_node(&args, name, Some(parent)),
        ("delete", [name]) => return manage::delete(&args, name),
        ("edit", [name, text]) => return manage::edit(&args, name, text),
        ("terminal", []) => return manage::terminal(&args, None),
        ("terminal", [run]) => return manage::terminal(&args, Some(run)),
        ("file", [path]) => return manage::file(&args, path),
        ("restart", [name]) => return manage::restart(&args, name),
        ("resume", [name]) => return manage::resume(&args, name),
        ("model", [name, id]) => return manage::model(&args, name, id),
        ("mode", [name, id]) => return manage::mode(&args, name, id),
        ("seen", [name]) => return manage::seen(&args, name),
        ("jobs", [name]) => return manage::jobs(&args, name),
        ("comments", [name]) => return manage::comments(&args, name),
        ("comment", [name, text]) => return manage::comment(&args, name, text),
        ("reply", [name, id, text]) => return manage::reply(&args, name, id, text),
        ("resolve", [name, id]) => return manage::resolve(&args, name, id),
        ("reopen", [name, id]) => return manage::reopen(&args, name, id),
        ("send-comments", [name, ids @ ..]) => return manage::send_comments(&args, name, ids),
        ("review", [name]) => return manage::review(&args, name),
        ("accept", [name]) => return manage::decide(&args, name, None),
        ("send-back", [name, note]) => return manage::decide(&args, name, Some(note)),
        ("schedules", []) => return manage::schedules(&args),
        ("schedule", [name]) => return manage::schedule(&args, name),
        ("schedule-add", [title]) => return manage::schedule_add(&args, title),
        ("schedule-delete", [name]) => return manage::schedule_delete(&args, name),
        ("schedule-run", [name]) => return manage::schedule_run(&args, name),
        ("defaults", []) => return manage::defaults(&args, None),
        ("defaults", [agent]) => return manage::defaults(&args, Some(agent)),
        _ => return Err(format!("wrong arguments for {command}\n\n{USAGE}")),
    }
    Ok(0)
}

/// Prints a line. A reader that went away, such as `head`, is not an error.
fn out(line: impl std::fmt::Display) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

/// The argument itself, or standard input for `-`.
fn text_of(arg: &str) -> Result<String, String> {
    let text = if arg == "-" {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("cannot read stdin: {e}"))?;
        text
    } else {
        arg.to_owned()
    };
    if text.trim().is_empty() {
        return Err("the text is empty".into());
    }
    Ok(text)
}

fn tree(args: &Args, root: Option<&str>) -> Result<u8, String> {
    let link = Link::open(args)?;
    let root = root.map(|name| link.node(name)).transpose()?;
    out(print::tree(
        link.replica(),
        root.as_ref(),
        args.archived,
        args.json,
    ));
    Ok(0)
}

fn show(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    link.load(&node)?;
    out(print::node(link.replica(), &node, args.json));
    Ok(0)
}

fn start(args: &Args, prompt: &str) -> Result<u8, String> {
    let prompt = text_of(prompt)?;
    let cwd = match &args.cwd {
        Some(cwd) => cwd.clone(),
        None => PathBuf::from("."),
    };
    let cwd = cwd
        .canonicalize()
        .map_err(|e| format!("{}: {e}", cwd.display()))?;
    let mut link = Link::open(args)?;
    let parent = args
        .under
        .as_deref()
        .map(|name| link.node(name))
        .transpose()?;
    let prompt = manage::with_images(args, &mut link, prompt)?;
    let node = link.create(
        parent,
        NewNode::Agent(StartAgent {
            harness: args.harness.clone().unwrap_or_default(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: Some(prompt),
            model: args.model.clone(),
            mode: args.mode.clone(),
            effort: args.effort.clone(),
        }),
    )?;
    if !args.wait {
        created(args, &node);
        return Ok(0);
    }
    // On stderr, so that stdout holds only what the agent says.
    eprintln!("{node}");
    link.load(&node)?;
    let turn = link.last_prompt(&node);
    finish(args, &mut link, &node, turn)
}

fn created(args: &Args, node: &NodeId) {
    if args.json {
        out(json!({"id": node}));
    } else {
        out(node);
    }
}

/// For a command that prints nothing to a person.
fn done(args: &Args, node: &NodeId) {
    if args.json {
        out(json!({"id": node}));
    }
}

fn send(args: &Args, name: &str, text: &str) -> Result<u8, String> {
    let text = text_of(text)?;
    let mut link = Link::open(args)?;
    let node = link.agent(name)?;
    // Before sending, so that the prompt is seen arriving.
    link.load(&node)?;
    let text = manage::with_images(args, &mut link, text)?;
    link.run(Command::Prompt {
        node: node.clone(),
        text: text.clone(),
    })?;
    if !args.wait {
        done(args, &node);
        return Ok(0);
    }
    let turn = link.prompt_turn(&node, &text);
    finish(args, &mut link, &node, turn)
}

fn wait(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.agent(name)?;
    link.load(&node)?;
    let turn = link.last_prompt(&node);
    finish(args, &mut link, &node, turn)
}

/// Waits for a turn and prints how it went.
fn finish(args: &Args, link: &mut Link, node: &NodeId, turn: Option<TurnId>) -> Result<u8, String> {
    match link.follow(node, turn.as_ref())? {
        Outcome::Done => {
            let said = print::said(link.replica(), node, turn.as_ref());
            if args.json {
                out(json!({"id": node, "state": "done", "message": said}));
            } else if let Some(said) = said {
                out(said);
            }
            Ok(0)
        }
        Outcome::Waiting(ask) => {
            if args.json {
                out(json!({"id": node, "state": "waiting", "ask": ask}));
            } else {
                out(print::ask(link.replica(), &ask));
            }
            Ok(WAITING)
        }
    }
}

fn stop(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.agent(name)?;
    link.run(Command::Interrupt { node: node.clone() })?;
    done(args, &node);
    Ok(0)
}

fn note(args: &Args, text: &str) -> Result<u8, String> {
    let text = text_of(text)?;
    let mut link = Link::open(args)?;
    let node = match args.under.as_deref() {
        Some(name) => {
            let parent = link.node(name)?;
            Some(link.create(Some(parent), NewNode::Note { markdown: text })?)
        }
        None => link.run(Command::QuickNote { text })?,
    };
    if let Some(node) = node {
        created(args, &node);
    }
    Ok(0)
}

fn inbox(args: &Args) -> Result<u8, String> {
    let link = Link::open(args)?;
    let replica = link.replica();
    if args.json {
        out(json!(replica.asks()));
    } else {
        for ask in replica.asks() {
            out(print::ask(replica, ask));
        }
    }
    Ok(0)
}

fn answer(args: &Args, name: &str, option: Option<&str>) -> Result<u8, String> {
    if std::env::var_os(IN_AGENT).is_some() {
        return Err("an agent may not answer for the user".into());
    }
    let ways = [option.is_some(), args.text.is_some(), args.cancel];
    if ways.iter().filter(|w| **w).count() != 1 {
        return Err("give one of an option, --text or --cancel".into());
    }
    let mut link = Link::open(args)?;
    let ask = link.ask(name)?;
    let answer = if args.cancel {
        Answer::Cancelled
    } else if let Some(text) = &args.text {
        Answer::Text {
            text: text_of(text)?,
        }
    } else {
        Answer::Option {
            id: link::option(&ask, option.unwrap_or_default())?,
        }
    };
    link.run(Command::Answer {
        ask: ask.id,
        answer,
    })?;
    done(args, &ask.agent);
    Ok(0)
}
