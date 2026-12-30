//! A small TOML config file: theme, fonts, notifications and keys.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use crate::keys::Keys;

#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub dark: bool,
    /// Font of the chrome: tree, headers, buttons.
    pub ui_font: String,
    /// Fonts that "change reading font" cycles through; the first is the default.
    pub read_fonts: Vec<String>,
    pub mono_font: String,
    /// Desktop notifications.
    pub notifications: bool,
    /// Status in the menu bar.
    pub menu_bar: bool,
    /// Action name to keys, replacing the defaults. `?` in the app lists them.
    pub keys: BTreeMap<String, Keys>,
}

/// Comes with macOS.
#[cfg(target_os = "macos")]
const UI_FONT: &str = "Avenir Next";
#[cfg(not(target_os = "macos"))]
const UI_FONT: &str = ".SystemUIFont";

impl Default for Config {
    fn default() -> Self {
        Self {
            dark: false,
            ui_font: UI_FONT.into(),
            read_fonts: [UI_FONT, ".SystemUIFont", "Charter", "Menlo"]
                .map(str::to_owned)
                .into(),
            mono_font: "Menlo".into(),
            notifications: true,
            menu_bar: true,
            keys: BTreeMap::new(),
        }
    }
}

/// `$LIM_CONFIG`, else `./lim.toml`, else `~/.config/lim/config.toml`.
pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LIM_CONFIG") {
        return Some(p.into());
    }
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/lim/config.toml"));
    [Some(PathBuf::from("lim.toml")), home]
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
}

/// The config, and what was wrong with the file.
pub fn load() -> (Config, Option<String>) {
    let Some(path) = path() else {
        return Default::default();
    };
    let parsed = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|s| parse(&s));
    match parsed {
        Ok(c) => (c, None),
        Err(e) => {
            let problem = format!("{}: {e}", path.display());
            eprintln!("lim: {problem}");
            (Config::default(), Some(problem))
        }
    }
}

fn parse(text: &str) -> Result<Config, String> {
    let mut c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    if c.read_fonts.is_empty() {
        c.read_fonts = Config::default().read_fonts;
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_file_keeps_defaults() {
        let c = parse("dark = true\nmono_font = \"Monaco\"\n[keys]\nquick_note = \"Q\"").unwrap();
        assert!(c.dark);
        assert_eq!(c.mono_font, "Monaco");
        assert_eq!(c.ui_font, UI_FONT);
        assert!(c.keys.contains_key("quick_note"));
    }
}
