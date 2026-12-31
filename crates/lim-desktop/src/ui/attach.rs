//! Images pasted or dropped onto a message field, shown under it until they are
//! sent. The field is a chat's, or that of a new agent's first message (`None`).

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::Paste;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{Command, MAX_ATTACHMENT, NodeId, attachment_link, attachment_mime};

use super::App;
use crate::view_state::Effect;

pub(super) type Field = Option<NodeId>;

pub(super) struct Pending {
    /// What it is uploaded as.
    name: String,
    image: Arc<Image>,
}

fn extension(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("png"),
        ImageFormat::Jpeg => Some("jpg"),
        ImageFormat::Gif => Some("gif"),
        ImageFormat::Webp => Some("webp"),
        _ => None,
    }
}

fn format_of(path: &std::path::Path) -> Option<ImageFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match attachment_mime(&format!("a.{extension}"))? {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

impl App {
    fn attach(&mut self, field: &Field, image: Image, cx: &mut Context<Self>) {
        let Some(extension) = extension(image.format) else {
            return self.show_toast("Only PNG, JPEG, GIF and WebP can be attached", true, cx);
        };
        if image.bytes.len() > MAX_ATTACHMENT {
            return self.show_toast("That image is too large to attach", true, cx);
        }
        let pending = Pending {
            name: format!("{}.{extension}", uuid::Uuid::new_v4()),
            image: Arc::new(image),
        };
        self.attached
            .entry(field.clone())
            .or_default()
            .push(pending);
        cx.notify();
    }

    fn attach_files(&mut self, field: &Field, paths: &[PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            let Some(format) = format_of(path) else {
                self.show_toast("Only images can be attached", true, cx);
                continue;
            };
            match std::fs::read(path) {
                Ok(bytes) => self.attach(field, Image::from_bytes(format, bytes), cx),
                Err(e) => self.show_toast(format!("Could not read it: {e}"), true, cx),
            }
        }
    }

    /// Takes an image or image files off the clipboard. Text is left to the
    /// field, also when there is a picture of it beside it.
    fn paste_images(&mut self, field: &Field, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(files)
                    if files.paths().iter().all(|p| format_of(p).is_some()) =>
                {
                    self.attach_files(field, files.paths(), cx);
                    return true;
                }
                ClipboardEntry::Image(image) if item.text().is_none_or(|t| t.is_empty()) => {
                    self.attach(field, image.clone(), cx);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// Makes `around` take images for `field`.
    pub(super) fn takes_images(&self, around: Div, field: Field, cx: &mut Context<Self>) -> Div {
        let dropped = field.clone();
        around
            .capture_action(cx.listener(move |this, _: &Paste, _, cx| {
                if this.paste_images(&field, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_drop(cx.listener(move |this, files: &ExternalPaths, _, cx| {
                this.attach_files(&dropped, files.paths(), cx);
            }))
    }

    /// The images waiting under a field, each with a button to take it off.
    pub(super) fn thumbnails(&self, field: &Field, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let pending = self.attached.get(field).filter(|a| !a.is_empty())?;
        let images = pending.iter().enumerate().map(|(i, a)| {
            let (field, name) = (field.clone(), a.name.clone());
            div()
                .relative()
                .child(
                    img(a.image.clone())
                        .h(px(56.))
                        .max_w(px(120.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(p.edge),
                )
                .child(
                    div()
                        .id(("detach", i))
                        .test_support()
                        .debug_selector(move || format!("detach-{i}"))
                        .absolute()
                        .top(px(-6.))
                        .right(px(-6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(16.))
                        .rounded_full()
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.edge)
                        .text_size(px(11.))
                        .cursor_pointer()
                        .child("×")
                        // The field keeps the keyboard.
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(list) = this.attached.get_mut(&field) {
                                list.retain(|a| a.name != name);
                            }
                            cx.notify();
                        })),
                )
        });
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap(px(10.))
                .py(px(6.))
                .children(images),
        )
    }

    /// `text` with a link for each image of a field.
    pub(super) fn with_links(&self, field: &Field, text: &str) -> String {
        let links: Vec<String> = self
            .attached
            .get(field)
            .into_iter()
            .flatten()
            .map(|a| attachment_link(&a.name))
            .collect();
        match (text.trim(), links.is_empty()) {
            (_, true) => text.to_owned(),
            ("", false) => links.join("\n"),
            (said, false) => format!("{said}\n\n{}", links.join("\n")),
        }
    }

    /// Takes the images off a field, as the uploads to send before its message.
    pub(super) fn uploads(&mut self, field: &Field) -> Vec<Effect> {
        let pending = self.attached.remove(field).unwrap_or_default();
        pending
            .into_iter()
            .map(|a| Effect::Send {
                command: Box::new(Command::Attach {
                    name: a.name,
                    data: STANDARD.encode(&a.image.bytes),
                }),
                open: false,
            })
            .collect()
    }
}
