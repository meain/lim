//! Writing in a note. The unit being written in is a text field in the place
//! of its rendered text; [`Draft`] knows what the keys do to the note.

use std::time::Duration;

use gpui_kit::component::input::{InputEvent, Textarea};
use gpui_kit::component::{Sizable as _, Size};
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_core::draft::{Caret, Draft};
use lim_core::units::{Kind, Task as Checkbox};
use lim_proto::{Command, CommentId, NodeId};

use super::{App, replica};
use crate::backend::Backend;
use crate::view_state::{Col, View};

/// A note is saved this long after the last change to it.
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// While typing goes on it is saved this often.
const SAVE_EVERY: Duration = Duration::from_secs(5);

/// Where the caret goes once the unit it moved to has been drawn.
#[derive(Clone, Copy)]
enum Goal {
    /// Under the pointer.
    At(Point<Pixels>),
    /// At this distance from the left, on the first or the last line.
    Line(Pixels, bool),
}

/// What the window keeps for a note that is, or was, written in.
pub(super) struct Page {
    pub draft: Draft,
    /// The comments on the unit being written in, which stay beside it.
    pub pinned: Vec<CommentId>,
    /// When the oldest change that is not saved was made.
    changed: Option<std::time::Instant>,
    opened: std::time::Instant,
    save: Task<()>,
}

#[derive(Default)]
pub(super) struct Pages {
    pub all: std::collections::HashMap<NodeId, Page>,
    /// Saves on their way.
    pub saves: std::collections::HashMap<lim_proto::CommandId, NodeId>,
    goal: Option<Goal>,
    /// Scroll the caret into view once it has been drawn.
    follow: bool,
}

fn column(node: &NodeId) -> Col {
    Col {
        node: node.clone(),
        view: View::Main,
    }
}

impl App {
    fn draft_page(&mut self, node: &NodeId, cx: &mut Context<Self>) -> Option<&mut Page> {
        if crate::view_state::read_only(replica!(self), node) {
            return None;
        }
        if !self.notes.all.contains_key(node) {
            let note = replica!(self).note(node)?;
            let page = Page {
                draft: Draft::new(note.revision, &note.markdown),
                pinned: Vec::new(),
                changed: None,
                opened: cx.background_executor().now(),
                save: Task::ready(()),
            };
            self.notes.all.insert(node.clone(), page);
        }
        self.notes.all.get_mut(node)
    }

    /// Writes in unit `unit` of a note, with the caret at its end or at `at`.
    pub(super) fn write(
        &mut self,
        node: &NodeId,
        unit: usize,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.view.editing.as_ref().is_some_and(|n| n != node) {
            self.stop_writing(window, cx);
        }
        if crate::view_state::read_only(replica!(self), node) {
            return;
        }
        let margin = crate::margin::Margin::new(replica!(self), node);
        let comments = margin.map_or(Vec::new(), |m| m.comments(unit));
        let pinned = comments.into_iter().map(|c| c.id.clone()).collect();
        let Some(page) = self.draft_page(node, cx) else {
            return;
        };
        page.draft.begin(unit, Caret::End);
        page.pinned = pinned;
        self.view.editing = Some(node.clone());
        self.view.writing = None;
        self.notes.goal = at.map(Goal::At);
        self.show_unit(window, cx);
        self.editor.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Puts the unit being written in, and its selection, in the field.
    fn show_unit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.view.editing.clone() else {
            return;
        };
        let Some(page) = self.notes.all.get(&node) else {
            return;
        };
        let (value, selection) = (page.draft.value().to_string(), page.draft.selection());
        if let (_, Some(at)) = page.draft.units() {
            self.view.state_mut(&column(&node)).cursor = at;
        }
        self.editor.update(cx, |i, cx| {
            if *i.value() != *value {
                i.set_value(value, window, cx);
            }
            if i.selected_range() != selection {
                i.set_selected_range(selection, cx);
            }
        });
        self.notes.follow = true;
        self.redraw_node(&node, cx);
        self.redraw_status(cx);
    }

    /// Stops writing and saves.
    pub(super) fn stop_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.view.editing.take() else {
            return;
        };
        self.notes.goal = None;
        if let Some(page) = self.notes.all.get_mut(&node) {
            page.draft.leave();
            page.pinned.clear();
        }
        self.save(&node, window, cx);
        cx.notify();
    }

    pub(super) fn editor_event(
        &mut self,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.view.editing.clone() else {
            return;
        };
        match event {
            InputEvent::Change => {
                let (value, selection) = {
                    let i = self.editor.read(cx);
                    (i.value(), i.selected_range())
                };
                let now = cx.background_executor().now();
                let Some(page) = self.notes.all.get_mut(&node) else {
                    return;
                };
                let now = now.duration_since(page.opened).as_millis() as u64;
                if page.draft.value() == value.as_ref() {
                    return;
                }
                page.draft.typed(&value, selection, now);
                self.touched(&node, window, cx);
                // What arrived while a word was being composed.
                self.catch_up(&node, window, cx);
                self.show_unit(window, cx);
            }
            // Another app may be in front for a moment.
            InputEvent::Blur if window.is_window_active() => self.stop_writing(window, cx),
            InputEvent::Blur => self.save(&node, window, cx),
            _ => {}
        }
    }

    /// A key while the field has the keyboard and nothing is being composed.
    pub(super) fn write_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(node) = self.view.editing.clone() else {
            return false;
        };
        let m = key.modifiers;
        let command = m.platform || m.control && !cfg!(target_os = "macos");
        let plain = !(m.platform || m.control || m.alt || m.shift);
        let name = key.key.as_str();
        let selection = self.editor.read(cx).selected_range();
        let edge = match name {
            "up" | "down" if plain => self.at_edge(name == "down", cx),
            _ => None,
        };
        let Some(page) = self.notes.all.get_mut(&node) else {
            return false;
        };
        let draft = &mut page.draft;
        draft.moved(selection);
        let before = draft.text().len();
        let mut changed = true;
        match name {
            "escape" => {
                self.stop_writing(window, cx);
                window.focus(&self.focus, cx);
                return true;
            }
            "s" if command => {
                self.save(&node, window, cx);
                return true;
            }
            "z" if command && m.shift => changed = draft.redo(),
            "y" if command && !cfg!(target_os = "macos") => changed = draft.redo(),
            "z" if command => changed = draft.undo(),
            "enter" if plain => {
                if !draft.enter() {
                    return false;
                }
            }
            "backspace" if plain => {
                if !draft.backspace() {
                    return false;
                }
            }
            "tab" if plain || m.shift && !command => {
                if !draft.tab(m.shift) {
                    return false;
                }
            }
            "up" | "down" => {
                let Some(x) = edge else { return false };
                let down = name == "down";
                if !draft.step(down) {
                    return false;
                }
                changed = draft.text().len() != before;
                self.notes.goal = Some(Goal::Line(x, down));
            }
            _ => return false,
        }
        if changed {
            self.touched(&node, window, cx);
        }
        self.show_unit(window, cx);
        true
    }

    /// How far from the left the caret is, if it is on the last line of the
    /// field, or on the first.
    fn at_edge(&self, last: bool, cx: &mut Context<Self>) -> Option<Pixels> {
        let i = self.editor.read(cx);
        if !i.selected_range().is_empty() {
            return None;
        }
        let ((caret, line), text) = (i.cursor_layout()?, i.text_bounds()?);
        let gap = if last {
            text.bottom() - caret.bottom()
        } else {
            caret.top() - text.top()
        };
        (gap < line / 2.).then_some(caret.left())
    }

    /// Runs once the field has been drawn.
    fn drawn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let goal = self.notes.goal.take();
        let follow = std::mem::take(&mut self.notes.follow);
        let Some(node) = self.view.editing.clone() else {
            return;
        };
        if let Some(goal) = goal {
            self.editor.update(cx, |i, cx| {
                let Some(text) = i.text_bounds() else { return };
                let half = i.cursor_layout().map_or(px(11.), |(_, line)| line / 2.);
                let at = match goal {
                    Goal::At(at) => at,
                    Goal::Line(x, true) => point(x, text.top() + half),
                    Goal::Line(x, false) => point(x, text.bottom() - half),
                };
                let (offset, _) = i.index_for_mouse_position(at);
                i.set_selected_range(offset..offset, cx);
            });
        }
        let Some((caret, _)) = self.editor.read(cx).cursor_layout().filter(|_| follow) else {
            return;
        };
        let handle = self.scroll_handle(&column(&node));
        let (view, mut offset) = (handle.bounds(), handle.offset());
        let margin = px(24.);
        if caret.bottom() + margin > view.bottom() {
            offset.y -= caret.bottom() + margin - view.bottom();
        } else if caret.top() - margin < view.top() {
            offset.y = (offset.y + view.top() + margin - caret.top()).min(px(0.));
        } else {
            return;
        }
        handle.set_offset(offset);
        self.redraw_node(&node, cx);
        self.redraw_status(cx);
        let _ = window;
    }

    /// The field, looking like the text it takes the place of.
    pub(super) fn unit_field(&self, kind: Kind, cx: &mut Context<Self>) -> Div {
        let raw = matches!(kind, Kind::Fence | Kind::Table | Kind::Code);
        let (size, line) = match kind {
            Kind::Heading(1) => (20., 28.),
            Kind::Heading(2) => (16., 24.),
            _ if raw => (12.5, 20.),
            _ => (14., 22.),
        };
        let app = cx.weak_entity();
        let drawn = canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let app = app.clone();
                window.defer(cx, move |window, cx| {
                    let _ = app.update(cx, |app, cx| {
                        if app.notes.goal.is_some() || app.notes.follow {
                            app.drawn(window, cx);
                        }
                    });
                });
            },
        );
        div()
            .debug_selector(|| "unit-field".into())
            // The padding of the field.
            .mx(px(-4.))
            .child(
                Textarea::new(&self.editor)
                    .appearance(false)
                    .bordered(false)
                    .with_size(Size::XSmall)
                    .text_size(px(size))
                    .line_height(px(line))
                    .when(raw, |t| t.font_family(self.mono()))
                    .when(matches!(kind, Kind::Heading(_)), |t| {
                        t.font_weight(FontWeight::SEMIBOLD)
                    }),
            )
            .child(drawn.absolute().size_0())
    }

    /// Turns a checkbox over.
    pub(crate) fn tick(
        &mut self,
        node: &NodeId,
        task: Checkbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.draft_page(node, cx) else {
            return;
        };
        // The note may have changed since it was drawn.
        let (units, _) = page.draft.units();
        let there = |u: &lim_core::units::Unit| {
            u.task == Some(task) || u.kind == Kind::Quote && u.range.contains(&task.at)
        };
        if units.iter().any(there) {
            page.draft.tick(task);
            self.touched(node, window, cx);
            self.save(node, window, cx);
            self.show_unit(window, cx);
            cx.notify();
        }
    }

    /// Takes their text, or keeps mine, where both changed the same lines.
    pub(super) fn settle_clash(
        &mut self,
        node: &NodeId,
        i: usize,
        theirs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.notes.all.get_mut(node) {
            page.draft.resolve(i, theirs);
            self.touched(node, window, cx);
            self.show_unit(window, cx);
            cx.notify();
        }
    }

    /// Undo or redo in a note that is not being written in.
    pub(super) fn replay(
        &mut self,
        node: &NodeId,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(page) = self.notes.all.get_mut(node) {
            let done = if back {
                page.draft.undo()
            } else {
                page.draft.redo()
            };
            if done {
                self.save(node, window, cx);
                cx.notify();
            }
        }
    }

    // Saving.

    /// Saves a changed note soon.
    fn touched(&mut self, node: &NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(page) = self.notes.all.get_mut(node) else {
            return;
        };
        if !page.draft.dirty() {
            return;
        }
        let since = now.duration_since(*page.changed.get_or_insert(now));
        let wait = SAVE_AFTER.min(SAVE_EVERY.saturating_sub(since));
        let node = node.clone();
        page.save = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |this, window, cx| this.save(&node, window, cx));
        });
    }

    /// Saves a note now, unless a save is on its way; then it is saved again
    /// after that one.
    pub(super) fn save(&mut self, node: &NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.send_draft(node);
        if matches!(self.backend, Backend::Demo(_)) {
            cx.defer_in(window, |this, window, cx| this.poll(window, cx));
        }
    }

    fn send_draft(&mut self, node: &NodeId) {
        let Some(page) = self.notes.all.get_mut(node) else {
            return;
        };
        let Some((base_revision, markdown)) = page.draft.save() else {
            return;
        };
        page.changed = None;
        page.save = Task::ready(());
        // Without a connection it is sent once there is one.
        let id = self.backend.send(Command::EditNote {
            node: node.clone(),
            base_revision,
            markdown,
        });
        match id {
            Some(id) => drop(self.notes.saves.insert(id, node.clone())),
            None => {
                if let Some(page) = self.notes.all.get_mut(node) {
                    page.draft.saved(false);
                }
            }
        }
    }

    /// The server answered a command: true if it was a save.
    pub(super) fn save_done(
        &mut self,
        command: &lim_proto::CommandId,
        ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(node) = self.notes.saves.remove(command) else {
            return false;
        };
        let Some(page) = self.notes.all.get_mut(&node) else {
            return true;
        };
        page.draft.saved(ok);
        let before = page.draft.revision();
        self.catch_up(&node, window, cx);
        let shown = self.view.cols.iter().any(|c| c.node == node);
        let Some(page) = self.notes.all.get(&node) else {
            return true;
        };
        if ok || page.draft.revision() != before {
            if page.draft.dirty() {
                self.touched(&node, window, cx);
            } else if !shown {
                self.notes.all.remove(&node);
            }
        } else if !shown {
            // Nothing typed is lost: the note comes back with it.
            self.view.show(node);
        }
        true
    }

    /// Takes in what others changed in a note that is or was written in.
    pub(super) fn catch_up(&mut self, node: &NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let writing = self.view.editing.as_ref() == Some(node);
        if writing && self.composing(window, cx) {
            return;
        }
        let Some(note) = replica!(self).note(node) else {
            return;
        };
        let (revision, markdown) = (note.revision, note.markdown.clone());
        let selection = self.editor.read(cx).selected_range();
        let Some(page) = self.notes.all.get_mut(node) else {
            return;
        };
        if page.draft.saving() || page.draft.revision() == revision {
            return;
        }
        if writing {
            page.draft.moved(selection);
        }
        page.draft.arrived(revision, &markdown);
        if writing {
            self.show_unit(window, cx);
        }
        self.redraw_node(node, cx);
    }

    /// After anything arrived, or columns were closed.
    pub(super) fn tend_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let nodes: Vec<_> = self.notes.all.keys().cloned().collect();
        for node in nodes {
            self.catch_up(&node, window, cx);
            if self.view.cols.iter().any(|c| c.node == node) {
                continue;
            }
            if self.view.editing.as_ref() == Some(&node) {
                self.stop_writing(window, cx);
            }
            self.save(&node, window, cx);
            if self
                .notes
                .all
                .get(&node)
                .is_some_and(|p| !p.draft.dirty() && !p.draft.saving())
            {
                self.notes.all.remove(&node);
            }
        }
    }

    /// The connection was given up along with the saves on it.
    pub(super) fn drop_saves(&mut self) {
        self.notes.saves.clear();
        for page in self.notes.all.values_mut() {
            page.draft.saved(false);
        }
    }

    /// Saves what is left when the app quits, and waits for a moment.
    pub(super) fn save_all(&mut self, cx: &mut Context<Self>) -> impl Future<Output = ()> + use<> {
        if let Some(node) = self.view.editing.take()
            && let Some(page) = self.notes.all.get_mut(&node)
        {
            page.draft.leave();
        }
        let nodes: Vec<_> = self.notes.all.keys().cloned().collect();
        for node in nodes {
            self.send_draft(&node);
        }
        let waiting = !self.notes.saves.is_empty();
        cx.background_executor()
            .timer(Duration::from_millis(if waiting { 80 } else { 0 }))
    }
}
