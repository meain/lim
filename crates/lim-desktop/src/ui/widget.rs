//! Widgets, in their own column and on the dashboard.

use gpui_kit::component::text::TextView;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{NodeId, NodeKind, Widget, WidgetBlock};

use super::column::button;
use super::{App, hint, icon, kind_icon, replica};
use crate::view_state::{Col, ViewState};

impl App {
    fn widget(
        &self,
        node: &NodeId,
        widget: &Widget,
        cursor: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let mut pressed = 0;
        let blocks: Vec<Div> =
            widget
                .blocks
                .iter()
                .enumerate()
                .filter_map(|(i, block)| {
                    Some(match block {
                        WidgetBlock::Markdown { text } => div().child(TextView::markdown(
                            SharedString::from(format!("{node}-{i}")),
                            text.clone(),
                        )),
                        WidgetBlock::Metric { label, value } => div()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(p.ink2)
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(value.clone()),
                            ),
                        WidgetBlock::Progress { label, value } => {
                            let value = value.clamp(0., 1.) as f32;
                            div()
                                .child(
                                    div()
                                        .flex()
                                        .justify_between()
                                        .text_size(px(12.))
                                        .text_color(p.ink2)
                                        .child(label.clone())
                                        .child(format!("{:.0}%", value * 100.)),
                                )
                                .child(div().mt(px(4.)).h(px(6.)).rounded_full().bg(p.sel).child(
                                    div().h_full().rounded_full().bg(p.ink2).w(relative(value)),
                                ))
                        }
                        WidgetBlock::Table { headers, rows } => {
                            let row = |cells: &[String]| {
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .py(px(4.))
                                    .border_b_1()
                                    .border_color(p.line)
                                    .children(cells.iter().map(|c| {
                                        div().flex_1().min_w_0().truncate().child(c.clone())
                                    }))
                            };
                            div()
                                .child(row(headers).text_size(px(12.)).text_color(p.ink2))
                                .children(rows.iter().map(|r| row(r)))
                        }
                        WidgetBlock::Buttons { buttons } => div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .children(buttons.iter().map(|b| {
                                let n = pressed;
                                pressed += 1;
                                let node = node.clone();
                                button(
                                    SharedString::from(format!("{node}-button-{n}")),
                                    b.label.clone(),
                                    (n + 1).to_string(),
                                    cursor == Some(n),
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        let effects =
                                            ViewState::widget_button(replica!(this), &node, n);
                                        this.run(effects, window, cx);
                                    },
                                ))
                            })),
                        WidgetBlock::Unknown => return None,
                    })
                })
                .collect();
        div().flex().flex_col().gap(px(12.)).children(blocks)
    }

    pub(super) fn widget_column(
        &mut self,
        col: &Col,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let scroll = self.scroll_handle(col);
        let widget = match replica!(self).node(&col.node).map(|n| &n.kind) {
            Some(NodeKind::Widget(w)) => w.clone(),
            _ => Widget::default(),
        };
        let cursor = on.then(|| self.view.state(col).cursor);
        div()
            .id("widget")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&scroll)
            .px(px(24.))
            .py(px(12.))
            .child(self.widget(&col.node, &widget, cursor, cx))
            .when(on, |d| {
                d.child(div().mt(px(16.)).child(hint(
                    self.keymap.shown(crate::keys::Act::Pin),
                    "pin to the dashboard",
                    p,
                )))
            })
            .into_any_element()
    }

    pub(super) fn dashboard(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let replica = replica!(self);
        let pinned: Vec<_> = ViewState::pinned(replica).into_iter().cloned().collect();
        let empty = pinned.is_empty();
        let cards: Vec<_> = pinned
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let cur = i == self.view.dash;
                let body = match &n.kind {
                    NodeKind::Widget(w) => self.widget(&n.id, w, None, cx),
                    _ => div().text_color(p.ink2).child("Enter opens it."),
                };
                let owner = ViewState::widget_owner(replica!(self), &n.id)
                    .and_then(|id| replica!(self).node(&id))
                    .map(|a| a.title.clone());
                div()
                    .w(px(360.))
                    .p(px(16.))
                    .border_1()
                    .border_color(if cur { p.here } else { p.edge })
                    .rounded(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .mb(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(icon(kind_icon(&n.kind), p.ink3))
                            .child(div().flex_1().min_w_0().truncate().child(n.title.clone()))
                            .children(owner.map(|o| {
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_size(px(12.))
                                    .text_color(p.ink3)
                                    .child(o)
                            })),
                    )
                    .child(body)
            })
            .collect();
        div()
            .id("dashboard")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.dash_scroll)
            .flex()
            .flex_wrap()
            .content_start()
            .items_start()
            .gap(px(16.))
            .p(px(24.))
            .children(cards)
            .when(empty, |d| {
                d.child(div().text_color(p.ink2).child(format!(
                    "Nothing is pinned. {} on a widget puts it here.",
                    self.keymap.shown(crate::keys::Act::Pin)
                )))
            })
    }
}
