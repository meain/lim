use std::path::PathBuf;

pub const USAGE: &str = "usage: lim-cli COMMAND [options]

  tree [NODE]               the tree, or the part under NODE
  show NODE                 a note's text or an agent's transcript
  start PROMPT              start an agent and print its id
  send AGENT TEXT           prompt an agent
  wait AGENT                wait until its turn ends or it needs you
  stop AGENT                interrupt its turn
  note TEXT                 add a note
  inbox                     what is waiting for you
  answer ASK [OPTION]       answer a permission or a question
  archive NODE              hide it and all under it, stopping its agents
  restore NODE              bring an archived node back
  schedules                 the schedules
  schedule SCHEDULE         one schedule; with the options below, change it

NODE, AGENT, SCHEDULE: an id, the start of one, or a title. ASK: an id from `inbox`, or
the agent asking. OPTION: its number, id or label. PROMPT or TEXT `-` reads
standard input.

  --json               print JSON, errors too
  --wait               start, send: wait and print the reply
  --under NODE         start, note: put it under this node
  --cwd DIR            start: working directory, default the current one
  --harness ID         start: default the server's
  --model ID           start
  --mode ID            start
  --archived           tree: show archived nodes too
  --text TEXT          answer: a typed reply
  --cancel             answer: dismiss it
  --title TEXT         schedule
  --cron \"M H D M W\"   schedule: when it runs, in the server's time zone
  --prompt TEXT        schedule: what its agent is told
  --cwd DIR, --harness ID, --model ID, --mode ID, --effort ID
                       schedule: \"\" leaves the model, mode or effort to the agent
  --on, --off          schedule
  --catch-up           schedule: run once for runs missed while the server was off
  --skip-missed        schedule: do not
  --data-dir DIR       default $XDG_DATA_HOME/lim
  --port PORT          default 7340
  --server-bin PATH    default lim-server beside this program, else in PATH
  --version
  --                   what follows is not an option

Exit status: 0 done, 1 failed, 2 the agent is waiting for an answer.";

#[derive(Default)]
pub struct Args {
    /// The command and what it is given.
    pub words: Vec<String>,
    pub json: bool,
    pub wait: bool,
    pub archived: bool,
    pub cancel: bool,
    pub under: Option<String>,
    pub cwd: Option<PathBuf>,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub text: Option<String>,
    pub title: Option<String>,
    pub cron: Option<String>,
    pub prompt: Option<String>,
    pub effort: Option<String>,
    pub enabled: Option<bool>,
    pub catch_up: Option<bool>,
    pub data_dir: Option<PathBuf>,
    pub port: Option<u16>,
    pub server_bin: Option<PathBuf>,
}

pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--json" => parsed.json = true,
            "--wait" => parsed.wait = true,
            "--archived" => parsed.archived = true,
            "--cancel" => parsed.cancel = true,
            "--under" => parsed.under = Some(value()?),
            "--cwd" => parsed.cwd = Some(value()?.into()),
            "--harness" => parsed.harness = Some(value()?),
            "--model" => parsed.model = Some(value()?),
            "--mode" => parsed.mode = Some(value()?),
            "--text" => parsed.text = Some(value()?),
            "--title" => parsed.title = Some(value()?),
            "--cron" => parsed.cron = Some(value()?),
            "--prompt" => parsed.prompt = Some(value()?),
            "--effort" => parsed.effort = Some(value()?),
            "--on" => parsed.enabled = Some(true),
            "--off" => parsed.enabled = Some(false),
            "--catch-up" => parsed.catch_up = Some(true),
            "--skip-missed" => parsed.catch_up = Some(false),
            "--data-dir" => parsed.data_dir = Some(value()?.into()),
            "--port" => {
                parsed.port = Some(value()?.parse().map_err(|e| format!("--port: {e}"))?);
            }
            "--server-bin" => parsed.server_bin = Some(value()?.into()),
            "-h" | "--help" => return Ok(help()),
            "--version" => {
                // The build stamp of a bundle, which the app and server share.
                let version = option_env!("LIM_BUILD").unwrap_or(env!("CARGO_PKG_VERSION"));
                return Ok(Args {
                    words: vec!["version".into(), version.into()],
                    ..Args::default()
                });
            }
            "--" => parsed.words.extend(args.by_ref()),
            "-" => parsed.words.push(arg),
            _ if arg.starts_with('-') => {
                return Err(format!("unknown option {arg}\n\n{USAGE}"));
            }
            _ => parsed.words.push(arg),
        }
    }
    Ok(parsed)
}

fn help() -> Args {
    Args {
        words: vec!["help".into()],
        ..Args::default()
    }
}
