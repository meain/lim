//! The commands that look after what is already there: rows of the tree,
//! agents, schedules, comments, reviews and defaults.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use lim_proto::*;
use serde_json::json;

use crate::args::Args;
use crate::link::Link;
use crate::{IN_AGENT, created, done, out, print, text_of};

/// Writing a review takes a session of its own.
const REVIEW_TIMEOUT: Duration = Duration::from_secs(600);

/// A name no other call has made.
fn fresh() -> String {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let nanos = since.map_or(0, |d| d.as_nanos());
    format!("cli-{}-{nanos}", std::process::id())
}

fn for_the_user() -> Result<(), String> {
    match std::env::var_os(IN_AGENT) {
        Some(_) => Err("an agent may not decide a review for the user".into()),
        None => Ok(()),
    }
}

/// Comments made here are the user's.
fn as_the_user() -> Result<(), String> {
    match std::env::var_os(IN_AGENT) {
        Some(_) => Err("an agent may not comment as the user; use the lim tools".into()),
        None => Ok(()),
    }
}

fn confirmed(args: &Args) -> Result<(), String> {
    match args.yes {
        true => Ok(()),
        false => Err("this cannot be undone; add --yes".into()),
    }
}

/// `text` with the images of `--image` uploaded and linked.
pub fn with_images(args: &Args, link: &mut Link, text: String) -> Result<String, String> {
    let mut lines = Vec::new();
    for (n, path) in args.images.iter().enumerate() {
        let extension = Path::new(path).extension().and_then(|e| e.to_str());
        let name = format!("{}-{n}.{}", fresh(), extension.unwrap_or("").to_lowercase());
        if attachment_mime(&name).is_none() {
            return Err(format!(
                "{path}: only png, jpg, gif and webp can be attached"
            ));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        if bytes.len() > MAX_ATTACHMENT {
            return Err(format!("{path}: too large to attach"));
        }
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        lines.push(attachment_link(&name));
        link.run(Command::Attach { name, data })?;
    }
    Ok(match lines.is_empty() {
        true => text,
        false => format!("{text}\n\n{}", lines.join("\n")),
    })
}

/// Sends one command about a node.
fn about(args: &Args, name: &str, command: impl FnOnce(NodeId) -> Command) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    link.run(command(node.clone()))?;
    done(args, &node);
    Ok(0)
}

pub fn archive(args: &Args, name: &str, archived: bool) -> Result<u8, String> {
    about(args, name, |node| Command::SetArchived { node, archived })
}

pub fn pin(args: &Args, name: &str, pinned: bool) -> Result<u8, String> {
    about(args, name, |node| Command::SetPinned { node, pinned })
}

pub fn rename(args: &Args, name: &str, title: &str) -> Result<u8, String> {
    let title = text_of(title)?;
    about(args, name, |node| Command::RenameNode { node, title })
}

pub fn move_node(args: &Args, name: &str, parent: Option<&str>) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    let parent = parent.map(|p| link.node(p)).transpose()?;
    link.run(Command::MoveNode {
        node: node.clone(),
        parent,
        index: None,
    })?;
    done(args, &node);
    Ok(0)
}

pub fn delete(args: &Args, name: &str) -> Result<u8, String> {
    confirmed(args)?;
    about(args, name, |node| Command::RemoveNode { node })
}

/// Changes part of a row's mark, keeping the rest.
fn marked(args: &Args, name: &str, change: impl FnOnce(&mut Mark)) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    let found = link.replica().node(&node);
    let mut mark = found.map(|n| n.mark.clone()).unwrap_or_default();
    change(&mut mark);
    link.run(Command::SetMark {
        node: node.clone(),
        mark,
    })?;
    done(args, &node);
    Ok(0)
}

pub fn set_done(args: &Args, name: &str, is: bool) -> Result<u8, String> {
    marked(args, name, |mark| mark.done = is)
}

/// Takes a row out of the tree for `hours`, or until woken.
pub fn snooze(args: &Args, name: &str, hours: Option<&str>) -> Result<u8, String> {
    let until = hours
        .map(|h| {
            let hours: f64 = h.parse().map_err(|_| format!("{h} is not hours"))?;
            let now = std::time::UNIX_EPOCH.elapsed().map_err(|e| e.to_string())?;
            let ms = now.as_millis() as i64 + (hours * 3_600_000.) as i64;
            Ok::<_, String>(Timestamp(ms))
        })
        .transpose()?;
    marked(args, name, |mark| mark.snoozed = Some(Snooze { until }))
}

pub fn wake(args: &Args, name: &str) -> Result<u8, String> {
    marked(args, name, |mark| mark.snoozed = None)
}

pub fn mark(args: &Args, name: &str) -> Result<u8, String> {
    let color = match args.color.as_deref() {
        None => None,
        Some("none") => Some(None),
        Some(given) => Some(Some(
            MarkColor::ALL
                .into_iter()
                .find(|c| c.name() == given)
                .ok_or_else(|| format!("there is no colour {given}"))?,
        )),
    };
    if color.is_none() && args.emoji.is_none() {
        return Err("give --color or --emoji".into());
    }
    marked(args, name, |mark| {
        if let Some(color) = color {
            mark.color = color;
        }
        if let Some(emoji) = &args.emoji {
            mark.emoji = Some(emoji.clone()).filter(|e| !e.is_empty());
        }
    })
}

/// Replaces a note's text.
pub fn edit(args: &Args, name: &str, text: &str) -> Result<u8, String> {
    let markdown = text_of(text)?;
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    link.load(&node)?;
    let note = link.replica().note(&node);
    let base_revision = note
        .ok_or_else(|| format!("{name} is not a note"))?
        .revision;
    link.run(Command::EditNote {
        node: node.clone(),
        base_revision,
        markdown,
    })?;
    done(args, &node);
    Ok(0)
}

/// Adds a row that is not a note or an agent.
fn add(args: &Args, new: NewNode) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let under = args.under.as_deref();
    let parent = under.map(|name| link.node(name)).transpose()?;
    let node = link.create(parent, new)?;
    created(args, &node);
    Ok(0)
}

pub fn terminal(args: &Args, command: Option<&str>) -> Result<u8, String> {
    let cwd = match &args.cwd {
        Some(cwd) => folder(cwd)?,
        None => String::new(),
    };
    let command = command.map(str::to_owned);
    add(args, NewNode::Terminal { cwd, command })
}

pub fn file(args: &Args, path: &str) -> Result<u8, String> {
    let path = folder(Path::new(path))?;
    add(args, NewNode::File { path })
}

fn folder(path: &Path) -> Result<String, String> {
    let full = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(full.to_string_lossy().into_owned())
}

pub fn restart(args: &Args, name: &str) -> Result<u8, String> {
    about(args, name, |node| Command::RestartTerminal { node })
}

pub fn resume(args: &Args, name: &str) -> Result<u8, String> {
    about(args, name, |node| Command::Resume { node })
}

pub fn model(args: &Args, name: &str, model: &str) -> Result<u8, String> {
    let model = model.to_owned();
    about(args, name, |node| Command::SetModel { node, model })
}

pub fn mode(args: &Args, name: &str, mode: &str) -> Result<u8, String> {
    let mode = mode.to_owned();
    about(args, name, |node| Command::SetMode { node, mode })
}

pub fn seen(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.agent(name)?;
    let info = link.replica().node(&node).and_then(Node::agent);
    let turns = info.map_or(0, |a| a.turns_ended);
    link.run(Command::MarkSeen {
        node: node.clone(),
        turns,
    })?;
    done(args, &node);
    Ok(0)
}

pub fn jobs(args: &Args, name: &str) -> Result<u8, String> {
    let link = Link::open(args)?;
    let node = link.agent(name)?;
    let jobs = link.replica().jobs(&node);
    if args.json {
        out(json!(jobs));
    } else {
        for job in jobs {
            out(print::job(job));
        }
    }
    Ok(0)
}

pub fn stop_job(args: &Args, name: &str, given: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.agent(name)?;
    let jobs = link.replica().jobs(&node).iter();
    let found: Vec<_> = jobs
        .filter(|j| j.id.as_str().starts_with(given) || j.title == given)
        .collect();
    let [job] = found.as_slice() else {
        return Err(format!("{given} is not one job; see `jobs`"));
    };
    let job = job.id.clone();
    link.run(Command::StopJob {
        node: node.clone(),
        job,
    })?;
    done(args, &node);
    Ok(0)
}

pub fn comments(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    link.load(&node)?;
    let content = link.replica().content(&node);
    let comments = content.map_or(&[][..], |c| c.comments());
    if args.json {
        out(json!(comments));
    } else {
        for comment in comments {
            out(print::comment(comment));
        }
    }
    Ok(0)
}

/// Comments on a quote from a note, or on a line of an agent's change.
pub fn comment(args: &Args, name: &str, text: &str) -> Result<u8, String> {
    as_the_user()?;
    let text = text_of(text)?;
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    let to = args.to.as_deref().map(|a| link.agent(a)).transpose()?;
    link.load(&node)?;
    let anchor = match (&args.quote, &args.path, args.line) {
        (Some(quote), None, None) => {
            let note = link.replica().note(&node);
            let note = note.ok_or_else(|| format!("{name} is not a note"))?;
            let start = note.markdown.find(quote.as_str());
            let start = start.ok_or("the note does not have that text")?;
            Anchor::Text {
                revision: note.revision,
                start,
                end: start + quote.len(),
                quote: quote.clone(),
            }
        }
        (None, Some(path), Some(line)) => {
            let content = link.replica().content(&node);
            let changes = content.and_then(|c| c.changes());
            let quote = changes.and_then(|c| new_line(c, path, line));
            Anchor::Line {
                path: path.clone(),
                line,
                quote: quote.ok_or("that line is not in the change")?,
                side: Some(DiffSide::New),
                end: None,
            }
        }
        _ => return Err("give --quote, or --path with --line".into()),
    };
    link.run(Command::AddComment {
        node: node.clone(),
        anchor,
        text,
        to,
    })?;
    done(args, &node);
    Ok(0)
}

/// Line `wanted` of the new side of a changed file.
fn new_line(changes: &Changes, path: &str, wanted: u32) -> Option<String> {
    let file = changes.files.iter().find(|f| f.path == path)?;
    for hunk in &file.hunks {
        let mut at = hunk.new_start;
        for line in &hunk.lines {
            if line.kind == LineKind::Remove {
                continue;
            }
            if at == wanted {
                return Some(line.text.clone());
            }
            at += 1;
        }
    }
    None
}

/// A comment by its id or the start of it.
fn find_comment(link: &Link, node: &NodeId, given: &str) -> Result<CommentId, String> {
    let content = link.replica().content(node);
    let all = content.map_or(&[][..], |c| c.comments()).iter();
    let found: Vec<_> = all
        .filter(|c| !given.is_empty() && c.id.as_str().starts_with(given))
        .collect();
    match found.as_slice() {
        [comment] => Ok(comment.id.clone()),
        _ => Err(format!("{given} is not one comment; see `comments`")),
    }
}

pub fn reply(args: &Args, name: &str, comment: &str, text: &str) -> Result<u8, String> {
    as_the_user()?;
    let text = text_of(text)?;
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    let to = args.to.as_deref().map(|a| link.agent(a)).transpose()?;
    link.load(&node)?;
    let comment = find_comment(&link, &node, comment)?;
    link.run(Command::ReplyComment {
        node: node.clone(),
        comment,
        text,
        to,
    })?;
    done(args, &node);
    Ok(0)
}

pub fn resolve(args: &Args, name: &str, comment: &str) -> Result<u8, String> {
    as_the_user()?;
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    link.load(&node)?;
    let comment = find_comment(&link, &node, comment)?;
    link.run(Command::ResolveComment {
        node: node.clone(),
        comment,
    })?;
    done(args, &node);
    Ok(0)
}

pub fn reopen(args: &Args, name: &str, comment: &str) -> Result<u8, String> {
    as_the_user()?;
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    link.load(&node)?;
    let comment = find_comment(&link, &node, comment)?;
    link.run(Command::ReopenComment {
        node: node.clone(),
        comment,
    })?;
    done(args, &node);
    Ok(0)
}

/// Sends threads of a node in one prompt: those given, else every draft.
pub fn send_comments(args: &Args, name: &str, given: &[&str]) -> Result<u8, String> {
    as_the_user()?;
    let mut link = Link::open(args)?;
    let node = link.node(name)?;
    let to = args.to.as_deref().map(|a| link.agent(a)).transpose()?;
    link.load(&node)?;
    let comments = if given.is_empty() {
        let content = link.replica().content(&node);
        let all = content.map_or(&[][..], |c| c.comments()).iter();
        let drafts = all.filter(|c| c.state() == ThreadState::Draft);
        drafts.map(|c| c.id.clone()).collect()
    } else {
        let found = given.iter().map(|id| find_comment(&link, &node, id));
        found.collect::<Result<Vec<_>, _>>()?
    };
    if comments.is_empty() {
        return Err("there are no drafts to send".into());
    }
    let to = to
        .or_else(|| link.replica().default_recipient(&node))
        .ok_or("there is no agent to send them to; give --to")?;
    link.run(Command::SendComments {
        node: node.clone(),
        comments,
        to,
    })?;
    done(args, &node);
    Ok(0)
}

/// Has the review written, if it is not, and prints it.
pub fn review(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let node = link.agent(name)?;
    link.load(&node)?;
    link.run(Command::OpenReview { node: node.clone() })?;
    let progress = link.wait_for(REVIEW_TIMEOUT, "the review", |replica| {
        let progress = &replica.review(&node)?.progress;
        (*progress != ReviewProgress::Generating).then(|| progress.clone())
    })?;
    match progress {
        ReviewProgress::Ready { doc } if args.json => out(json!(doc)),
        ReviewProgress::Ready { doc } => out(print::review(&doc)),
        ReviewProgress::Failed { error } => return Err(error),
        ReviewProgress::Generating => unreachable!("waited past it"),
    }
    Ok(0)
}

pub fn decide(args: &Args, name: &str, note: Option<&str>) -> Result<u8, String> {
    for_the_user()?;
    let verdict = match note {
        Some(_) => Verdict::SentBack,
        None => Verdict::Accepted,
    };
    let note = note.map(text_of).transpose()?;
    let mut link = Link::open(args)?;
    let node = link.agent(name)?;
    link.load(&node)?;
    let content = link.replica().content(&node);
    let end = content.and_then(|c| c.changes()).map(|c| c.end.clone());
    link.run(Command::DecideReview {
        node: node.clone(),
        verdict,
        note,
        end,
        comments: None,
    })?;
    done(args, &node);
    Ok(0)
}

pub fn schedules(args: &Args) -> Result<u8, String> {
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

/// Puts what the options say into `wanted`.
fn apply(args: &Args, wanted: &mut Schedule) -> Result<(), String> {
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
        wanted.agent.cwd = folder(cwd)?;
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
    Ok(())
}

/// Saves a schedule, if asked to, and prints it as the server has it.
fn save(args: &Args, link: &mut Link, wanted: Schedule, changed: bool) -> Result<u8, String> {
    let (id, catch_up) = (wanted.id.clone(), wanted.catch_up);
    if changed {
        link.run(Command::SaveSchedule { schedule: wanted })?;
    }
    let now = link.schedule(id.as_str())?;
    // A server from before the setting takes the rest and drops it.
    if now.catch_up != catch_up {
        return Err("the running server cannot skip missed runs; restart it".into());
    }
    if args.json {
        out(json!(now));
    } else {
        out(print::schedule(&now));
    }
    Ok(0)
}

/// Shows a schedule, after changing what the options say to.
pub fn schedule(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let mut wanted = link.schedule(name)?;
    let before = wanted.clone();
    apply(args, &mut wanted)?;
    let changed = wanted != before;
    save(args, &mut link, wanted, changed)
}

pub fn schedule_add(args: &Args, title: &str) -> Result<u8, String> {
    if args.cron.is_none() || args.prompt.is_none() {
        return Err("a schedule needs --cron and --prompt".into());
    }
    let mut link = Link::open(args)?;
    let under = args.under.as_deref();
    let parent = under.map(|name| link.node(name)).transpose()?;
    let mut wanted = Schedule {
        id: ScheduleId::new(fresh()),
        parent,
        title: text_of(title)?,
        cron: String::new(),
        agent: StartAgent {
            harness: String::new(),
            cwd: folder(Path::new("."))?,
            prompt: None,
            model: None,
            mode: None,
            effort: None,
        },
        enabled: true,
        catch_up: true,
        last_run: None,
        next_run: None,
        runs: Vec::new(),
    };
    apply(args, &mut wanted)?;
    save(args, &mut link, wanted, true)
}

pub fn schedule_delete(args: &Args, name: &str) -> Result<u8, String> {
    confirmed(args)?;
    let mut link = Link::open(args)?;
    let schedule = link.schedule(name)?.id;
    link.run(Command::RemoveSchedule { schedule })?;
    Ok(0)
}

pub fn schedule_run(args: &Args, name: &str) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let schedule = link.schedule(name)?.id;
    if let Some(node) = link.run(Command::RunSchedule { schedule })? {
        created(args, &node);
    }
    Ok(0)
}

/// Shows what new agents get, after changing what the options say to. With
/// `agent`, the model, mode and effort are that harness's.
pub fn defaults(args: &Args, agent: Option<&str>) -> Result<u8, String> {
    let mut link = Link::open(args)?;
    let now = link.replica().start_options().defaults.clone();
    let mut wanted = now.clone();
    if let Some(harness) = &args.harness {
        wanted.harness = Some(harness.clone()).filter(|h| !h.is_empty());
    }
    if let Some(cwd) = &args.cwd {
        wanted.cwd = Some(folder(cwd)?);
    }
    let settings = [&args.model, &args.mode, &args.effort];
    if settings.iter().any(|s| s.is_some()) {
        let agent = agent.ok_or("say which harness they are for: defaults HARNESS ...")?;
        let entry = wanted.agents.entry(agent.to_owned()).or_default();
        let fields = [&mut entry.model, &mut entry.mode, &mut entry.effort];
        for (field, given) in fields.into_iter().zip(settings) {
            if let Some(given) = given {
                *field = Some(given.clone()).filter(|g| !g.is_empty());
            }
        }
    }
    if wanted != now {
        link.run(Command::SetDefaults {
            defaults: wanted.clone(),
        })?;
    }
    out(json!(wanted));
    Ok(0)
}
