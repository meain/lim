//! Where things are, and `server.toml`.

use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_PORT: u16 = 7340;

/// `$XDG_CONFIG_HOME/lim/server.toml`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Used when a command names no harness.
    pub default_harness: Option<String>,
    /// Used when a command names no working directory.
    pub default_cwd: Option<String>,
    /// Writes behaviour reviews; the default harness when unset.
    pub review_harness: Option<String>,
    /// The reviewer's model. Unset, it is the reviewed agent's when the harness
    /// is the same, and else the harness's own default.
    pub review_model: Option<String>,
    /// Working directories offered when starting an agent.
    pub directories: Vec<String>,
    /// The `claude-agent-acp` adapter, when it is not on `PATH`.
    pub claude_acp: Option<String>,
    /// The `opencode` to run instead of the one on `PATH`.
    pub opencode: Option<String>,
}

impl Settings {
    /// A missing file means the defaults.
    pub fn read(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(fallback))
        .join("lim")
}

pub fn default_data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

pub fn default_config_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("server.toml")
}

/// Expands a leading `~`.
pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home(),
        Some(rest) if rest.starts_with('/') => home().join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}
