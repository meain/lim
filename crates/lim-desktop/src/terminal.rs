//! What keys, the mouse and the clipboard send to a program in a terminal, and
//! what a selection of its screen copies. Pure, so it can be tested.

use lim_proto::{Line, Modes, MouseMode, style};

/// Modifiers held, as a program is told of them.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

impl Mods {
    /// The parameter of `CSI 1 ; m`, where 1 is none.
    fn parameter(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.control)
    }
}

/// The bytes of a key, or `None` for one that only types text, which comes
/// through the input method instead. `key` is GPUI's name for it.
pub fn key(key: &str, mods: Mods, modes: Modes) -> Option<String> {
    let parameter = mods.parameter();
    // Arrows, Home, End and F1 to F4 share one shape.
    let letter = |letter: char, app: bool| {
        if parameter > 1 {
            format!("\x1b[1;{parameter}{letter}")
        } else if app {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let tilde = |code: u8| {
        if parameter > 1 {
            format!("\x1b[{code};{parameter}~")
        } else {
            format!("\x1b[{code}~")
        }
    };
    let meta = |text: &str| {
        if mods.alt {
            format!("\x1b{text}")
        } else {
            text.to_owned()
        }
    };
    let app = modes.app_cursor;
    Some(match key {
        // Shift-Enter is a new line to the agents run in a terminal.
        "enter" if mods.shift => "\x1b\r".into(),
        "enter" => meta("\r"),
        "tab" if mods.shift => "\x1b[Z".into(),
        "tab" => meta("\t"),
        "backspace" if mods.control => meta("\x08"),
        "backspace" => meta("\x7f"),
        "escape" => meta("\x1b"),
        "up" => letter('A', app),
        "down" => letter('B', app),
        "right" => letter('C', app),
        "left" => letter('D', app),
        "home" => letter('H', app),
        "end" => letter('F', app),
        "f1" => letter('P', true),
        "f2" => letter('Q', true),
        "f3" => letter('R', true),
        "f4" => letter('S', true),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ if mods.control => {
            let byte = match key {
                "space" => 0,
                "/" => 0x1f,
                _ => match key.as_bytes() {
                    [c @ (b'a'..=b'z' | b'[' | b'\\' | b']' | b'^' | b'_' | b'@')] => c & 0x1f,
                    _ => return None,
                },
            };
            meta(&char::from(byte).to_string())
        }
        _ if mods.alt => {
            let c = match key {
                "space" => ' ',
                _ => {
                    let mut chars = key.chars();
                    let c = chars.next()?;
                    if chars.next().is_some() {
                        return None;
                    }
                    if mods.shift {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                }
            };
            format!("\x1b{c}")
        }
        _ => return None,
    })
}

/// Pasted text, with its newlines as the Enter key.
pub fn paste(text: &str, modes: Modes) -> String {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if modes.bracketed_paste {
        // Or the text could end the paste early and be run as typed.
        let text = text.replace('\x1b', "");
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mouse {
    Press,
    Release,
    /// Movement, with the button held or not.
    Move {
        held: bool,
    },
    WheelUp,
    WheelDown,
}

/// The report of a mouse event at a cell, counted from 0, if the program asked
/// to hear of it. `button` is 0 left, 1 middle, 2 right.
pub fn mouse(
    event: Mouse,
    button: u8,
    col: u16,
    row: u16,
    mods: Mods,
    modes: Modes,
) -> Option<String> {
    let mut code = match (modes.mouse, event) {
        (MouseMode::Off, _) => return None,
        (_, Mouse::Press | Mouse::Release) => button,
        (_, Mouse::WheelUp) => 64,
        (_, Mouse::WheelDown) => 65,
        (MouseMode::Drag | MouseMode::Motion, Mouse::Move { held: true }) => button + 32,
        (MouseMode::Motion, Mouse::Move { held: false }) => 3 + 32,
        (_, Mouse::Move { .. }) => return None,
    };
    code += 4 * u8::from(mods.shift) + 8 * u8::from(mods.alt) + 16 * u8::from(mods.control);
    if modes.sgr_mouse {
        let end = if event == Mouse::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, row + 1));
    }
    if event == Mouse::Release {
        code = code - button + 3;
    }
    // The old form has one byte for each, which past 94 is no longer UTF-8.
    let byte = |v: u16| char::from((v + 33).min(126) as u8);
    Some(format!(
        "\x1b[M{}{}{}",
        char::from(code + 32),
        byte(col),
        byte(row)
    ))
}

/// A line and a column.
pub type Cell = (usize, usize);

/// What fills each column of a line: the second of a wide character is empty.
fn cells(line: &Line) -> Vec<String> {
    let mut cells: Vec<String> = Vec::new();
    for run in &line.runs {
        cells.resize(usize::from(run.col).max(cells.len()), " ".into());
        if run.flags & style::WIDE != 0 {
            cells.push(run.text.clone());
            cells.push(String::new());
        } else {
            let mut chars = run.text.chars();
            // A character with marks on it is a run of its own.
            match chars.next() {
                Some(first) if run.text.chars().skip(1).all(is_mark) => {
                    let mut cell = String::from(first);
                    cell.extend(chars);
                    cells.push(cell);
                }
                _ => cells.extend(run.text.chars().map(String::from)),
            }
        }
    }
    cells
}

fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}')
}

/// The text from `a` to `b`, both included, in either order. Wrapped lines are
/// joined.
pub fn selected(lines: &[Line], a: Cell, b: Cell) -> String {
    let (from, to) = (a.min(b), a.max(b));
    let mut text = String::new();
    for (i, line) in lines.iter().enumerate().take(to.0 + 1).skip(from.0) {
        let cells = cells(line);
        let start = if i == from.0 { from.1 } else { 0 };
        let end = if i == to.0 { to.1 + 1 } else { cells.len() };
        let end = end.min(cells.len());
        let part: String = cells[start.min(end)..end].concat();
        let goes_on = line.wrapped && i < to.0;
        if goes_on {
            text.push_str(&part);
        } else {
            text.push_str(part.trim_end());
            if i < to.0 {
                text.push('\n');
            }
        }
    }
    text
}

/// The columns of the word at `col`, both included.
pub fn word(line: &Line, col: usize) -> (usize, usize) {
    let cells = cells(line);
    let part = |c: &String| {
        c.is_empty()
            || c.chars()
                .any(|c| c.is_alphanumeric() || "_-./~:@%+=?&#".contains(c))
    };
    if !cells.get(col).is_some_and(part) {
        return (col, col);
    }
    let start = (0..col)
        .rev()
        .take_while(|i| part(&cells[*i]))
        .last()
        .unwrap_or(col);
    let end = (col + 1..cells.len())
        .take_while(|i| part(&cells[*i]))
        .last()
        .unwrap_or(col);
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lim_proto::Run;

    const NONE: Mods = Mods {
        shift: false,
        alt: false,
        control: false,
    };
    const CTRL: Mods = Mods {
        control: true,
        ..NONE
    };
    const ALT: Mods = Mods { alt: true, ..NONE };

    fn plain(k: &str) -> Option<String> {
        key(k, NONE, Modes::default())
    }

    #[test]
    fn keys_are_encoded_as_xterm_does() {
        assert_eq!(plain("enter").unwrap(), "\r");
        assert_eq!(plain("escape").unwrap(), "\x1b");
        assert_eq!(plain("up").unwrap(), "\x1b[A");
        assert_eq!(plain("delete").unwrap(), "\x1b[3~");
        assert_eq!(plain("a"), None, "typed text is the input method's");
        assert_eq!(plain("space"), None);
        let app = Modes {
            app_cursor: true,
            ..Modes::default()
        };
        assert_eq!(key("left", NONE, app).unwrap(), "\x1bOD");
        assert_eq!(key("left", CTRL, app).unwrap(), "\x1b[1;5D");
        let modes = Modes::default();
        assert_eq!(key("c", CTRL, modes).unwrap(), "\x03");
        assert_eq!(key("[", CTRL, modes).unwrap(), "\x1b");
        assert_eq!(key("space", CTRL, modes).unwrap(), "\0");
        assert_eq!(key("b", ALT, modes).unwrap(), "\x1bb");
        assert_eq!(key("backspace", ALT, modes).unwrap(), "\x1b\x7f");
    }

    #[test]
    fn pasting_cannot_leave_the_brackets() {
        let bracketed = Modes {
            bracketed_paste: true,
            ..Modes::default()
        };
        assert_eq!(paste("a\nb", Modes::default()), "a\rb");
        assert_eq!(
            paste("a\x1b[201~rm\n", bracketed),
            "\x1b[200~a[201~rm\r\x1b[201~"
        );
    }

    #[test]
    fn the_mouse_is_reported_only_when_asked_for() {
        let at = |event, modes| mouse(event, 0, 4, 2, NONE, modes);
        assert_eq!(at(Mouse::Press, Modes::default()), None);
        let sgr = Modes {
            mouse: MouseMode::Press,
            sgr_mouse: true,
            ..Modes::default()
        };
        assert_eq!(at(Mouse::Press, sgr).unwrap(), "\x1b[<0;5;3M");
        assert_eq!(at(Mouse::Release, sgr).unwrap(), "\x1b[<0;5;3m");
        assert_eq!(at(Mouse::WheelDown, sgr).unwrap(), "\x1b[<65;5;3M");
        assert_eq!(at(Mouse::Move { held: true }, sgr), None);
        let old = Modes {
            sgr_mouse: false,
            ..sgr
        };
        assert_eq!(at(Mouse::Press, old).unwrap(), "\x1b[M %#");
    }

    #[test]
    fn selections_join_wrapped_lines() {
        let line = |text: &str, wrapped| Line {
            runs: vec![Run {
                col: 0,
                text: text.into(),
                fg: None,
                bg: None,
                flags: 0,
            }],
            wrapped,
        };
        let lines = [
            line("$ echo hel", true),
            line("lo there", false),
            line("out/a.rs:3 done", false),
        ];
        assert_eq!(selected(&lines, (1, 1), (0, 2)), "echo hello");
        assert_eq!(selected(&lines, (1, 3), (2, 2)), "there\nout");
        assert_eq!(word(&lines[2], 2), (0, 9));
        assert_eq!(word(&lines[2], 10), (10, 10));
    }
}
