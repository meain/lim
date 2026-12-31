//! HTML pages, drawn by a native web view laid over their column.
//!
//! The view is not part of GPUI's drawing: it covers whatever GPUI puts under
//! it. So it is shown only while its column is wholly on screen and nothing is
//! open over it, and a note stands in its place otherwise. Hiding keeps the
//! page running; closing the column ends it.
//!
//! A clicked view holds the keyboard, and GPUI's view never takes it back by
//! itself: shortcuts and Enter would still arrive, typing would only beep. So
//! it is released on a click outside the pages, when a field or terminal is
//! focused, and before a view is hidden or dropped.
//!
//! Comments on a page are drawn beside it (see `rail.rs`). The page reports
//! what is selected, and is told which words to highlight; it is given no
//! comment, and has no way to make one.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde::Deserialize;

use super::{App, replica};
use crate::view_state::{Col, ColumnKind, PageSelection, column_kind};

/// What a page tells the window.
#[cfg_attr(not(all(target_os = "macos", not(test))), allow(dead_code))]
pub(super) enum PageEvent {
    /// Escape was pressed: the keyboard goes back to Lim.
    Escape(Col),
    /// The page was clicked, so its column is the one in use.
    Pressed(Col),
    /// It was loaded, and has nothing highlighted or selected.
    Ready(Col),
    /// What is selected in it, if anything.
    Selected(Col, Option<Selected>),
}

/// Words selected in a page, as the page tells it.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selected {
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
}

/// The longest message taken from a page.
const MAX_MESSAGE: usize = 8 * 1024;
/// The longest quote kept, in characters: all of it is shown before sending.
const MAX_QUOTE: usize = 500;
/// How much of the text around a quote is kept.
const AROUND: usize = 32;

/// What a page says is selected, from the JSON after `select`. A page can send
/// anything, so the text is cut to size and what cannot be seen is left out.
/// `None` is a message to ignore.
#[cfg_attr(not(all(target_os = "macos", not(test))), allow(dead_code))]
fn selection(json: &str) -> Option<Option<Selected>> {
    if json.len() > MAX_MESSAGE {
        return None;
    }
    if json.is_empty() {
        return Some(None);
    }
    let said: Selected = serde_json::from_str(json).ok()?;
    let clean = |text: &str| {
        let seen = text.chars().filter(|c| {
            c.is_whitespace()
                || !(c.is_control()
                    || matches!(c,
                        '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}'))
        });
        let seen: String = seen.collect();
        seen.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let mut quote = clean(&said.quote);
    let cut = quote.char_indices().nth(MAX_QUOTE).map(|(at, _)| at);
    if let Some(at) = cut {
        quote.truncate(at);
    }
    if quote.is_empty() {
        return Some(None);
    }
    let prefix = clean(&said.prefix);
    let skip = prefix.chars().count().saturating_sub(AROUND);
    Some(Some(Selected {
        quote,
        prefix: prefix.chars().skip(skip).collect(),
        // What followed a quote that was cut short is not what follows now.
        suffix: match cut {
            Some(_) => String::new(),
            None => clean(&said.suffix).chars().take(AROUND).collect(),
        },
    }))
}

/// The web views, one a column.
#[derive(Default)]
pub(super) struct Pages {
    views: HashMap<Col, view::Page>,
    /// Something is open over the strip, so no page may be shown.
    covered: bool,
}

pub(super) type SharedPages = Rc<RefCell<Pages>>;

/// Whether this build can draw pages inside a column.
pub(super) const SUPPORTED: bool = cfg!(all(target_os = "macos", not(test)));

impl Pages {
    fn hide_all(&mut self) {
        for page in self.views.values_mut() {
            page.show(false);
        }
    }

    pub(super) fn hide(&mut self, col: &Col) {
        if let Some(page) = self.views.get_mut(col) {
            page.show(false);
        }
    }

    pub(super) fn reload(&self, col: &Col) {
        if let Some(page) = self.views.get(col) {
            page.reload();
        }
    }

    /// Highlights these words in a page, given as the JSON the script takes.
    pub(super) fn mark(&mut self, col: &Col, marks: &str) {
        if let Some(page) = self.views.get_mut(col) {
            page.mark(marks);
        }
    }

    /// The page was loaded again, so it has nothing highlighted.
    fn forget_marks(&mut self, col: &Col) {
        if let Some(page) = self.views.get_mut(col) {
            page.forget_marks();
        }
    }

    pub(super) fn script(&self, col: &Col, script: &str) {
        if let Some(page) = self.views.get(col) {
            page.script(script);
        }
    }

    /// Whether a page is drawn at `at`.
    pub(super) fn covers(&self, at: Point<Pixels>) -> bool {
        self.views.values().any(|page| page.covers(at))
    }

    /// Gives the keyboard back to the window from whichever page has it.
    pub(super) fn release_keys(&self) {
        for page in self.views.values() {
            page.release_keys();
        }
    }
}

/// Where a page may not be drawn over: run before the columns are laid out.
impl App {
    pub(super) fn arrange_pages(&mut self, blank: bool, cx: &mut Context<Self>) {
        let covered = self.view.overlay.is_some()
            || self.view.schedules.is_some()
            || self.view.settings.is_some()
            || self.menu.is_some()
            || (!self.view.pending.is_empty() && self.which_key)
            || cx.has_active_drag();
        let mut pages = self.pages.borrow_mut();
        pages.covered = covered;
        // A closed column takes its page with it.
        let cols = &self.view.cols;
        pages.views.retain(|col, page| {
            let open = cols.contains(col);
            if !open {
                page.release_keys();
            }
            open
        });
        if covered || blank || self.view.dashboard {
            pages.hide_all();
        }
    }

    /// The body of a page column.
    pub(super) fn page(
        &mut self,
        col: &Col,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let replica = replica!(self);
        debug_assert_eq!(column_kind(replica, col), ColumnKind::Page);
        let note = replica.note(&col.node);
        let words = |text: &str| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .px(px(24.))
                .text_color(p.ink3)
                .child(text.to_string())
        };
        let body = div().id("page").relative().flex_1().min_w_0();
        let line = p.line;
        let framed = move |body: Stateful<Div>, rail: Option<AnyElement>| {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .border_t_1()
                .border_color(line)
                .child(body)
                .children(rail)
        };
        let Some(note) = note else {
            return framed(body.child(words("Loading...")), None).into_any_element();
        };
        if !SUPPORTED {
            let body = body.child(words(
                "Pages are not drawn here. Press b to open this one in the browser.",
            ));
            return self.beside_page(col, on, framed, body, cx);
        }

        // Creating a view is left until the frame is drawn. A page can be large,
        // so it is copied only for a view that does not have this revision.
        let has = self.pages.borrow().views.contains_key(col);
        if !has {
            let (col, revision, html) = (col.clone(), note.revision, note.markdown.clone());
            cx.defer_in(window, move |this, window, cx| {
                this.open_page(col, revision, html, window, cx)
            });
        } else if let Some(page) = self.pages.borrow_mut().views.get_mut(col) {
            page.set_html(note.revision, &note.markdown);
        }

        let pages = self.pages.clone();
        let placed = col.clone();
        let place = canvas(
            move |bounds, window, _| {
                let mask = window.content_mask().bounds;
                // A rounding error at an edge does not count as cut off.
                let slack = px(1.);
                let whole = bounds.left() >= mask.left() - slack
                    && bounds.right() <= mask.right() + slack
                    && bounds.size.width > px(0.)
                    && bounds.size.height > px(0.);
                let mut pages = pages.borrow_mut();
                let covered = pages.covered;
                if let Some(page) = pages.views.get_mut(&placed) {
                    if whole && !covered {
                        page.place(bounds);
                        page.show(true);
                    } else {
                        page.show(false);
                    }
                }
            },
            |_, _, _, _| {},
        )
        .size_full();
        // Seen only when the view over it is hidden.
        let body = body
            .child(words(
                "The page is hidden while the column is partly off screen or something is open over it.",
            ))
            .child(place);
        self.beside_page(col, on, framed, body, cx)
    }

    fn open_page(
        &mut self,
        col: Col,
        revision: u64,
        html: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.view.cols.contains(&col) || self.pages.borrow().views.contains_key(&col) {
            return;
        }
        match view::Page::new(
            col.clone(),
            revision,
            html,
            self.page_events.clone(),
            window,
        ) {
            Ok(page) => {
                self.pages.borrow_mut().views.insert(col, page);
                cx.notify();
            }
            Err(e) => self.show_toast(format!("Cannot show the page: {e}"), true, cx),
        }
    }

    pub(super) fn page_event(
        &mut self,
        event: PageEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (col, escaped) = match event {
            PageEvent::Escape(col) => (col, true),
            PageEvent::Pressed(col) => (col, false),
            PageEvent::Ready(col) => {
                self.pages.borrow_mut().forget_marks(&col);
                self.page_selected(&col, None, cx);
                return self.redraw_node(&col.node, cx);
            }
            PageEvent::Selected(col, selected) => {
                return self.page_selected(&col, selected, cx);
            }
        };
        if let Some(i) = self.view.cols.iter().position(|c| *c == col) {
            self.view.act = Some(i);
            self.menu = None;
            // A field left focused would look like it still takes what is typed,
            // and focusing it again would not be a change.
            window.focus(&self.focus, cx);
            if escaped {
                self.pages.borrow().release_keys();
            }
            cx.notify();
        }
    }

    /// Keeps what a page says is selected, for the next comment.
    fn page_selected(&mut self, col: &Col, said: Option<Selected>, cx: &mut Context<Self>) {
        if !self.view.cols.contains(col) {
            return;
        }
        let node = col.node.clone();
        let now = match said {
            Some(said) => Some(PageSelection {
                node: node.clone(),
                quote: said.quote,
                prefix: said.prefix,
                suffix: said.suffix,
            }),
            // Nothing selected here says nothing about another page.
            None => self.view.page_selection.clone().filter(|s| s.node != node),
        };
        if self.view.page_selection != now {
            self.view.page_selection = now;
            self.redraw_node(&node, cx);
        }
    }

    /// Writes the page to a file and hands it to the default browser.
    pub(super) fn open_in_browser(&mut self, col: &Col, cx: &mut Context<Self>) {
        let Some(html) = replica!(self).note(&col.node).map(|n| n.markdown.clone()) else {
            return self.show_toast("Still loading", false, cx);
        };
        let name: String = col
            .node
            .to_string()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        let dir = std::env::temp_dir().join("lim-pages");
        let file = dir.join(format!("{name}.html"));
        let written = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, html));
        match written {
            Ok(()) => cx.open_url(&format!("file://{}", file.display())),
            Err(e) => self.show_toast(format!("Cannot write the page: {e}"), true, cx),
        }
    }
}

/// Events of every page arrive on the sender the views are given.
pub(super) type PageSender = UnboundedSender<PageEvent>;

#[cfg(all(target_os = "macos", not(test)))]
mod view {
    use std::borrow::Cow;
    use std::sync::{Arc, Mutex};

    use gpui_kit::{Bounds, Pixels, Point, Window};
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::{NewWindowResponse, Rect, WebView, WebViewBuilder};

    use super::{PageEvent, PageSender};
    use crate::view_state::Col;

    const SCHEME: &str = "limpage";
    /// Pages run script and load over https; plain http, sockets, frames and
    /// form posts are refused.
    const POLICY: &str = "default-src https: data: blob: 'unsafe-inline' 'unsafe-eval'; \
        frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'";
    /// What a page has for words with the window, and highlights with.
    const SCRIPT: &str = include_str!("page.js");

    pub(super) struct Page {
        view: WebView,
        html: Arc<Mutex<String>>,
        revision: u64,
        shown: bool,
        bounds: Option<Bounds<Pixels>>,
        /// What the page was last told to highlight.
        marks: Option<String>,
    }

    /// Leaves web and mail links to the system; nothing else is followed.
    fn hand_off(url: &str) {
        let web = ["https://", "http://", "mailto:"];
        if web.iter().any(|s| url.starts_with(s)) {
            let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn();
        }
    }

    impl Page {
        pub(super) fn new(
            col: Col,
            revision: u64,
            html: String,
            events: PageSender,
            window: &mut Window,
        ) -> Result<Self, String> {
            let html = Arc::new(Mutex::new(html));
            let served = html.clone();
            let view = WebViewBuilder::new()
                .with_custom_protocol(SCHEME.into(), move |_, _| {
                    let body = served.lock().map(|h| h.clone()).unwrap_or_default();
                    wry::http::Response::builder()
                        .header("Content-Type", "text/html; charset=utf-8")
                        .header("Content-Security-Policy", POLICY)
                        .body(Cow::Owned(body.into_bytes()))
                        .expect("a fixed set of headers")
                })
                .with_url(format!("{SCHEME}://page/"))
                // Nothing a page stores outlives its column.
                .with_incognito(true)
                .with_visible(false)
                .with_focused(false)
                .with_devtools(cfg!(debug_assertions))
                .with_initialization_script(SCRIPT)
                .with_ipc_handler(move |request| {
                    let event = match request.body().as_str() {
                        "escape" => PageEvent::Escape(col.clone()),
                        "pressed" => PageEvent::Pressed(col.clone()),
                        "ready" => PageEvent::Ready(col.clone()),
                        said => match said.strip_prefix("select").and_then(super::selection) {
                            Some(selected) => PageEvent::Selected(col.clone(), selected),
                            None => return,
                        },
                    };
                    let _ = events.unbounded_send(event);
                })
                .with_navigation_handler(|url| {
                    let own = url.starts_with("limpage://") || url == "about:blank";
                    if !own {
                        hand_off(&url);
                    }
                    own
                })
                .with_new_window_req_handler(|url, _| {
                    hand_off(&url);
                    NewWindowResponse::Deny
                })
                .build_as_child(window)
                .map_err(|e| e.to_string())?;
            Ok(Self {
                view,
                html,
                revision,
                shown: false,
                bounds: None,
                marks: None,
            })
        }

        pub(super) fn set_html(&mut self, revision: u64, html: &str) {
            if revision == self.revision {
                return;
            }
            self.revision = revision;
            if let Ok(mut held) = self.html.lock() {
                *held = html.to_owned();
            }
            self.reload();
        }

        pub(super) fn reload(&self) {
            let _ = self.view.load_url(&format!("{SCHEME}://page/"));
        }

        pub(super) fn script(&self, script: &str) {
            let _ = self.view.evaluate_script(script);
        }

        pub(super) fn mark(&mut self, marks: &str) {
            if self.marks.as_deref() != Some(marks) {
                self.script(&format!("window.__limMark && window.__limMark({marks})"));
                self.marks = Some(marks.to_owned());
            }
        }

        pub(super) fn forget_marks(&mut self) {
            self.marks = None;
        }

        pub(super) fn release_keys(&self) {
            let _ = self.view.focus_parent();
        }

        pub(super) fn covers(&self, at: Point<Pixels>) -> bool {
            self.shown && self.bounds.is_some_and(|b| b.contains(&at))
        }

        pub(super) fn show(&mut self, shown: bool) {
            if shown == self.shown {
                return;
            }
            // A hidden view must not keep the keyboard.
            if !shown {
                self.release_keys();
            }
            if self.view.set_visible(shown).is_ok() {
                self.shown = shown;
            }
        }

        pub(super) fn place(&mut self, bounds: Bounds<Pixels>) {
            if self.bounds == Some(bounds) {
                return;
            }
            let at = LogicalPosition::new(
                f64::from(f32::from(bounds.origin.x)),
                f64::from(f32::from(bounds.origin.y)),
            );
            let size = LogicalSize::new(
                f64::from(f32::from(bounds.size.width)),
                f64::from(f32::from(bounds.size.height)),
            );
            let rect = Rect {
                position: at.into(),
                size: size.into(),
            };
            if self.view.set_bounds(rect).is_ok() {
                self.bounds = Some(bounds);
            }
        }
    }
}

/// Where no page can be drawn, none is ever made.
#[cfg(not(all(target_os = "macos", not(test))))]
mod view {
    use gpui_kit::{Bounds, Pixels, Point, Window};

    use super::PageSender;
    use crate::view_state::Col;

    pub(super) struct Page;

    impl Page {
        pub(super) fn new(
            _: Col,
            _: u64,
            _: String,
            _: PageSender,
            _: &mut Window,
        ) -> Result<Self, String> {
            Err("not supported on this system".into())
        }
        pub(super) fn set_html(&mut self, _: u64, _: &str) {}
        pub(super) fn reload(&self) {}
        pub(super) fn script(&self, _: &str) {}
        pub(super) fn mark(&mut self, _: &str) {}
        pub(super) fn forget_marks(&mut self) {}
        pub(super) fn release_keys(&self) {}
        pub(super) fn covers(&self, _: Point<Pixels>) -> bool {
            false
        }
        pub(super) fn show(&mut self, _: bool) {}
        pub(super) fn place(&mut self, _: Bounds<Pixels>) {}
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_MESSAGE, MAX_QUOTE, selection};

    #[test]
    fn what_a_page_says_is_selected_is_read_strictly() {
        let said = |quote: &str| {
            let json = serde_json::json!({"quote": quote, "prefix": "a\n b ", "suffix": "c"});
            selection(&json.to_string())
        };
        let got = said("  rose\n\tto \u{202e}840\u{0} ms ").unwrap().unwrap();
        assert_eq!(got.quote, "rose to 840 ms");
        assert_eq!((got.prefix.as_str(), got.suffix.as_str()), ("a b", "c"));
        assert_eq!(said(" \u{200b} "), Some(None));
        assert_eq!(selection(""), Some(None));
        let long = said(&"é".repeat(MAX_QUOTE + 1)).unwrap().unwrap();
        assert_eq!(long.quote.chars().count(), MAX_QUOTE);
        assert_eq!(long.suffix, "");
        assert_eq!(said(&"x".repeat(MAX_MESSAGE)), None);
        for bad in [
            "{}",
            "[1]",
            r#"{"quote":"a","prefix":"","suffix":"","to":"a1"}"#,
        ] {
            assert_eq!(selection(bad), None, "{bad}");
        }
    }
}
