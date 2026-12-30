//! Text an agent has drafted to be sent elsewhere, as a box in the markdown it
//! is in, with buttons to copy, change and send it.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::text::{
    MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextView,
    markdown_ast::Node,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_core::letter::{self, Letter};
use lim_proto::{ItemBody, NodeId, NodeKind, Role, WidgetBlock};

use super::column::button;
use super::{App, replica};
use crate::clipboard;
use crate::margin::Margin;
use crate::mermaid;
use crate::theme::Palette;
use crate::view_state::{Col, ColumnKind, column_kind};

/// Changes the reader made to drafts, by [`key`]. They stay on this device.
pub type Edits = Arc<BTreeMap<String, String>>;

/// Names a draft by where it is and what the agent wrote, so that a new one in
/// its place is not shown with old changes.
fn key(node: &NodeId, text: &str) -> String {
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    format!("{node}:{:x}", hash.finish())
}

/// The node of a [`key`].
pub fn node_of(key: &str) -> &str {
    key.rsplit_once(':').map_or(key, |(node, _)| node)
}

struct Letters {
    app: WeakEntity<App>,
    node: NodeId,
    edits: Edits,
    /// The one being changed, and the field for it.
    open: Option<String>,
    field: Entity<TextareaState>,
    dark: bool,
    palette: Palette,
}

impl MarkdownPlugin for Letters {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "draft"
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Code(code) = node else {
            return None;
        };
        let lang = code.lang.as_deref()?;
        if !letter::is_letter(lang) {
            return None;
        }
        let info = format!("{lang} {}", code.meta.as_deref().unwrap_or_default());
        let letter = Letter {
            text: code.value.clone(),
            link: letter::link(&info).map(str::to_owned),
        };
        Some(
            MarkdownNode::new("draft", letter)
                .text(code.value.clone())
                .markdown(cx.node_source(node)?.to_owned())
                .accessibility_label("Draft"),
        )
    }

    fn render(
        &self,
        node: &MarkdownNode,
        _: &mut Window,
        _: &mut gpui_kit::App,
    ) -> impl IntoElement {
        div()
            .w_full()
            .children(node.data::<Letter>().map(|l| self.draw(l)))
    }
}

impl Letters {
    fn draw(&self, letter: &Letter) -> Div {
        let p = self.palette;
        let key = key(&self.node, &letter.text);
        let edited = self.edits.get(&key);
        let text = edited.unwrap_or(&letter.text).clone();
        let open = self.open.as_ref() == Some(&key);
        let act = |run: fn(&mut App, &str, &str, &mut Window, &mut Context<App>)| {
            let (app, key, text) = (self.app.clone(), key.clone(), letter.text.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                cx.stop_propagation();
                let _ = app.update(cx, |app, cx| run(app, &key, &text, window, cx));
            }
        };
        let id = |name: &str| SharedString::from(format!("{name}-{key}"));
        let named = |name: &'static str| move || name.to_owned();
        let link = letter.link.clone().map(|link| {
            div()
                .id(id("draft-open"))
                .test_support()
                .debug_selector(named("draft-open"))
                .cursor_pointer()
                .text_color(p.here)
                .child("Open thread")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&link);
                })
        });
        let body = if open {
            Textarea::new(&self.field).into_any_element()
        } else {
            TextView::markdown(id("draft-text"), text)
                .markdown_extensions(mermaid::extensions(self.dark))
                .selectable(true)
                .into_any_element()
        };
        div()
            .debug_selector(named("draft"))
            .w_full()
            .my(px(4.))
            .px(px(12.))
            .py(px(9.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .bg(p.surface)
            .border_1()
            .border_color(p.edge)
            .rounded(px(8.))
            .cursor_default()
            // Neither the selection of the chat nor writing in the note.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(p.ink3)
                    .child("Draft")
                    .children(link),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .child(
                        button(id("draft-copy"), "Copy", "Y", true, p)
                            .test_support()
                            .debug_selector(named("draft-copy"))
                            .on_click(act(|app, key, text, _, cx| {
                                let text = app.edited(key, text);
                                clipboard::write_formatted(&text, cx);
                                app.show_toast("Copied with formatting", false, cx);
                            })),
                    )
                    .child(
                        button(id("draft-markdown"), "Copy markdown", "", false, p)
                            .test_support()
                            .debug_selector(named("draft-markdown"))
                            .on_click(act(|app, key, text, _, cx| {
                                let text = app.edited(key, text);
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                app.show_toast("Copied", false, cx);
                            })),
                    )
                    .child(
                        button(
                            id("draft-edit"),
                            if open { "Done" } else { "Edit" },
                            "",
                            false,
                            p,
                        )
                        .test_support()
                        .debug_selector(named("draft-edit"))
                        .on_click(act(App::edit_letter)),
                    )
                    .when(edited.is_some(), |d| {
                        d.child(
                            div()
                                .debug_selector(named("draft-edited"))
                                .text_size(px(12.))
                                .text_color(p.ink3)
                                .child("Edited by you. The agent has not seen it."),
                        )
                    }),
            )
    }
}

impl App {
    /// What every markdown view is given: diagrams, and the drafts of `node`.
    pub(super) fn extensions(&self, node: &NodeId, cx: &Context<Self>) -> MarkdownExtensions {
        mermaid::extensions(self.dark).plugin(Letters {
            app: cx.weak_entity(),
            node: node.clone(),
            edits: self.view.letters.clone(),
            open: self.letter.clone(),
            field: self.letter_field.clone(),
            dark: self.dark,
            palette: self.colors(node),
        })
    }

    /// A draft with the reader's changes, if there are any.
    fn edited(&self, key: &str, text: &str) -> String {
        let edited = self.view.letters.get(key);
        edited.map_or_else(|| text.to_owned(), Clone::clone)
    }

    /// Opens the field on a draft, or closes it if it was on this one.
    fn edit_letter(&mut self, key: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.letter.clone();
        self.close_letter(window, cx);
        if was.as_deref() == Some(key) {
            return;
        }
        let value = self.edited(key, text);
        self.letter = Some(key.to_owned());
        self.letter_original = text.to_owned();
        self.letter_field.update(cx, |i, cx| {
            i.set_value(value, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    /// Takes in what is typed into the field.
    pub(super) fn letter_typed(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.letter.clone() else {
            return;
        };
        let value = self.letter_field.read(cx).value().to_string();
        let edits = Arc::make_mut(&mut self.view.letters);
        if value == self.letter_original {
            edits.remove(&key);
        } else {
            edits.insert(key, value);
        }
        cx.notify();
    }

    pub(super) fn close_letter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.letter.take().is_some() {
            if self.letter_field.focus_handle(cx).is_focused(window) {
                window.focus(&self.focus, cx);
            }
            cx.notify();
        }
    }

    /// The draft that `Y` is about: the one under the cursor of a note, else
    /// the last one in the column.
    fn letter_in(&self, col: &Col) -> Option<Letter> {
        let replica = replica!(self);
        match column_kind(replica, col) {
            ColumnKind::Chat => replica.items(&col.node).iter().rev().find_map(|item| {
                let role = match &item.body {
                    ItemBody::Message { role, .. } => role,
                    _ => return None,
                };
                (*role == Role::Agent)
                    .then(|| letter::letters(item.body.text()).pop())
                    .flatten()
            }),
            ColumnKind::Note => {
                let margin = Margin::new(replica, &col.node)?;
                let under = margin.source(self.view.state(col).cursor);
                under
                    .and_then(|s| letter::letters(s).pop())
                    .or_else(|| letter::letters(margin.markdown).pop())
            }
            ColumnKind::Widget => {
                let NodeKind::Widget(widget) = &replica.node(&col.node)?.kind else {
                    return None;
                };
                widget.blocks.iter().rev().find_map(|b| match b {
                    WidgetBlock::Markdown { text } => letter::letters(text).pop(),
                    _ => None,
                })
            }
            _ => None,
        }
    }

    pub(super) fn copy_letter(&mut self, col: &Col, cx: &mut Context<Self>) {
        let Some(letter) = self.letter_in(col) else {
            return self.show_toast("No draft here", false, cx);
        };
        let text = self.edited(&key(&col.node, &letter.text), &letter.text);
        clipboard::write_formatted(&text, cx);
        self.show_toast("Copied the draft", false, cx);
    }
}
