//! The virtualized transcript and the selection over it.

use std::ops::Range;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Copy, Textarea};
use gpui_kit::component::text::{RangeHighlight, TextView, TextViewState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_core::Replica;
use lim_proto::{
    Item, ItemBody, ItemId, Job, JobState, LineKind, NodeId, Role, ToolContent, ToolStatus,
    split_attachments,
};

use super::jobs::state_word;
use super::menu::Target;
use super::{App, replica};
use crate::fold;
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

/// The transcript a column shows: the agent's own, or a subagent's.
pub(super) fn items_of<'a>(replica: &'a Replica, col: &Col) -> &'a [Item] {
    match &col.view {
        View::Job(job) => replica.job_items(&col.node, job),
        _ => replica.items(&col.node),
    }
}

impl App {
    /// Tells the list about items added at either end.
    fn transcript(&mut self, col: &Col) -> ListState {
        let items = items_of(replica!(self), col);
        let (first, len) = (items.first().map(|i| i.id.clone()), items.len());
        let t = self.lists.entry(col.clone()).or_insert_with(|| {
            let list = ListState::new(len, ListAlignment::Top, px(400.));
            list.set_follow_mode(FollowMode::Tail);
            Transcript {
                list,
                first: first.clone(),
            }
        });
        let have = t.list.item_count();
        if t.first == first && len > have {
            // What is said now may fold the calls before it.
            let from = fold::start(items, have);
            t.list.splice(from..have, len - from);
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
        if let Some(s) = self
            .selection
            .as_mut()
            .filter(|s| s.chat.node == *id && s.chat.view == View::Main)
        {
            s.anchor.0 += added;
            s.head.0 += added;
        }
    }

    /// The parsed text of a message, with its share of the selection painted.
    fn text(
        &mut self,
        col: &Col,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TextViewState>> {
        let item = items_of(replica!(self), col).get(ix)?;
        // The images a message ends with are drawn under it. They are at the end,
        // so offsets into what is left are offsets into the whole.
        let source = match &item.body {
            ItemBody::Message {
                role: Role::User, ..
            } => split_attachments(item.body.text()).0,
            body => body.text(),
        };
        let key = (col.node.clone(), item.id.clone());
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
            .filter(|s| s.chat == *col)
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

    fn toggle_item(&mut self, col: &Col, item: ItemId, cx: &mut Context<Self>) {
        let st = self.view.state_mut(col);
        if !st.expanded.remove(&item) {
            st.expanded.insert(item);
        }
        if let Some(t) = self.lists.get(col) {
            t.list.remeasure();
        }
        cx.notify();
    }

    /// Calls still going are never folded away.
    fn live(&self, node: &NodeId) -> impl Fn(&Item) -> bool {
        let jobs = replica!(self).jobs(node);
        move |item| {
            fold::running(item)
                || jobs
                    .iter()
                    .any(|j| j.running() && j.item.as_ref() == Some(&item.id))
        }
    }

    /// Whether the run behind `message` shows. `o` flips it along with every output.
    fn unfolded(&self, col: &Col, message: &ItemId) -> bool {
        let st = self.view.state(col);
        st.expanded.contains(message) != st.expand_all
    }

    /// The number beside a message: how many calls and thoughts led up to it.
    fn gutter(&self, col: &Col, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette;
        let items = items_of(replica!(self), col);
        let run = fold::run(items, self.live(&col.node), ix);
        if run.is_empty() {
            return None;
        }
        let jobs = replica!(self).jobs(&col.node);
        let failed = run
            .iter()
            .filter(|item| {
                matches!(&item.body, ItemBody::Tool(c) if c.status == ToolStatus::Failed)
                    || jobs
                        .iter()
                        .any(|j| j.state == JobState::Failed && j.item.as_ref() == Some(&item.id))
            })
            .count();
        let mut about = fold::summary(&run);
        if failed > 0 {
            about = format!("{about} · {failed} failed");
        }
        let id = items[ix].id.clone();
        let open = self.unfolded(col, &id);
        let user = matches!(
            items[ix].body,
            ItemBody::Message {
                role: Role::User,
                ..
            }
        );
        let color = match (failed > 0, open) {
            (true, _) => p.bad,
            (false, true) => p.ink,
            (false, false) => p.ink3.opacity(0.7),
        };
        let at = col.clone();
        Some(
            div()
                .id(SharedString::from(format!("fold-{id}")))
                .test_support()
                .absolute()
                .left_0()
                // Level with the first line of the message.
                .top(px(if user { 10. } else { 0. }))
                .w(px(if user { 11. } else { 18. }))
                .flex()
                .justify_end()
                .cursor_pointer()
                .text_size(px(11.))
                .line_height(px(22.))
                .text_color(color)
                .hover(|d| d.text_color(if failed > 0 { p.bad } else { p.ink }))
                .child(run.len().to_string())
                .tooltip(move |window, cx| Tooltip::new(about.clone()).build(window, cx))
                // Not the start of a text selection.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_item(&at, id.clone(), cx)))
                .into_any_element(),
        )
    }

    /// A tool call or a thought: one muted line, with the rest on demand.
    fn aside(&self, col: &Col, item: &Item, cx: &mut Context<Self>) -> Div {
        let p = self.colors(&col.node);
        let st = self.view.state(col);
        // The subagent or background command this line started.
        let job = replica!(self)
            .jobs(&col.node)
            .iter()
            .find(|j| j.item.as_ref() == Some(&item.id));
        // Its call is over long before it is.
        let tail = job.is_some_and(Job::running);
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
        let mark = match job {
            Some(j) if j.state != JobState::Done => Some((
                state_word(j.state),
                if j.state == JobState::Failed {
                    p.bad
                } else {
                    p.ink3
                },
            )),
            _ => mark,
        };
        let view = job.map(|j| {
            let (node, job) = (col.node.clone(), j.id.clone());
            div()
                .id(SharedString::from(format!("view-{}", item.id)))
                .test_support()
                .flex_none()
                .cursor_pointer()
                .text_color(p.accent)
                .child("view")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let before = this.position();
                    this.view.show_job(node.clone(), job.clone());
                    this.reveal(before);
                    cx.notify();
                }))
        });
        let has_more = match &item.body {
            ItemBody::Tool(call) => !call.content.is_empty(),
            _ => true,
        };
        let twisty = match (has_more, open) {
            (false, _) => "·",
            (true, false) => "▸",
            (true, true) => "▾",
        };
        let (at, iid) = (col.clone(), item.id.clone());
        let line = div()
            .id(SharedString::from(format!("aside-{}", item.id)))
            .flex()
            .items_center()
            .gap(px(6.))
            .when(has_more, |d| {
                d.cursor_pointer().on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_item(&at, iid.clone(), cx)),
                )
            })
            .child(div().flex_none().w(px(10.)).child(twisty))
            .child(div().min_w_0().truncate().child(label))
            .children(mark.map(|(m, color)| div().flex_none().text_color(color).child(m)))
            .children(view);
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
                                    .children(
                                        if tail {
                                            last_lines(output)
                                        } else {
                                            clip(output)
                                        }
                                        .into_iter()
                                        .map(|l| div().child(l)),
                                    )
                                    .children(exit_code.filter(|c| *c != 0).map(|c| {
                                        div().text_color(p.bad).child(format!("exit {c}"))
                                    }))
                            }
                            ToolContent::Diff(diff) => {
                                let lines: Vec<_> = diff
                                    .hunks
                                    .iter()
                                    .flat_map(|h| &h.lines)
                                    .take(OUTPUT_LINES * 2)
                                    .map(|l| (l.kind, l.text.as_str()))
                                    .collect();
                                let theme = &cx.theme().highlight_theme;
                                let styles = self.syntax.diff(&diff.path, &lines, theme, self.dark);
                                block()
                                    .font_family(self.mono())
                                    .child(div().text_color(p.ink).child(diff.path.clone()))
                                    .children(lines.iter().zip(styles.iter()).map(
                                        |((kind, text), styles)| {
                                            div()
                                                .whitespace_nowrap()
                                                .when(*kind == LineKind::Add, |d| d.bg(p.add))
                                                .when(*kind == LineKind::Remove, |d| d.bg(p.del))
                                                .child(
                                                    StyledText::new((*text).to_owned())
                                                        .with_highlights(styles.clone()),
                                                )
                                        },
                                    ))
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

    /// What a turn changed, under the last thing said in it.
    fn turn_foot(&self, col: &Col, ix: usize, cx: &mut Context<Self>) -> Option<Div> {
        if col.view != View::Main {
            return None;
        }
        let replica = replica!(self);
        let items = items_of(replica, col);
        let id = items.get(ix)?.turn.as_ref()?;
        if items[ix + 1..].iter().any(|i| i.turn.as_ref() == Some(id)) {
            return None;
        }
        let turns = replica.content(&col.node)?.turns();
        let turn = turns.iter().rev().find(|t| t.id == *id)?;
        let took = turn.ended_at?.0 - turn.started_at.0;
        if turn.files.is_empty() {
            return None;
        }
        let p = self.colors(&col.node);
        let count = |kind| {
            let lines = turn.files.iter().flat_map(|f| &f.hunks);
            lines
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == kind)
                .count()
        };
        let (added, removed) = (count(LineKind::Add), count(LineKind::Remove));
        let files = match turn.files.len() {
            1 => "1 file changed".to_owned(),
            n => format!("{n} files changed"),
        };
        let node = col.node.clone();
        let review = div()
            .id(SharedString::from(format!("review-{id}")))
            .test_support()
            .debug_selector(|| format!("review-{id}"))
            .ml_auto()
            .flex_none()
            .cursor_pointer()
            .text_color(p.accent)
            .font_weight(FontWeight::SEMIBOLD)
            .child("Review")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let before = this.position();
                this.view.show_view(node.clone(), View::Review);
                this.run(Vec::new(), window, cx);
                this.reveal(before);
                cx.notify();
            }));
        Some(
            div()
                .flex()
                .max_w(px(540.))
                .mx(px(24.))
                .mb(px(18.))
                .gap(px(10.))
                .text_size(px(12.))
                .text_color(p.ink2)
                .child(files)
                .when(added > 0, |d| {
                    d.child(div().text_color(p.plus).child(format!("+{added}")))
                })
                .when(removed > 0, |d| {
                    d.child(div().text_color(p.bad).child(format!("\u{2212}{removed}")))
                })
                .child(crate::fold::took(took))
                .child(review),
        )
    }

    fn message(&mut self, col: &Col, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let id = &col.node;
        let p = self.colors(id);
        // Reaching the top asks for what came before.
        if ix == 0 && replica!(self).content(id).is_some_and(|c| c.more_before()) {
            let id = id.clone();
            let app = cx.entity();
            cx.defer(move |cx| app.update(cx, |app, _| app.backend.page(&id)));
        }
        let Some(item) = items_of(replica!(self), col).get(ix) else {
            return div().into_any_element();
        };
        // Tool calls and thoughts are one muted line; `None` for those.
        let role = match &item.body {
            ItemBody::Message { role, .. } => Some(*role),
            _ => None,
        };
        let (pressed, dragged) = (col.clone(), col.clone());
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
            let items = items_of(replica!(self), col);
            let folded = fold::behind(items, self.live(id), ix).map(|at| items[at].id.clone());
            let item = item.clone();
            return match folded {
                Some(message) if !self.unfolded(col, &message) => row.into_any_element(),
                // A rule ties an opened run to the message it leads up to.
                Some(_) => row
                    .child(
                        div()
                            .border_l_2()
                            .border_color(p.edge)
                            .pl(px(8.))
                            .pb(px(8.))
                            .child(self.aside(col, &item, cx)),
                    )
                    .into_any_element(),
                None => row
                    .pb(px(8.))
                    .child(self.aside(col, &item, cx))
                    .into_any_element(),
            };
        };
        let images = match role {
            Role::User => split_attachments(item.body.text()).1,
            _ => Vec::new(),
        };
        let images = images.into_iter().map(str::to_owned).collect();
        let asked = col.clone();
        let row = row
            .relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let target = Target::Message(asked.clone(), ix);
                    this.open_menu(target, event.position, window, cx);
                }),
            )
            .children(self.gutter(col, ix, cx));
        let Some(text) = self.text(col, ix, cx) else {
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
                    .markdown_extensions(self.extensions(id, cx))
                    .selectable(false),
            )
            .children(self.pictures(images));
        if role == Role::User {
            row.pt(px(8.)).pb(px(12.)).child(
                prose
                    .max_w(px(564.))
                    .mx(px(-12.))
                    .pl(px(9.))
                    .pr(px(12.))
                    .py(px(2.))
                    .border_l_3()
                    .border_color(p.accent)
                    .font_weight(FontWeight::MEDIUM),
            )
        } else {
            row.pb(px(8.)).child(prose)
        }
        .into_any_element()
    }

    /// The source position under `point` in message `ix`, clamped to its start or end.
    fn hit(&self, col: &Col, ix: usize, point: Point<Pixels>, cx: &App_) -> Option<Pos> {
        let item = items_of(replica!(self), col).get(ix)?;
        let len = item.body.text().len();
        let offset = self
            .texts
            .get(&(col.node.clone(), item.id.clone()))
            .and_then(|t| t.state.read(cx).source_offset_for_point(point))
            .map(|hit| hit.offset());
        let offset = offset.unwrap_or_else(|| {
            let row = self.lists.get(col).and_then(|t| t.list.bounds_for_item(ix));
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
        col: &Col,
        ix: usize,
        point: Point<Pixels>,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self.hit(col, ix, point, cx) else {
            return;
        };
        self.selection = Some(match self.selection.take() {
            Some(s) if extend && s.chat == *col => Selection { head: pos, ..s },
            _ => Selection {
                chat: col.clone(),
                anchor: pos,
                head: pos,
            },
        });
        self.selecting = true;
        cx.notify();
    }

    fn drag(&mut self, col: &Col, ix: usize, point: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let Some(pos) = self.hit(col, ix, point, cx) else {
            return;
        };
        // Dragging near the top or bottom edge scrolls.
        if let Some(t) = self.lists.get(col) {
            let view = t.list.viewport_bounds();
            if point.y < view.top() + px(32.) {
                t.list.scroll_by(px(-20.));
            } else if point.y > view.bottom() - px(32.) {
                t.list.scroll_by(px(20.));
            }
        }
        if let Some(s) = self.selection.as_mut().filter(|s| s.chat == *col) {
            s.head = pos;
            cx.notify();
        }
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let s = self.selection.as_ref().filter(|s| !s.is_empty())?;
        let items = items_of(replica!(self), &s.chat);
        let live = self.live(&s.chat.node);
        // What is folded away is not copied.
        Some(s.text(items, |ix| {
            fold::behind(items, &live, ix).is_some_and(|at| !self.unfolded(&s.chat, &items[at].id))
        }))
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

    /// The list of a transcript, or `empty` in its place.
    pub(super) fn messages(&mut self, col: &Col, empty: &str, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let view = cx.entity();
        let state = self.transcript(col);
        let at = col.clone();
        let replica = replica!(self);
        let content = replica.content(&col.node);
        if !items_of(replica, col).is_empty() {
            let messages = list(state, move |ix, _, cx| {
                view.update(cx, |app, cx| match app.turn_foot(&at, ix, cx) {
                    Some(foot) => div()
                        .w_full()
                        .child(app.message(&at, ix, cx))
                        .child(foot)
                        .into_any_element(),
                    None => app.message(&at, ix, cx),
                })
            })
            .size_full();
            return div().flex_1().min_h_0().pt(px(12.)).child(messages);
        }
        // Everything loaded so far may be a subagent's.
        if content.is_some_and(|c| c.more_before()) {
            let id = col.node.clone();
            let app = cx.entity();
            cx.defer(move |cx| app.update(cx, |app, _| app.backend.page(&id)));
        }
        let text = if content.is_none() {
            "Loading..."
        } else {
            empty
        };
        div()
            .flex_1()
            .min_h_0()
            .px(px(24.))
            .pt(px(12.))
            .text_color(p.ink3)
            .child(text.to_owned())
    }

    pub(super) fn chat(
        &mut self,
        col: &Col,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &col.node;
        let p = self.colors(id);
        let input = self.input(id, window, cx);
        let body = self.messages(col, "No messages yet.", cx);
        let focused = input.focus_handle(cx).is_focused(window);
        let thumbnails = self.thumbnails(&Some(id.clone()), cx);
        let around = div().flex_1().min_h_0().flex().flex_col();
        self.takes_images(around, Some(id.clone()), cx)
            .child(body)
            .children(self.agent_line(id, column, cx))
            .children(self.pinned(id, column, cx))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .px(px(14.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(if focused { p.accent } else { p.edge })
                    .children(thumbnails)
                    .child(
                        Textarea::new(&input)
                            .appearance(false)
                            .max_w(px(620.))
                            .text_size(px(14.)),
                    )
                    .children(self.slash_above(id, window, cx)),
            )
            .into_any_element()
    }
}

use gpui_kit::App as App_;

/// The end of a command's output, which is what is new while it runs.
fn last_lines(text: &str) -> Vec<String> {
    let total = text.lines().count();
    let cut = total.saturating_sub(OUTPUT_LINES);
    (cut > 0)
        .then(|| format!("... {cut} earlier lines"))
        .into_iter()
        .chain(text.lines().skip(cut).map(str::to_owned))
        .collect()
}
