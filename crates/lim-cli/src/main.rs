//! Lim from the command line: another client of the server, like the apps.

mod args;
mod link;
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
        ("archive", [name]) => return set_archived(&args, name, true),
        ("restore", [name]) => return set_archived(&args, name, false),
        ("schedules", []) => return schedules(&args),
        ("schedule", [name]) => return schedule(&args, name),
        ("answer", [ask]) => return answer(&args, ask, None),
        ("answer", [ask, option]) => return answer(&args, ask, Some(option)),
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
    let node = link.create(
        parent,
        NewNode::Agent(StartAgent {
            harness: args.harness.clone().unwrap_or_default(),
            cwd: cwd.to_string_lossy().into_owned(),
            prompt: Some(prompt),
            model: args.model.clone(),
            mode: args.mode.clone(),
            effort: None,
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

fn set_archived(args: &Args, name: &str, archived: bool) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    link.run(Command::SetArchived {
        node: node.clone(),
        archived,
    })?;
    done(args, &node);
    Ok(0)
}

fn schedules(args: &Args) -> Result<u8, String> {
    let link = Link::open(args)?;
    let all = link.replica().schedules();
    if args.json {
        out(json!(all));
    } else {
        for schedule in all {
            out(print::schedule_line(schedule));
        }
    }
    Ok(0)
}

/// Shows a schedule, after changing what the options say to.
fn schedule(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let mut wanted = link.schedule(name)?;
    let before = wanted.clone();
    if let Some(title) = &args.title {
        wanted.title = text_of(title)?;
    }
    if let Some(cron) = &args.cron {
        wanted.cron.clone_from(cron);
    }
    if let Some(prompt) = &args.prompt {
        wanted.agent.prompt = Some(text_of(prompt)?);
    }
    if let Some(harness) = &args.harness {
        wanted.agent.harness.clone_from(harness);
    }
    if let Some(cwd) = &args.cwd {
        let cwd = cwd
            .canonicalize()
            .map_err(|e| format!("{}: {e}", cwd.display()))?;
        wanted.agent.cwd = cwd.to_string_lossy().into_owned();
    }
    let chosen = |given: &str| Some(given.to_owned()).filter(|g| !g.is_empty());
    if let Some(model) = &args.model {
        wanted.agent.model = chosen(model);
    }
    if let Some(mode) = &args.mode {
        wanted.agent.mode = chosen(mode);
    }
    if let Some(effort) = &args.effort {
        wanted.agent.effort = chosen(effort);
    }
    wanted.enabled = args.enabled.unwrap_or(wanted.enabled);
    wanted.catch_up = args.catch_up.unwrap_or(wanted.catch_up);
    if wanted != before {
        link.run(Command::SaveSchedule {
            schedule: wanted.clone(),
        })?;
    }
    let now = link.schedule(wanted.id.as_str())?;
    // A server from before the setting takes the rest and drops it.
    if args.catch_up.is_some_and(|c| c != now.catch_up) {
        return Err("the running server cannot skip missed runs; restart it".into());
    }
    if args.json {
        out(json!(now));
    } else {
        out(print::schedule(&now));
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
