//! The pinned "needs you" inbox and the tree under it.

use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{AgentStatus, NodeKind};

use super::{App, age, icon, kind_icon, replica};
use crate::notify::plain;
use crate::theme::Palette;
use crate::view_state::{INBOX, ViewState};

/// State by the shape of a dot: filled needs you, ring is busy, cross failed.
pub(super) fn dot(status: &AgentStatus, waiting: bool, p: Palette) -> Option<Div> {
    let round = div().flex_none().size(px(8.)).rounded_full();
    if waiting {
        return Some(round.bg(p.needdot));
    }
    match status {
        AgentStatus::Idle => None,
        AgentStatus::Waiting => Some(round.bg(p.needdot)),
        AgentStatus::Starting | AgentStatus::Running => Some(round.border_1().border_color(p.ink3)),
        AgentStatus::Failed { .. } | AgentStatus::Interrupted => Some(
            div()
                .flex_none()
                .w(px(8.))
                .text_color(p.bad)
                .font_weight(FontWeight::BOLD)
                .child("×"),
        ),
    }
}

/// Of the tree and inbox.
pub(super) const WIDTH: f32 = 256.;

impl App {
    fn open_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.view.cur = index;
        self.view.act = None;
        self.view.dashboard = false;
        let replica = replica!(self);
        if let Some(id) = self.view.items(replica).get(index).cloned() {
            let effects = if index < ViewState::inbox_len(replica) {
                self.view.show_need(id, replica)
            } else {
                self.view.show(id);
                Vec::new()
            };
            window.focus(&self.focus, cx);
            let before = self.position();
            self.run(effects, window, cx);
            self.reveal(before);
        }
    }

    fn inbox(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let replica = replica!(self);
        if replica.asks().is_empty() {
            return div()
                .px(px(8.))
                .py(px(4.))
                .mb(px(12.))
                .text_color(p.ink3)
                .child("Nothing needs you");
        }
        let in_tree = self.view.act.is_none();
        let asks = replica.asks().iter().take(INBOX).enumerate().map(|(i, a)| {
            let cur = i == self.view.cur;
            let node = replica.node(&a.agent);
            let kind = node.map(|n| kind_icon(&n.kind));
            let who = node.map_or("", |n| &n.title);
            div()
                .id(("ask", i))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(4.))
                .border_l_2()
                .border_color(if cur && in_tree {
                    p.here
                } else {
                    transparent_black()
                })
                .when(cur, |d| d.bg(p.sel))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.open_row(i, window, cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .children(kind.map(|k| icon(k, p.ink2)))
                        .child(
                            div()
                                .min_w_0()
                                .font_weight(FontWeight::MEDIUM)
                                .line_height(px(18.))
                                .truncate()
                                .child(plain(a.kind.title())),
                        ),
                )
                .child(
                    div()
                        // Under the question, past the icon.
                        .pl(px(20.))
                        .text_size(px(12.))
                        .text_color(p.ink2)
                        .truncate()
                        .child(format!("{who}, {}", age(a.at))),
                )
        });
        let more = replica.asks().len().saturating_sub(INBOX);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .p(px(4.))
            .mb(px(12.))
            .rounded(px(6.))
            .bg(p.needbg)
            .children(asks)
            .when(more > 0, |d| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(2.))
                        .text_size(px(12.))
                        .text_color(p.need)
                        .child(format!("{more} more: n goes through them")),
                )
            })
    }

    pub(super) fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette;
        let inbox = self.inbox(cx);
        let replica = replica!(self);
        let first = ViewState::inbox_len(replica);
        let in_tree = self.view.act.is_none() && !self.view.dashboard;
        let rows: Vec<_> = self
            .view
            .visible(replica)
            .into_iter()
            .enumerate()
            .map(|(row, (depth, n))| {
                let index = first + row;
                let cur = index == self.view.cur;
                let parent = !replica.children(Some(&n.id)).is_empty();
                let twisty = match (parent, self.view.closed.contains(&n.id)) {
                    (false, _) => "",
                    (true, true) => "▸",
                    (true, false) => "▾",
                };
                let agent = n.agent();
                let waiting = replica.ask_of(&n.id).is_some();
                let done = matches!(n.kind, NodeKind::Task { done: true });
                div()
                    .id(("row", row))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .pl(px(4. + 14. * depth as f32))
                    .pr(px(8.))
                    .rounded(px(4.))
                    .border_l_2()
                    .border_color(if cur && in_tree {
                        p.here
                    } else {
                        transparent_black()
                    })
                    .when(cur, |d| d.bg(p.sel))
                    .when(depth == 0 && row > 0, |d| d.mt(px(8.)))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_row(index, window, cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.))
                            .text_center()
                            .text_color(p.ink3)
                            .child(twisty),
                    )
                    .child(icon(kind_icon(&n.kind), p.ink3))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(depth == 0, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .when(done, |d| d.line_through().text_color(p.ink3))
                            .child(n.title.clone()),
                    )
                    .when(cur && self.view.details, |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.ink2)
                                .child(age(n.created_at)),
                        )
                    })
                    .children(agent.and_then(|a| dot(&a.status, waiting, p)))
            })
            .collect();
        div()
            .id("tree")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(WIDTH))
            .p(px(8.))
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.tree_scroll)
            .child(inbox)
            .children(rows)
    }
}
