//! The threads beside a page. A web view covers whatever is drawn under it, so
//! they and the box for a new one are beside it, never over it.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{Anchor, Comment};

use super::threads::Card;
use super::{App, replica};
use crate::keys::{Act, Ctx};
use crate::view_state::{Col, Writing, comments};

const WIDTH: f32 = 240.;

impl App {
    /// A page column: `body` with what is said about it, and drafts above.
    pub(super) fn beside_page(
        &mut self,
        col: &Col,
        on: bool,
        framed: impl Fn(Stateful<Div>, Option<AnyElement>) -> Div,
        body: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !comments::takes_comments(replica!(self), &col.node) {
            return framed(body, None).into_any_element();
        }
        let rail = self.page_rail(col, on, cx);
        let waiting = comments::drafts(replica!(self), &col.node).len();
        let framed = framed(body, rail);
        if waiting == 0 {
            return framed.into_any_element();
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.drafts_bar(&col.node, waiting, cx))
            .child(framed)
            .into_any_element()
    }

    /// Nothing, and no room taken, when there is nothing to show or to say.
    /// Also tells the page what to highlight.
    fn page_rail(&mut self, col: &Col, on: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette;
        let replica = replica!(self);
        let shown = self.view.state(col).resolved;
        let threads = comments::page_threads(replica, &col.node, shown);
        let all = comments::page_threads(replica, &col.node, true);
        let resolved = all.iter().filter(|c| c.resolved).count();
        let writing = match &self.view.writing {
            Some(Writing::Block { node, anchor, .. }) if *node == col.node => Some(anchor),
            _ => None,
        };
        let selected = self.view.page_selection.as_ref();
        let selected = selected.filter(|s| s.node == col.node && writing.is_none());
        let picked = (on && self.view.ctx(replica) == Ctx::Page)
            .then(|| self.view.comment_at_cursor(replica))
            .flatten()
            .map(|c| c.id.clone());

        let mark = |anchor: &Anchor, strong: bool| match anchor {
            Anchor::Page {
                quote,
                prefix,
                suffix,
                ..
            } => Some(serde_json::json!({
                "quote": quote, "prefix": prefix, "suffix": suffix, "strong": strong,
            })),
            _ => None,
        };
        let marks: Vec<_> = threads
            .iter()
            .filter(|c| !c.resolved)
            .filter_map(|c| mark(&c.anchor, self.view.thread.as_ref() == Some(&c.id)))
            .chain(writing.and_then(|a| mark(a, true)))
            .collect();
        let marks = serde_json::Value::from(marks).to_string();
        self.pages.borrow_mut().mark(col, &marks);

        if threads.is_empty() && writing.is_none() && selected.is_none() {
            return None;
        }
        let quote = |text: &str| {
            div()
                .mb(px(4.))
                .pl(px(6.))
                .border_l_2()
                .border_color(p.needdot)
                .text_color(p.ink2)
                .child(text.to_string())
        };
        let new = writing.map(|anchor| {
            div()
                .mb(px(8.))
                .child(quote(anchor.quote()))
                .child(self.comment_field(true, cx))
        });
        let ask = selected.map(|selected| {
            let key = self.keymap.shown(Act::Comment);
            let button = div()
                .id("comment-selection")
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.here)
                .child("Comment")
                // The page is let go of, and the field takes the keyboard.
                .on_click(cx.listener({
                    let col = col.clone();
                    move |this, _, window, cx| {
                        this.view.act = this.view.cols.iter().position(|c| *c == col);
                        let effects = this.view.run(Act::Comment, replica!(this), &this.keymap);
                        this.run(effects, window, cx);
                    }
                }))
                .test_support()
                .debug_selector(|| "comment-selection".into());
            div().mb(px(8.)).child(quote(&selected.quote)).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(button)
                    .child(div().text_color(p.ink3).child(key)),
            )
        });
        let cards: Vec<_> = threads
            .iter()
            .enumerate()
            .map(|(n, c): (usize, &&Comment)| {
                let card = Card {
                    col,
                    stop: n,
                    n,
                    picked: picked.as_ref() == Some(&c.id),
                    quoted: true,
                    gone: false,
                };
                self.card(&card, c, cx).into_any_element()
            })
            .collect();
        let toggle = (resolved > 0).then(|| self.resolved_line(col, resolved, shown, cx));
        Some(
            div()
                .id("rail")
                .flex_none()
                .w(px(WIDTH))
                .h_full()
                .overflow_y_scroll()
                .p(px(8.))
                .border_l_1()
                .border_color(p.edge)
                .text_size(px(12.))
                .line_height(px(17.))
                .children(new)
                .children(ask)
                .children(cards)
                .children(toggle)
                .test_support()
                .debug_selector(|| "rail".into())
                .into_any_element(),
        )
    }
}
