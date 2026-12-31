//! The threads beside a note, and the boxes comments are typed in.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{Comment, NodeId, ThreadState};

use super::{App, replica};
use crate::view_state::comments::{self, Recipient};
use crate::view_state::{Col, Effect, Writing};

/// How one thread is drawn in a note.
pub(super) struct Card<'a> {
    pub col: &'a Col,
    /// Where the cursor goes for it.
    pub stop: usize,
    /// Which card of the note it is, to name its buttons.
    pub n: usize,
    /// The keys act on it.
    pub picked: bool,
    /// Its text is not beside it, so it is quoted.
    pub quoted: bool,
    /// What it quotes is no longer there.
    pub gone: bool,
}

impl App {
    pub(super) fn card(
        &self,
        card: &Card,
        c: &Comment,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let replica = replica!(self);
        let state = c.state();
        let agent = c.to.as_ref().and_then(|id| replica.node(id));
        let agent = agent.map(|n| n.title.clone());
        let name = agent.clone().unwrap_or_else(|| "its agent".into());
        let (words, color) = match state {
            ThreadState::Draft if agent.is_some() => (format!("draft, not sent to {name}"), p.need),
            ThreadState::Draft => ("draft".into(), p.need),
            ThreadState::Queued => (format!("queued for {name}"), p.ink3),
            ThreadState::Waiting => (format!("waiting on {name}"), p.need),
            ThreadState::Answered => (for_you(c).into(), p.plus),
            ThreadState::Resolved => match &c.resolved_by {
                Some(by) => (format!("resolved by {}", self.who(by)), p.ink3),
                None => ("resolved".into(), p.ink3),
            },
        };
        let replying = matches!(
            &self.view.writing,
            Some(Writing::Reply { comment, .. }) if *comment == c.id
        ) && self.view.active() == Some(card.col);
        let n = card.n;
        // A click on anything in the card picks it.
        let pick = {
            let (col, id, stop) = (card.col.clone(), c.id.clone(), card.stop);
            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                this.view.state_mut(&col).cursor = stop;
                this.view.thread = Some(id.clone());
                cx.notify();
            })
        };
        let reply = {
            let (node, id) = (c.node.clone(), c.id.clone());
            self.thread_button(("reply", n), "Reply")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let effects = this
                        .view
                        .reply_under(replica!(this), node.clone(), id.clone());
                    this.run(effects, window, cx);
                }))
        };
        let toggle = {
            let resolved = state == ThreadState::Resolved;
            let (node, id) = (c.node.clone(), c.id.clone());
            let (name, label) = match resolved {
                true => ("reopen", "Reopen"),
                false => ("resolve", "Resolve"),
            };
            self.thread_button((name, n), label).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    let (node, comment) = (node.clone(), id.clone());
                    let command = if resolved {
                        lim_proto::Command::ReopenComment { node, comment }
                    } else {
                        lim_proto::Command::ResolveComment { node, comment }
                    };
                    let command = Box::new(command);
                    let open = false;
                    this.run(vec![Effect::Send { command, open }], window, cx);
                },
            ))
        };
        let message = |author: &lim_proto::Actor, text: &str| {
            div()
                .mb(px(4.))
                .child(
                    div()
                        .text_color(p.ink)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.who(author)),
                )
                .child(text.to_string())
        };
        let field = (state == ThreadState::Answered && !replying).then(|| {
            let (node, id) = (c.node.clone(), c.id.clone());
            div()
                .id(("answer", n))
                .flex()
                .gap(px(4.))
                .mb(px(4.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .border_1()
                .border_color(p.edge)
                .cursor_text()
                .text_color(p.ink3)
                .child("Reply\u{2026}")
                .child(
                    div()
                        .ml_auto()
                        .min_w_0()
                        .truncate()
                        .child(format!("\u{2192} {name}")),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let effects = this
                        .view
                        .reply_under(replica!(this), node.clone(), id.clone());
                    this.run(effects, window, cx);
                }))
                .test_support()
                .debug_selector(move || format!("answer-{n}"))
        });
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(10.))
            .child(div().min_w_0().truncate().text_color(color).child(words))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .ml_auto()
                    .when(
                        !matches!(state, ThreadState::Resolved | ThreadState::Answered)
                            && !replying,
                        |d| d.child(reply.test_support()),
                    )
                    .child(toggle.test_support()),
            );
        div()
            .id(("thread", n))
            .mb(px(8.))
            .p(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(if card.picked { p.here } else { p.edge })
            .bg(p.surface)
            .font_family(SharedString::from(self.config.ui_font.clone()))
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(p.ink2)
            .on_mouse_down(MouseButton::Left, pick)
            .when(card.quoted, |d| {
                d.child(
                    div()
                        .mb(px(4.))
                        .text_color(p.ink3)
                        .when(card.gone && state != ThreadState::Resolved, |d| {
                            d.line_through()
                        })
                        .line_clamp(2)
                        .child(c.anchor.quote().to_string()),
                )
            })
            .child(message(&c.author, &c.text))
            .children(c.replies.iter().map(|r| message(&r.author, &r.text)))
            .children(field)
            .when(replying, |d| d.child(self.comment_field(true, cx)))
            .child(actions)
            .test_support()
            .debug_selector(move || format!("thread-{n}"))
    }

    fn thread_button(
        &self,
        (name, n): (&'static str, usize),
        label: &'static str,
    ) -> Stateful<Div> {
        let p = self.palette;
        div()
            .id(SharedString::from(format!("{name}-{n}")))
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.here)
            .child(label)
            .debug_selector(move || format!("{name}-{n}"))
    }

    /// The field for a new comment on a note or a reply, with its recipient:
    /// in the field, or under it where that is `narrow`.
    pub(super) fn comment_field(&self, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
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
            .map(|d| {
                if narrow {
                    let under = div().flex().justify_end().mt(px(4.)).child(chip);
                    d.child(Input::new(&self.comment)).child(under)
                } else {
                    d.child(Input::new(&self.comment).suffix(chip))
                }
            })
            .children(list)
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(p.ink3)
                    .child(if narrow {
                        "Tab changes recipient"
                    } else {
                        "Enter sends \u{b7} Tab changes recipient"
                    }),
            )
    }

    /// Under the header while comments wait to be sent.
    pub(super) fn drafts_bar(
        &self,
        node: &NodeId,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette;
        let replica = replica!(self);
        let picker = self.view.bar_picker(replica, node);
        let none = picker.to == Recipient::Nobody;
        let name = match none {
            true => "pick an agent".to_string(),
            false => comments::name_of(replica, &picker.to),
        };
        let id = node.clone();
        let chip = self.recipient_chip(&name, cx, move |this, cx| {
            let replica = replica!(this);
            let mut picker = this.view.bar_picker(replica, &id);
            picker.open = !picker.open;
            this.view.bar = Some((id.clone(), picker));
            cx.notify();
        });
        let list = picker.open.then(|| {
            let choices = self.view.bar_choices(replica, node);
            let id = node.clone();
            self.recipient_list(&choices, &picker.to, cx, move |this, to, cx| {
                let picker = comments::Picker { to, open: false };
                this.view.bar = Some((id.clone(), picker));
                cx.notify();
            })
        });
        let send = {
            let node = node.clone();
            div()
                .id("send-drafts")
                .flex_none()
                .px(px(10.))
                .rounded(px(4.))
                .bg(p.accent)
                .text_color(p.on)
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .child("Send")
                .on_click(cx.listener(move |this, _, window, cx| {
                    let effects = this.view.send_drafts(replica!(this), node.clone());
                    this.run(effects, window, cx);
                }))
                .test_support()
                .debug_selector(|| "send-drafts".into())
        };
        let count = match count {
            1 => "1 draft".to_string(),
            n => format!("{n} drafts"),
        };
        div()
            .id("drafts")
            .flex_none()
            .px(px(16.))
            .py(px(6.))
            .border_b_1()
            .border_color(p.edge)
            .bg(p.needbg)
            .text_size(px(12.5))
            .line_height(px(20.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(p.need).child(count))
                    .child(div().flex_1())
                    .when(!none, |d| d.child(send))
                    .child(chip),
            )
            .children(list.map(|list| div().max_w(px(360.)).ml_auto().child(list)))
            .test_support()
            .debug_selector(|| "drafts".into())
    }

    /// The keys of the list of recipients for drafts, while it is open.
    pub(super) fn bar_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(node) = self.view.bar_open().cloned() else {
            return false;
        };
        let replica = replica!(self);
        let mut picker = self.view.bar_picker(replica, &node);
        let down = match key.key.as_str() {
            "tab" => !key.modifiers.shift,
            "down" | "j" => true,
            "up" | "k" => false,
            "enter" => {
                let effects = self.view.send_drafts(replica, node);
                self.run(effects, window, cx);
                return true;
            }
            name => {
                picker.open = false;
                self.view.bar = Some((node, picker));
                cx.notify();
                // Anything else closes the list and then means what it does.
                return name == "escape";
            }
        };
        let choices = self.view.bar_choices(replica, &node);
        picker.step(&choices, down);
        let at = choices.iter().position(|c| c.to == picker.to);
        self.pick_scroll.scroll_to_item(at.unwrap_or(0));
        self.view.bar = Some((node, picker));
        cx.notify();
        true
    }

    /// Who it is for; a click lists the others.
    fn recipient_chip<F: Fn(&mut Self, &mut Context<Self>) + 'static>(
        &self,
        name: &str,
        cx: &mut Context<Self>,
        toggle: F,
    ) -> impl IntoElement + use<F> {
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
        pick: impl Fn(&mut Self, Recipient, &mut Context<Self>) + Clone + 'static,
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
                .on_click(cx.listener({
                    let pick = pick.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        pick(this, to.clone(), cx);
                    }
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

/// The state of a thread that waits on the user. One an agent has just started
/// has had no answer from anyone.
fn for_you(c: &Comment) -> &'static str {
    match c.replies.is_empty() {
        true => "for you",
        false => "answered",
    }
}

#[cfg(test)]
mod tests {
    use lim_proto::{Actor, Anchor, Comment, Delivery, Reply, ThreadState, Timestamp};

    #[test]
    fn a_thread_an_agent_has_just_started_is_not_called_answered() {
        let agent = Actor::Agent { node: "a".into() };
        let mut c = Comment {
            id: "c".into(),
            node: "n".into(),
            anchor: Anchor::Text {
                revision: 1,
                start: 0,
                end: 1,
                quote: "x".into(),
            },
            author: agent.clone(),
            text: "Keep it?".into(),
            at: Timestamp(0),
            replies: Vec::new(),
            resolved: false,
            sent: true,
            delivery: Delivery::Delivered,
            to: Some("a".into()),
            resolved_by: None,
        };
        assert_eq!(c.state(), ThreadState::Answered);
        assert_eq!(super::for_you(&c), "for you");
        c.replies.push(Reply {
            author: agent,
            text: "Yes".into(),
            at: Timestamp(0),
        });
        assert_eq!(super::for_you(&c), "answered");
    }
}
