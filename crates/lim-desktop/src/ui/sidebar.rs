//! The pinned "needs you" inbox and the tree under it.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{AgentStatus, NodeId, NodeKind, TerminalStatus};

use super::menu::Target;
use super::{App, age, icon, kind_icon, replica};
use crate::keys::Act;
use crate::notify::plain;
use crate::theme::Palette;
use crate::view_state::{INBOX, Place, ViewState, holds_nodes};

/// A tree row being dragged; also what follows the pointer.
#[derive(Clone)]
struct DragRow {
    node: NodeId,
    title: SharedString,
    p: Palette,
}

impl Render for DragRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(4.))
            .bg(self.p.surface)
            .text_color(self.p.ink)
            .border_1()
            .border_color(self.p.edge)
            .rounded(px(6.))
            .shadow_lg()
            .child(self.title.clone())
    }
}

/// What a row says of a terminal that is no longer running.
fn ended(kind: &NodeKind) -> Option<String> {
    let NodeKind::Terminal(info) = kind else {
        return None;
    };
    Some(match info.status {
        TerminalStatus::Running | TerminalStatus::Exited { code: Some(0) } => return None,
        TerminalStatus::Exited { code: Some(code) } => format!("exit {code}"),
        TerminalStatus::Exited { code: None } => "stopped".into(),
        TerminalStatus::Lost => "lost".into(),
    })
}

/// State by the shape of a dot: filled needs you, ring is busy, cross failed.
pub(super) fn dot(status: &AgentStatus, waiting: bool, p: Palette) -> Option<Div> {
    let round = div().flex_none().size(px(8.)).rounded_full();
    if waiting {
        return Some(round.bg(p.needdot));
    }
    match status {
        AgentStatus::Idle => None,
        AgentStatus::Waiting => Some(round.bg(p.needdot)),
        AgentStatus::Starting | AgentStatus::Running => Some(round.border_1().border_color(p.ink3)),
        AgentStatus::Failed { .. } | AgentStatus::Interrupted => Some(
            div()
                .flex_none()
                .w(px(8.))
                .text_color(p.bad)
                .font_weight(FontWeight::BOLD)
                .child("×"),
        ),
    }
}

/// Of the tree and inbox.
/// How wide the tree is until its edge is dragged.
const WIDTH: f32 = 256.;
const MIN_WIDTH: f32 = 180.;
/// What a wide tree leaves to the columns.
const MIN_STRIP: f32 = 360.;

/// The tree's right edge being dragged.
#[derive(Clone)]
struct DragEdge;

impl Render for DragEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl App {
    fn open_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.view.cur = index;
        self.view.focus_tree();
        self.view.dashboard = false;
        let replica = replica!(self);
        if let Some(id) = self.view.items(replica).get(index).cloned() {
            let effects = if index < ViewState::inbox_len(replica) {
                self.view.show_need(id, replica)
            } else {
                self.view.show(id);
                Vec::new()
            };
            window.focus(&self.focus, cx);
            let before = self.position();
            self.run(effects, window, cx);
            self.reveal(before);
        }
    }

    /// The parts of a row that take a drop: its edges put the dragged row
    /// beside it and, where it can hold rows, its middle puts it inside.
    fn drop_zones(
        &self,
        row: usize,
        target: &NodeId,
        holds: bool,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let p = self.palette;
        let zones: &[(Place, f32, f32)] = if holds {
            &[
                (Place::Above, 0., 0.25),
                (Place::Inside, 0.25, 0.5),
                (Place::Below, 0.75, 0.25),
            ]
        } else {
            &[(Place::Above, 0., 0.5), (Place::Below, 0.5, 0.5)]
        };
        zones
            .iter()
            .map(|&(place, top, height)| {
                let target = target.clone();
                div()
                    .id(("drop", row * 3 + place as usize))
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(relative(top))
                    .h(relative(height))
                    .drag_over::<DragRow>(move |style, _, _, _| match place {
                        Place::Above => style.border_t_2().border_color(p.here),
                        Place::Below => style.border_b_2().border_color(p.here),
                        Place::Inside => style.border_1().border_color(p.here),
                    })
                    .on_drop(cx.listener(move |this, drag: &DragRow, window, cx| {
                        let replica = replica!(this);
                        let effects =
                            this.view
                                .drop_node(drag.node.clone(), &target, place, replica);
                        this.run(effects, window, cx);
                        cx.notify();
                    }))
            })
            .collect()
    }

    /// "Add inside" and "more", over the right end of the row under the pointer.
    fn row_tools(&self, row: usize, id: &NodeId, holds: bool, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let tool = |name: &'static str, glyph: IconName, target: Target| {
            div()
                .id((name, row))
                .test_support()
                .debug_selector(move || format!("{name}-{row}"))
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(4.))
                .hover(move |d| d.bg(p.surface))
                .child(icon(glyph, p.ink2))
                // Or the press starts dragging the row.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    // The row under the button does not also open.
                    cx.stop_propagation();
                    // Clear of the button, so that it can be pressed again.
                    let at = event.position() + point(px(0.), px(20.));
                    this.toggle_menu(target.clone(), Some(at), event, cx);
                }))
        };
        let add = holds.then(|| tool("add", IconName::Plus, Target::Add(id.clone())));
        let more = tool("row-more", IconName::Ellipsis, Target::Row(id.clone()));
        div()
            .absolute()
            .right(px(2.))
            .top(px(3.))
            .flex()
            .rounded(px(4.))
            .bg(p.sel)
            .invisible()
            .group_hover("row", |s| s.visible())
            .children(add)
            .child(more)
    }

    fn inbox(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let replica = replica!(self);
        if replica.asks().is_empty() {
            return div()
                .px(px(8.))
                .py(px(4.))
                .mb(px(12.))
                .text_color(p.ink3)
                .child("Nothing needs you");
        }
        let in_tree = self.view.act.is_none();
        let asks = replica.asks().iter().take(INBOX).enumerate().map(|(i, a)| {
            let cur = i == self.view.cur;
            let node = replica.node(&a.agent);
            let kind = node.map(|n| kind_icon(&n.kind));
            let who = node.map_or("", |n| &n.title);
            div()
                .id(("ask", i))
                .test_support()
                .px(px(8.))
                .py(px(6.))
                .rounded(px(4.))
                .border_l_2()
                .border_color(if cur && in_tree {
                    p.here
                } else {
                    transparent_black()
                })
                .when(cur, |d| d.bg(p.sel))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.open_row(i, window, cx)))
                .on_mouse_down(MouseButton::Right, {
                    let agent = a.agent.clone();
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_menu(Target::Ask(agent.clone()), event.position, window, cx);
                    })
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .children(kind.map(|k| icon(k, p.ink2)))
                        .child(
                            div()
                                .min_w_0()
                                .font_weight(FontWeight::MEDIUM)
                                .line_height(px(18.))
                                .truncate()
                                .child(plain(a.kind.title())),
                        ),
                )
                .child(
                    div()
                        // Under the question, past the icon.
                        .pl(px(20.))
                        .text_size(px(12.))
                        .text_color(p.ink2)
                        .truncate()
                        .child(format!("{who}, {}", age(a.at))),
                )
        });
        let more = replica.asks().len().saturating_sub(INBOX);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .p(px(4.))
            .mb(px(12.))
            .rounded(px(6.))
            .bg(p.needbg)
            .children(asks)
            .when(more > 0, |d| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(2.))
                        .text_size(px(12.))
                        .text_color(p.need)
                        .child(format!("{more} more: n goes through them")),
                )
            })
    }

    /// The dragged width, held to what fits the window.
    pub(super) fn tree_width(&self, window: &Window) -> f32 {
        let wanted = self.view.tree_width.map_or(WIDTH, |w| w as f32);
        let most = f32::from(window.viewport_size().width) - MIN_STRIP;
        wanted.min(most).max(MIN_WIDTH)
    }

    /// The strip over the tree's right edge that drags it wider or narrower.
    /// A double click puts it back.
    pub(super) fn tree_edge(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette;
        div()
            .id("tree-edge")
            .test_support()
            .debug_selector(|| "tree-edge".into())
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-3.))
            .w(px(6.))
            .occlude()
            .cursor_col_resize()
            .hover(move |d| d.bg(p.here.opacity(0.4)))
            .on_drag(DragEdge, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DragEdge>, window, cx| {
                    this.view.tree_width = Some(f32::from(event.event.position.x).max(0.) as u32);
                    // What does not fit is not remembered.
                    this.view.tree_width = Some(this.tree_width(window) as u32);
                    cx.notify();
                }),
            )
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.view.tree_width = None;
                    cx.notify();
                }
            }))
    }

    /// Under the rows, when anything is archived: how much is out of sight,
    /// and the switch for it.
    fn archived_foot(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.palette;
        let replica = replica!(self);
        let hidden = replica.walk().count() - replica.live().count();
        let said = match (hidden, self.view.show_archived) {
            (0, _) => return None,
            (_, true) => "Archived shown".to_owned(),
            (n, false) => format!("{n} archived hidden"),
        };
        Some(
            div()
                .id("archived")
                .test_support()
                .debug_selector(|| "archived".into())
                .flex()
                .flex_none()
                .justify_between()
                .mt(px(8.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(4.))
                .text_size(px(12.))
                .text_color(p.ink3)
                .cursor_pointer()
                .hover(move |d| d.bg(p.sel))
                .child(said)
                .child(self.keymap.shown(Act::Archived))
                .on_click(cx.listener(|this, _, window, cx| {
                    let effects = this.view.run(Act::Archived, replica!(this), &this.keymap);
                    this.run(effects, window, cx);
                    cx.notify();
                })),
        )
    }

    pub(super) fn sidebar(
        &mut self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.palette;
        let inbox = self.inbox(cx);
        let replica = replica!(self);
        let first = ViewState::inbox_len(replica);
        let in_tree = self.view.act.is_none() && !self.view.dashboard;
        let zones: Vec<_> = self
            .view
            .visible(replica)
            .into_iter()
            .map(|(_, n)| (n.id.clone(), holds_nodes(n)))
            .collect();
        let mut zones: Vec<_> = zones
            .into_iter()
            .enumerate()
            .map(|(row, (id, holds))| self.drop_zones(row, &id, holds, cx))
            .collect();
        let replica = replica!(self);
        let rows: Vec<_> = self
            .view
            .visible(replica)
            .into_iter()
            .enumerate()
            .map(|(row, (depth, n))| {
                let index = first + row;
                let cur = index == self.view.cur;
                let parent = !replica.children(Some(&n.id)).is_empty();
                let twisty = match (parent, self.view.closed.contains(&n.id)) {
                    (false, _) => "",
                    (true, true) => "▸",
                    (true, false) => "▾",
                };
                let agent = n.agent();
                let drag = DragRow {
                    node: n.id.clone(),
                    title: n.title.clone().into(),
                    p,
                };
                let fold = n.id.clone();
                let waiting = replica.ask_of(&n.id).is_some();
                let done = matches!(n.kind, NodeKind::Task { done: true });
                // Greyed with everything under what is archived.
                let faded = replica.is_archived(&n.id);
                let menu_on = matches!(
                    self.menu_target(),
                    Some(Target::Row(id) | Target::Add(id)) if *id == n.id
                );
                let id = n.id.clone();
                let color = n.mark.color.map(|c| p.mark(c));
                let glyph = match &n.mark.emoji {
                    Some(emoji) => div()
                        .flex_none()
                        .w(px(14.))
                        .text_center()
                        .text_size(px(12.))
                        .when(faded, |d| d.opacity(0.4))
                        .child(emoji.clone())
                        .into_any_element(),
                    None => {
                        let color = color.filter(|_| !faded).unwrap_or(p.ink3);
                        div()
                            .flex_none()
                            .when(faded, |d| d.opacity(0.5))
                            .child(icon(kind_icon(&n.kind), color))
                            .into_any_element()
                    }
                };
                // A dot on the corner of the icon, clear of the status dots.
                let unseen = !faded && self.view.unseen.contains(&n.id);
                let glyph = div().relative().flex_none().child(glyph).when(unseen, |d| {
                    d.child(
                        div()
                            .id(("unseen", row))
                            .test_support()
                            .debug_selector(move || format!("unseen-{row}"))
                            .absolute()
                            .top(px(-3.))
                            .right(px(-3.))
                            .size(px(7.))
                            .rounded_full()
                            .bg(p.here),
                    )
                });
                let tools = self.row_tools(row, &n.id, holds_nodes(n), cx);
                div()
                    .id(("row", row))
                    .test_support()
                    .debug_selector(move || format!("row-{row}"))
                    .relative()
                    .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .pl(px(4. + 14. * depth as f32))
                    .pr(px(8.))
                    .rounded(px(4.))
                    .border_l_2()
                    .border_color(if cur && in_tree {
                        p.here
                    } else {
                        transparent_black()
                    })
                    .when(cur || menu_on, |d| d.bg(p.sel))
                    .group("row")
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_menu(Target::Row(id.clone()), event.position, window, cx);
                        }),
                    )
                    .when(depth == 0 && row > 0, |d| d.mt(px(8.)))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_row(index, window, cx)),
                    )
                    .child(
                        div()
                            .id(("fold", row))
                            .flex_none()
                            .w(px(12.))
                            .text_center()
                            .text_color(p.ink3)
                            .when(parent, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    // Folding does not also open the row.
                                    cx.stop_propagation();
                                    this.view.toggle_fold(&fold);
                                    this.view.clamp(replica!(this));
                                    cx.notify();
                                }))
                            })
                            .child(twisty),
                    )
                    .child(glyph)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(depth == 0, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .when_some(color, |d, c| d.text_color(c))
                            .when(done, |d| d.line_through().text_color(p.ink3))
                            .when(faded, |d| d.text_color(p.ink3).opacity(0.6))
                            .child(n.title.clone()),
                    )
                    .children(ended(&n.kind).map(|how| {
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(p.ink3)
                            .group_hover("row", |s| s.invisible())
                            .child(how)
                    }))
                    .when(n.kind.is_page() || (cur && self.view.details), |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.ink2)
                                // The row's buttons take its place.
                                .group_hover("row", |s| s.invisible())
                                .child(age(n.created_at)),
                        )
                    })
                    // What the agent has running beside it.
                    .children(
                        agent
                            .map(|a| a.jobs.iter().filter(|j| j.running()).count())
                            .filter(|n| *n > 0)
                            .map(|n| {
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(px(3.))
                                    .text_size(px(12.))
                                    .text_color(p.ink3)
                                    .group_hover("row", |s| s.invisible())
                                    .child(n.to_string())
                                    .child(icon(IconName::RefreshCw, p.ink3).size(px(10.)))
                            }),
                    )
                    // Archiving is what stopped it, so that says nothing.
                    .children(
                        agent
                            .filter(|_| !faded)
                            .and_then(|a| dot(&a.status, waiting, p)),
                    )
                    .children(std::mem::take(&mut zones[row]))
                    // Over the drop zones, so that they take their clicks.
                    .child(tools)
            })
            .collect();
        let archived = self.archived_foot(cx);
        div()
            .id("tree")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .p(px(8.))
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.tree_scroll)
            // Rows and the inbox keep their own right clicks to themselves.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_menu(Target::Tree, event.position, window, cx);
                }),
            )
            .child(inbox)
            .children(rows)
            .children(archived)
    }
}
