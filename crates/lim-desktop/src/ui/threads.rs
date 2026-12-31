//! Comments as they are typed: the box, and the list of who it is for.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{App, replica};
use crate::view_state::comments::{self, Recipient};

impl App {
    /// The field for a new comment on a note, with its recipient.
    pub(super) fn comment_field(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let replica = replica!(self);
        let Some(picker) = self.view.shown_picker() else {
            return div().id("say").child(Input::new(&self.comment));
        };
        let name = comments::name_of(replica, &picker.to);
        let chip = self.recipient_chip(&name, cx, |this, cx| {
            if let Some(picker) = this.view.picker() {
                picker.open = !picker.open;
            }
            cx.notify();
        });
        let list = picker.open.then(|| {
            let choices = self.view.box_choices(replica);
            self.recipient_list(&choices, &picker.to, cx, |this, to, cx| {
                if let Some(picker) = this.view.picker() {
                    picker.to = to;
                    picker.open = false;
                }
                cx.notify();
            })
        });
        div()
            .id("say")
            // The paragraph under it is not clicked.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(Input::new(&self.comment).suffix(chip))
            .children(list)
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(p.ink3)
                    .child("Enter sends \u{b7} Tab changes recipient"),
            )
    }

    /// Who it is for; a click lists the others.
    fn recipient_chip(
        &self,
        name: &str,
        cx: &mut Context<Self>,
        toggle: fn(&mut Self, &mut Context<Self>),
    ) -> impl IntoElement + use<> {
        let p = self.palette;
        div()
            .id("to")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .max_w(px(170.))
            .px(px(6.))
            .rounded(px(4.))
            .bg(p.raised)
            .border_1()
            .border_color(p.edge)
            .cursor_pointer()
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(p.ink2)
            .child("\u{2192}")
            .child(div().min_w_0().truncate().child(name.to_string()))
            .child("\u{25be}")
            .test_support()
            .debug_selector(|| "to".into())
            // The field keeps the keyboard.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                toggle(this, cx);
            }))
    }

    fn recipient_list(
        &self,
        choices: &[comments::Choice],
        chosen: &Recipient,
        cx: &mut Context<Self>,
        pick: fn(&mut Self, Recipient, &mut Context<Self>),
    ) -> Div {
        let p = self.palette;
        let rows = choices.iter().enumerate().map(|(i, choice)| {
            let name = match &choice.to {
                Recipient::Agent(_) => format!("to-{i}"),
                Recipient::New => "to-new".to_string(),
                Recipient::Nobody => "to-nobody".to_string(),
            };
            let on = choice.to == *chosen;
            let to = choice.to.clone();
            div()
                .id(SharedString::from(name.clone()))
                .flex()
                .flex_none()
                .gap(px(6.))
                .px(px(8.))
                .py(px(2.))
                .cursor_pointer()
                .when(on, |d| d.bg(p.sel))
                .hover(|d| d.bg(p.raised))
                .child(
                    div()
                        .flex_none()
                        .w(px(12.))
                        .children(on.then_some("\u{2713}")),
                )
                .child(div().min_w_0().truncate().child(choice.label.clone()))
                .child(
                    div()
                        .ml_auto()
                        .flex_none()
                        .text_color(p.ink3)
                        .child(choice.detail),
                )
                .test_support()
                .debug_selector(move || name.clone())
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    pick(this, to.clone(), cx);
                }))
        });
        let mut agents: Vec<_> = rows.collect();
        // Starting one, and saving for later, stay in sight under the agents.
        let count = choices
            .iter()
            .filter(|c| matches!(c.to, Recipient::Agent(_)))
            .count();
        let rest = agents.split_off(count);
        div()
            .mt(px(4.))
            .flex()
            .flex_col()
            .py(px(4.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.edge)
            .bg(p.surface)
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(p.ink)
            .child(
                div()
                    .id("to-list")
                    .max_h(px(132.))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.pick_scroll)
                    .children(agents),
            )
            .children(rest)
    }

    /// Tab, the arrows and Escape while a comment is typed.
    pub(super) fn picker_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(open) = self.view.shown_picker().map(|p| p.open) else {
            return false;
        };
        let down = match key.key.as_str() {
            "tab" => !key.modifiers.shift,
            "down" if open => true,
            "up" if open => false,
            "n" if open && key.modifiers.control => true,
            "p" if open && key.modifiers.control => false,
            "escape" if open => {
                if let Some(picker) = self.view.picker() {
                    picker.open = false;
                }
                cx.notify();
                return true;
            }
            _ => return false,
        };
        let choices = self.view.box_choices(replica!(self));
        if let Some(picker) = self.view.picker() {
            picker.step(&choices, down);
            let at = choices.iter().position(|c| c.to == picker.to);
            self.pick_scroll.scroll_to_item(at.unwrap_or(0));
        }
        cx.notify();
        true
    }
}
