//! A note: rendered markdown with margin comments, or its source in the
//! editor. Files and artifacts are shown here too, read only.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_core::units::{self, Kind, Task, Unit};
use lim_proto::{Actor, NodeId, NodeKind};

use super::menu::Target;
use super::{App, hint, replica};
use crate::margin::{Margin, unit_of};
use crate::mermaid;
use crate::view_state::{Col, Writing};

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
        if self.view.editing.as_ref().is_some_and(|(n, _)| *n == id) {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .px(px(16.))
                .pt(px(8.))
                .pb(px(8.))
                .gap(px(6.))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .font_family(self.mono())
                        .child(Textarea::new(&self.editor).h_full()),
                )
                .child(hint("Esc", "saves and closes the editor", p))
                .into_any_element();
        }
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
        let margin = Margin::new(replica, &id);
        // A note that does not start with a title shows the node's.
        let titled = margin
            .as_ref()
            .and_then(|m| m.units.first())
            .is_some_and(|u| u.kind == Kind::Heading(1));
        let name = node.map(|n| n.title.clone()).unwrap_or_default();
        let units = margin.as_ref().map_or(&[][..], |m| &m.units);
        let empty = units.is_empty();
        let rail = margin.as_ref().is_some_and(Margin::has_comments);
        // Found again each time, as the note may change under it.
        let writing = match self.writing() {
            Some(Writing::Block { node, anchor }) if *node == id => {
                Some(unit_of(markdown, units, anchor))
            }
            _ => None,
        };
        let field = |d: Div| d.child(div().py(px(6.)).child(Input::new(&self.comment)));
        let cursor = self.view.state(col).cursor;
        let mut rows = Vec::new();
        for (j, unit) in units.iter().enumerate() {
            let next = units.get(j + 1);
            let tight = unit.kind == Kind::Item
                && next.is_some_and(|n| {
                    n.kind == Kind::Item
                        && markdown[unit.range.end..n.range.start].trim_matches('\r') == "\n"
                });
            let here = margin.iter().flat_map(|m| m.comments(j));
            let here: Vec<_> = here.map(|c| self.thread(c)).collect();
            let body = div()
                .ml(px(18. * unit.depth as f32))
                .child(self.unit(&id, j, unit, &markdown[unit.range.clone()], cx))
                .when(writing == Some(Some(j)), field);
            let side = rail.then(|| {
                div().flex_none().w(px(180.)).when(!here.is_empty(), |d| {
                    d.pl(px(8.))
                        .border_l_2()
                        .border_color(p.needdot)
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(p.ink2)
                        .children(here)
                })
            });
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
        let lost = margin.as_ref().map_or(&[][..], |m| &m.lost);
        for (n, comment) in lost.iter().enumerate() {
            let j = units.len() + n;
            let body = div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(p.ink2)
                .child(
                    div()
                        .text_color(p.ink3)
                        .line_through()
                        .line_clamp(2)
                        .child(comment.anchor.quote().to_string()),
                )
                .child(self.thread(comment));
            rows.push(
                div()
                    .flex_none()
                    .when(n == 0, |d| {
                        d.mt(px(16.)).child(
                            div()
                                .mb(px(6.))
                                .text_size(px(12.))
                                .text_color(p.ink3)
                                .child("On text that has since changed"),
                        )
                    })
                    .child(self.stop(col, j, on && j == cursor, body, cx)),
            );
        }
        container
            .text_size(px(14.))
            .line_height(px(22.))
            .font_family(self.read_font())
            // Always there, so that the units are children 1 and on.
            .child(div().flex_none().when(!titled, |d| {
                d.mb(px(16.)).child(self.heading(1).child(name))
            }))
            .children(rows)
            .when(writing == Some(None), |d| d.child(field(div().flex_none())))
            .when(empty, |d| {
                d.child(div().text_color(p.ink3).child(if loaded {
                    "Nothing written yet."
                } else {
                    "Loading..."
                }))
            })
            .into_any_element()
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
        let (col, asked) = (col.clone(), col.clone());
        div()
            .id(("para", j))
            .flex_1()
            .min_w_0()
            .max_w(px(480.))
            .ml(px(-8.))
            .px(px(6.))
            .rounded(px(4.))
            .border_l_2()
            .border_color(if cur { p.here } else { transparent_black() })
            .when(cur, |d| d.bg(p.sel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.view.state_mut(&col).cursor = j;
                    cx.notify();
                }),
            )
            .test_support()
            .debug_selector(move || format!("para-{j}"))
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
                .markdown_extensions(mermaid::extensions(self.dark))
                .selectable(true)
        };
        match unit.kind {
            Kind::Heading(level) => {
                let text = source.trim_start().trim_start_matches('#').trim();
                self.heading(level)
                    .when(level > 1, |d| d.mt(px(12.)))
                    .child(view(text.to_string()))
                    .into_any_element()
            }
            _ => {
                let (mut text, cut) = outdent(source);
                if unit.kind == Kind::Code {
                    text = text.lines().map(|l| format!("    {l}\n")).collect();
                }
                let (this, node) = (cx.weak_entity(), node.clone());
                let start = unit.range.start;
                view(text)
                    .on_task_toggle(move |event, window, cx| {
                        let task = Task {
                            at: start + cut + event.marker_range().start + 1,
                            done: !event.checked(),
                        };
                        let _ = this.update(cx, |app, cx| app.tick(&node, task, window, cx));
                    })
                    .into_any_element()
            }
        }
    }

    fn tick(&mut self, node: &NodeId, task: Task, window: &mut Window, cx: &mut Context<Self>) {
        // The note may have changed since it was drawn.
        let drawn = replica!(self).note(node).is_some_and(|n| {
            let mut units = units::units(&n.markdown).into_iter();
            units.any(|u| {
                u.task == Some(task) || u.kind == Kind::Quote && u.range.contains(&task.at)
            })
        });
        if drawn {
            let effects = crate::view_state::ViewState::tick(replica!(self), node, task);
            self.run(effects, window, cx);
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
