//! The floating list-and-field, and the leader menu.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Input, InputEvent, Textarea};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{App, hint, kbd, replica};
use crate::overlay::Kind;
use crate::view_state::{Effect, own_shell};

impl App {
    /// Puts the field in step with a new overlay and gives it the keyboard.
    pub(super) fn show_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = &self.view.overlay else { return };
        let (query, multiline) = (o.query.clone(), o.multiline());
        self.overlay_scroll.scroll_to_item(0);
        if let Kind::Prompt(flow) = &o.kind {
            self.slash = Default::default();
            self.backend.follow_slash_commands(&flow.harness, &flow.cwd);
        }
        match o.kind {
            // Nothing to type: the keys go to the list.
            Kind::Info | Kind::Delete(_) => window.focus(&self.focus, cx),
            _ if multiline => self.area.update(cx, |i, cx| {
                i.set_value(query, window, cx);
                i.focus(window, cx)
            }),
            _ => {
                let placeholder = if o.takes_text() { "" } else { "Type to filter" };
                // The offered shell is replaced by whatever is typed.
                let select = matches!(o.kind, Kind::Terminal { .. }) && query == own_shell();
                self.line.update(cx, |i, cx| {
                    i.set_placeholder(placeholder, window, cx);
                    i.set_value(query, window, cx);
                    i.focus(window, cx);
                    if select {
                        i.select_all(window, cx);
                    }
                });
            }
        }
    }

    pub(super) fn overlay_input(
        &mut self,
        event: &InputEvent,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                // The field of the step before reports once more after the
                // next one is up.
                let shown = match &self.view.overlay {
                    Some(o) if o.multiline() => self.area.read(cx).value(),
                    _ => self.line.read(cx).value(),
                };
                if let Some(o) = &mut self.view.overlay
                    && o.kind != Kind::Info
                    && shown.as_ref() == value
                {
                    o.set_query(value);
                    self.overlay_scroll.scroll_to_item(o.sel);
                    cx.notify();
                }
                self.slash_typed(window, cx);
            }
            InputEvent::PressEnter { shift: false, .. } => {
                if let Some(o) = &mut self.view.overlay {
                    o.set_query(value);
                }
                let before = self.position();
                let effects = self.submit_overlay(cx);
                if self.view.overlay.is_none() {
                    window.focus(&self.focus, cx);
                }
                self.after_press(cx);
                self.run(effects, window, cx);
                self.reveal(before);
            }
            _ => {}
        }
    }

    pub(super) fn overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let commands = self.slash_below(window, cx);
        let p = self.palette;
        if self.view.overlay.is_none() {
            self.attached.remove(&None);
        }
        let takes_images = self
            .view
            .overlay
            .as_ref()
            .is_some_and(|o| matches!(&o.kind, Kind::Prompt(f) if f.schedule.is_none()));
        let thumbnails = takes_images.then(|| self.thumbnails(&None, cx)).flatten();
        let o = self.view.overlay.as_ref()?;
        let info = o.kind == Kind::Info;
        let field = match o.kind {
            Kind::Delete(_) => None,
            Kind::Info => Some(
                div()
                    .children(
                        o.query
                            .lines()
                            .find_map(|l| l.strip_prefix("link:"))
                            .and_then(|link| qr(link.trim())),
                    )
                    .font_family(self.mono())
                    .text_size(px(12.5))
                    .line_height(px(20.))
                    .children(
                        o.query
                            .lines()
                            .map(|l| div().min_h(px(20.)).child(l.to_owned())),
                    )
                    .into_any_element(),
            ),
            _ if o.multiline() => Some(Textarea::new(&self.area).into_any_element()),
            _ => Some(Input::new(&self.line).into_any_element()),
        };
        let sel = o.sel;
        let rows: Vec<_> = o
            .filtered()
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let cur = i == sel;
                div()
                    .id(("choice", i))
                    .test_support()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(4.))
                    .border_l_2()
                    .border_color(if cur { p.here } else { transparent_black() })
                    .when(cur, |d| d.bg(p.sel))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(o) = &mut this.view.overlay {
                            o.sel = i;
                            if o.ticks() {
                                o.tick();
                                cx.notify();
                                return;
                            }
                        }
                        let effects = this.submit_overlay(cx);
                        if this.view.overlay.is_none() {
                            window.focus(&this.focus, cx);
                        }
                        this.run(effects, window, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(380.))
                            .truncate()
                            .child(c.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.ink3)
                            .child(c.detail.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(p.ink2)
                            .child(c.keys.clone()),
                    )
            })
            .collect();
        let chips = self.chips(cx);
        let none = rows.is_empty() && !o.takes_text() && !info;
        let panel = div()
            .w(px(580.))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .bg(p.surface)
            .border_1()
            .border_color(p.edge)
            .rounded(px(10.))
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(18.))
                    .child(o.title.clone()),
            )
            .children(field.map(|field| {
                if takes_images {
                    let around = self.takes_images(div(), None, cx);
                    around.child(field).children(thumbnails).into_any_element()
                } else {
                    field
                }
            }))
            .children(commands)
            .children(chips)
            .when(!rows.is_empty(), |d| {
                d.child(
                    div()
                        .id("choices")
                        .flex()
                        .flex_col()
                        .max_h(px(336.))
                        .overflow_y_scroll()
                        .track_scroll(&self.overlay_scroll)
                        .children(rows),
                )
            })
            .when(none, |d| {
                d.child(div().px(px(8.)).text_color(p.ink3).child("No match"))
            })
            .when(!o.hint.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.ink3)
                        .child(o.hint.clone()),
                )
            });
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(96.))
                .px(px(16.))
                // A click outside closes it.
                .child(
                    div()
                        .id("shade")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
                        .on_click(cx.listener(|this, _, window, cx| {
                            let effects: Vec<Effect> = this.view.close_overlay();
                            if this.view.overlay.is_none() {
                                window.focus(&this.focus, cx);
                            }
                            this.run(effects, window, cx);
                        })),
                )
                .child(panel),
        )
    }

    /// What the agent will be started with, beside its first message.
    fn chips(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let Kind::Prompt(flow) = &self.view.overlay.as_ref()?.kind else {
            return None;
        };
        if !flow.quick {
            return None;
        }
        let held = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl "
        };
        let chips = self.view.chips(flow).into_iter().map(|(at, label)| {
            div()
                .id(("chip", at))
                .test_support()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .py(px(3.))
                .rounded_full()
                .border_1()
                .border_color(p.edge)
                .bg(p.raised)
                .cursor_pointer()
                .hover(|d| d.bg(p.sel))
                .child(label)
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.ink3)
                        .child(format!("{held}{}", at + 1)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let effects = this.view.open_chip(at);
                    this.run(effects, window, cx);
                }))
        });
        Some(div().flex().flex_wrap().gap(px(6.)).children(chips))
    }

    pub(super) fn which_key(&self) -> Div {
        let p = self.palette;
        let replica = replica!(self);
        let rows = self.keymap.next(self.view.ctx(replica), &self.view.pending);
        let title = self
            .view
            .pending
            .iter()
            .map(|k| crate::keys::pretty(k))
            .collect::<Vec<_>>()
            .join(" ");
        let half = rows.len().div_ceil(2).max(1);
        let column = |rows: &[(String, String)]| {
            div().w(px(210.)).children(rows.iter().map(|(key, label)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(24.))
                    .child(
                        div()
                            .w(px(44.))
                            .flex()
                            .flex_none()
                            .justify_center()
                            .child(kbd(key.clone(), p)),
                    )
                    .child(div().min_w_0().truncate().child(label.clone()))
            }))
        };
        div()
            .absolute()
            .right(px(16.))
            .bottom(px(40.))
            .px(px(12.))
            .py(px(10.))
            .bg(p.surface)
            .border_1()
            .border_color(p.edge)
            .rounded(px(10.))
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .mb(px(6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .child(hint("Esc", "close", p)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .children(rows.chunks(half).map(column)),
            )
    }
}

/// The link as a code for a phone's camera: always dark on white, with the
/// quiet border scanners need.
fn qr(link: &str) -> Option<impl IntoElement + use<>> {
    const DOT: f32 = 4.;
    const BORDER: usize = 4;
    let code = qrcode::QrCode::new(link).ok()?;
    let width = code.width();
    let dots = code.to_colors();
    let side = px((width + 2 * BORDER) as f32 * DOT);
    let paint = move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut gpui_kit::App| {
        window.paint_quad(fill(bounds, white()));
        for (i, dot) in dots.iter().enumerate() {
            if *dot == qrcode::Color::Dark {
                let at = point(
                    px(((i % width) + BORDER) as f32 * DOT),
                    px(((i / width) + BORDER) as f32 * DOT),
                );
                let square = size(px(DOT), px(DOT));
                window.paint_quad(fill(Bounds::new(bounds.origin + at, square), black()));
            }
        }
    };
    Some(
        div()
            .id("pair-code")
            .test_support()
            .mb(px(8.))
            .size(side)
            .child(canvas(|_, _, _| (), paint).size_full()),
    )
}
