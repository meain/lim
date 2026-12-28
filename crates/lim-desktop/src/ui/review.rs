//! The review column: how behaviour changes, then the code.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{
    Anchor, Comment, DiffLine, Evidence, FileDiff, LineKind, Marked, NodeId, ReviewProgress,
    Verdict,
};

use super::column::button;
use super::menu::Target;
use super::{App, hint, kbd, replica};
use crate::keys::Act;
use crate::view_state::{CodeLine, Col, Writing, code_lines, review_doc, review_page};

/// Lines of one diff page that are drawn.
const MAX_LINES: usize = 2000;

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

    fn code_line(&self, kind: LineKind, text: &str) -> Div {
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
            .child(format!("{sign} {text}"))
    }

    fn snippet(&self, name: String, code: &[DiffLine]) -> Div {
        let rows = code
            .iter()
            .map(|l| self.code_line(l.kind, &l.text).into_any_element())
            .collect();
        self.code_block(name, rows)
    }

    /// The files of a page, with a cursor, comments and the comment field.
    fn diff(
        &self,
        col: &Col,
        files: Vec<&FileDiff>,
        cursor: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let p = self.palette;
        let comments: &[Comment] = replica!(self)
            .content(&col.node)
            .map_or(&[], |c| c.comments());
        let lines: Vec<CodeLine> = code_lines(files.iter().copied())
            .into_iter()
            .take(MAX_LINES)
            .collect();
        let mut blocks = Vec::new();
        let mut at = 0;
        while at < lines.len() {
            let path = lines[at].path.clone();
            let mut rows = Vec::new();
            while at < lines.len() && lines[at].path == path {
                let l = &lines[at];
                let n = at;
                let col2 = col.clone();
                let asked = col.clone();
                let cur = cursor == Some(n);
                rows.push(
                    div()
                        .id(("line", n))
                        .test_support()
                        .debug_selector(move || format!("line-{n}"))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                let target = Target::Line(asked.clone(), n);
                                this.open_menu(target, event.position, window, cx);
                            }),
                        )
                        .border_l_2()
                        .border_color(if cur { p.here } else { transparent_black() })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.view.state_mut(&col2).line = n;
                            cx.notify();
                        }))
                        .child(
                            self.code_line(l.kind, &l.text)
                                .when(cur && l.kind == LineKind::Context, |d| d.bg(p.sel)),
                        )
                        .into_any_element(),
                );
                let here: Vec<_> = comments
                    .iter()
                    .filter(|c| !c.resolved)
                    .filter(|c| {
                        matches!(&c.anchor, Anchor::Line { path, line, quote }
                            if *path == l.path && *line == l.line && *quote == l.text)
                    })
                    .map(|c| self.thread(c))
                    .collect();
                let writing = matches!(self.writing(),
                    Some(Writing::Line { node, index, .. }) if *node == col.node && *index == n);
                if !here.is_empty() || writing {
                    rows.push(
                        div()
                            .mx(px(12.))
                            .my(px(4.))
                            .max_w(px(440.))
                            .pl(px(8.))
                            .border_l_2()
                            .border_color(p.needdot)
                            .font_family(SharedString::from(self.config.ui_font.clone()))
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(p.ink2)
                            .children(here)
                            .when(writing, |d| d.child(Input::new(&self.comment)))
                            .into_any_element(),
                    );
                }
                at += 1;
            }
            blocks.push(
                div()
                    .flex_none()
                    .mt(px(16.))
                    .child(
                        div()
                            .font_family(self.mono())
                            .text_size(px(12.))
                            .text_color(p.ink2)
                            .child(path.clone()),
                    )
                    .child(self.code_block(format!("{}-{path}", col.node), rows)),
            );
        }
        // Binary files and renames have no lines to show.
        for f in files.iter().filter(|f| f.hunks.is_empty()) {
            blocks.push(
                div()
                    .mt(px(12.))
                    .text_size(px(12.))
                    .text_color(p.ink2)
                    .child(format!("{}: {:?}, no text to show", f.path, f.change)),
            );
        }
        blocks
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
                let code = st
                    .open
                    .contains(&i)
                    .then(|| self.snippet(format!("{}-example-{i}", col.node), &e.code));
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

    /// A step of the walkthrough or a turn.
    fn pages(&self, col: &Col, tab: usize, on: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let st = self.view.state(col);
        let replica = replica!(self);
        let Some(page) = review_page(replica, &col.node, tab, st.page) else {
            return div().text_color(p.ink2).child("No changes yet.");
        };
        let others = page
            .shared_with
            .iter()
            .filter_map(|id: &NodeId| replica.node(id).map(|n| n.title.clone()))
            .collect::<Vec<_>>();
        let cursor = on.then_some(st.line);
        div()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .mb(px(12.))
                    .text_color(p.ink2)
                    .child(format!(
                        "{} {} of {}",
                        page.noun,
                        page.index + 1,
                        page.count
                    ))
                    .when(page.count > 1, |d| d.child(kbd(",", p)).child(kbd(".", p))),
            )
            .child(Self::lead(page.title))
            .child(
                div()
                    .max_w(px(480.))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .child(page.why),
            )
            .when(!others.is_empty(), |d| {
                d.child(div().mt(px(8.)).text_color(p.ink2).child(format!(
                    "{} worked in the same directory, so some of this may be theirs.",
                    others.join(", ")
                )))
            })
            .children(self.diff(col, page.files, cursor, cx))
    }

    pub(super) fn review(
        &mut self,
        col: &Col,
        column: usize,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let scroll = self.scroll_handle(col);
        let tab = self.view.state(col).tab;
        let tabs = div().flex().flex_none().gap(px(16.)).mb(px(20.)).children(
            ["Behaviour", "Walkthrough", "Turns"]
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
                        .border_color(if here { p.ink } else { transparent_black() })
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
        let review = replica.review(&col.node);
        let has_changes = review_page(replica, &col.node, 3, 0).is_some();
        let note = |text: String| div().mb(px(12.)).text_color(p.ink2).child(text);
        let content = match review.map(|r| &r.progress) {
            _ if replica.content(&col.node).is_none() => div().child(note("Loading...".into())),
            _ if tab != 1 => self.pages(col, tab, on, cx),
            Some(ReviewProgress::Ready { .. }) => self.behaviour(col, on, cx),
            Some(ReviewProgress::Generating) => div().child(note(
                "Writing the review. The diff is on tabs 2 and 3 meanwhile.".into(),
            )),
            Some(ReviewProgress::Failed { error }) => div()
                .child(note(format!("Could not write the review: {error}")))
                .child(self.pages(col, 2, on, cx)),
            None if has_changes => div()
                .child(note(
                    "No written review yet: this is the plain diff.".into(),
                ))
                .child(self.pages(col, 2, on, cx)),
            None => div().child(note("No changes to review yet.".into())),
        };
        let waiting = replica!(self)
            .ask_of(&col.node)
            .is_some_and(|a| matches!(a.kind, lim_proto::AskKind::Review { .. }));
        let verdict = replica!(self).review(&col.node).and_then(|r| r.verdict);
        let actions = if waiting || (verdict.is_none() && has_changes) {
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
                .when(tab != 1, |d| {
                    d.child(div().ml_auto().child(hint("c", "comment on the line", p)))
                })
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
            .child(
                div()
                    .id("review")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&scroll)
                    .px(px(24.))
                    .pt(px(12.))
                    .pb(px(24.))
                    .child(tabs)
                    .child(content),
            )
            .child(actions)
            .into_any_element()
    }
}
