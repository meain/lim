//! The review column: how behaviour changes, then the code, as one continuous
//! list with an outline beside it when there is room.

use gpui_kit::base::TestSupportExt as _;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui_kit::App as App_;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{
    Anchor, Comment, CommentId, DiffLine, Evidence, FileChange, LineKind, Marked, NodeId,
    ReviewProgress, Verdict,
};

use super::column::button;
use super::menu::Target;
use super::{App, replica, syntax};
use crate::keys::Act;
use crate::view_state::diff::{CodeLine, Doc, Row, unsent};
use crate::view_state::{Col, Writing, review_doc};

/// The narrowest review column with room for the outline.
const RAIL_FROM: f32 = 720.;
const RAIL_WIDTH: f32 = 220.;

/// A review column's diff as last drawn.
pub(super) struct DiffView {
    pub(super) doc: Rc<Doc>,
    pub(super) list: ListState,
    /// What each row was, to tell the list which ones changed.
    keys: Vec<u64>,
    /// The movement it has scrolled for.
    moved: u64,
    /// The row under the cursor, the rows selected and the one with the field.
    cursor: Option<usize>,
    selected: std::ops::RangeInclusive<usize>,
    writing: Option<usize>,
    /// The colours of each line of code drawn so far, by its place in the
    /// document, and whether they are for the dark theme.
    styles: HashMap<usize, syntax::Styles>,
    dark: bool,
}

impl DiffView {
    /// Colours the stretch of one file's lines that row `ix` is in.
    fn colour(&mut self, ix: usize, dark: bool, theme: &HighlightTheme) {
        let Some(Row::Line(at)) = self.doc.rows.get(ix) else {
            return;
        };
        if self.dark != dark {
            self.dark = dark;
            self.styles.clear();
        }
        if self.styles.contains_key(at) {
            return;
        }
        let file = self.doc.lines[*at].file;
        let same = |row: &Row| match row {
            Row::Line(i) if self.doc.lines[*i].file == file => Some(*i),
            _ => None,
        };
        let mut run: Vec<usize> = self.doc.rows[..ix].iter().rev().map_while(same).collect();
        run.reverse();
        run.extend(self.doc.rows[ix..].iter().map_while(same));
        let shown: Vec<(LineKind, String)> = run
            .iter()
            .map(|i| &self.doc.lines[*i])
            .map(|l| (l.kind, l.text.replace('\t', "    ")))
            .collect();
        let code: Vec<_> = shown.iter().map(|(k, t)| (*k, t.as_str())).collect();
        let styles = syntax::diff(&self.doc.lines[*at].path, &code, theme);
        self.styles.extend(run.into_iter().zip(styles));
    }

    /// Tells the list which rows differ. Only those are measured again, so the
    /// place is kept.
    fn measure_changed(&mut self, doc: &Doc, writing: Option<usize>) {
        let rows = doc.rows.iter().enumerate();
        let keys: Vec<u64> = rows
            .map(|(i, r)| row_key(doc, r, writing == Some(i)))
            .collect();
        let head = self
            .keys
            .iter()
            .zip(&keys)
            .take_while(|(a, b)| a == b)
            .count();
        let most = self.keys.len().min(keys.len()) - head;
        let ends = self.keys.iter().rev().zip(keys.iter().rev());
        let tail = ends.take(most).take_while(|(a, b)| a == b).count();
        if head + tail < self.keys.len() || head + tail < keys.len() {
            self.list
                .splice(head..self.keys.len() - tail, keys.len() - tail - head);
        }
        self.keys = keys;
    }
}

fn row_key(doc: &Doc, row: &Row, writing: bool) -> u64 {
    let mut h = DefaultHasher::new();
    std::mem::discriminant(row).hash(&mut h);
    writing.hash(&mut h);
    match row {
        Row::OutdatedHead => {}
        Row::Outdated(id) => id.to_string().hash(&mut h),
        Row::Section(i) => doc.sections[*i].title.hash(&mut h),
        Row::File(i) | Row::NoText(i) => {
            let f = &doc.files[*i];
            (&f.path, f.section, f.folded).hash(&mut h);
        }
        Row::Gap { file, n, .. } => (&doc.files[*file].path, n).hash(&mut h),
        Row::Line(i) => {
            let l = &doc.lines[*i];
            (&l.path, l.old, l.new, &l.text).hash(&mut h);
            doc.threads.get(i).map_or(0, Vec::len).hash(&mut h);
        }
    }
    h.finish()
}

fn counts(added: usize, removed: usize) -> String {
    match (added, removed) {
        (a, 0) => format!("+{a}"),
        (0, r) => format!("\u{2212}{r}"),
        (a, r) => format!("+{a} \u{2212}{r}"),
    }
}

impl App {
    /// A block of rows. Long lines scroll sideways; `name` keeps the position.
    fn code_block(&self, name: String, rows: Vec<AnyElement>) -> Div {
        let p = self.palette;
        let scroll = self
            .code_scroll
            .borrow_mut()
            .entry(name.clone())
            .or_default()
            .clone();
        let lines = div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_full()
            .children(rows);
        let block = div()
            .id(SharedString::from(name))
            .flex()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&scroll)
            .child(lines);
        div()
            .flex_none()
            .mt(px(8.))
            .py(px(8.))
            .rounded(px(6.))
            .bg(p.raised)
            .font_family(self.mono())
            .text_size(px(12.5))
            .line_height(px(20.))
            // A sideways swipe over code that can scroll stays off the strip.
            .on_scroll(move |event, window, cx| {
                let sideways = event.delta.pixel_delta(window.line_height()).x != px(0.);
                if sideways && scroll.max_offset().x > px(0.) {
                    cx.stop_propagation();
                }
            })
            .child(block)
    }

    fn code_line(&self, kind: LineKind, text: &str, styles: &syntax::Styles) -> Div {
        let p = self.palette;
        let sign = match kind {
            LineKind::Add => '+',
            LineKind::Remove => '-',
            LineKind::Context => ' ',
        };
        div()
            .px(px(12.))
            .whitespace_nowrap()
            .when(kind == LineKind::Add, |d| d.bg(p.add))
            .when(kind == LineKind::Remove, |d| d.bg(p.del))
            .child(
                div()
                    .flex()
                    .child(format!("{sign}\u{a0}"))
                    .child(StyledText::new(text.to_owned()).with_highlights(styles.clone())),
            )
    }

    fn snippet(&self, name: String, path: &str, code: &[DiffLine], cx: &App_) -> Div {
        let lines: Vec<_> = code.iter().map(|l| (l.kind, l.text.as_str())).collect();
        let theme = &cx.theme().highlight_theme;
        let styles = self.syntax.diff(path, &lines, theme, self.dark);
        let rows = lines
            .iter()
            .zip(styles.iter())
            .map(|((kind, text), s)| self.code_line(*kind, text, s).into_any_element())
            .collect();
        self.code_block(name, rows)
    }

    fn marked(&self, marked: &Marked, color: Hsla) -> StyledText {
        let Marked {
            prefix,
            mark,
            suffix,
        } = marked;
        let range = prefix.len()..prefix.len() + mark.len();
        let style = HighlightStyle {
            background_color: Some(color),
            ..Default::default()
        };
        StyledText::new(format!("{prefix}{mark}{suffix}"))
            .with_highlights((!mark.is_empty()).then_some((range, style)))
    }

    fn lead(text: String) -> Div {
        div()
            .max_w(px(460.))
            .mb(px(20.))
            .text_size(px(17.))
            .line_height(px(24.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text)
    }

    /// The written review: a sentence, examples, and what is left out.
    fn behaviour(&self, col: &Col, on: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let Some(doc) = review_doc(replica!(self), &col.node) else {
            return div().text_color(p.ink2).child("No written review.");
        };
        let st = self.view.state(col);
        // Examples name no file: the change's first with a grammar stands in.
        let path = doc
            .steps
            .iter()
            .flat_map(|s| &s.files)
            .map(|f| f.path.as_str())
            .find(|p| syntax::language(p).is_some())
            .unwrap_or_default();
        let examples: Vec<_> = doc
            .examples
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let cur = on && i == st.cursor;
                let label = |t: &'static str| {
                    div()
                        .flex_none()
                        .w(px(52.))
                        .text_size(px(12.))
                        .text_color(p.ink3)
                        .child(t)
                };
                let code = st.open.contains(&i).then(|| {
                    let name = format!("{}-example-{i}", col.node);
                    self.snippet(name, path, &e.code, cx)
                });
                let col = col.clone();
                div()
                    .id(("example", i))
                    .relative()
                    .mx(px(-6.))
                    .px(px(8.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(p.line)
                    .when(i == doc.examples.len() - 1, |d| d.border_b_1())
                    .when(cur, |d| {
                        d.bg(p.sel).child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(2.))
                                .bg(p.here),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let st = this.view.state_mut(&col);
                        st.cursor = i;
                        if !st.open.remove(&i) {
                            st.open.insert(i);
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .mb(px(6.))
                            .line_height(px(18.))
                            .child(e.input.clone())
                            .child(div().text_size(px(12.)).text_color(p.ink3).child(
                                match e.evidence {
                                    Evidence::Tested { .. } => "tested by running it",
                                    Evidence::Inferred => "inferred, not run",
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .line_height(px(20.))
                            .child(label("Before"))
                            .child(div().flex_1().child(self.marked(&e.before, p.del))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .line_height(px(20.))
                            .child(label("After"))
                            .child(div().flex_1().child(self.marked(&e.after, p.add))),
                    )
                    .children(code)
            })
            .collect();
        let fact = |title: &'static str, text: &[String]| {
            (!text.is_empty()).then(|| {
                div()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .mt(px(24.))
                            .mb(px(8.))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_color(p.ink2)
                            .line_height(px(20.))
                            .max_w(px(480.))
                            .children(text.iter().map(|t| div().child(t.clone()))),
                    )
            })
        };
        div()
            .child(Self::lead(doc.lead.clone()))
            .children(examples)
            .children(fact("Unchanged", &doc.unchanged))
            .children(fact("Not sure about", &doc.unsure))
    }

    /// Builds the column's document and brings its list in step.
    fn refresh_diff(&mut self, col: &Col) {
        let replica = replica!(self);
        let doc = self.view.doc(replica, col);
        let st = self.view.state(col);
        let here = doc.resolve(st.at.as_ref());
        let cursor = doc.stops.get(here).copied();
        let selected = match &st.mark {
            Some(mark) => {
                let other = doc.stops.get(doc.resolve(Some(mark))).copied();
                let (a, b) = (cursor.unwrap_or(0), other.unwrap_or(0));
                a.min(b)..=a.max(b)
            }
            #[allow(clippy::reversed_empty_ranges)]
            None => 1..=0,
        };
        let writing = match self.writing() {
            Some(Writing::Line { node, at, .. }) if *node == col.node => {
                doc.stops.get(doc.resolve(Some(at))).copied()
            }
            _ => None,
        };
        for path in &doc.wanted {
            self.backend.file(&col.node, path);
        }
        let view = self.diffs.entry(col.clone()).or_insert_with(|| DiffView {
            doc: Rc::default(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            keys: Vec::new(),
            moved: 0,
            cursor: None,
            selected: 0..=0,
            writing: None,
            styles: HashMap::new(),
            dark: false,
        });
        if !Rc::ptr_eq(&view.doc, &doc) {
            view.styles.clear();
        }
        if !Rc::ptr_eq(&view.doc, &doc) || view.writing != writing {
            view.measure_changed(&doc, writing);
        }
        if view.moved != st.moved
            && let Some(row) = cursor
        {
            if st.jumped {
                // With its file's header, and a heading, in view.
                view.list.scroll_to(ListOffset {
                    item_ix: row.saturating_sub(2),
                    offset_in_item: px(0.),
                });
            } else {
                view.list.scroll_to_reveal_item(row);
                // The stuck file name covers the top: keep the cursor under it.
                if view.list.logical_scroll_top().item_ix + 1 >= row {
                    view.list.scroll_to(ListOffset {
                        item_ix: row.saturating_sub(2),
                        offset_in_item: px(0.),
                    });
                }
            }
            view.moved = st.moved;
        }
        view.doc = doc;
        view.cursor = cursor;
        view.selected = selected;
        view.writing = writing;
    }

    fn comment_box(&self, c: &Comment, tag: String) -> Div {
        let p = self.palette;
        div()
            .my(px(4.))
            .max_w(px(520.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(p.edge)
            .border_l_2()
            .border_color(if c.sent { p.here } else { p.needdot })
            .bg(p.surface)
            .font_family(SharedString::from(self.config.ui_font.clone()))
            .text_size(px(12.))
            .line_height(px(17.))
            .text_color(p.ink2)
            .child(div().text_color(p.ink3).child(tag))
            .child(self.thread(c))
    }

    fn tag(c: &Comment) -> String {
        let state = if c.sent { "sent" } else { "not sent" };
        match &c.anchor {
            Anchor::Line {
                line,
                end: Some(end),
                ..
            } => format!("lines {line}\u{2013}{end}, {state}"),
            Anchor::Line { line, .. } => format!("line {line}, {state}"),
            Anchor::Text { .. } | Anchor::Page { .. } => state.to_owned(),
        }
    }

    fn find_comment(&self, col: &Col, id: &CommentId) -> Option<&Comment> {
        let content = replica!(self).content(&col.node)?;
        content.comments().iter().find(|c| c.id == *id)
    }

    fn code_row(
        &self,
        col: &Col,
        l: &CodeLine,
        row: usize,
        cursor: bool,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette;
        let number = |n: Option<u32>| {
            div()
                .flex_none()
                .w(px(38.))
                .pr(px(6.))
                .text_color(p.ink3)
                .flex()
                .justify_end()
                .child(n.map(|n| n.to_string()).unwrap_or_default())
        };
        let (sign, bg, word) = match l.kind {
            LineKind::Add => ('+', Some(p.add), p.addw),
            LineKind::Remove => ('-', Some(p.del), p.delw),
            LineKind::Context => (' ', None, p.raised),
        };
        // Tabs and nothing else would collapse the row.
        let shown = l.text.replace('\t', "    ");
        let words = l.words.clone().map(|w| {
            let at = |to: usize| to + 3 * l.text[..to].matches('\t').count();
            (
                at(w.start)..at(w.end),
                HighlightStyle {
                    background_color: Some(word),
                    ..Default::default()
                },
            )
        });
        let styles = self.diffs.get(col).and_then(|v| match v.doc.rows.get(row) {
            Some(Row::Line(i)) => v.styles.get(i),
            _ => None,
        });
        let styles = styles.map(Vec::as_slice).unwrap_or_default();
        let shown_styles = syntax::with(styles, words);
        let col = col.clone();
        let asked = col.clone();
        // Lines are named by their place among the stops.
        let stop = self
            .diffs
            .get(&col)
            .and_then(|v| v.doc.stops.binary_search(&row).ok())
            .unwrap_or_default();
        div()
            .id(("line", stop))
            .test_support()
            .debug_selector(move || format!("line-{stop}"))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    let target = Target::Line(asked.clone(), stop);
                    this.open_menu(target, event.position, window, cx);
                }),
            )
            .flex()
            .border_l_2()
            .border_color(if cursor { p.here } else { transparent_black() })
            .when_some(bg, |d, bg| d.bg(bg))
            .when(cursor && bg.is_none(), |d| d.bg(p.sel))
            .when(selected, |d| d.bg(p.here.opacity(0.18)))
            .child(number(l.old))
            .child(number(l.new))
            .child(div().flex_none().w(px(14.)).child(sign.to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr(px(8.))
                    .child(StyledText::new(shown).with_highlights(shown_styles)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.click_line(&col, row, event.modifiers().shift);
                cx.notify();
            }))
    }

    /// Puts the cursor on a row; with Shift, selects from where it was.
    fn click_line(&mut self, col: &Col, row: usize, extend: bool) {
        let Some(view) = self.diffs.get(col) else {
            return;
        };
        let Some(stop) = view.doc.stops.iter().position(|r| *r == row) else {
            return;
        };
        let at = view.doc.at(stop);
        let st = self.view.state_mut(col);
        if extend {
            let from = st.mark.take().or_else(|| st.at.clone());
            st.mark = from.or_else(|| view.doc.at(view.doc.resolve(None)));
        } else {
            st.mark = None;
        }
        st.at = at;
    }

    fn file_row(&self, col: &Col, file: usize, cursor: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let Some(view) = self.diffs.get(col) else {
            return div();
        };
        let f = &view.doc.files[file];
        let tab = self.view.shown_tab(replica!(self), col);
        let (col1, col2) = (col.clone(), col.clone());
        let name = match f.change {
            FileChange::Added => format!("{}  (new)", f.path),
            FileChange::Deleted => format!("{}  (deleted)", f.path),
            FileChange::Renamed => format!("{}  (renamed)", f.path),
            FileChange::Modified => f.path.clone(),
        };
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(5.))
            .px(px(8.))
            .bg(if cursor { p.sel } else { p.raised })
            .border_l_2()
            .border_color(if cursor { p.here } else { transparent_black() })
            .font_family(self.mono())
            .text_size(px(12.))
            .child(
                div()
                    .id(("fold", file))
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .child(format!(
                        "{} {name}",
                        if f.folded { "\u{25b8}" } else { "\u{25be}" }
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view.toggle_file(&col1, file, replica!(this));
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(p.ink3)
                    .child(counts(f.added, f.removed)),
            )
            .when(tab == 2, |d| {
                d.child(
                    div()
                        .id(("viewed", file))
                        .test_support()
                        .flex_none()
                        .cursor_pointer()
                        .font_family(SharedString::from(self.config.ui_font.clone()))
                        .text_color(if f.viewed { p.here } else { p.ink3 })
                        .child(if f.viewed {
                            "\u{2713} viewed"
                        } else {
                            "m: viewed"
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let effects = this.view.toggle_viewed(&col2, file, replica!(this));
                            this.run(effects, window, cx);
                        })),
                )
            });
        div().pt(px(12.)).child(head)
    }

    /// The field for a comment, under its line.
    fn composer(&self, node: &NodeId, ask: bool, cx: &mut Context<Self>) -> Div {
        let p = self.colors(node);
        let buttons = [
            ("Add to review", "Enter", false),
            ("Ask now", "\u{2318}Enter", true),
        ];
        div()
            .mx(px(12.))
            .my(px(4.))
            .max_w(px(520.))
            .font_family(SharedString::from(self.config.ui_font.clone()))
            .child(Input::new(&self.comment))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .mt(px(4.))
                    .text_size(px(12.))
                    .children(buttons.into_iter().filter(|(_, _, now)| *now || !ask).map(
                        |(label, key, now)| {
                            let key = if ask { "Enter" } else { key };
                            button(label, label, key, now == ask, p).on_click(cx.listener(
                                move |this, _, window, cx| this.submit_comment(now, window, cx),
                            ))
                        },
                    )),
            )
    }

    fn diff_row(&mut self, col: &Col, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let Some(view) = self.diffs.get(col) else {
            return div().into_any_element();
        };
        let doc = view.doc.clone();
        let (cursor, selected, writing) = (
            view.cursor == Some(ix) && self.view.active() == Some(col),
            view.selected.contains(&ix),
            view.writing == Some(ix),
        );
        let row = div().w_full().px(px(16.));
        let Some(kind) = doc.rows.get(ix) else {
            return row.into_any_element();
        };
        match kind {
            Row::OutdatedHead => row
                .pt(px(8.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Comments on lines that have changed"),
            Row::Outdated(id) => row
                .border_l_2()
                .border_color(if cursor { p.here } else { transparent_black() })
                .children(self.find_comment(col, id).map(|c| {
                    let path = match &c.anchor {
                        Anchor::Line { path, .. } => path.clone(),
                        Anchor::Text { .. } | Anchor::Page { .. } => String::new(),
                    };
                    div()
                        .child(
                            div()
                                .font_family(self.mono())
                                .text_size(px(12.))
                                .text_color(p.ink3)
                                .child(format!("{path}: {}", c.anchor.quote())),
                        )
                        .child(self.comment_box(c, format!("outdated, {}", Self::tag(c))))
                })),
            Row::Section(i) => {
                let s = &doc.sections[*i];
                let replica = replica!(self);
                let others = s
                    .shared_with
                    .iter()
                    .filter_map(|id| replica.node(id).map(|n| n.title.clone()))
                    .collect::<Vec<_>>();
                row.pt(px(16.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .child(s.title.clone()),
                    )
                    .child(div().text_color(p.ink2).child(s.why.clone()))
                    .when(!others.is_empty(), |d| {
                        d.child(div().text_color(p.ink2).child(format!(
                            "{} worked in the same directory, so some of this may be theirs.",
                            others.join(", ")
                        )))
                    })
            }
            Row::File(f) => row.child(self.file_row(col, *f, cursor, cx)),
            Row::Gap { file, n, hidden } => {
                let (path, n) = (doc.files[*file].path.clone(), *n);
                let col = col.clone();
                let said = match hidden {
                    Some(1) => "1 unchanged line".to_owned(),
                    Some(h) => format!("{h} unchanged lines"),
                    None => "unchanged lines below".to_owned(),
                };
                row.child(
                    div()
                        .id(("gap", ix))
                        .test_support()
                        .px(px(10.))
                        .bg(p.raised)
                        .text_size(px(12.))
                        .text_color(p.ink3)
                        .cursor_pointer()
                        .child(format!("\u{22ef} {said}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let effects = this.view.unfold(&col, path.clone(), n);
                            this.run(effects, window, cx);
                        })),
                )
            }
            Row::Line(i) => {
                let (dark, theme) = (self.dark, cx.theme().highlight_theme.clone());
                if let Some(view) = self.diffs.get_mut(col) {
                    view.colour(ix, dark, &theme);
                }
                let line = self.code_row(col, &doc.lines[*i], ix, cursor, selected, cx);
                let threads: Vec<_> = doc
                    .threads
                    .get(i)
                    .into_iter()
                    .flatten()
                    .filter_map(|id| self.find_comment(col, id))
                    .map(|c| self.comment_box(c, Self::tag(c)).mx(px(12.)))
                    .collect();
                let ask = matches!(self.writing(), Some(Writing::Line { ask: true, .. }));
                row.font_family(self.mono())
                    .text_size(px(12.5))
                    .line_height(px(20.))
                    .child(line)
                    .children(threads)
                    .when(writing, |d| d.child(self.composer(&col.node, ask, cx)))
            }
            Row::NoText(f) => {
                let file = &doc.files[*f];
                row.py(px(4.))
                    .text_size(px(12.))
                    .text_color(p.ink2)
                    .child(format!("{:?}, no text to show", file.change))
            }
        }
        .into_any_element()
    }

    /// The outline: sections and their files, with what is read and commented.
    fn rail(&self, col: &Col, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let p = self.palette;
        let view = self.diffs.get(col)?;
        let doc = &view.doc;
        let here = view.cursor.map(|row| {
            let before = doc.files.iter().take_while(|f| f.row <= row);
            before.count().saturating_sub(1)
        });
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut section = None;
        for (i, f) in doc.files.iter().enumerate() {
            if section != Some(f.section) {
                section = Some(f.section);
                let title = &doc.sections[f.section].title;
                if !title.is_empty() {
                    rows.push(
                        div()
                            .px(px(10.))
                            .pt(px(8.))
                            .truncate()
                            .text_size(px(11.))
                            .text_color(p.ink3)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title.clone())
                            .into_any_element(),
                    );
                }
            }
            let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_owned();
            let col = col.clone();
            rows.push(
                div()
                    .id(("outline", i))
                    .test_support()
                    .flex()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(2.))
                    .border_l_2()
                    .border_color(if here == Some(i) {
                        p.here
                    } else {
                        transparent_black()
                    })
                    .when(here == Some(i), |d| d.bg(p.sel))
                    .cursor_pointer()
                    .child(div().flex_none().text_color(p.ink3).child(if f.viewed {
                        "\u{2713}"
                    } else {
                        "\u{25cb}"
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(f.viewed, |d| d.text_color(p.ink3))
                            .child(name),
                    )
                    .when(f.comments > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(p.need)
                                .child(format!("\u{25cf}{}", f.comments)),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_color(p.ink3)
                            .child(counts(f.added, f.removed)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view.go_to_file(&col, i, replica!(this));
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("rail")
                .flex_none()
                .w(px(RAIL_WIDTH))
                .h_full()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .border_r_1()
                .border_color(p.line)
                .bg(p.raised)
                .text_size(px(12.))
                .pb(px(12.))
                .children(rows),
        )
    }

    /// The diff: outline, list and the header of the file being read.
    fn changes(&mut self, col: &Col, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        self.refresh_diff(col);
        let wide = self
            .review_widths
            .borrow()
            .get(col)
            .is_some_and(|w| *w >= RAIL_FROM);
        let widths = self.review_widths.clone();
        let app = cx.entity();
        let measured = col.clone();
        // The outline needs room, which is only known once laid out.
        let measure = canvas(
            move |bounds, _, cx| {
                let width = f32::from(bounds.size.width);
                let old = widths.borrow_mut().insert(measured, width);
                if old.is_none_or(|old| (old >= RAIL_FROM) != (width >= RAIL_FROM)) {
                    cx.defer(move |cx| app.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let body = div().relative().flex_1().min_h_0().flex().child(measure);
        let Some(view) = self.diffs.get(col) else {
            return body;
        };
        if view.doc.rows.is_empty() {
            return body.child(
                div()
                    .px(px(24.))
                    .text_color(p.ink2)
                    .child("No changes to review yet."),
            );
        }
        let top = view.list.logical_scroll_top();
        // Stays at the top once its own header has scrolled away. A header or
        // heading that is wholly at the top must not be covered.
        let at_top = top.offset_in_item == px(0.)
            && matches!(
                view.doc.rows.get(top.item_ix),
                Some(Row::File(_) | Row::Section(_) | Row::OutdatedHead)
            );
        let stuck = view
            .doc
            .files
            .iter()
            .rev()
            .find(|f| f.row <= top.item_ix)
            .filter(|f| !at_top && !f.folded)
            .map(|f| f.path.clone());
        let list_state = view.list.clone();
        let app = cx.entity();
        let drawn = col.clone();
        // Laying the list out can move it (a jump to a row not yet measured),
        // after the header above was chosen. Draw again if it did.
        let (state, again) = (list_state.clone(), app.clone());
        let settle = canvas(
            move |_, _, cx| {
                let now = state.logical_scroll_top();
                if now.item_ix != top.item_ix || now.offset_in_item != top.offset_in_item {
                    let again = again.clone();
                    cx.defer(move |cx| again.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0();
        let rows = list(list_state, move |ix, _, cx| {
            app.update(cx, |this, cx| this.diff_row(&drawn, ix, cx))
        })
        .size_full();
        body.when(wide, |d| d.children(self.rail(col, cx))).child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(rows)
                .child(settle)
                .children(stuck.map(|path| {
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .px(px(24.))
                        .py(px(4.))
                        .bg(p.surface)
                        .border_b_1()
                        .border_color(p.line)
                        .font_family(self.mono())
                        .text_size(px(12.))
                        .truncate()
                        .child(path)
                })),
        )
    }

    /// What is waiting, under the diff.
    fn tray(&self, col: &Col) -> Option<Div> {
        let p = self.palette;
        let replica = replica!(self);
        let mut said = Vec::new();
        match unsent(replica, &col.node).len() {
            0 => {}
            1 => said.push("1 comment waits for your verdict".to_owned()),
            n => said.push(format!("{n} comments wait for your verdict")),
        }
        if let Some(view) = self.diffs.get(col) {
            match view.doc.outdated.len() {
                0 => {}
                1 => said.push("1 comment is on a line that changed".to_owned()),
                n => said.push(format!("{n} comments are on lines that changed")),
            }
        }
        if self.view.moved_on(col, replica) {
            said.push("Changed since you looked".to_owned());
        }
        (!said.is_empty()).then(|| {
            div()
                .flex_none()
                .px(px(24.))
                .py(px(6.))
                .bg(p.needbg)
                .text_color(p.need)
                .text_size(px(12.))
                .child(said.join("  \u{b7}  "))
        })
    }

    pub(super) fn review(
        &mut self,
        col: &Col,
        column: usize,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.colors(&col.node);
        self.view.see(col, replica!(self));
        let scroll = self.scroll_handle(col);
        let tab = self.view.state(col).tab;
        let shown = self.view.shown_tab(replica!(self), col);
        let tabs = div().flex().flex_none().gap(px(16.)).children(
            ["Behaviour", "Changes", "Turns"]
                .into_iter()
                .enumerate()
                .map(|(i, name)| {
                    let here = tab == i + 1;
                    let act = [Act::Tab1, Act::Tab2, Act::Tab3][i];
                    div()
                        .id(("tab", i))
                        .test_support()
                        .flex()
                        .gap(px(5.))
                        .pb(px(4.))
                        .border_b_2()
                        .border_color(if here { p.accent } else { transparent_black() })
                        .text_color(if here { p.ink } else { p.ink3 })
                        .when(here, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.act_in(column, act, window, cx)
                        }))
                        .child(name)
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.ink3)
                                .child(format!("{}", i + 1)),
                        )
                }),
        );
        let replica = replica!(self);
        let loaded = replica.content(&col.node).is_some();
        let progress = replica.review(&col.node).map(|r| r.progress.clone());
        let has_changes = replica.content(&col.node).is_some_and(|c| {
            c.changes().is_some_and(|c| !c.files.is_empty())
                || c.turns().iter().any(|t| !t.files.is_empty())
        });
        let note = |text: String| {
            div()
                .flex_none()
                .px(px(24.))
                .pb(px(8.))
                .text_color(p.ink2)
                .child(text)
        };
        let said = match &progress {
            Some(ReviewProgress::Generating) if shown == 1 => {
                Some("Writing the review. The diff is on tabs 2 and 3 meanwhile.".to_owned())
            }
            Some(ReviewProgress::Failed { error }) if tab == 1 => {
                Some(format!("Could not write the review: {error}"))
            }
            None if tab == 1 && has_changes => {
                Some("No written review yet: this is the plain diff.".to_owned())
            }
            _ => None,
        };
        let diff = (loaded && shown != 1).then(|| self.changes(col, cx));
        let progress_line = self.diffs.get(col).filter(|_| shown == 2).map(|view| {
            let files = &view.doc.files;
            let viewed = files.iter().filter(|f| f.viewed).count();
            format!("{viewed}/{} viewed, since last accept", files.len())
        });
        let top = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .px(px(24.))
            .pt(px(12.))
            .pb(px(12.))
            .child(tabs)
            .children(progress_line.map(|l| {
                div()
                    .ml_auto()
                    .text_size(px(12.))
                    .text_color(p.ink3)
                    .child(l)
            }));
        let content = if !loaded {
            note("Loading...".into()).into_any_element()
        } else if let Some(diff) = diff {
            diff.into_any_element()
        } else {
            div()
                .id("review")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&scroll)
                .px(px(24.))
                .pb(px(24.))
                .children(
                    matches!(progress, Some(ReviewProgress::Ready { .. }))
                        .then(|| self.behaviour(col, on, cx)),
                )
                .into_any_element()
        };
        let verdict = replica!(self).review(&col.node).and_then(|r| r.verdict);
        let actions = if verdict.is_none() && has_changes {
            div()
                .flex()
                .flex_none()
                .gap(px(6.))
                .items_center()
                .px(px(24.))
                .py(px(10.))
                .border_t_1()
                .border_color(p.line)
                .children(
                    [
                        ("Accept", "y", Act::Approve, true),
                        ("Send back", "x", Act::Reject, false),
                    ]
                    .map(|(label, key, act, primary)| {
                        button(label, label, key, primary, p).on_click(cx.listener(
                            move |this, _, window, cx| this.act_in(column, act, window, cx),
                        ))
                    }),
                )
        } else {
            let said = match verdict {
                Some(Verdict::Accepted) => "Accepted",
                Some(Verdict::SentBack) => "Sent back to the agent",
                None => "",
            };
            div()
                .flex_none()
                .px(px(24.))
                .py(px(10.))
                .text_color(p.ink2)
                .child(said)
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(top)
            .children(said.map(note))
            .child(content)
            .children((shown != 1).then(|| self.tray(col)).flatten())
            .child(actions)
            .into_any_element()
    }
}
