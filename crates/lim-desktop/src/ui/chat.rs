//! The virtualized transcript and the selection over it.

use std::ops::Range;

use gpui_kit::component::input::{Copy, Textarea};
use gpui_kit::component::text::{RangeHighlight, TextView, TextViewState};
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{Item, ItemBody, ItemId, LineKind, NodeId, Role, ToolContent, ToolStatus};

use super::{App, hint, replica};
use crate::mermaid;
use crate::selection::{Pos, Selection};
use crate::view_state::{Col, View};

/// The list of a chat and what it was last built from.
pub(super) struct Transcript {
    pub list: ListState,
    first: Option<ItemId>,
}

pub(super) struct Text {
    pub state: Entity<TextViewState>,
    /// What `state` was given.
    source: String,
    highlighted: Option<Range<usize>>,
}

/// Lines of tool output shown before the rest is cut.
const OUTPUT_LINES: usize = 20;

impl App {
    /// Tells the list about items added at either end.
    fn transcript(&mut self, id: &NodeId) -> ListState {
        let items = replica!(self).items(id);
        let (first, len) = (items.first().map(|i| i.id.clone()), items.len());
        let t = self.lists.entry(id.clone()).or_insert_with(|| {
            let list = ListState::new(len, ListAlignment::Top, px(400.));
            list.set_follow_mode(FollowMode::Tail);
            Transcript {
                list,
                first: first.clone(),
            }
        });
        let have = t.list.item_count();
        if t.first == first && len > have {
            t.list.splice(have..have, len - have);
        } else if t.first != first && len > have && have > 0 {
            // Older items paged in.
            t.list.splice(0..0, len - have);
        } else if t.first != first || len != have {
            t.list.reset(len);
            t.list.set_follow_mode(FollowMode::Tail);
        }
        t.first = first;
        t.list.clone()
    }

    /// Older items went in front; what is selected moves down with them.
    pub(super) fn paged(&mut self, id: &NodeId, added: usize) {
        if let Some(s) = self.selection.as_mut().filter(|s| s.chat == *id) {
            s.anchor.0 += added;
            s.head.0 += added;
        }
    }

    /// The parsed text of a message, with its share of the selection painted.
    fn text(
        &mut self,
        id: &NodeId,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TextViewState>> {
        let item = replica!(self).items(id).get(ix)?;
        let source = item.body.text();
        let key = (id.clone(), item.id.clone());
        let text = self.texts.entry(key).or_insert_with(|| Text {
            state: cx.new(|cx| TextViewState::markdown(source, cx).hit_testable(true)),
            source: source.to_owned(),
            highlighted: None,
        });
        if text.source != source {
            // Streaming appends; anything else is parsed again.
            match source.strip_prefix(text.source.as_str()) {
                Some(more) => text.state.update(cx, |t, cx| t.push_str(more, cx)),
                None => {
                    text.state =
                        cx.new(|cx| TextViewState::markdown(source, cx).hit_testable(true));
                    text.highlighted = None;
                }
            }
            text.source = source.to_owned();
        }
        let want = self
            .selection
            .as_ref()
            .filter(|s| s.chat == *id)
            .and_then(|s| s.range_in(ix, source.len()));
        if want != text.highlighted {
            let color = self.palette.here.opacity(0.25);
            let range = want.clone();
            let done = text.state.update(cx, |state, cx| {
                let highlight = match range {
                    // `None` while the parse is still catching up; tried again next frame.
                    Some(r) => vec![RangeHighlight::new(
                        state.rendered_text().range_for_source(r)?,
                        color,
                    )],
                    None => Vec::new(),
                };
                state.set_range_highlights(highlight, cx).ok()
            });
            if done.is_some() {
                text.highlighted = want;
            }
        }
        Some(text.state.clone())
    }

    fn toggle_item(&mut self, id: &NodeId, item: ItemId, cx: &mut Context<Self>) {
        let col = Col {
            node: id.clone(),
            view: View::Main,
        };
        let st = self.view.state_mut(&col);
        if !st.expanded.remove(&item) {
            st.expanded.insert(item);
        }
        if let Some(t) = self.lists.get(id) {
            t.list.remeasure();
        }
        cx.notify();
    }

    /// A tool call or a thought: one muted line, with the rest on demand.
    fn aside(&self, id: &NodeId, item: &Item, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let col = Col {
            node: id.clone(),
            view: View::Main,
        };
        let st = self.view.state(&col);
        // A set entry flips what `o` chose for all.
        let open = st.expanded.contains(&item.id) != st.expand_all;
        let (label, mark) = match &item.body {
            ItemBody::Tool(call) => (
                call.title.clone(),
                match call.status {
                    ToolStatus::Pending | ToolStatus::Running => Some(("running", p.ink3)),
                    ToolStatus::Failed => Some(("failed", p.bad)),
                    ToolStatus::Done => None,
                },
            ),
            _ => ("Thought".to_owned(), None),
        };
        let has_more = match &item.body {
            ItemBody::Tool(call) => !call.content.is_empty(),
            _ => true,
        };
        let twisty = match (has_more, open) {
            (false, _) => "·",
            (true, false) => "▸",
            (true, true) => "▾",
        };
        let (node, iid) = (id.clone(), item.id.clone());
        let line = div()
            .id(SharedString::from(format!("aside-{}", item.id)))
            .flex()
            .items_center()
            .gap(px(6.))
            .when(has_more, |d| {
                d.cursor_pointer().on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_item(&node, iid.clone(), cx)),
                )
            })
            .child(div().flex_none().w(px(10.)).child(twisty))
            .child(div().min_w_0().truncate().child(label))
            .children(mark.map(|(m, color)| div().flex_none().text_color(color).child(m)));
        let block = || {
            div()
                .mt(px(4.))
                .ml(px(16.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .bg(p.raised)
                .text_color(p.ink2)
                .line_height(px(18.))
                .overflow_hidden()
        };
        let clip = |text: &str| {
            let total = text.lines().count();
            let mut shown: Vec<_> = text.lines().take(OUTPUT_LINES).map(str::to_owned).collect();
            if total > OUTPUT_LINES {
                shown.push(format!("... {} more lines", total - OUTPUT_LINES));
            }
            shown
        };
        let mut more = Vec::new();
        if open {
            match &item.body {
                ItemBody::Thought { text } => more.push(block().child(text.clone())),
                ItemBody::Tool(call) => {
                    for content in &call.content {
                        more.push(match content {
                            ToolContent::Text { text } => {
                                block().children(clip(text).into_iter().map(|l| div().child(l)))
                            }
                            ToolContent::Command {
                                command,
                                exit_code,
                                output,
                            } => {
                                block()
                                    .font_family(self.mono())
                                    .child(div().text_color(p.ink).child(format!("$ {command}")))
                                    .children(clip(output).into_iter().map(|l| div().child(l)))
                                    .children(exit_code.filter(|c| *c != 0).map(|c| {
                                        div().text_color(p.bad).child(format!("exit {c}"))
                                    }))
                            }
                            ToolContent::Diff(diff) => {
                                let lines = diff.hunks.iter().flat_map(|h| &h.lines);
                                block()
                                    .font_family(self.mono())
                                    .child(div().text_color(p.ink).child(diff.path.clone()))
                                    .children(lines.take(OUTPUT_LINES * 2).map(|l| {
                                        div()
                                            .whitespace_nowrap()
                                            .when(l.kind == LineKind::Add, |d| d.bg(p.add))
                                            .when(l.kind == LineKind::Remove, |d| d.bg(p.del))
                                            .child(l.text.clone())
                                    }))
                            }
                        });
                    }
                }
                ItemBody::Message { .. } => {}
            }
        }
        div()
            .text_size(px(12.))
            .text_color(p.ink3)
            .child(line)
            .children(more)
    }

    fn message(&mut self, id: &NodeId, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        // Reaching the top asks for what came before.
        if ix == 0 && replica!(self).content(id).is_some_and(|c| c.more_before()) {
            let id = id.clone();
            let app = cx.entity();
            cx.defer(move |cx| app.update(cx, |app, _| app.backend.page(&id)));
        }
        let Some(item) = replica!(self).items(id).get(ix) else {
            return div().into_any_element();
        };
        // Tool calls and thoughts are one muted line; `None` for those.
        let role = match &item.body {
            ItemBody::Message { role, .. } => Some(*role),
            _ => None,
        };
        let (pressed, dragged) = (id.clone(), id.clone());
        let row = div()
            .id(("message", ix))
            .w_full()
            .px(px(24.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // Clicking a message focuses its text view. Take the focus back, or
                    // the keys stop working once that row scrolls out of the list.
                    window.focus(&this.focus, cx);
                    this.press(&pressed, ix, event.position, event.modifiers.shift, cx)
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.drag(&dragged, ix, event.position, cx)
                }
            }));
        let Some(role) = role else {
            let item = item.clone();
            return row
                .pb(px(8.))
                .child(self.aside(id, &item, cx))
                .into_any_element();
        };
        let Some(text) = self.text(id, ix, cx) else {
            return row.into_any_element();
        };
        let prose = div()
            .max_w(px(540.))
            .cursor_text()
            .text_size(px(14.))
            .line_height(px(22.))
            .font_family(self.read_font())
            .child(
                TextView::new(&text)
                    .markdown_extensions(mermaid::extensions(self.dark))
                    .selectable(false),
            );
        if role == Role::User {
            row.pt(px(8.)).pb(px(12.)).child(
                prose
                    .max_w(px(564.))
                    .mx(px(-12.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(p.raised),
            )
        } else {
            row.pb(px(8.)).child(prose)
        }
        .into_any_element()
    }

    /// The source position under `point` in message `ix`, clamped to its start or end.
    fn hit(&self, id: &NodeId, ix: usize, point: Point<Pixels>, cx: &App_) -> Option<Pos> {
        let item = replica!(self).items(id).get(ix)?;
        let len = item.body.text().len();
        let offset = self
            .texts
            .get(&(id.clone(), item.id.clone()))
            .and_then(|t| t.state.read(cx).source_offset_for_point(point))
            .map(|hit| hit.offset());
        let offset = offset.unwrap_or_else(|| {
            let row = self.lists.get(id).and_then(|t| t.list.bounds_for_item(ix));
            match row {
                Some(row) if point.y > row.center().y => len,
                _ => 0,
            }
        });
        Some((ix, offset))
    }

    /// A click starts a selection; a shift-click extends it, however far you have scrolled.
    fn press(
        &mut self,
        id: &NodeId,
        ix: usize,
        point: Point<Pixels>,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self.hit(id, ix, point, cx) else {
            return;
        };
        self.selection = Some(match self.selection.take() {
            Some(s) if extend && s.chat == *id => Selection { head: pos, ..s },
            _ => Selection {
                chat: id.clone(),
                anchor: pos,
                head: pos,
            },
        });
        self.selecting = true;
        cx.notify();
    }

    fn drag(&mut self, id: &NodeId, ix: usize, point: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let Some(pos) = self.hit(id, ix, point, cx) else {
            return;
        };
        // Dragging near the top or bottom edge scrolls.
        if let Some(t) = self.lists.get(id) {
            let view = t.list.viewport_bounds();
            if point.y < view.top() + px(32.) {
                t.list.scroll_by(px(-20.));
            } else if point.y > view.bottom() - px(32.) {
                t.list.scroll_by(px(20.));
            }
        }
        if let Some(s) = self.selection.as_mut().filter(|s| s.chat == *id) {
            s.head = pos;
            cx.notify();
        }
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let s = self.selection.as_ref().filter(|s| !s.is_empty())?;
        Some(s.text(replica!(self).items(&s.chat)))
    }

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.copy_terminal_selection(cx) {
            return;
        }
        match self.selected_text() {
            Some(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            // Let gpui-kit copy what is selected in the note.
            None => cx.propagate(),
        }
    }

    pub(super) fn chat(
        &mut self,
        col: &Col,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let id = &col.node;
        let input = self.input(id, window, cx);
        let view = cx.entity();
        let state = self.transcript(id);
        let node = id.clone();
        let replica = replica!(self);
        let body = if !replica.items(id).is_empty() {
            let messages = list(state, move |ix, _, cx| {
                view.update(cx, |app, cx| app.message(&node, ix, cx))
            })
            .size_full();
            div().flex_1().min_h_0().pt(px(12.)).child(messages)
        } else {
            let text = if replica.content(id).is_none() {
                "Loading..."
            } else {
                "No messages yet."
            };
            div()
                .flex_1()
                .min_h_0()
                .px(px(24.))
                .pt(px(12.))
                .text_color(p.ink3)
                .child(text)
        };
        let focused = input.focus_handle(cx).is_focused(window);
        let tip = if focused {
            hint("Enter", "send, Shift-Enter new line, Esc back", p)
        } else {
            hint("i", "type a message", p)
        };
        let on = self.view.act == Some(column);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(body)
            .children(self.agent_line(id))
            .children(self.pinned(id, column, cx))
            .child(
                div()
                    .flex_none()
                    .max_w(px(652.))
                    .px(px(16.))
                    .pb(px(8.))
                    .child(Textarea::new(&input))
                    // The hint keeps its line so that the field does not jump.
                    .child(div().h(px(20.)).pt(px(4.)).when(on, |d| d.child(tip))),
            )
            .into_any_element()
    }
}

use gpui_kit::App as App_;
