//! A note: rendered markdown with margin comments, and a field in the place of
//! the unit being written in (see `writing.rs`). Files and artifacts are shown here too, read only.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_core::units::{Kind, Task, Unit};
use lim_proto::{Actor, NodeId, NodeKind};

use super::menu::Target;
use super::threads::Card;
use super::{App, replica};
use crate::keys::Ctx;
use crate::margin::{Margin, unit_of};
use crate::view_state::{Col, Writing, comments};

impl App {
    pub(super) fn who(&self, author: &Actor) -> String {
        match author {
            Actor::User => "You".into(),
            Actor::Agent { node } => {
                let node = replica!(self).node(node);
                node.map_or_else(|| "Agent".into(), |n| n.title.clone())
            }
            Actor::System => "Lim".into(),
        }
    }

    /// A comment and its replies, as the margin shows them.
    pub(super) fn thread(&self, c: &lim_proto::Comment) -> Div {
        let p = self.palette;
        let bold = |t: String| {
            div()
                .text_color(p.ink)
                .font_weight(FontWeight::SEMIBOLD)
                .child(t)
        };
        div()
            .mb(px(8.))
            .child(bold(self.who(&c.author)))
            .child(c.text.clone())
            .children(c.replies.iter().map(|r| {
                div()
                    .mt(px(6.))
                    .child(bold(self.who(&r.author)))
                    .child(r.text.clone())
            }))
    }

    pub(super) fn note(&mut self, col: &Col, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let id = col.node.clone();
        let scroll = self.scroll_handle(col);
        let replica = replica!(self);
        let node = replica.node(&id);
        let loaded = replica.content(&id).is_some();
        let markdown = replica.note(&id).map_or("", |n| &n.markdown);
        let container = div()
            .id("note")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&scroll)
            .px(px(24.))
            .pt(px(12.))
            .pb(px(40.));
        if let Some(NodeKind::File { .. } | NodeKind::Artifact { .. }) = node.map(|n| &n.kind) {
            // A minified page is one line of megabytes: only its start is drawn.
            let lines = markdown.lines().take(2000).map(|l| {
                div().whitespace_nowrap().child(if l.is_empty() {
                    " ".into()
                } else {
                    l.chars().take(2000).collect::<String>()
                })
            });
            return container
                .overflow_x_scroll()
                .font_family(self.mono())
                .text_size(px(12.5))
                .line_height(px(20.))
                .when(!loaded, |d| d.child("Loading..."))
                .children(lines)
                .into_any_element();
        }
        // A draft is ahead of what is saved.
        let page = self.notes.all.get(&id);
        let (margin, field_at) = match page {
            Some(page) => {
                let (units, at) = page.draft.units();
                let comments = replica.content(&id).map_or(&[][..], |c| c.comments());
                let pinned = at.map(|at| (at, page.pinned.as_slice()));
                (
                    Some(Margin::of(page.draft.text(), units, comments, pinned)),
                    at,
                )
            }
            None => (Margin::new(replica, &id), None),
        };
        let markdown = margin.as_ref().map_or("", |m| m.markdown);
        let clashes = page.map_or(&[][..], |p| p.draft.clashes());
        // A note that does not start with a title shows the node's.
        let titled = margin
            .as_ref()
            .and_then(|m| m.units.first())
            .is_some_and(|u| u.kind == Kind::Heading(1));
        let name = node.map(|n| n.title.clone()).unwrap_or_default();
        let units = margin.as_ref().map_or(&[][..], |m| &m.units);
        let empty = units.is_empty();
        let rail = margin.as_ref().is_some_and(Margin::has_comments);
        let shown = self.view.state(col).resolved;
        // The thread the keys act on.
        let picked = (on && self.view.ctx(replica!(self)) == Ctx::Note)
            .then(|| self.view.comment_at_cursor(replica!(self)))
            .flatten()
            .map(|c| c.id.clone());
        let mut cards = 0;
        // Found again each time, as the note may change under it.
        let writing = match self.writing() {
            Some(Writing::Block { node, anchor, .. }) if *node == id => {
                Some(unit_of(markdown, units, anchor))
            }
            _ => None,
        };
        let cursor = self.view.state(col).cursor;
        let mut rows = Vec::new();
        for (j, unit) in units.iter().enumerate() {
            let next = units.get(j + 1);
            let tight = unit.kind == Kind::Item
                && next.is_some_and(|n| {
                    n.kind == Kind::Item
                        && markdown[unit.range.end..n.range.start].trim_matches('\r') == "\n"
                });
            let here: Vec<_> = margin.iter().flat_map(|m| m.comments(j)).collect();
            let here: Vec<_> = here
                .into_iter()
                .map(|c| {
                    let card = Card {
                        col,
                        stop: j,
                        n: cards,
                        picked: picked.as_ref() == Some(&c.id),
                        quoted: false,
                    };
                    cards += 1;
                    self.card(&card, c, cx).into_any_element()
                })
                .collect();
            let body = div()
                .ml(px(18. * unit.depth as f32))
                .when(matches!(unit.kind, Kind::Heading(2..)), |d| d.pt(px(12.)))
                .map(|d| {
                    let source = &markdown[unit.range.clone()];
                    if field_at != Some(j) {
                        return d.child(self.unit(&id, j, unit, source, cx));
                    }
                    let drawing = source
                        .trim_start_matches(['`', '~', ' '])
                        .starts_with("mermaid");
                    d.child(self.unit_field(unit.kind, cx))
                        .when(unit.kind == Kind::Fence && drawing, |d| {
                            d.child(self.unit(&id, j, unit, source, cx))
                        })
                })
                .children(clashes.iter().enumerate().filter_map(|(n, clash)| {
                    let last = next.is_none_or(|n| clash.mine.start < n.range.start);
                    let first = j == 0 || clash.mine.start >= unit.range.start;
                    (last && first).then(|| self.clash(&id, n, &clash.theirs, cx))
                }))
                .when(writing == Some(Some(j)), |d| {
                    d.child(div().py(px(6.)).child(self.comment_field(false, cx)))
                });
            let side = rail.then(|| div().flex_none().w(px(180.)).children(here));
            rows.push(
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap(px(20.))
                    .mb(px(if tight { 2. } else { 12. }))
                    .child(self.stop(col, j, on && j == cursor, body, cx))
                    .children(side),
            );
        }
        // What is not beside its text is listed under the note.
        let lost = margin.as_ref().map_or(&[][..], |m| &m.lost);
        let resolved = margin.as_ref().map_or(&[][..], |m| &m.resolved);
        let count = resolved.len();
        let heading = |text: &'static str| {
            div()
                .mb(px(6.))
                .text_size(px(12.))
                .text_color(p.ink3)
                .child(text)
        };
        let listed = if shown { resolved } else { &[] };
        for (i, comment) in lost.iter().chain(listed).enumerate() {
            let j = units.len() + i;
            let card = Card {
                col,
                stop: j,
                n: cards,
                picked: picked.as_ref() == Some(&comment.id),
                quoted: true,
            };
            cards += 1;
            let body = div().child(self.card(&card, comment, cx));
            rows.push(
                div()
                    .flex_none()
                    .when(i == 0 && !lost.is_empty(), |d| {
                        d.mt(px(16.))
                            .child(heading("On text that has since changed"))
                    })
                    .when(i == lost.len(), |d| {
                        d.child(self.resolved_line(col, count, shown, cx))
                    })
                    .child(self.stop(col, j, on && j == cursor, body, cx)),
            );
        }
        if count > 0 && !shown {
            rows.push(
                div()
                    .flex_none()
                    .child(self.resolved_line(col, count, shown, cx)),
            );
        }
        let waiting = comments::drafts(replica!(self), &id).len();
        let body = container
            .text_size(px(14.))
            .line_height(px(22.))
            .font_family(self.read_font())
            // Always there, so that the units are children 1 and on.
            .child(div().flex_none().when(!titled, |d| {
                d.mb(px(16.)).child(self.heading(1).child(name))
            }))
            .children(rows)
            .when(writing == Some(None), |d| {
                d.child(
                    div()
                        .flex_none()
                        .py(px(6.))
                        .child(self.comment_field(false, cx)),
                )
            })
            .when(empty, |d| {
                let words = div().id("empty").text_color(p.ink3);
                d.child(if loaded {
                    let node = id.clone();
                    words
                        .cursor_text()
                        .child("Nothing written yet.")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.write(&node, 0, None, window, cx);
                        }))
                } else {
                    words.child("Loading...")
                })
            });
        if waiting == 0 {
            return body.into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.drafts_bar(&id, waiting, cx))
            .child(body)
            .into_any_element()
    }

    /// Shows or hides the resolved threads.
    fn resolved_line(
        &self,
        col: &Col,
        count: usize,
        shown: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let col = col.clone();
        let verb = if shown { "Hide" } else { "Show" };
        div()
            .id("resolved")
            .my(px(8.))
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(self.palette.ink3)
            .child(format!("{verb} resolved ({count})"))
            .on_click(cx.listener(move |this, _, _, cx| {
                let st = this.view.state_mut(&col);
                st.resolved = !st.resolved;
                cx.notify();
            }))
            .test_support()
            .debug_selector(|| "resolved".into())
    }

    /// What someone else wrote in the lines above, which were changed here too.
    fn clash(&self, node: &NodeId, n: usize, theirs: &str, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let button = |name: &'static str, theirs: bool, cx: &mut Context<Self>| {
            let node = node.clone();
            div()
                .id((name, n))
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.here)
                .child(name)
                .test_support()
                .debug_selector(move || format!("{}-{n}", name.replace(' ', "-").to_lowercase()))
                // The field keeps the keyboard.
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.settle_clash(&node, n, theirs, window, cx);
                }))
        };
        let gone = theirs.trim().is_empty();
        div()
            .my(px(4.))
            .pl(px(8.))
            .border_l_2()
            .border_color(p.needdot)
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(p.ink2)
            .child(if gone {
                "Someone else deleted this meanwhile.".to_string()
            } else {
                format!("Meanwhile changed to: {theirs}")
            })
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(button("Use theirs", true, cx))
                    .child(button("Keep mine", false, cx)),
            )
    }

    /// A place the cursor can be, with what is drawn there.
    fn stop(
        &self,
        col: &Col,
        j: usize,
        cur: bool,
        body: Div,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let writing = self.view.editing.as_ref() == Some(&col.node);
        let (col, asked, clicked) = (col.clone(), col.clone(), col.clone());
        div()
            .id(("para", j))
            .flex_1()
            .min_w_0()
            .max_w(px(480.))
            .ml(px(-8.))
            .pl(px(8.))
            .pr(px(6.))
            .rounded(px(4.))
            .when(cur && !writing, |d| d.bg(p.sel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.view.state_mut(&col).cursor = j;
                    cx.notify();
                }),
            )
            .test_support()
            .debug_selector(move || format!("para-{j}"))
            // Links and checkboxes keep their clicks to themselves, and a drag
            // selects.
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let ClickEvent::Mouse(mouse) = event else {
                    return;
                };
                let moved = mouse.up.position - mouse.down.position;
                let still = moved.x.abs() < px(3.) && moved.y.abs() < px(3.);
                let written = this.view.editing.as_ref() == Some(&clicked.node)
                    && this.view.state(&clicked).cursor == j
                    && this.typing(window, cx);
                let units = this.unit_count(&clicked.node);
                if still && !written && j < units {
                    this.write(&clicked.node, j, Some(mouse.up.position), window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let target = Target::Block(asked.clone(), j);
                    this.open_menu(target, event.position, window, cx);
                }),
            )
            .child(body)
    }

    /// The look of a heading's text.
    fn heading(&self, level: u8) -> Div {
        let (size, line) = match level {
            1 => (20., 28.),
            2 => (16., 24.),
            _ => (14., 22.),
        };
        div()
            .text_size(px(size))
            .line_height(px(line))
            .font_weight(FontWeight::SEMIBOLD)
    }

    fn unit(
        &self,
        node: &NodeId,
        j: usize,
        unit: &Unit,
        source: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = |text: String| {
            TextView::markdown((SharedString::from(node.to_string()), j), text)
                .markdown_extensions(self.extensions(node, cx))
                .selectable(true)
        };
        match unit.kind {
            Kind::Heading(level) => {
                let text = source.trim_start().trim_start_matches('#').trim();
                self.heading(level)
                    .child(view(text.to_string()))
                    .into_any_element()
            }
            _ => {
                let (mut text, cut) = outdent(source);
                // Offsets in what is drawn, less those in the source.
                let mut longer = 0;
                if let Some(number) = unit.number {
                    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
                    let number = number.to_string();
                    longer = number.len() as isize - digits as isize;
                    text.replace_range(..digits, &number);
                }
                if unit.kind == Kind::Code {
                    text = text.lines().map(|l| format!("    {l}\n")).collect();
                }
                let (this, node) = (cx.weak_entity(), node.clone());
                let start = unit.range.start;
                view(text)
                    .on_task_toggle(move |event, window, cx| {
                        let task = Task {
                            at: (start + cut + event.marker_range().start + 1)
                                .saturating_add_signed(-longer),
                            done: !event.checked(),
                        };
                        let _ = this.update(cx, |app, cx| app.tick(&node, task, window, cx));
                    })
                    .into_any_element()
            }
        }
    }

    /// How many units a note has, as it is shown.
    fn unit_count(&self, node: &NodeId) -> usize {
        match self.notes.all.get(node) {
            Some(page) => page.draft.units().0.len(),
            None => Margin::new(replica!(self), node).map_or(0, |m| m.units.len()),
        }
    }
}

/// `source` without the indentation of its first line, and how much that was.
/// Drawn alone, a nested item would otherwise be code.
fn outdent(source: &str) -> (String, usize) {
    let space = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
    let cut = space(source);
    if cut == 0 {
        return (source.to_string(), 0);
    }
    let lines = source.split('\n').map(|l| &l[space(l).min(cut)..]);
    (lines.collect::<Vec<_>>().join("\n"), cut)
}
