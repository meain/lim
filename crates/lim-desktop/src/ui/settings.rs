//! The window with what new agents get: a row per setting.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{App, hint, replica};

impl App {
    pub(super) fn settings_window(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let at = self.view.settings?;
        let mut section = String::new();
        let mut body = Vec::new();
        for (i, row) in self.view.setting_rows().into_iter().enumerate() {
            if row.section != section {
                section = row.section.clone();
                body.push(
                    div()
                        .flex_none()
                        .pt(px(12.))
                        .pb(px(2.))
                        .px(px(8.))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink3)
                        .child(section.to_uppercase())
                        .into_any_element(),
                );
            }
            let value = if row.segmented {
                let options = row.options.iter().enumerate().map(|(n, option)| {
                    let on = option.value == row.value;
                    let (field, value) = (row.field.clone(), option.value.clone());
                    div()
                        .id(("option", i * 16 + n))
                        .test_support()
                        .px(px(9.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(if on { p.accent } else { p.edge })
                        .when(on, |d| d.bg(p.accent).text_color(p.on))
                        .child(option.label.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.view.settings = Some(i);
                            let effects = this.view.set_default(&field, value.clone());
                            this.run(effects, window, cx);
                            cx.notify();
                        }))
                });
                div().flex().flex_wrap().gap(px(4.)).children(options)
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .px(px(9.))
                    .py(px(2.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(p.edge)
                    .bg(p.surface)
                    .child(div().min_w_0().truncate().child(row.shown()))
                    .child(div().flex_none().text_color(p.ink3).child("▾"))
            };
            let segmented = row.segmented;
            body.push(
                div()
                    .id(("setting", i))
                    .test_support()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(32.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(i == at, |d| d.bg(p.sel))
                    .child(div().flex_none().w(px(150.)).child(row.label))
                    .child(value)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let effects = if segmented {
                            this.view.settings = Some(i);
                            Vec::new()
                        } else {
                            this.view.open_setting(i, replica!(this))
                        };
                        this.run(effects, window, cx);
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let panel = div()
            .id("settings")
            .test_support()
            .w(px(580.))
            .max_w_full()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_1()
            .border_color(p.edge)
            .rounded(px(10.))
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .px(px(16.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(p.line)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("New agents"),
            )
            .child(
                div()
                    .id("setting-rows")
                    .flex()
                    .flex_col()
                    .max_h(px(520.))
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(10.))
                    .children(body),
            )
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(p.line)
                    .child(hint("j k", "setting", p))
                    .child(hint("h l", "change", p))
                    .child(hint("Enter", "list", p))
                    .child(hint("Esc", "close", p)),
            );
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(64.))
                .px(px(16.))
                .pb(px(16.))
                .child(
                    div()
                        .id("settings-shade")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view.settings = None;
                            cx.notify();
                        })),
                )
                .child(panel),
        )
    }
}
