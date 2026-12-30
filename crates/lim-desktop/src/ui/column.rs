//! One column of the strip: its header, its body by kind, and what is pinned
//! under a chat that waits.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{AgentStatus, AskKind, NodeId};

use super::jobs::job_icon;
use super::menu::Target;
use super::sidebar::dot;
use super::{App, hint, icon, kind_icon, replica};
use crate::keys::Act;
use crate::notify::{change_summary, plain};
use crate::theme::Palette;
use crate::view_state::{Col, ColumnKind, View, column_kind, review_doc};

/// A column being dragged by its header; also what follows the pointer.
#[derive(Clone)]
struct DragColumn {
    col: Col,
    title: SharedString,
    p: Palette,
}

impl Render for DragColumn {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(6.))
            .bg(self.p.surface)
            .text_color(self.p.ink)
            .border_1()
            .border_color(self.p.edge)
            .rounded(px(6.))
            .shadow_lg()
            .child(self.title.clone())
    }
}

pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    key: impl Into<SharedString>,
    primary: bool,
    p: Palette,
) -> Stateful<Div> {
    let (bg, fg, edge) = if primary {
        (p.ink, p.surface, p.ink)
    } else {
        (p.surface, p.ink, p.edge)
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(10.))
        .py(px(5.))
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(edge)
        .rounded(px(6.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child(label.into())
        .child(div().opacity(0.65).text_size(px(12.)).child(key.into()))
}

impl App {
    /// A click on a button does what its key does in that column.
    pub(super) fn act_in(
        &mut self,
        column: usize,
        act: Act,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.position();
        self.view.act = Some(column);
        let effects = self.view.run(act, replica!(self), &self.keymap);
        window.focus(&self.focus, cx);
        self.run(effects, window, cx);
        self.reveal(before);
    }

    pub(super) fn column(
        &mut self,
        i: usize,
        // Of each column, when the strip overflows.
        width: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let col = self.view.cols[i].clone();
        let id = col.node.clone();
        let replica = replica!(self);
        let node = replica.node(&id);
        let kind = column_kind(replica, &col);
        let name = node.map_or("", |n| n.title.as_str());
        let job = match &col.view {
            View::Job(job) => replica.jobs(&id).iter().find(|j| j.id == *job),
            _ => None,
        };
        let title: SharedString = match (&col.view, review_doc(replica, &id)) {
            (View::Review, Some(doc)) => doc.title.clone().into(),
            (View::Review, None) => format!("Review: {name}").into(),
            _ => job.map_or(name, |j| j.title.as_str()).to_owned().into(),
        };
        let agent = node.and_then(|n| n.agent());
        let waiting = replica.ask_of(&id).is_some();
        let state = agent
            .filter(|_| col.view == View::Main)
            .and_then(|a| dot(&a.status, waiting, p));
        let glyph = match kind {
            ColumnKind::Review => Some(IconName::FileDiff),
            ColumnKind::Job => job.map(|j| job_icon(j.kind)),
            _ => node.map(|n| kind_icon(&n.kind)),
        };
        let on = self.view.act == Some(i);
        let wide = self.view.wide.as_ref() == Some(&col);
        let meta = agent
            .filter(|_| self.view.details && col.view == View::Main)
            .map(|a| format!("{}  ·  {}", a.harness.label, base_name(&a.cwd)));

        let drag = DragColumn {
            col: col.clone(),
            title: title.clone(),
            p,
        };
        let main_chat = kind == ColumnKind::Chat;
        let chip = main_chat.then(|| self.job_chip(i, &id, cx)).flatten();
        let head = div()
            .id("head")
            .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel_strip(event, true, cx)))
            // A second line says what runs where.
            .h(px(if meta.is_some() { 48. } else { 34. }))
            .px(px(24.))
            .font_weight(if on {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if on { p.ink } else { p.ink2 })
            .children(glyph.map(|g| icon(g, p.ink3)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().truncate().child(title))
                            .children(state),
                    )
                    .children(meta.map(|m| {
                        div()
                            .truncate()
                            .font_weight(FontWeight::NORMAL)
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(p.ink3)
                            .child(m)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .ml_auto()
                    .children(chip)
                    .child(self.column_tools(i, &col, on, cx)),
            )
            .on_mouse_down(MouseButton::Right, {
                let col = col.clone();
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.view.act = Some(i);
                    this.open_menu(Target::Head(col.clone()), event.position, window, cx);
                })
            });

        let body = match kind {
            ColumnKind::Note | ColumnKind::File => self.note(&col, on, cx),
            ColumnKind::Review => self.review(&col, i, on, cx),
            ColumnKind::Chat => self.chat(&col, i, window, cx),
            ColumnKind::Widget => self.widget_column(&col, on, cx),
            ColumnKind::Page if self.view.state(&col).source => {
                self.pages.borrow_mut().hide(&col);
                self.note(&col, on, cx)
            }
            ColumnKind::Page => self.page(&col, window, cx),
            ColumnKind::Terminal => self.terminal(&col, i, cx),
            ColumnKind::Job => self.job_column(&col, i, cx),
        };

        let name = SharedString::from(format!("{id}:{:?}", col.view));
        let mut column = div()
            // Named by node and view, so that element state moves with the column.
            .id(name)
            .test_support()
            .debug_selector(move || format!("column-{i}"))
            .group("column")
            .drag_over::<DragColumn>(move |style, _, _, _| style.bg(p.raised))
            .on_drop(cx.listener(move |this, drag: &DragColumn, _, cx| {
                if let Some(from) = this.view.cols.iter().position(|c| *c == drag.col) {
                    let before = this.position();
                    this.view.move_column(from, i);
                    this.reveal(before);
                    cx.notify();
                }
            }))
            .flex()
            .flex_col()
            .flex_shrink_0()
            .min_w_0()
            .h_full()
            .border_r_1()
            .border_color(p.edge)
            // Code that scrolls sideways takes the wheel before this does.
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel_strip(event, false, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.view.act = Some(i);
                    cx.notify();
                }),
            )
            // The 2px line that says "you are here".
            .child(div().flex_none().h(px(2.)).when(on, |d| d.bg(p.here)))
            .child(head)
            .child(body);
        column = match width {
            _ if wide => column.w_full(),
            Some(width) => column.w(px(width)),
            None => {
                let large = matches!(
                    kind,
                    ColumnKind::Note | ColumnKind::Review | ColumnKind::Page | ColumnKind::Terminal
                );
                column = column.flex_basis(px(wanted_width(kind)));
                column.style().flex_grow = Some(if large { 1.4 } else { 1. });
                column
            }
        };
        column.into_any_element()
    }

    /// "More" and close, on the focused or hovered column.
    fn column_tools(&self, i: usize, col: &Col, on: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let tool = |id: &'static str, name: IconName| {
            div()
                .id((id, i))
                .test_support()
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |d| d.bg(p.sel))
                .child(icon(name, p.ink2))
        };
        let shown = col.clone();
        let more = tool("more", IconName::Ellipsis)
            .debug_selector(move || format!("more-{i}"))
            .on_click(cx.listener(move |this, event, _, cx| {
                this.view.act = Some(i);
                this.toggle_menu(Target::More(shown.clone()), None, event, cx);
            }));
        let close = tool("close", IconName::Close)
            .debug_selector(move || format!("close-{i}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menu = None;
                this.act_in(i, Act::CloseColumn, window, cx);
                // Or the column underneath takes the click as its own.
                cx.stop_propagation();
            }));
        let open = matches!(self.menu_target(), Some(Target::More(c)) if c == col);
        let menu = open
            .then(|| self.menu_box(cx))
            .flatten()
            .map(|m| deferred(anchored().snap_to_window().child(m)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .mr(px(-16.))
            .font_weight(FontWeight::NORMAL)
            .when(!on, |d| {
                d.invisible().group_hover("column", |s| s.visible())
            })
            .when(column_kind(replica!(self), col) == ColumnKind::Page, |d| {
                let source = self.view.state(col).source;
                let replica = replica!(self);
                // Restore only what was archived itself, not what is inside it.
                let own = replica.node(&col.node).is_some_and(|n| n.archived);
                let archive = own || !replica.is_archived(&col.node);
                let act = |name: &'static str, glyph, act: Act| {
                    tool(name, glyph)
                        .debug_selector(move || format!("{name}-{i}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.menu = None;
                            this.act_in(i, act, window, cx);
                            cx.stop_propagation();
                        }))
                };
                // Most pages are read once and then put away.
                d.when(archive, |d| {
                    d.child(act("archive", IconName::Archive, Act::Archive))
                })
                .when(!source, |d| {
                    d.child(act("reload", IconName::RefreshCw, Act::Reload))
                })
                .child(act("browser", IconName::ExternalLink, Act::Browser))
            })
            .child(div().child(more).children(menu))
            .child(close)
    }

    /// The request pinned under a chat that is waiting.
    pub(super) fn pinned(&self, id: &NodeId, column: usize, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let replica = replica!(self);
        // Label, key and action of each button.
        let (question, detail, buttons, typed) = match &replica.ask_of(id)?.kind {
            AskKind::Permission {
                title,
                detail,
                options,
                ..
            } => {
                let first = |allow: bool| options.iter().position(|o| o.kind.allows() == allow);
                let (yes, no) = (first(true), first(false));
                let buttons: Vec<_> = options
                    .iter()
                    .enumerate()
                    .map(|(n, o)| {
                        let (key, act) = if Some(n) == yes {
                            ("y".to_owned(), Some(Act::Approve))
                        } else if Some(n) == no {
                            ("x".to_owned(), Some(Act::Reject))
                        } else {
                            ((n + 1).to_string(), pick(n))
                        };
                        (o.label.clone(), key, act)
                    })
                    .collect();
                (plain(title), detail.clone(), buttons, false)
            }
            AskKind::Question {
                question,
                options,
                free_text,
            } => {
                let buttons: Vec<_> = options
                    .iter()
                    .enumerate()
                    .map(|(n, o)| (o.label.clone(), (n + 1).to_string(), pick(n)))
                    .collect();
                (plain(question), None, buttons, *free_text)
            }
            AskKind::Review { .. } => {
                let key = self.keymap.shown(Act::Review);
                let buttons = vec![("Open the review".to_owned(), key, Some(Act::Review))];
                let turns = replica.content(id).map_or(&[][..], |c| c.turns());
                let changed = change_summary(turns);
                ("Ready for review".to_owned(), changed, buttons, false)
            }
        };
        let buttons = buttons
            .into_iter()
            .enumerate()
            .filter_map(|(n, (label, key, act))| {
                let act = act?;
                let b = button(("answer", n), label, key, n == 0, p);
                Some(b.on_click(
                    cx.listener(move |this, _, window, cx| this.act_in(column, act, window, cx)),
                ))
            });
        let code = matches!(replica.ask_of(id)?.kind, AskKind::Permission { .. });
        Some(
            div()
                .flex_none()
                .max_w(px(620.))
                .mx(px(16.))
                .mb(px(12.))
                .p(px(12.))
                .rounded(px(8.))
                .bg(p.needbg)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(px(18.))
                        .mb(px(8.))
                        .child(question),
                )
                .children(detail.map(|c| {
                    div()
                        .when(code, |d| d.font_family(self.mono()))
                        .text_size(px(12.5))
                        .line_height(px(20.))
                        .mb(px(8.))
                        .child(c)
                }))
                .child(div().flex().flex_wrap().gap(px(6.)).children(buttons))
                .when(typed, |d| {
                    d.child(div().mt(px(8.)).child(hint("i", "or type an answer", p)))
                }),
        )
    }

    /// A line under a chat saying what the agent is doing.
    pub(super) fn agent_line(&self, id: &NodeId) -> Option<Div> {
        let p = self.palette;
        let info = replica!(self).node(id)?.agent()?;
        let row = || {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(24.))
                .pb(px(8.))
                .text_size(px(12.))
                .text_color(p.ink3)
        };
        Some(match &info.status {
            AgentStatus::Idle | AgentStatus::Waiting => return None,
            AgentStatus::Starting => row().child("Starting..."),
            AgentStatus::Running => {
                row()
                    .child("Working...")
                    .child(hint(self.keymap.shown(Act::Interrupt), "stop", p))
            }
            AgentStatus::Failed { error } => row()
                .child(
                    div()
                        .min_w_0()
                        .text_color(p.bad)
                        .child(format!("Failed: {error}")),
                )
                .child(hint(self.keymap.shown(Act::Resume), "resume", p)),
            AgentStatus::Interrupted => {
                row()
                    .child("Interrupted")
                    .child(hint(self.keymap.shown(Act::Resume), "resume", p))
            }
        })
    }
}

/// What a column of this kind asks for.
pub(super) fn wanted_width(kind: ColumnKind) -> f32 {
    match kind {
        ColumnKind::Note | ColumnKind::Review | ColumnKind::Page => 560.,
        // Eighty columns and the padding.
        ColumnKind::Terminal => 640.,
        _ => 440.,
    }
}

fn pick(n: usize) -> Option<Act> {
    Act::all().find(|a| a.number() == Some(n + 1))
}

/// The last folder of a path, or the path when it has none.
fn base_name(path: &str) -> &str {
    let name = std::path::Path::new(path).file_name();
    name.and_then(|n| n.to_str()).unwrap_or(path)
}
