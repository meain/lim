//! One column of the strip: its header, its body by kind, and what is pinned
//! under a chat that waits.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{AgentStatus, AskKind, NodeId, NodeKind};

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
        let title: SharedString = match (col.view, review_doc(replica, &id)) {
            (View::Review, Some(doc)) => doc.title.clone().into(),
            (View::Review, None) => format!("Review: {name}").into(),
            _ => name.to_owned().into(),
        };
        let agent = node.and_then(|n| n.agent());
        let waiting = replica.ask_of(&id).is_some();
        let state = agent
            .filter(|_| col.view == View::Main)
            .and_then(|a| dot(&a.status, waiting, p));
        let glyph = match kind {
            ColumnKind::Review => Some(IconName::FileDiff),
            _ => node.map(|n| kind_icon(&n.kind)),
        };
        let on = self.view.act == Some(i);
        let wide = self.view.wide.as_ref() == Some(&col);
        let meta = agent
            .filter(|_| self.view.details)
            .map(|a| format!("{}  ·  {}", a.harness.label, a.cwd));

        let drag = DragColumn {
            col: col.clone(),
            title: title.clone(),
            p,
        };
        let head = div()
            .id("head")
            .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .px(px(24.))
            .font_weight(if on {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if on { p.ink } else { p.ink2 })
            .children(glyph.map(|g| icon(g, p.ink3)))
            .child(div().truncate().child(title))
            .children(state)
            .children(meta.map(|m| {
                div()
                    .ml_auto()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::NORMAL)
                    .text_size(px(12.))
                    .text_color(p.ink3)
                    .child(m)
            }))
            .child(self.column_tools(i, &col, kind, on, cx));

        let body = match kind {
            ColumnKind::Note | ColumnKind::File => self.note(&col, on, cx),
            ColumnKind::Review => self.review(&col, i, on, cx),
            ColumnKind::Chat => self.chat(&col, i, window, cx),
            ColumnKind::Widget => self.widget_column(&col, on, cx),
        };

        let name = SharedString::from(format!("{id}:{:?}", col.view));
        let mut column = div()
            // Named by node and view, so that element state moves with the column.
            .id(name)
            .test_support()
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
                let large = matches!(kind, ColumnKind::Note | ColumnKind::Review);
                column = column.flex_basis(px(wanted_width(kind)));
                column.style().flex_grow = Some(if large { 1.4 } else { 1. });
                column
            }
        };
        column.into_any_element()
    }

    /// "More" and close, on the focused or hovered column.
    fn column_tools(
        &self,
        i: usize,
        col: &Col,
        kind: ColumnKind,
        on: bool,
        cx: &mut Context<Self>,
    ) -> Div {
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
            .on_hover(cx.listener(|this, over, _, _| this.on_more = *over))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.view.act = Some(i);
                let open = this.menu.as_ref() == Some(&shown);
                this.menu = (!open).then(|| shown.clone());
                cx.notify();
            }));
        let close = tool("close", IconName::Close)
            .debug_selector(move || format!("close-{i}"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.menu = None;
                this.act_in(i, Act::CloseColumn, window, cx);
                // Or the column underneath takes the click as its own.
                cx.stop_propagation();
            }));
        let menu = (self.menu.as_ref() == Some(col)).then(|| {
            deferred(
                anchored()
                    .snap_to_window()
                    .child(self.column_menu(i, col, kind, cx)),
            )
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .ml_auto()
            .mr(px(-16.))
            .font_weight(FontWeight::NORMAL)
            .when(!on, |d| {
                d.invisible().group_hover("column", |s| s.visible())
            })
            .child(div().child(more).children(menu))
            .child(close)
    }

    /// Everything else a column can do, each with its key.
    fn column_menu(
        &self,
        i: usize,
        col: &Col,
        kind: ColumnKind,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette;
        let node = replica!(self).node(&col.node);
        let wide = self.view.wide.as_ref() == Some(col);
        let mut items = vec![(if wide { "Restore width" } else { "Maximize" }, Act::Wide)];
        if i > 0 {
            items.push(("Move left", Act::MoveLeft));
        }
        if i + 1 < self.view.cols.len() {
            items.push(("Move right", Act::MoveRight));
        }
        match (kind, node.map(|n| &n.kind)) {
            (ColumnKind::Chat, Some(NodeKind::Agent(agent))) => {
                items.push(("Review the change", Act::Review));
                match agent.status {
                    AgentStatus::Starting | AgentStatus::Running | AgentStatus::Waiting => {
                        items.push(("Stop the agent", Act::Interrupt))
                    }
                    AgentStatus::Failed { .. } | AgentStatus::Interrupted => {
                        items.push(("Resume the agent", Act::Resume))
                    }
                    AgentStatus::Idle => {}
                }
                items.extend([
                    ("Change model", Act::SetModel),
                    ("Change mode", Act::SetMode),
                    ("Show details", Act::Details),
                    ("Show tool details", Act::Expand),
                ]);
            }
            (ColumnKind::Note, kind) => {
                items.push(("Edit markdown", Act::EditNote));
                if matches!(kind, Some(NodeKind::Task { .. })) {
                    items.push(("Toggle task done", Act::ToggleDone));
                }
            }
            _ => {}
        }
        // A review shares its node with the chat, which is where the node is managed.
        if col.view == View::Main {
            items.extend([
                ("Pin to dashboard", Act::Pin),
                ("Rename", Act::Rename),
                ("Move to...", Act::MoveNode),
                ("Archive", Act::Archive),
                ("Delete", Act::Delete),
            ]);
        }
        let rows = items.into_iter().map(|(label, act)| {
            div()
                .id(SharedString::from(format!("menu-{}", act.name())))
                .test_support()
                .debug_selector(move || format!("menu-{}", act.name()))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |d| d.bg(p.sel))
                .child(label)
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.ink3)
                        .child(self.keymap.shown(act)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    this.act_in(i, act, window, cx);
                    cx.stop_propagation();
                }))
        });
        div()
            .id("menu")
            .test_support()
            .occlude()
            .w(px(230.))
            .p(px(4.))
            .bg(p.surface)
            .text_color(p.ink)
            .border_1()
            .border_color(p.edge)
            .rounded(px(8.))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if !this.on_more {
                    this.menu = None;
                    cx.notify();
                }
            }))
            .children(rows)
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
        ColumnKind::Note | ColumnKind::Review => 560.,
        _ => 440.,
    }
}

fn pick(n: usize) -> Option<Act> {
    Act::all().find(|a| a.number() == Some(n + 1))
}
