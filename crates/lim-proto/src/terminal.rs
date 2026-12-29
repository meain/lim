//! Terminals. The server emulates them and sends rows of styled text; clients
//! only draw those. Output is not part of the event log.

use serde::{Deserialize, Serialize};

/// Lines of scrollback the server keeps for each terminal.
pub const SCROLLBACK: usize = 5_000;

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TerminalInfo {
    /// Where the shell starts.
    pub cwd: String,
    /// Run instead of an interactive shell.
    pub command: Option<String>,
    pub status: TerminalStatus,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TerminalStatus {
    Running,
    /// `code` is `None` when a signal ended it.
    Exited {
        code: Option<i32>,
    },
    /// The server stopped while it was running.
    Lost,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Color {
    /// One of the 256 terminal colours; the first 16 follow the theme.
    Indexed(u8),
    Rgb([u8; 3]),
}

/// Bits of [`Run::flags`].
pub mod style {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const STRIKE: u8 = 8;
    pub const INVERSE: u8 = 16;
    pub const DIM: u8 = 32;
    /// The run is one character two cells wide.
    pub const WIDE: u8 = 64;
}

fn zero(n: &u8) -> bool {
    *n == 0
}

/// Text in one style, starting at a column.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Run {
    pub col: u16,
    pub text: String,
    /// `None` is the default colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<Color>,
    #[serde(default, skip_serializing_if = "zero")]
    pub flags: u8,
}

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Line {
    /// Blank cells with the default background are left out.
    pub runs: Vec<Run>,
    /// It goes on in the next line, without a newline between.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wrapped: bool,
}

impl Line {
    /// The characters, with the gaps between runs as spaces.
    pub fn text(&self) -> String {
        let mut text = String::new();
        let mut col = 0;
        for run in &self.runs {
            while col < usize::from(run.col) {
                text.push(' ');
                col += 1;
            }
            text.push_str(&run.text);
            col += if run.flags & style::WIDE != 0 {
                2
            } else {
                run.text.chars().count()
            };
        }
        text
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Cursor {
    pub row: u16,
    pub col: u16,
    pub shape: CursorShape,
}

/// What a program wants to hear of the mouse.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseMode {
    #[default]
    Off,
    /// Presses, releases and the wheel.
    Press,
    /// Also movement with a button held.
    Drag,
    /// All movement.
    Motion,
}

/// What changes how a client encodes keys and the mouse.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Modes {
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub mouse: MouseMode,
    pub sgr_mouse: bool,
    pub alt_screen: bool,
}

/// The visible screen, or what changed of it since the last one.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Screen {
    pub rows: u16,
    pub cols: u16,
    /// Every row is given; otherwise only the ones that changed.
    pub full: bool,
    pub lines: Vec<(u16, Line)>,
    /// `None` when hidden.
    pub cursor: Option<Cursor>,
    pub modes: Modes,
    /// Lines of scrollback above the screen.
    pub history: u32,
}

/// A screen as a client holds it.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Grid {
    pub cols: u16,
    pub lines: Vec<Line>,
    pub cursor: Option<Cursor>,
    pub modes: Modes,
    pub history: u32,
}

impl Grid {
    pub fn apply(&mut self, screen: Screen) {
        if screen.full {
            self.lines.clear();
        }
        self.lines.resize(usize::from(screen.rows), Line::default());
        for (row, line) in screen.lines {
            if let Some(slot) = self.lines.get_mut(usize::from(row)) {
                *slot = line;
            }
        }
        self.cols = screen.cols;
        self.cursor = screen.cursor;
        self.modes = screen.modes;
        self.history = screen.history;
    }
}
