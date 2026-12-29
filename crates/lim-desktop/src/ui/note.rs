//! A note or task: rendered markdown with margin comments, or its source in the
//! editor. Files and artifacts are shown here too, read only.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{Actor, Anchor, NodeKind};

use super::menu::Target;
use super::{App, hint, replica};
use crate::blocks;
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
        let comments = replica.content(&id).map_or(&[][..], |c| c.comments());
        let has_comments = comments.iter().any(|c| !c.resolved);
        let heading = blocks::title(markdown)
            .or_else(|| node.map(|n| n.title.as_str()))
            .unwrap_or_default()
            .to_string();
        let cursor = self.view.state(col).cursor;
        let ranges = blocks::body(markdown);
        let empty = ranges.is_empty();
        let paragraphs: Vec<_> = ranges
            .iter()
            .enumerate()
            .map(|(j, range)| {
                let source = &markdown[range.clone()];
                let cur = on && j == cursor;
                let block = match source.strip_prefix("## ") {
                    Some(title) => div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .mt(px(12.))
                        .child(title.to_string())
                        .into_any_element(),
                    None => TextView::markdown(
                        (SharedString::from(id.to_string()), j),
                        source.to_string(),
                    )
                    .markdown_extensions(mermaid::extensions(self.dark))
                    .selectable(true)
                    .into_any_element(),
                };
                // A comment sits by the block where its anchor starts.
                let here: Vec<_> = comments
                    .iter()
                    .filter(|c| !c.resolved)
                    .filter(|c| {
                        matches!(c.anchor, Anchor::Text { start, .. } if range.contains(&start))
                    })
                    .map(|c| self.thread(c))
                    .collect();
                let writing = matches!(self.writing(),
                    Some(Writing::Block { node, block }) if *node == id && *block == j);
                let col = col.clone();
                let asked = col.clone();
                let text = div()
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
                    .child(block)
                    .when(writing, |d| {
                        d.child(div().py(px(6.)).child(Input::new(&self.comment)))
                    });
                let rail = has_comments.then(|| {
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
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap(px(20.))
                    .mb(px(12.))
                    .child(text)
                    .children(rail)
            })
            .collect();
        let tips = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap(px(12.))
            .mt(px(12.))
            .child(hint("e", "edit", p))
            .child(hint("c", "comment on the paragraph", p))
            .when(has_comments, |d| {
                d.child(hint("r", "reply", p))
                    .child(hint("v", "resolve", p))
            });
        container
            .text_size(px(14.))
            .line_height(px(22.))
            .font_family(self.read_font())
            .child(
                div()
                    .flex_none()
                    .text_size(px(20.))
                    .line_height(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .mb(px(16.))
                    .child(heading),
            )
            .children(paragraphs)
            .when(empty, |d| {
                d.child(div().text_color(p.ink3).child(if loaded {
                    "Nothing written yet."
                } else {
                    "Loading..."
                }))
            })
            .when(on, |d| d.child(tips))
            .into_any_element()
    }
}
