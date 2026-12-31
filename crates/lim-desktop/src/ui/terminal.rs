//! A terminal column: a grid of cells painted from what the server sent, and
//! what is typed, clicked and scrolled sent back.
//!
//! It has two modes. While it has the keyboard every key but the platform's
//! own shortcuts goes to the program; otherwise the column's keys work and
//! `j` and `k` scroll.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
// `App` is taken by the view, so GPUI's application context gets another name here.
use gpui_kit::App as Cx;

use lim_proto::{
    Color, CursorShape, Grid, Line, Modes, MouseMode, NodeId, NodeKind, Run, TerminalStatus, style,
};

use super::{App, hint, replica};
use crate::keys::Act;
use crate::terminal::{self, Cell, Mods, Mouse};
use crate::theme::{self, Palette};
use crate::view_state::{Col, Writing};

const FONT_SIZE: f32 = 12.5;
const LINE_HEIGHT: f32 = 15.;

/// Where the cells were last painted, to tell which one the pointer is on.
#[derive(Clone, Copy, Default)]
struct Geometry {
    origin: Point<Pixels>,
    cell: f32,
    rows: usize,
    cols: usize,
    /// The line shown at the top, counted within what is shown from.
    first: usize,
}

/// What this window keeps about one terminal.
pub(super) struct TermView {
    pub focus: FocusHandle,
    /// Lines scrolled up from the newest.
    scroll: usize,
    /// While scrolled up: the lines above the screen and the screen, as they
    /// were, so that output does not move what is being read.
    frozen: Option<Arc<Vec<Line>>>,
    /// The size last asked of the server.
    asked: Option<(u16, u16)>,
    /// Anchor and head, within what is shown from.
    pub selection: Option<(Cell, Cell)>,
    selecting: bool,
    /// The button a program was told is down.
    held: Option<u8>,
    /// What an input method has not finished.
    pub marked: String,
    /// Wheel movement short of a line.
    wheel: f32,
    geometry: Geometry,
}

impl TermView {
    fn new(focus: FocusHandle) -> Self {
        Self {
            focus,
            scroll: 0,
            frozen: None,
            asked: None,
            selection: None,
            selecting: false,
            held: None,
            marked: String::new(),
            wheel: 0.,
            geometry: Geometry::default(),
        }
    }
}

fn button_number(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    }
}

fn mods(m: Modifiers) -> Mods {
    Mods {
        shift: m.shift,
        alt: m.alt,
        control: m.control,
    }
}

impl App {
    fn term(&mut self, node: &NodeId, cx: &mut Context<Self>) -> &mut TermView {
        self.terms
            .entry(node.clone())
            .or_insert_with(|| TermView::new(cx.focus_handle()))
    }

    fn terminal_status(&self, node: &NodeId) -> Option<TerminalStatus> {
        match &replica!(self).node(node)?.kind {
            NodeKind::Terminal(info) => Some(info.status),
            _ => None,
        }
    }

    fn grid(&self, node: &NodeId) -> Option<&Grid> {
        replica!(self).content(node)?.grid()
    }

    /// The terminal whose program has the keyboard.
    pub(super) fn typing_into(&self, window: &Window) -> Option<NodeId> {
        let (node, _) = self
            .terms
            .iter()
            .find(|(_, t)| t.focus.is_focused(window))?;
        (self.terminal_status(node) == Some(TerminalStatus::Running)).then(|| node.clone())
    }

    /// Gives a terminal the keyboard.
    pub(super) fn focus_terminal(
        &mut self,
        node: &NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .terminal_status(node)
            .is_some_and(|s| s != TerminalStatus::Running)
        {
            let key = self.keymap.shown(Act::Reload);
            self.show_toast(format!("It is not running: {key} starts it"), false, cx);
            return;
        }
        let term = self.term(node, cx);
        // The one typed into decides the size again.
        term.asked = None;
        let focus = term.focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Types `data` into a terminal, which goes back to its newest line.
    pub(super) fn type_into(&mut self, node: &NodeId, data: String, cx: &mut Context<Self>) {
        self.scroll_terminal_to(node, 0, cx);
        if let Some(term) = self.terms.get_mut(node) {
            term.selection = None;
        }
        self.backend.input(node, data);
        cx.notify();
    }

    /// A key while a terminal has the keyboard. Whether it was taken.
    pub(super) fn terminal_key(
        &mut self,
        node: &NodeId,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = key.modifiers;
        let name = key.key.as_str();
        // Control-Shift does for the platform key where there is none to spare.
        let own = m.platform || (!cfg!(target_os = "macos") && m.control && m.shift);
        if own {
            match name {
                "escape" => window.focus(&self.focus, cx),
                "c" => self.copy_terminal(node, cx),
                "v" => self.paste_terminal(node, cx),
                "enter" => return self.quote_terminal(node, window, cx),
                _ => return false,
            }
            cx.notify();
            return true;
        }
        if self.terms.get(node).is_some_and(|t| !t.marked.is_empty()) {
            return false;
        }
        let modes = self.grid(node).map(|g| g.modes).unwrap_or_default();
        let Some(data) = terminal::key(name, mods(m), modes) else {
            return false;
        };
        self.type_into(node, data, cx);
        true
    }

    fn copy_terminal(&mut self, node: &NodeId, cx: &mut Context<Self>) {
        let Some((a, b)) = self.terms.get(node).and_then(|t| t.selection) else {
            return;
        };
        let text = terminal::selected(self.lines(node), a, b);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.show_toast("Copied", false, cx);
        }
    }

    /// Asks for a note to send with the selected output to an agent. Whether
    /// anything was selected.
    pub(super) fn quote_terminal(
        &mut self,
        node: &NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((a, b)) = self.terms.get(node).and_then(|t| t.selection) else {
            return false;
        };
        let text = terminal::selected(self.lines(node), a, b);
        if text.trim().is_empty() {
            return false;
        }
        let effects = self.view.quote_output(replica!(self), node.clone(), text);
        self.run(effects, window, cx);
        cx.notify();
        true
    }

    /// Over the bottom of a terminal: the offer to send what is selected, or
    /// the box it is sent with.
    fn selection_bar(&self, node: &NodeId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette;
        let panel = || {
            div()
                .absolute()
                .right(px(12.))
                .bottom(px(8.))
                .p(px(8.))
                .rounded(px(6.))
                .bg(p.surface)
                .border_1()
                .border_color(p.edge)
                .shadow_md()
                .font_family(SharedString::from(self.config.ui_font.clone()))
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(p.ink2)
                // The cells under it are not selected or clicked through it.
                .occlude()
        };
        if let Some(Writing::Output {
            node: of, quote, ..
        }) = &self.view.writing
            && of == node
        {
            return Some(
                panel()
                    .left(px(12.))
                    // All of what goes, so that nothing is sent unseen.
                    .child(
                        div()
                            .id("quoted-output")
                            .mb(px(4.))
                            .max_h(px(105.))
                            .overflow_y_scroll()
                            .pl(px(6.))
                            .border_l_2()
                            .border_color(p.needdot)
                            .font_family(self.mono())
                            .line_height(px(LINE_HEIGHT))
                            .children(quote.lines().take(200).map(|line| {
                                let line = if line.is_empty() { " " } else { line };
                                div().whitespace_nowrap().child(line.to_string())
                            }))
                            // A wheel over it does not scroll the terminal.
                            .on_scroll(|_, _, cx| cx.stop_propagation()),
                    )
                    .child(self.comment_field(true, cx))
                    .into_any_element(),
            );
        }
        let term = self.terms.get(node)?;
        if term.selection.is_none() || term.selecting {
            return None;
        }
        let key = if cfg!(target_os = "macos") {
            "\u{2318}\u{21a9}"
        } else {
            "Ctrl Shift Enter"
        };
        let id = node.clone();
        let button = div()
            .id("quote-output")
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.here)
            .child("Send to an agent")
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.quote_terminal(&id, window, cx);
            }))
            .test_support()
            .debug_selector(|| "quote-output".into());
        Some(
            panel()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(button)
                .child(div().text_color(p.ink3).child(key))
                .into_any_element(),
        )
    }

    /// Copies what is selected in the terminal of the active column, if any.
    pub(super) fn copy_terminal_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(node) = self.view.active().map(|c| c.node.clone()) else {
            return false;
        };
        let selected = self.terms.get(&node).is_some_and(|t| t.selection.is_some());
        if selected {
            self.copy_terminal(&node, cx);
        }
        selected
    }

    fn paste_terminal(&mut self, node: &NodeId, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return;
        };
        let modes = self.grid(node).map(|g| g.modes).unwrap_or_default();
        self.type_into(node, terminal::paste(&text, modes), cx);
    }

    /// What is shown from: the screen, or while scrolled up the lines frozen.
    fn lines(&self, node: &NodeId) -> &[Line] {
        match self.terms.get(node).and_then(|t| t.frozen.as_deref()) {
            Some(frozen) => frozen,
            None => self.grid(node).map_or(&[], |g| &g.lines),
        }
    }

    /// Scrolls to `back` lines above the newest, asking for them if need be.
    pub(super) fn scroll_terminal_to(
        &mut self,
        node: &NodeId,
        back: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(grid) = self.grid(node) else { return };
        let history = grid.history as usize;
        let Some(term) = self.terms.get_mut(node) else {
            return;
        };
        let most = match &term.frozen {
            Some(frozen) => frozen.len().saturating_sub(term.geometry.rows),
            None => history,
        };
        let back = back.min(most);
        if back == term.scroll {
            return;
        }
        let was_live = term.scroll == 0;
        term.scroll = back;
        // Lines of the screen and of the frozen copy are counted differently.
        if was_live || back == 0 {
            term.selection = None;
        }
        if back == 0 {
            term.frozen = None;
            self.backend.drop_scrollback(node);
        } else if was_live {
            self.backend.scrollback(node);
        }
        cx.notify();
    }

    /// Scrolls up by `lines`, or down when negative.
    pub(super) fn scroll_terminal(&mut self, node: &NodeId, lines: isize, cx: &mut Context<Self>) {
        let scroll = self.terms.get(node).map_or(0, |t| t.scroll);
        self.scroll_terminal_to(node, scroll.saturating_add_signed(lines), cx);
    }

    /// The lines above the screen have arrived.
    pub(super) fn terminal_scrollback(&mut self, node: &NodeId) {
        let Some(content) = replica!(self).content(node) else {
            return;
        };
        let (Some(above), Some(grid)) = (content.scrollback(), content.grid()) else {
            return;
        };
        let lines: Vec<Line> = above.iter().chain(&grid.lines).cloned().collect();
        if let Some(term) = self.terms.get_mut(node)
            && term.scroll > 0
        {
            term.frozen = Some(Arc::new(lines));
        }
    }

    /// Called as the grid is laid out, with the room it has.
    fn lay_out_terminal(
        &mut self,
        node: &NodeId,
        bounds: Bounds<Pixels>,
        cell: f32,
    ) -> Option<Painted> {
        let rows = (f32::from(bounds.size.height) / LINE_HEIGHT).floor() as usize;
        let cols = (f32::from(bounds.size.width) / cell).floor() as usize;
        let status = self.terminal_status(node);
        let running = status == Some(TerminalStatus::Running);
        let size = (rows.min(500) as u16, cols.min(1000) as u16);
        // A column squeezed to nothing while being laid out is not a size.
        let asked = self.terms.get(node)?.asked;
        if running && size.0 >= 2 && size.1 >= 10 && asked != Some(size) && self.connected {
            self.backend.resize(node, size.0, size.1);
            self.terms.get_mut(node)?.asked = Some(size);
        }
        if !running {
            self.terms.get_mut(node)?.asked = None;
        }
        let cursor = self.grid(node).and_then(|g| g.cursor);
        let term = self.terms.get(node)?;
        // Down to the last line in use, so that the empty rows of a screen
        // taller than the room push nothing off the top.
        let lines = self.lines(node);
        let written = lines
            .iter()
            .rposition(|l| !l.runs.is_empty())
            .map_or(0, |i| i + 1);
        let used = match cursor {
            Some(c) if term.frozen.is_none() => written.max(usize::from(c.row) + 1),
            _ => written,
        };
        let mut first = used.saturating_sub(rows);
        if term.frozen.is_some() {
            first = first.saturating_sub(term.scroll);
        }
        let lines = self
            .lines(node)
            .iter()
            .skip(first)
            .take(rows)
            .cloned()
            .collect();
        let cursor = cursor
            .filter(|_| running && term.frozen.is_none())
            .and_then(|c| {
                let row = usize::from(c.row).checked_sub(first)?;
                (row < rows).then_some((row, usize::from(c.col), c.shape))
            });
        let painted = Painted {
            lines,
            cursor,
            selection: term.selection,
            marked: term.marked.clone(),
            first,
            cols,
        };
        self.terms.get_mut(node)?.geometry = Geometry {
            origin: bounds.origin,
            cell,
            rows,
            cols,
            first,
        };
        Some(painted)
    }

    /// The cell under a point, counted on the screen.
    fn cell_at(&self, node: &NodeId, at: Point<Pixels>) -> Option<(u16, u16)> {
        let g = self.terms.get(node)?.geometry;
        if g.cell <= 0. || g.rows == 0 || g.cols == 0 {
            return None;
        }
        let col = (f32::from(at.x - g.origin.x) / g.cell).max(0.) as usize;
        let row = (f32::from(at.y - g.origin.y) / LINE_HEIGHT).max(0.) as usize;
        Some((col.min(g.cols - 1) as u16, row.min(g.rows - 1) as u16))
    }

    /// Whether the mouse is the program's: it asked, and Shift does not take it
    /// back to select with.
    fn mouse_modes(&self, node: &NodeId, m: Modifiers) -> Option<Modes> {
        let modes = self.grid(node)?.modes;
        let live = self.terms.get(node)?.scroll == 0
            && self.terminal_status(node) == Some(TerminalStatus::Running);
        (modes.mouse != MouseMode::Off && live && !m.shift).then_some(modes)
    }

    fn report_mouse(
        &mut self,
        node: &NodeId,
        event: Mouse,
        button: u8,
        at: Point<Pixels>,
        m: Modifiers,
    ) {
        let Some(modes) = self.mouse_modes(node, m) else {
            return;
        };
        let Some((col, row)) = self.cell_at(node, at) else {
            return;
        };
        if let Some(data) = terminal::mouse(event, button, col, row, mods(m), modes) {
            self.backend.input(node, data);
        }
    }

    fn terminal_down(
        &mut self,
        node: &NodeId,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(button) = button_number(event.button) else {
            return;
        };
        if self.terminal_status(node) == Some(TerminalStatus::Running) {
            let focus = self.term(node, cx).focus.clone();
            if !focus.is_focused(window) {
                self.focus_terminal(node, window, cx);
            }
        }
        if self.mouse_modes(node, event.modifiers).is_some() {
            self.term(node, cx).held = Some(button);
            self.report_mouse(node, Mouse::Press, button, event.position, event.modifiers);
        } else if button == 0
            && let Some((col, row)) = self.cell_at(node, event.position)
        {
            let at = (
                self.term(node, cx).geometry.first + usize::from(row),
                usize::from(col),
            );
            let selection = match event.click_count {
                1 => (at, at),
                n => {
                    let line = self.lines(node).get(at.0);
                    let (start, end) = match line {
                        Some(line) if n == 2 => terminal::word(line, at.1),
                        _ => (0, usize::from(u16::MAX)),
                    };
                    ((at.0, start), (at.0, end))
                }
            };
            let term = self.term(node, cx);
            term.selection = Some(selection);
            term.selecting = event.click_count == 1;
        }
        cx.notify();
    }

    fn terminal_move(&mut self, node: &NodeId, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(term) = self.terms.get(node) else {
            return;
        };
        let held = term.held.filter(|_| event.pressed_button.is_some());
        if term.selecting && event.pressed_button == Some(MouseButton::Left) {
            if let Some((col, row)) = self.cell_at(node, event.position) {
                let term = self.term(node, cx);
                let at = (term.geometry.first + usize::from(row), usize::from(col));
                if let Some(selection) = &mut term.selection
                    && selection.1 != at
                {
                    selection.1 = at;
                    cx.notify();
                }
            }
            return;
        }
        let motion = Mouse::Move {
            held: held.is_some(),
        };
        self.report_mouse(
            node,
            motion,
            held.unwrap_or(0),
            event.position,
            event.modifiers,
        );
    }

    fn terminal_up(&mut self, node: &NodeId, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(term) = self.terms.get_mut(node) else {
            return;
        };
        // A click without a drag selects nothing.
        if std::mem::take(&mut term.selecting) && term.selection.is_some_and(|(a, b)| a == b) {
            term.selection = None;
        }
        if let Some(button) = term.held.take() {
            self.report_mouse(
                node,
                Mouse::Release,
                button,
                event.position,
                event.modifiers,
            );
        }
        cx.notify();
    }

    fn terminal_wheel(&mut self, node: &NodeId, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(LINE_HEIGHT));
        // Sideways is the strip's.
        if delta.x.abs() > delta.y.abs() {
            return;
        }
        cx.stop_propagation();
        let Some(term) = self.terms.get_mut(node) else {
            return;
        };
        term.wheel += f32::from(delta.y) / LINE_HEIGHT;
        let lines = term.wheel.trunc() as isize;
        term.wheel -= lines as f32;
        if lines == 0 {
            return;
        }
        let up = lines > 0;
        if self.mouse_modes(node, event.modifiers).is_some() {
            let wheel = if up { Mouse::WheelUp } else { Mouse::WheelDown };
            for _ in 0..lines.unsigned_abs() {
                self.report_mouse(node, wheel, 0, event.position, event.modifiers);
            }
        } else if self.grid(node).is_some_and(|g| g.modes.alt_screen) {
            // A pager has no scrollback of its own here: move in it instead.
            let modes = self.grid(node).map(|g| g.modes).unwrap_or_default();
            let name = if up { "up" } else { "down" };
            if let Some(data) = terminal::key(name, Mods::default(), modes) {
                self.backend.input(node, data.repeat(lines.unsigned_abs()));
            }
        } else {
            self.scroll_terminal(node, lines, cx);
        }
    }

    /// The body of a terminal column.
    pub(super) fn terminal(&mut self, col: &Col, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let node = col.node.clone();
        let status = self.terminal_status(&node);
        let focus = self.term(&node, cx).focus.clone();
        let ended = match status {
            Some(TerminalStatus::Exited { code: Some(0) }) => Some("Exited".to_owned()),
            Some(TerminalStatus::Exited { code: Some(c) }) => Some(format!("Exited with {c}")),
            Some(TerminalStatus::Exited { code: None }) => Some("Stopped".to_owned()),
            Some(TerminalStatus::Lost) => Some("Lost when the server stopped".to_owned()),
            _ => None,
        };
        let back = self.terms.get(&node).map_or(0, |t| t.scroll);
        let font = self.mono();
        let dark = self.dark;
        let app = cx.entity();
        let grid = {
            let (app, node, focus) = (app.clone(), node.clone(), focus.clone());
            canvas(
                move |bounds, window, cx| {
                    let id = window
                        .text_system()
                        .resolve_font(&gpui_kit::font(font.clone()));
                    let cell = window
                        .text_system()
                        .advance(id, px(FONT_SIZE), 'm')
                        .map_or(FONT_SIZE * 0.6, |a| f32::from(a.width));
                    let painted =
                        app.update(cx, |app, _| app.lay_out_terminal(&node, bounds, cell));
                    (painted, cell, font, app, node)
                },
                move |bounds, (painted, cell, font, app, node), window, cx| {
                    let Some(painted) = painted else { return };
                    let typing = focus.is_focused(window)
                        && app.read(cx).typing_into(window).as_ref() == Some(&node);
                    let cursor = painted.paint(bounds, cell, font, typing, p, dark, window, cx);
                    if typing {
                        let handler = Ime {
                            app: app.clone(),
                            node: node.clone(),
                            cursor,
                        };
                        window.handle_input(&focus, handler, cx);
                    }
                },
            )
            .size_full()
        };
        let on = |button: MouseButton, d: Stateful<Div>, cx: &mut Context<Self>| {
            let (down, up, out) = (node.clone(), node.clone(), node.clone());
            d.on_mouse_down(
                button,
                cx.listener(move |this, event, window, cx| {
                    this.view.act = Some(i);
                    this.terminal_down(&down, event, window, cx);
                    // Or the column takes the keyboard back.
                    cx.stop_propagation();
                    window.prevent_default();
                }),
            )
            .on_mouse_up(
                button,
                cx.listener(move |this, event, _, cx| this.terminal_up(&up, event, cx)),
            )
            .on_mouse_up_out(
                button,
                cx.listener(move |this, event, _, cx| this.terminal_up(&out, event, cx)),
            )
        };
        let (moved, wheeled) = (node.clone(), node.clone());
        let mut body = div().id(("terminal", i));
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            body = on(button, body, cx);
        }
        let body = body
            .test_support()
            .debug_selector(move || format!("terminal-{i}"))
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .px(px(12.))
            .py(px(6.))
            .cursor_text()
            .track_focus(&focus)
            .on_mouse_move(
                cx.listener(move |this, event, _, cx| this.terminal_move(&moved, event, cx)),
            )
            .on_scroll(
                cx.listener(move |this, event, _, cx| this.terminal_wheel(&wheeled, event, cx)),
            )
            .child(grid);

        let bar = |text: String| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(24.))
                .py(px(6.))
                .text_size(px(12.))
                .text_color(p.ink3)
                .border_t_1()
                .border_color(p.line)
                .child(text)
        };
        let footer =
            ended.map(|e| bar(e).child(hint(self.keymap.shown(Act::Reload), "start again", p)));
        // Over the grid: taking room from it would resize the program.
        let scrolled = (back > 0).then(|| {
            div()
                .absolute()
                .top(px(4.))
                .right(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .bg(p.raised)
                .border_1()
                .border_color(p.edge)
                .text_size(px(12.))
                .text_color(p.ink2)
                .child(format!("{back} lines up"))
                .child(hint("G", "newest", p))
        });
        let selection = self.selection_bar(&node, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .relative()
            .child(body)
            .children(footer)
            .children(scrolled)
            .children(selection)
            .into_any_element()
    }
}

/// What one frame of the grid draws.
struct Painted {
    lines: Vec<Line>,
    /// Row and column on screen.
    cursor: Option<(usize, usize, CursorShape)>,
    selection: Option<(Cell, Cell)>,
    marked: String,
    first: usize,
    cols: usize,
}

impl Painted {
    /// Returns where the cursor is, for an input method to put its window.
    #[allow(clippy::too_many_arguments)]
    fn paint(
        &self,
        bounds: Bounds<Pixels>,
        cell: f32,
        font: SharedString,
        typing: bool,
        p: Palette,
        dark: bool,
        window: &mut Window,
        cx: &mut Cx,
    ) -> Bounds<Pixels> {
        let at = |row: usize, col: usize| {
            point(
                bounds.origin.x + px(col as f32 * cell),
                bounds.origin.y + px(row as f32 * LINE_HEIGHT),
            )
        };
        let area = |row: usize, col: usize, cells: usize| {
            Bounds::new(at(row, col), size(px(cells as f32 * cell), px(LINE_HEIGHT)))
        };
        let color = |c: Color| match c {
            Color::Indexed(i) => theme::ansi(i, dark),
            Color::Rgb([r, g, b]) => Hsla::from(rgb(u32::from_be_bytes([0, r, g, b]))),
        };
        // The text's colour and what is behind it.
        let colors = |run: &Run| {
            let fg = run.fg.map(color);
            let bg = run.bg.map(color);
            let (mut fg, bg) = if run.flags & style::INVERSE != 0 {
                (bg.unwrap_or(p.surface), Some(fg.unwrap_or(p.ink)))
            } else {
                (fg.unwrap_or(p.ink), bg)
            };
            if run.flags & style::DIM != 0 {
                fg = fg.opacity(0.6);
            }
            (fg, bg)
        };
        let shape = |text: &str, color: Hsla, flags: u8, width: f32, window: &mut Window| {
            let mut face = gpui_kit::font(font.clone());
            if flags & style::BOLD != 0 {
                face.weight = FontWeight::BOLD;
            }
            if flags & style::ITALIC != 0 {
                face.style = FontStyle::Italic;
            }
            let run = TextRun {
                len: text.len(),
                font: face,
                color,
                background_color: None,
                underline: (flags & style::UNDERLINE != 0).then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: (flags & style::STRIKE != 0).then(|| StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            };
            window.text_system().shape_line(
                text.to_owned().into(),
                px(FONT_SIZE),
                &[run],
                Some(px(width)),
            )
        };
        let text = |line: ShapedLine, origin, window: &mut Window, cx: &mut Cx| {
            let painted = line.paint(origin, px(LINE_HEIGHT), TextAlign::Left, None, window, cx);
            if let Err(e) = painted {
                eprintln!("lim: terminal text: {e}");
            }
        };
        let width = |run: &Run| {
            if run.flags & style::WIDE != 0 {
                2
            } else {
                run.text.chars().count()
            }
        };
        for (row, line) in self.lines.iter().enumerate() {
            for run in &line.runs {
                if let Some(bg) = colors(run).1 {
                    let cells = width(run);
                    window.paint_quad(fill(area(row, usize::from(run.col), cells), bg));
                }
            }
            if let Some((a, b)) = self.selection {
                let (from, to) = (a.min(b), a.max(b));
                let i = self.first + row;
                if (from.0..=to.0).contains(&i) {
                    let start = if i == from.0 { from.1 } else { 0 };
                    let end = if i == to.0 {
                        to.1.saturating_add(1).min(self.cols)
                    } else {
                        self.cols
                    };
                    let cells = end.saturating_sub(start);
                    window.paint_quad(fill(area(row, start, cells), p.here.opacity(0.25)));
                }
            }
            for run in &line.runs {
                let cells = if run.flags & style::WIDE != 0 { 2 } else { 1 };
                let shaped = shape(
                    &run.text,
                    colors(run).0,
                    run.flags,
                    cell * cells as f32,
                    window,
                );
                text(shaped, at(row, usize::from(run.col)), window, cx);
            }
        }
        let (row, col, cursor) = self.cursor.unwrap_or((0, 0, CursorShape::Block));
        let here = area(row, col, 1);
        if !self.marked.is_empty() {
            let shaped = shape(&self.marked, p.ink, style::UNDERLINE, cell, window);
            window.paint_quad(fill(area(row, col, self.marked.chars().count()), p.surface));
            text(shaped, at(row, col), window, cx);
        } else if self.cursor.is_some() {
            match cursor {
                _ if !typing => window.paint_quad(outline(here, p.ink3, BorderStyle::Solid)),
                CursorShape::Bar => window.paint_quad(fill(
                    Bounds::new(here.origin, size(px(2.), here.size.height)),
                    p.ink,
                )),
                CursorShape::Underline => window.paint_quad(fill(
                    Bounds::new(
                        point(here.origin.x, here.origin.y + here.size.height - px(2.)),
                        size(here.size.width, px(2.)),
                    ),
                    p.ink,
                )),
                CursorShape::Block => {
                    window.paint_quad(fill(here, p.ink));
                    // The character under it, in the background's colour.
                    let under = self.lines.get(row).and_then(|line| {
                        line.runs.iter().find_map(|run| {
                            let offset = col.checked_sub(usize::from(run.col))?;
                            let c = run.text.chars().nth(offset)?;
                            Some((c, run.flags))
                        })
                    });
                    if let Some((c, flags)) = under {
                        let flags = flags & (style::BOLD | style::ITALIC);
                        let shaped = shape(&c.to_string(), p.surface, flags, cell, window);
                        text(shaped, here.origin, window, cx);
                    }
                }
            }
        }
        here
    }
}

/// Typed text, which comes through the platform's input method.
struct Ime {
    app: Entity<App>,
    node: NodeId,
    cursor: Bounds<Pixels>,
}

impl Ime {
    fn mark(&self, text: &str, cx: &mut Cx) {
        self.app.update(cx, |app, cx| {
            if let Some(term) = app.terms.get_mut(&self.node) {
                term.marked = text.to_owned();
                cx.notify();
            }
        });
    }
}

impl InputHandler for Ime {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut Cx) -> Option<Range<usize>> {
        let marked = &self.app.read(cx).terms.get(&self.node)?.marked;
        (!marked.is_empty()).then(|| 0..marked.encode_utf16().count())
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Cx,
    ) {
        self.mark("", cx);
        if !text.is_empty() {
            self.app.update(cx, |app, cx| {
                app.type_into(&self.node, text.to_owned(), cx);
            });
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Cx,
    ) {
        self.mark(text, cx);
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Cx) {
        self.mark("", cx);
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<Bounds<Pixels>> {
        Some(self.cursor)
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<usize> {
        None
    }
}
