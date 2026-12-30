//! How to run each harness and what to tell it. Everything that differs between
//! them is data here.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lim_proto::Capabilities;
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    ToAgent,
    FromAgent,
}

/// Sees every raw ACP line, for a debug log. Must not block.
pub type FrameTap = Arc<dyn Fn(Direction, &str) + Send + Sync>;

#[derive(Clone)]
pub struct AcpConfig {
    pub id: String,
    pub label: String,
    /// A path, or a name looked up on `PATH`.
    pub command: PathBuf,
    pub args: Vec<String>,
    /// Added to the server's environment.
    pub env: Vec<(String, String)>,
    /// `clientCapabilities._meta` of `initialize`.
    pub client_meta: Map<String, Value>,
    /// `_meta` of `session/new`, `session/resume` and `session/load`.
    pub session_meta: Map<String, Value>,
    /// Ask for each subagent as a session of its own.
    pub subagents: bool,
    /// Offer form elicitation, which is how an agent asks questions.
    pub questions: bool,
    /// Said when the agent reports that it is not logged in.
    pub login_hint: String,
    /// Said when the command cannot be found.
    pub install_hint: String,
    /// Not being logged in ends the session. Off where each model has its own
    /// login, so that another one can be picked.
    pub login_is_fatal: bool,
    /// Ask for the session's title with `session/list` after each turn, for an
    /// agent that does not send it as an update.
    pub title_from_list: bool,
    pub tap: Option<FrameTap>,
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

impl AcpConfig {
    /// `LIM_CLAUDE_ACP` overrides the adapter. The adapter runs the installed
    /// `claude` (or `CLAUDE_CODE_EXECUTABLE`), else the one it ships with.
    pub fn claude() -> Self {
        let mut env = Vec::new();
        if std::env::var_os("CLAUDE_CODE_EXECUTABLE").is_none()
            && let Some(claude) = find(Path::new("claude"))
        {
            env.push((
                "CLAUDE_CODE_EXECUTABLE".into(),
                claude.to_string_lossy().into_owned(),
            ));
        }
        Self {
            id: "claude".into(),
            label: "Claude Code".into(),
            command: std::env::var_os("LIM_CLAUDE_ACP")
                .map_or_else(|| "claude-agent-acp".into(), PathBuf::from),
            args: Vec::new(),
            env,
            // Command output and exit codes on tool calls.
            client_meta: object(json!({ "terminal_output": true })),
            session_meta: Map::new(),
            subagents: true,
            questions: true,
            login_hint: "Claude Code is not logged in: run `claude` and use /login".into(),
            install_hint: "run `npm install -g @agentclientprotocol/claude-agent-acp`, then \
                           `pkill lim-server` and reopen Lim"
                .into(),
            login_is_fatal: true,
            title_from_list: false,
            tap: None,
        }
    }

    /// `LIM_OPENCODE` overrides the `opencode` found on `PATH`.
    pub fn opencode() -> Self {
        Self {
            id: "opencode".into(),
            label: "OpenCode".into(),
            command: std::env::var_os("LIM_OPENCODE")
                .map_or_else(|| "opencode".into(), PathBuf::from),
            args: vec!["acp".into()],
            env: Vec::new(),
            // Subagents as sessions of their own; without it what they say
            // is mixed into the agent's.
            client_meta: object(json!({ "opencode/child-session-updates": true })),
            session_meta: Map::new(),
            subagents: false,
            questions: true,
            login_hint:
                "OpenCode is not logged in to this model's provider: run `opencode auth login`"
                    .into(),
            install_hint: "install opencode or set LIM_OPENCODE".into(),
            login_is_fatal: false,
            title_from_list: true,
            tap: None,
        }
    }

    /// Whether the command can be run at all.
    pub fn resolve(&self) -> Option<PathBuf> {
        find(&self.command)
    }

    pub(super) fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            interrupt: true,
            permissions: true,
            questions: self.questions,
            mcp: true,
            usage: true,
            ..Capabilities::default()
        }
    }
}

fn find(command: &Path) -> Option<PathBuf> {
    if command.components().count() > 1 {
        return command.is_file().then(|| command.to_owned());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(command))
        .find(|path| path.is_file())
}
