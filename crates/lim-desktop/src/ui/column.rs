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
use super::{App, icon, kind_icon, label_of, replica};
use crate::keys::Act;
use crate::notify::plain;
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
    let key: SharedString = key.into();
    let (bg, fg, edge) = if primary {
        (p.accent, p.on, p.accent)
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
        .when(!key.is_empty(), |d| {
            d.child(div().opacity(0.65).text_size(px(12.)).child(key))
        })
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

    /// The place of a column in the strip. `width` is that of each column, when
    /// the strip overflows.
    pub(super) fn column_frame(
        &mut self,
        i: usize,
        width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let col = self.view.cols[i].clone();
        let kind = column_kind(replica!(self), &col);
        let frame = div()
            .flex_shrink_0()
            .min_w_0()
            .h_full()
            .child(self.column_pane(&col, cx));
        match width {
            _ if self.view.wide.as_ref() == Some(&col) => frame.w_full(),
            Some(width) => frame.w(px(width)),
            None => {
                let large = matches!(
                    kind,
                    ColumnKind::Note | ColumnKind::Review | ColumnKind::Page | ColumnKind::Terminal
                );
                let mut frame = frame.flex_basis(px(wanted_width(kind)));
                frame.style().flex_grow = Some(if large { 1.4 } else { 1. });
                frame
            }
        }
        .into_any_element()
    }

    pub(super) fn column(
        &mut self,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let col = self.view.cols[i].clone();
        let id = col.node.clone();
        let p = self.colors(&id);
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
        let on = self.view.act == Some(i);
        // On the project's colour while focused, on a wash of it otherwise.
        let fg = if on { p.on } else { p.accent };
        let state = agent
            .filter(|_| col.view == View::Main)
            .map(|a| dot(&a.status, waiting, false, Some(fg), p));
        let glyph = match kind {
            ColumnKind::Review => Some(IconName::FileDiff),
            ColumnKind::Job => job.map(|j| job_icon(j.kind)),
            _ => node.map(|n| kind_icon(&n.kind)),
        };
        let aside = match agent.filter(|_| col.view == View::Main) {
            Some(a) => a
                .model
                .as_ref()
                .map(|m| label_of(&a.capabilities.models, m)),
            // Whose this is, where its own name does not say.
            None => replica
                .path(&id)
                .first()
                .filter(|n| n.id != id)
                .map(|n| n.title.clone()),
        };
        let meta = agent
            .filter(|_| self.view.details && col.view == View::Main)
            .map(|a| format!("{}  ·  {}", a.harness.label, base_name(&a.cwd)));

        let drag = DragColumn {
            col: col.clone(),
            title: title.clone(),
            p,
        };
        let main_chat = kind == ColumnKind::Chat;
        let chip = main_chat.then(|| self.job_chip(i, &id, fg, cx)).flatten();
        let head = div()
            .id("head")
            .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel_strip(event, true, cx)))
            // A second line says what runs where.
            .h(px(if meta.is_some() { 52. } else { 40. }))
            .px(px(24.))
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(if on { p.accent } else { p.wash(0.13) })
            .text_color(fg)
            // An agent's icon is its state.
            .map(|d| match state {
                Some(state) => d.child(state),
                None => d.children(glyph.map(|g| icon(g, fg))),
            })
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
                            .children(aside.filter(|_| meta.is_none()).map(|a| {
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(180.))
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::NORMAL)
                                    .opacity(0.85)
                                    .child(a)
                            })),
                    )
                    .children(meta.map(|m| {
                        div()
                            .truncate()
                            .font_weight(FontWeight::NORMAL)
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .opacity(0.85)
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
                    .child(self.column_tools(i, &col, on, fg, cx)),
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
            ColumnKind::Page => self.page(&col, on, window, cx),
            ColumnKind::Terminal => self.terminal(&col, i, cx),
            ColumnKind::Job => self.job_column(&col, i, cx),
        };

        let name = SharedString::from(format!("{id}:{:?}", col.view));
        div()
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
            .size_full()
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
            .child(head)
            .child(body)
            .into_any_element()
    }

    /// "More" and close, on the focused or hovered column.
    fn column_tools(&self, i: usize, col: &Col, on: bool, fg: Hsla, cx: &mut Context<Self>) -> Div {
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
                .hover(move |d| d.bg(fg.opacity(0.2)))
                .child(icon(name, fg))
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
        let p = self.colors(id);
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
                .px(px(24.))
                .py(px(14.))
                .border_t_3()
                .border_color(p.needdot)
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
                    d.child(
                        div()
                            .mt(px(8.))
                            .text_size(px(12.))
                            .text_color(p.ink2)
                            .child("Or type an answer below"),
                    )
                }),
        )
    }

    /// A line under a chat saying what the agent is doing.
    pub(super) fn agent_line(
        &self,
        id: &NodeId,
        column: usize,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let p = self.colors(id);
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
        let link = |label: &'static str, act: Act| {
            div()
                .id(label)
                .flex_none()
                .text_color(p.accent)
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act_in(column, act, window, cx);
                    cx.notify();
                }))
        };
        Some(match &info.status {
            AgentStatus::Idle | AgentStatus::Waiting => return None,
            AgentStatus::Starting => row().child("Starting..."),
            AgentStatus::Running => row()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(plain(info.step.as_deref().unwrap_or("Working"))),
                )
                .child(link("Stop", Act::Interrupt)),
            AgentStatus::Failed { error } => row()
                .child(
                    div()
                        .min_w_0()
                        .text_color(p.bad)
                        .child(format!("Failed: {error}")),
                )
                .child(link("Resume", Act::Resume)),
            AgentStatus::Interrupted => row()
                .child("Interrupted")
                .child(link("Resume", Act::Resume)),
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
