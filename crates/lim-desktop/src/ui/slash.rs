//! The list of `/` commands above a message box, and under the first message
//! of a new agent.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::TextareaState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use lim_core::slash;
use lim_proto::{NodeId, SlashCommand};

use super::{App, hint, replica};
use crate::overlay::Kind;
use crate::theme::Palette;

#[derive(Default)]
pub(super) struct Slash {
    /// The word the list is about; another one starts it at the top again.
    word: String,
    input: Option<EntityId>,
    sel: usize,
    /// Closed with Escape, until the word changes.
    shut: bool,
    scroll: ScrollHandle,
}

/// The message box being typed in.
struct Box_ {
    input: Entity<TextareaState>,
    /// Harness and directory.
    whose: (String, String),
    /// `None` for the first message of a new agent.
    chat: Option<NodeId>,
}

impl App {
    /// Harness and directory of an agent.
    pub(super) fn slash_of(&self, node: &NodeId) -> Option<(String, String)> {
        let info = replica!(self).node(node)?.agent()?;
        Some((info.harness.id.clone(), info.cwd.clone()))
    }

    fn message_box(&self, window: &Window, cx: &App_) -> Option<Box_> {
        let focused = |i: &Entity<TextareaState>| i.focus_handle(cx).is_focused(window);
        if let Some(o) = &self.view.overlay {
            let Kind::Prompt(flow) = &o.kind else {
                return None;
            };
            return focused(&self.area).then(|| Box_ {
                input: self.area.clone(),
                whose: (flow.harness.clone(), flow.cwd.clone()),
                chat: None,
            });
        }
        let (node, input) = self.inputs.iter().find(|(_, i)| focused(i))?;
        Some(Box_ {
            input: input.clone(),
            whose: self.slash_of(node)?,
            chat: Some(node.clone()),
        })
    }

    /// The commands that match what is typed there; none while the list is shut.
    fn slash_matches(&self, at: &Box_, cx: &App_) -> (String, Vec<SlashCommand>) {
        let input = at.input.read(cx);
        let (text, caret) = (input.value(), input.selected_range());
        let Some(word) = slash::typed(&text, caret.end).filter(|_| caret.is_empty()) else {
            return (String::new(), Vec::new());
        };
        let same = self.slash.input == Some(at.input.entity_id()) && self.slash.word == word;
        if self.slash.shut && same {
            return (word.to_owned(), Vec::new());
        }
        let all = self.backend.slash_commands(&at.whose.0, &at.whose.1);
        let found = slash::matching(all, word).into_iter().cloned().collect();
        (word.to_owned(), found)
    }

    /// Takes in what was typed into a message box.
    pub(super) fn slash_typed(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(at) = self.message_box(window, cx) else {
            return;
        };
        let text = at.input.read(cx).value();
        let word = slash::typed(&text, 1).unwrap_or_default().to_owned();
        let input = Some(at.input.entity_id());
        if word != self.slash.word || input != self.slash.input || !text.starts_with('/') {
            self.slash.word = word;
            self.slash.input = input;
            self.slash.sel = 0;
            self.slash.shut = false;
            self.slash.scroll.scroll_to_item(0);
        }
        self.redraw_box(&at, cx);
    }

    fn redraw_box(&self, at: &Box_, cx: &mut Context<Self>) {
        match &at.chat {
            Some(node) => self.redraw_node(node, cx),
            None => cx.notify(),
        }
    }

    /// A key while a message box has the keyboard and nothing is being
    /// composed. Returns whether the list took it.
    pub(super) fn slash_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = key.modifiers;
        if m.platform || m.alt || m.shift {
            return false;
        }
        let Some(at) = self.message_box(window, cx) else {
            return false;
        };
        let (word, found) = self.slash_matches(&at, cx);
        if found.is_empty() {
            return false;
        }
        let sel = self.slash.sel.min(found.len() - 1);
        let step = match key.key.as_str() {
            "up" if !m.control => found.len() - 1,
            "down" if !m.control => 1,
            "p" | "k" if m.control => found.len() - 1,
            "n" | "j" if m.control => 1,
            "escape" if !m.control => {
                self.slash.word = word;
                self.slash.input = Some(at.input.entity_id());
                self.slash.shut = true;
                self.redraw_box(&at, cx);
                return true;
            }
            // A name typed in full is sent, unless another was moved to.
            "enter" if !m.control && found[sel].name == word => return false,
            "enter" | "tab" if !m.control => {
                self.slash_fill(&at, &found[sel].name, window, cx);
                return true;
            }
            _ => return false,
        };
        self.slash.sel = (sel + step) % found.len();
        self.slash.scroll.scroll_to_item(self.slash.sel);
        self.redraw_box(&at, cx);
        true
    }

    fn slash_fill(&mut self, at: &Box_, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        at.input.update(cx, |i, cx| {
            let (text, caret) = slash::fill(&i.value(), name);
            i.set_value(text, window, cx);
            i.set_selected_range(caret..caret, cx);
            i.focus(window, cx);
        });
        // Setting the value is not reported as a change.
        if let Some(o) = &mut self.view.overlay {
            o.set_query(&at.input.read(cx).value());
        }
        self.slash_typed(window, cx);
    }

    /// The list, or what the command just filled in takes.
    fn slash_list(&self, at: &Box_, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let (_, found) = self.slash_matches(at, cx);
        let panel = || {
            div()
                .w_full()
                .max_w(px(620.))
                .flex()
                .flex_col()
                .bg(p.surface)
                .border_1()
                .border_color(p.edge)
                .rounded(px(8.))
                .shadow_md()
                .occlude()
        };
        if found.is_empty() {
            let all = self.backend.slash_commands(&at.whose.0, &at.whose.1);
            let text = at.input.read(cx).value();
            let (name, takes) = slash::hint(all, &text)?;
            return Some(
                panel()
                    .debug_selector(|| "slash-hint".into())
                    .px(px(10.))
                    .py(px(5.))
                    .text_size(px(12.))
                    .text_color(p.ink2)
                    .child(format!("/{name} takes: {takes}")),
            );
        }
        let sel = self.slash.sel.min(found.len() - 1);
        let rows = found.into_iter().enumerate().map(|(i, c)| {
            let cur = i == sel;
            let name = c.name.clone();
            div()
                .id(("slash", i))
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
                // Before the click takes the keyboard from the box.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                        if let Some(at) = this.message_box(window, cx) {
                            this.slash_fill(&at, &name, window, cx);
                        }
                    }),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(260.))
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("/{}", c.name)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(p.ink3)
                        // Some are whole paragraphs.
                        .child(c.description.lines().next().unwrap_or_default().to_owned()),
                )
        });
        Some(
            panel()
                .debug_selector(|| "slash-list".into())
                .p(px(4.))
                .child(
                    div()
                        .id("slash-rows")
                        .flex()
                        .flex_col()
                        .max_h(px(232.))
                        .overflow_y_scroll()
                        .track_scroll(&self.slash.scroll)
                        .children(rows),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .px(px(8.))
                        .pt(px(5.))
                        .pb(px(3.))
                        .child(hint("\u{2191}\u{2193}", "move", p))
                        .child(hint("Tab", "fill in", p))
                        .child(hint("Esc", "close", p)),
                ),
        )
    }

    /// Floats above the message box of a chat, if that is typed in.
    pub(super) fn slash_above(
        &self,
        node: &NodeId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let at = self.message_box(window, cx)?;
        if at.chat.as_ref() != Some(node) {
            return None;
        }
        let list = self.slash_list(&at, self.colors(node), cx)?;
        Some(
            div()
                .absolute()
                .left(px(14.))
                .right(px(14.))
                .bottom(relative(1.))
                .pb(px(4.))
                .child(list),
        )
    }

    /// Goes under the first message of a new agent.
    pub(super) fn slash_below(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let at = self.message_box(window, cx)?;
        let list = self.slash_list(&at, self.palette, cx)?;
        at.chat.is_none().then_some(list)
    }
}

use gpui_kit::App as App_;
