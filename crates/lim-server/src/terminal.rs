//! Terminals: a shell in a PTY, emulated here so that every client shows the
//! same screen and a late one gets it whole.
//!
//! Lock order: the state, then a terminal's emulator. The reader thread takes
//! only the emulator.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line as Row};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config as TermConfig, TermMode};
use alacritty_terminal::vte::ansi::{
    Color as AnsiColor, CursorShape as AnsiCursor, NamedColor, Processor, Rgb,
};
use lim_proto::*;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};

use crate::{Inner, State};

/// The size until a client says how large it draws.
const SIZE: (u16, u16) = (24, 80);

/// Answers to programs' questions go back into the PTY.
struct Replies(Sender<Vec<u8>>);

impl EventListener for Replies {
    fn send_event(&self, event: TermEvent) {
        let reply = match event {
            TermEvent::PtyWrite(text) => text,
            // Programs ask to tell a light background from a dark one.
            TermEvent::ColorRequest(index, format) => {
                let v = if index == NamedColor::Background as usize {
                    0xff
                } else {
                    0x1c
                };
                format(Rgb { r: v, g: v, b: v })
            }
            _ => return,
        };
        let _ = self.0.send(reply.into_bytes());
    }
}

#[derive(Clone, Copy)]
struct Size {
    rows: u16,
    cols: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

/// What subscribers were last sent.
#[derive(Clone, PartialEq)]
struct Sent {
    cols: u16,
    lines: Vec<Line>,
    cursor: Option<Cursor>,
    modes: Modes,
    history: u32,
}

impl Sent {
    fn full(&self) -> Screen {
        Screen {
            rows: self.lines.len() as u16,
            cols: self.cols,
            full: true,
            lines: (0u16..).zip(self.lines.iter().cloned()).collect(),
            cursor: self.cursor,
            modes: self.modes,
            history: self.history,
        }
    }
}

struct Emulator {
    term: Term<Replies>,
    parser: Processor,
    /// Changed since [`Sent`] was made.
    dirty: bool,
    sent: Option<Sent>,
}

/// A screen and what scrolled off it, as kept after the program is gone.
#[derive(Serialize, Deserialize)]
pub(crate) struct Saved {
    screen: Screen,
    scrollback: Vec<Line>,
}

impl Saved {
    pub(crate) fn screen(&self) -> Screen {
        self.screen.clone()
    }

    pub(crate) fn scrollback(self) -> Vec<Line> {
        self.scrollback
    }

    fn lines(&self) -> impl Iterator<Item = &Line> {
        self.scrollback
            .iter()
            .chain(self.screen.lines.iter().map(|(_, l)| l))
    }

    /// Only a message, for a terminal that could not start.
    fn message(text: &str) -> Self {
        let line = Line {
            runs: vec![Run {
                col: 0,
                text: text.into(),
                fg: Some(Color::Indexed(1)),
                bg: None,
                flags: 0,
            }],
            wrapped: false,
        };
        let sent = Sent {
            cols: SIZE.1,
            lines: vec![line],
            cursor: None,
            modes: Modes::default(),
            history: 0,
        };
        Self {
            screen: sent.full(),
            scrollback: Vec::new(),
        }
    }
}

/// A running terminal.
pub(crate) struct Terminal {
    emulator: Mutex<Emulator>,
    input: Sender<Vec<u8>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    pid: Option<i32>,
    /// The shell has been waited for, so its pid may be reused.
    reaped: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Terminal {
    fn emulator(&self) -> MutexGuard<'_, Emulator> {
        lock(&self.emulator)
    }

    pub(crate) fn write(&self, data: Vec<u8>) {
        let _ = self.input.send(data);
    }

    pub(crate) fn resize(&self, rows: u16, cols: u16) {
        let size = Size {
            rows: rows.clamp(2, 500),
            cols: cols.clamp(10, 1000),
        };
        let mut emulator = self.emulator();
        let grid = emulator.term.grid();
        if (grid.screen_lines(), grid.columns()) == (size.screen_lines(), size.columns()) {
            return;
        }
        emulator.term.resize(size);
        emulator.dirty = true;
        let _ = lock(&self.master).resize(PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// What subscribers have to be sent to be up to date, if anything.
    pub(crate) fn update(&self) -> Option<Screen> {
        let mut emulator = self.emulator();
        let emulator = &mut *emulator;
        // A program that began a synchronized update and never ended it.
        let due = emulator.parser.sync_timeout().sync_timeout();
        if due.is_some_and(|due| due <= Instant::now()) {
            emulator.parser.stop_sync(&mut emulator.term);
            emulator.dirty = true;
        }
        if !std::mem::take(&mut emulator.dirty) && emulator.sent.is_some() {
            return None;
        }
        let now = shown(&emulator.term);
        let screen = match &emulator.sent {
            Some(old) if *old == now => return None,
            Some(old) if old.cols == now.cols && old.lines.len() == now.lines.len() => Screen {
                full: false,
                lines: (0u16..)
                    .zip(now.lines.iter())
                    .zip(&old.lines)
                    .filter(|((_, new), old)| new != old)
                    .map(|((row, line), _)| (row, line.clone()))
                    .collect(),
                ..now.full()
            },
            _ => now.full(),
        };
        emulator.sent = Some(now);
        Some(screen)
    }

    /// The whole screen as [`Terminal::update`] last left it.
    pub(crate) fn full(&self) -> Option<Screen> {
        self.emulator().sent.as_ref().map(Sent::full)
    }

    pub(crate) fn scrollback(&self) -> Vec<Line> {
        history(&self.emulator().term)
    }

    fn saved(&self) -> Saved {
        let emulator = self.emulator();
        Saved {
            screen: shown(&emulator.term).full(),
            scrollback: history(&emulator.term),
        }
    }

    /// Hangs up on everything in the terminal, and kills the shell if that is
    /// not enough.
    pub(crate) fn kill(self: &Arc<Self>) {
        let foreground = lock(&self.master).process_group_leader();
        let groups: Vec<i32> = [self.pid, foreground]
            .into_iter()
            .flatten()
            .filter(|pid| *pid > 1)
            .collect();
        signal(&groups, libc::SIGHUP);
        let terminal = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            if !terminal.reaped.load(Ordering::SeqCst) {
                signal(&groups, libc::SIGKILL);
            }
        });
    }
}

fn signal(groups: &[i32], signal: i32) {
    for &group in groups {
        // SAFETY: sends a signal; no memory is involved.
        unsafe { libc::killpg(group, signal) };
    }
}

fn color(color: AnsiColor) -> Option<Color> {
    match color {
        AnsiColor::Spec(rgb) => Some(Color::Rgb([rgb.r, rgb.g, rgb.b])),
        AnsiColor::Indexed(i) => Some(Color::Indexed(i)),
        AnsiColor::Named(name) => match name as usize {
            i @ 0..16 => Some(Color::Indexed(i as u8)),
            _ => None,
        },
    }
}

fn line(cells: impl Iterator<Item = Cell>) -> Line {
    let mut line = Line::default();
    // Whether the next cell may join the last run.
    let mut open = false;
    for (col, cell) in (0u16..).zip(cells) {
        let flags = cell.flags;
        line.wrapped |= flags.contains(Flags::WRAPLINE);
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let mut bits = 0;
        for (flag, bit) in [
            (Flags::BOLD, style::BOLD),
            (Flags::ITALIC, style::ITALIC),
            (Flags::ALL_UNDERLINES, style::UNDERLINE),
            (Flags::STRIKEOUT, style::STRIKE),
            (Flags::INVERSE, style::INVERSE),
            (Flags::DIM, style::DIM),
            (Flags::WIDE_CHAR, style::WIDE),
        ] {
            if flags.intersects(flag) {
                bits |= bit;
            }
        }
        let (fg, bg) = (color(cell.fg), color(cell.bg));
        let c = if flags.contains(Flags::HIDDEN) || cell.c == '\t' {
            ' '
        } else {
            cell.c
        };
        let blank = c == ' '
            && bg.is_none()
            && bits & (style::INVERSE | style::UNDERLINE | style::STRIKE) == 0;
        if blank {
            open = false;
            continue;
        }
        let zerowidth = cell.zerowidth().unwrap_or_default();
        // A character two cells wide, or one built of several, stands alone.
        let alone = bits & style::WIDE != 0 || !zerowidth.is_empty();
        match line.runs.last_mut() {
            Some(run) if open && !alone && run.fg == fg && run.bg == bg && run.flags == bits => {
                run.text.push(c)
            }
            _ => {
                let mut text = String::from(c);
                text.extend(zerowidth);
                line.runs.push(Run {
                    col,
                    text,
                    fg,
                    bg,
                    flags: bits,
                });
            }
        }
        open = !alone;
    }
    line
}

fn row(term: &Term<Replies>, at: i32) -> Line {
    let row = &term.grid()[Row(at)];
    line((0..term.grid().columns()).map(|c| row[Column(c)].clone()))
}

fn history(term: &Term<Replies>) -> Vec<Line> {
    let history = term.grid().history_size() as i32;
    (-history..0).map(|at| row(term, at)).collect()
}

fn shown(term: &Term<Replies>) -> Sent {
    let grid = term.grid();
    let mode = *term.mode();
    let point = grid.cursor.point;
    let shape = match term.cursor_style().shape {
        AnsiCursor::Underline => CursorShape::Underline,
        AnsiCursor::Beam => CursorShape::Bar,
        _ => CursorShape::Block,
    };
    let cursor = (mode.contains(TermMode::SHOW_CURSOR) && point.line.0 >= 0).then_some(Cursor {
        row: point.line.0 as u16,
        col: point.column.0 as u16,
        shape,
    });
    let mouse = if mode.contains(TermMode::MOUSE_MOTION) {
        MouseMode::Motion
    } else if mode.contains(TermMode::MOUSE_DRAG) {
        MouseMode::Drag
    } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        MouseMode::Press
    } else {
        MouseMode::Off
    };
    Sent {
        cols: grid.columns() as u16,
        lines: (0..grid.screen_lines() as i32)
            .map(|at| row(term, at))
            .collect(),
        cursor,
        modes: Modes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse,
            sgr_mouse: mode.contains(TermMode::SGR_MOUSE),
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
        },
        history: grid.history_size() as u32,
    }
}

fn shell(info: &TerminalInfo) -> CommandBuilder {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| Path::new(s).is_file())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut command = CommandBuilder::new(shell);
    command.arg("-l");
    if let Some(line) = &info.command {
        command.arg("-c");
        command.arg(line);
    }
    command.cwd(&info.cwd);
    // What an agent or Lim itself set is not the user's environment.
    for (name, _) in std::env::vars_os() {
        let name_text = name.to_string_lossy();
        if name_text.starts_with("CLAUDE") || name_text.starts_with("LIM_") {
            command.env_remove(name);
        }
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "lim");
    // An app started from the desktop has no locale, and programs then print
    // only ASCII.
    if ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .all(|v| std::env::var_os(v).is_none())
    {
        command.env("LANG", "en_US.UTF-8");
    }
    command
}

/// Starts the shell of a terminal node and the threads that follow it.
fn spawn(inner: &Arc<Inner>, node: &NodeId, info: &TerminalInfo) -> Result<Arc<Terminal>, String> {
    let fail = |e: anyhow::Error| format!("{e:#}");
    let size = Size {
        rows: SIZE.0,
        cols: SIZE.1,
    };
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(fail)?;
    let mut reader = pair.master.try_clone_reader().map_err(fail)?;
    let mut writer = pair.master.take_writer().map_err(fail)?;
    let mut child = pair.slave.spawn_command(shell(info)).map_err(fail)?;
    // Or the reader never sees the end.
    drop(pair.slave);

    let (input, keys) = channel::<Vec<u8>>();
    let config = TermConfig {
        scrolling_history: SCROLLBACK,
        ..TermConfig::default()
    };
    let terminal = Arc::new(Terminal {
        emulator: Mutex::new(Emulator {
            term: Term::new(config, &size, Replies(input.clone())),
            parser: Processor::new(),
            dirty: true,
            sent: None,
        }),
        input,
        master: Mutex::new(pair.master),
        pid: child.process_id().map(|p| p as i32),
        reaped: AtomicBool::new(false),
    });

    // Writing blocks while the program does not read, so it has its own thread.
    // Ends when the terminal is dropped.
    std::thread::spawn(move || {
        for data in keys {
            if writer.write_all(&data).is_err() {
                break;
            }
        }
    });

    let read = Arc::new(AtomicBool::new(false));
    let done = read.clone();
    let output = Arc::downgrade(&terminal);
    std::thread::spawn(move || {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let n = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            };
            let Some(terminal) = output.upgrade() else {
                break;
            };
            let mut emulator = terminal.emulator();
            let emulator = &mut *emulator;
            emulator.parser.advance(&mut emulator.term, &buffer[..n]);
            emulator.dirty = true;
        }
        done.store(true, Ordering::SeqCst);
    });

    let state = Arc::downgrade(inner);
    let waited = terminal.clone();
    let node = node.clone();
    std::thread::spawn(move || {
        let code = match child.wait() {
            Ok(status) if status.signal().is_none() => Some(status.exit_code() as i32),
            _ => None,
        };
        waited.reaped.store(true, Ordering::SeqCst);
        // Its last output; a program left behind may keep the PTY open.
        let patience = Instant::now() + Duration::from_millis(300);
        while !read.load(Ordering::SeqCst) && Instant::now() < patience {
            std::thread::sleep(Duration::from_millis(5));
        }
        exited(state, &node, &waited, code);
    });
    Ok(terminal)
}

/// The shell ended by itself.
fn exited(inner: Weak<Inner>, node: &NodeId, terminal: &Arc<Terminal>, code: Option<i32>) {
    let Some(inner) = inner.upgrade() else { return };
    if inner.stopping() {
        return;
    }
    let mut state = inner.state();
    // Removed or restarted meanwhile.
    if !state
        .terminals
        .get(node)
        .is_some_and(|t| Arc::ptr_eq(t, terminal))
    {
        return;
    }
    state.send_screen(node);
    terminal.kill();
    state.terminals.remove(node);
    save(&inner.config.data_dir, node, &terminal.saved());
    record(&mut state, node, TerminalStatus::Exited { code });
}

fn record(state: &mut State, node: &NodeId, status: TerminalStatus) {
    let event = Event::TerminalStatusChanged {
        node: node.clone(),
        status,
    };
    if let Err(e) = state.commit(vec![event], None, Vec::new()) {
        eprintln!("lim-server: terminal: {}", e.message);
    }
}

/// Starts the shell of a node that was just added or restarted.
pub(crate) fn start(inner: &Arc<Inner>, state: &mut State, node: &NodeId) {
    let Some(NodeKind::Terminal(info)) = state.replica.node(node).map(|n| &n.kind) else {
        return;
    };
    let info = info.clone();
    forget(&inner.config.data_dir, node);
    match spawn(inner, node, &info) {
        Ok(terminal) => {
            state.terminals.insert(node.clone(), terminal);
            state.send_screen(node);
        }
        Err(e) => {
            let saved = Saved::message(&format!("Could not start: {e}"));
            save(&inner.config.data_dir, node, &saved);
            state.send_saved(node, &saved);
            record(state, node, TerminalStatus::Exited { code: Some(127) });
        }
    }
}

/// Ends the terminal of a node, keeping what it showed.
pub(crate) fn stop(inner: &Inner, state: &mut State, node: &NodeId) {
    let Some(terminal) = state.terminals.remove(node) else {
        return;
    };
    save(&inner.config.data_dir, node, &terminal.saved());
    terminal.kill();
}

/// Ends every terminal as the server stops. Nothing is recorded: the next one
/// to open the data marks them lost.
pub(crate) fn shutdown(inner: &Inner) {
    let terminals: Vec<_> = inner.state().terminals.drain().collect();
    for (node, terminal) in terminals {
        save(&inner.config.data_dir, &node, &terminal.saved());
        terminal.kill();
    }
}

/// Marks the terminals a previous server left running.
pub(crate) fn recover(inner: &Inner) -> Result<(), lim_proto::Error> {
    let mut state = inner.state();
    let events: Vec<_> = state
        .replica
        .walk()
        .filter(|(_, n)| {
            matches!(&n.kind, NodeKind::Terminal(t) if t.status == TerminalStatus::Running)
        })
        .map(|(_, n)| Event::TerminalStatusChanged {
            node: n.id.clone(),
            status: TerminalStatus::Lost,
        })
        .collect();
    state.commit(events, None, Vec::new())
}

fn file(data_dir: &Path, node: &NodeId) -> PathBuf {
    data_dir.join("terminals").join(format!("{node}.json"))
}

fn save(data_dir: &Path, node: &NodeId, saved: &Saved) {
    let write = || -> std::io::Result<()> {
        crate::private_dir(&data_dir.join("terminals"))?;
        std::fs::write(file(data_dir, node), serde_json::to_vec(saved)?)
    };
    if let Err(e) = write() {
        eprintln!("lim-server: keeping a terminal's screen: {e}");
    }
}

pub(crate) fn load(data_dir: &Path, node: &NodeId) -> Option<Saved> {
    serde_json::from_slice(&std::fs::read(file(data_dir, node)).ok()?).ok()
}

pub(crate) fn forget(data_dir: &Path, node: &NodeId) {
    let _ = std::fs::remove_file(file(data_dir, node));
}

/// The last `limit` lines of a terminal as plain text.
pub(crate) fn text(inner: &Inner, state: &State, node: &NodeId, limit: usize) -> String {
    let saved = match state.terminals.get(node) {
        Some(terminal) => Some(terminal.saved()),
        None => load(&inner.config.data_dir, node),
    };
    let Some(saved) = saved else {
        return String::new();
    };
    let mut text = String::new();
    for line in saved.lines() {
        text.push_str(&line.text());
        if !line.wrapped {
            text.push('\n');
        }
    }
    let lines: Vec<_> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(limit)..].join("\n")
}
