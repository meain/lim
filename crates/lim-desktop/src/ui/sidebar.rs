//! The pinned "needs you" inbox and the tree under it.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{AgentInfo, AgentStatus, NodeId, NodeKind, Phase, TerminalStatus, Timestamp};

use super::menu::Target;
use super::{App, age, icon, kind_icon, replica};
use crate::keys::Act;
use crate::notify::plain;
use crate::project::{self, State, Tint};
use crate::theme::Palette;
use crate::view_state::find::hits;
use crate::view_state::snooze::when;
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

/// State by the shape of a dot, in a box the size of an icon: filled needs you,
/// ring is busy, cross failed, small is idle. `unseen` fills an idle one.
/// `fg` draws what is neither amber nor blue, over a coloured background.
pub(super) fn dot(
    status: &AgentStatus,
    waiting: bool,
    unseen: bool,
    fg: Option<Hsla>,
    p: Palette,
) -> Div {
    let round = |size: f32| div().flex_none().size(px(size)).rounded_full();
    let waits = || match fg {
        None => round(9.).bg(p.needdot),
        // The rim keeps amber apart from a project's colour.
        Some(_) => round(12.).bg(p.needdot).border_2().border_color(p.surface),
    };
    let shape = match status {
        _ if waiting => waits(),
        AgentStatus::Waiting => waits(),
        AgentStatus::Starting | AgentStatus::Running => {
            round(9.).border_2().border_color(fg.unwrap_or(p.accent))
        }
        AgentStatus::Idle if unseen => round(8.).bg(fg.unwrap_or(p.here)),
        AgentStatus::Idle => round(5.).bg(fg.unwrap_or(p.ink3).opacity(0.5)),
        AgentStatus::Failed { .. } | AgentStatus::Interrupted => div()
            .flex_none()
            .text_color(fg.unwrap_or(p.bad))
            .text_size(px(15.))
            .font_weight(FontWeight::BOLD)
            .child("×"),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .child(shape)
}

/// The dot of a row whose emoji leaves no icon to put a glyph on.
fn state_dot(state: State, p: Palette) -> Div {
    let (status, unread) = match state {
        State::NeedsYou => (AgentStatus::Waiting, false),
        State::Failed => (AgentStatus::Interrupted, false),
        State::Working => (AgentStatus::Running, false),
        State::Unread => (AgentStatus::Idle, true),
    };
    dot(&status, false, unread, None, p)
}

/// A state as a small icon on the corner of a row's own, ringed by the row's
/// background so that the two stay apart.
fn badge(state: State, bg: Option<Hsla>, p: Palette) -> Div {
    let (glyph, color) = match state {
        State::NeedsYou => (IconName::MessageCircleQuestionMark, p.needdot),
        State::Failed => (IconName::CircleX, p.bad),
        State::Working => (IconName::LoaderCircle, p.here),
        State::Unread => (IconName::CircleCheck, p.here),
    };
    div()
        .absolute()
        .right(px(-4.))
        .bottom(px(-4.))
        .flex()
        .items_center()
        .justify_center()
        .size(px(13.))
        .rounded_full()
        .bg(bg.unwrap_or(p.surface))
        // The row under the pointer washes; the ring goes with it.
        .when(bg.is_none(), |d| {
            d.group_hover("row", move |s| s.bg(p.wash(0.07)))
        })
        .child(icon(glyph, color).size(px(11.)))
}

/// When an agent at rest last did something.
fn rested(info: &AgentInfo, created: Timestamp) -> Timestamp {
    info.history.last().map_or(created, |stint| stint.from)
}

/// The last hour of an agent, if it did anything in it.
fn track(info: &AgentInfo, p: Palette) -> Option<Div> {
    let slots = project::last_hour(&info.history, crate::fixture::now())?;
    Some(
        div()
            .flex()
            .flex_none()
            .gap(px(1.))
            .w(px(47.))
            .h(px(9.))
            .children(slots.map(|phase| {
                div().flex_1().h_full().rounded(px(1.)).bg(match phase {
                    Phase::Idle => p.line,
                    Phase::Working => p.accent.opacity(0.6),
                    Phase::Failed => p.bad,
                    Phase::Waiting => p.needdot,
                })
            })),
    )
}

/// How wide the tree is until its edge is dragged.
const WIDTH: f32 = 272.;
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
            self.view.show(id);
            window.focus(&self.focus, cx);
            let before = self.position();
            self.run(Vec::new(), window, cx);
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
    fn row_tools(
        &self,
        row: usize,
        id: &NodeId,
        holds: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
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
            .bg(p.wash(0.15))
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
                .px(px(16.))
                .py(px(10.))
                .border_b_1()
                .border_color(p.line)
                .text_color(p.ink3)
                .child("Nothing needs you");
        }
        let in_tree = self.view.act.is_none();
        let asks = replica.asks().iter().take(INBOX).enumerate().map(|(i, a)| {
            let cur = i == self.view.cur;
            let node = replica.node(&a.agent);
            let who = node.map_or("", |n| &n.title);
            div()
                .id(("ask", i))
                .test_support()
                .px(px(8.))
                .py(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(if cur && in_tree {
                    p.needdot
                } else {
                    transparent_black()
                })
                .when(cur, |d| d.bg(p.needdot.opacity(0.16)))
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
                        .child(dot(&AgentStatus::Waiting, true, false, None, p))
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
            .px(px(8.))
            .py(px(6.))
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

    /// Under the rows, when anything is snoozed: how much, and on demand what,
    /// with the parent each is under. `first` is the cursor's index of the first.
    fn snoozed_list(&self, first: usize, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let replica = replica!(self);
        let all = ViewState::snoozed(replica);
        if all.is_empty() {
            return None;
        }
        let open = self.view.show_snoozed;
        let head = div()
            .id("snoozed")
            .test_support()
            .debug_selector(|| "snoozed".into())
            .px(px(16.))
            .py(px(8.))
            .text_size(px(12.))
            .text_color(p.ink3)
            .cursor_pointer()
            .hover(move |d| d.bg(p.sel))
            .child(format!(
                "{} {} snoozed",
                if open { "▾" } else { "▸" },
                all.len()
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                let effects = this.view.run(Act::Snoozed, replica!(this), &this.keymap);
                this.run(effects, window, cx);
                cx.notify();
            }));
        let rows = self
            .view
            .listed_snoozed(replica)
            .into_iter()
            .enumerate()
            .map(|(i, n)| {
                let path = replica.path(&n.id);
                let above: Vec<_> = path[..path.len() - 1]
                    .iter()
                    .map(|p| p.title.as_str())
                    .collect();
                let under = match above.is_empty() {
                    true => "top level".to_owned(),
                    false => format!("in {}", above.join(" › ")),
                };
                let until = n.mark.snoozed.and_then(|s| s.until);
                let (id, woken) = (n.id.clone(), n.id.clone());
                div()
                    .id(("snoozed-row", i))
                    .test_support()
                    .debug_selector(move || format!("snoozed-{i}"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(3.))
                    .cursor_pointer()
                    .when(first + i == self.view.cur, |d| d.bg(p.sel))
                    .hover(move |d| d.bg(p.sel))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_color(p.ink2).child(n.title.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(p.ink3)
                                    .child(format!("{} · {under}", when(until))),
                            ),
                    )
                    .child(
                        div()
                            .id(("wake", i))
                            .test_support()
                            .debug_selector(move || format!("wake-{i}"))
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(p.accent)
                            .child("wake")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                let Some(node) = replica!(this).node(&woken) else {
                                    return;
                                };
                                let effects = ViewState::wake(node);
                                this.run(effects, window, cx);
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.view.show(id.clone());
                        this.run(Vec::new(), window, cx);
                        cx.notify();
                    }))
            });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .child(head)
                .children(rows),
        )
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
                .px(px(16.))
                .py(px(8.))
                .text_size(px(12.))
                .text_color(p.ink3)
                .cursor_pointer()
                .hover(move |d| d.bg(p.sel))
                .child(said)
                .on_click(cx.listener(|this, _, window, cx| {
                    let effects = this.view.run(Act::Archived, replica!(this), &this.keymap);
                    this.run(effects, window, cx);
                    cx.notify();
                })),
        )
    }

    /// Above the tree: the way into its search, and the field once in it. Both
    /// are as tall, so that no row moves.
    fn tree_head(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette;
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(38.))
            .px(px(8.))
            .border_b_1()
            .border_color(p.line);
        if self.view.find.is_some() {
            return head.child(
                div()
                    .id("find-field")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.find)),
            );
        }
        head.child(
            div()
                .id("tree-find")
                .test_support()
                .debug_selector(|| "tree-find".into())
                .flex()
                .flex_1()
                .items_center()
                .justify_between()
                .h(px(28.))
                .px(px(8.))
                .rounded(px(5.))
                .text_color(p.ink3)
                .cursor_pointer()
                .hover(move |d| d.bg(p.sel))
                .child("Tree")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon(IconName::Search, p.ink3))
                        .child("/"),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    let effects = this.view.run(Act::Find, replica!(this), &this.keymap);
                    this.run(effects, window, cx);
                    cx.notify();
                })),
        )
    }

    /// Under the tree while searching: where in the matches the cursor is.
    fn find_foot(&self) -> Option<impl IntoElement + use<>> {
        let p = self.palette;
        let find = self.view.find.as_ref()?;
        let said = match self.view.find_count(replica!(self)) {
            _ if find.query.trim().is_empty() => "Esc closes".to_owned(),
            (_, 0) => "No matches · Esc closes".to_owned(),
            (Some(at), of) => format!("{at} of {of} · Enter next · Esc closes"),
            (None, of) => format!("{of} matches · Enter next · Esc closes"),
        };
        Some(
            div()
                .id("find-count")
                .test_support()
                .flex_none()
                .px(px(16.))
                .py(px(6.))
                .border_t_1()
                .border_color(p.line)
                .text_size(px(12.))
                .text_color(p.ink2)
                .truncate()
                .child(said),
        )
    }

    pub(super) fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = self.palette;
        let inbox = self.inbox(cx);
        let replica = replica!(self);
        let first = ViewState::inbox_len(replica);
        let in_tree = self.view.act.is_none() && !self.view.dashboard;
        // Every move of a drag draws the window again, the first included.
        let dragging = cx.has_active_drag();
        let tints = project::tints(replica);
        let visible = self.view.visible(replica);
        let mut tint = Tint::Slate;
        let ends: Vec<bool> = (1..=visible.len())
            .map(|next| visible.get(next).is_none_or(|(depth, _)| *depth == 0))
            .collect();
        let rows: Vec<_> = visible
            .into_iter()
            .enumerate()
            .map(|(row, (depth, n))| {
                if depth == 0 {
                    tint = tints.get(&n.id).copied().unwrap_or(Tint::Slate);
                }
                let p = p.of(tint);
                let index = first + row;
                let cur = index == self.view.cur;
                let parent = replica
                    .children(Some(&n.id))
                    .iter()
                    .any(|c| replica.node(c).is_some_and(|c| c.mark.snoozed.is_none()));
                let closed = self.view.closed.contains(&n.id);
                let twisty = match (parent, closed) {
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
                // While searching, what matches is marked and the rest dimmed.
                let query = self.view.find.as_ref().map(|f| f.query.trim());
                let query = query.filter(|q| !q.is_empty());
                let found = query.and_then(|q| hits(&n.title, q));
                let dimmed = query.is_some() && found.is_none();
                let title = SharedString::from(n.title.clone());
                let title = StyledText::new(title).with_highlights(
                    found.into_iter().flatten().map(|range| {
                        let style = HighlightStyle {
                            background_color: Some(p.needdot.opacity(0.3)),
                            ..Default::default()
                        };
                        (range, style)
                    }),
                );
                // Greyed with everything under what is archived.
                let faded = replica.is_archived(&n.id);
                // Fainter too, but it still says what it is doing.
                let done = replica.path(&n.id).iter().any(|p| p.mark.done);
                let menu_on = matches!(
                    self.menu_target(),
                    Some(Target::Row(id) | Target::Add(id)) if *id == n.id
                );
                let id = n.id.clone();
                // The colour of a top-level row is that of all under it.
                let color = match n.mark.color {
                    _ if depth == 0 => Some(p.accent),
                    color => color.map(|c| p.mark(c)),
                };
                let unseen = !faded && self.view.unseen.contains(&n.id);
                let own = project::state(replica, n, &self.view.unseen);
                // A folded row speaks for what it hides.
                let (hidden, inside) = if parent && closed {
                    let shown = self.view.show_archived;
                    project::folded(replica, &n.id, &self.view.unseen, shown)
                } else {
                    (0, None)
                };
                let state = own.max(inside);
                // What is only new has nothing to say but that.
                let new = unseen && agent.is_none() && state == Some(State::Unread);
                let lit = (cur || menu_on).then(|| p.wash(0.15));
                let corner = match (&n.mark.emoji, state) {
                    _ if new => Some(
                        div()
                            .absolute()
                            .right(px(-1.))
                            .bottom(px(-1.))
                            .size(px(7.))
                            .rounded_full()
                            .bg(p.here),
                    ),
                    (None, Some(state)) => Some(badge(state, lit, p)),
                    _ => None,
                };
                // An emoji takes the icon's place, so the state goes to the end.
                let tail = match &n.mark.emoji {
                    Some(_) if !new => state.map(|state| state_dot(state, p)),
                    _ => None,
                };
                let glyph = match &n.mark.emoji {
                    Some(emoji) => div()
                        .text_size(px(12.))
                        .when(faded || done, |d| d.opacity(0.4))
                        .child(emoji.clone())
                        .into_any_element(),
                    None => {
                        // A top-level row's colour is in its title and edge.
                        let color = color.filter(|_| depth > 0 && !faded);
                        div()
                            .when(faded || done, |d| d.opacity(0.5))
                            .child(icon(kind_icon(&n.kind), color.unwrap_or(p.ink3)))
                            .into_any_element()
                    }
                };
                let glyph = div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .child(glyph)
                    .children(corner)
                    .when(unseen, |d| {
                        d.child(
                            div()
                                .id(("unseen", row))
                                .test_support()
                                .debug_selector(move || format!("unseen-{row}"))
                                .absolute()
                                .top_0()
                                .right_0()
                                .size(px(7.)),
                        )
                    });
                // One under each row this one is inside of.
                let guides = (0..depth).map(|level| {
                    div()
                        .absolute()
                        .left(px(10. + 14. * level as f32))
                        .top(px(-1.))
                        .bottom(px(-1.))
                        .w(px(1.))
                        .bg(p.line)
                });
                let tools = self.row_tools(row, &n.id, holds_nodes(n), p, cx);
                let zones = dragging.then(|| self.drop_zones(row, &n.id, holds_nodes(n), cx));
                let live = agent
                    .filter(|a| !faded && a.status == AgentStatus::Running)
                    .map(|a| {
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(15.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(p.ink2)
                            .child(plain(a.step.as_deref().unwrap_or("Working")))
                    });
                let line = div()
                    .id(("row", row))
                    .test_support()
                    .debug_selector(move || format!("row-{row}"))
                    .relative()
                    .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .min_h(px(27.))
                    .when(live.is_some(), |d| d.py(px(4.)))
                    .pl(px(4. + 14. * depth as f32))
                    .pr(px(6.))
                    .rounded(px(5.))
                    .border_1()
                    .when(dimmed, |d| d.opacity(0.4))
                    // The keyboard is here, not just in the column it opened.
                    .border_color(if cur && in_tree {
                        p.accent
                    } else {
                        transparent_black()
                    })
                    .when(cur || menu_on, |d| d.bg(p.wash(0.15)))
                    .when(!(cur || menu_on), |d| d.hover(move |d| d.bg(p.wash(0.07))))
                    .group("row")
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_menu(Target::Row(id.clone()), event.position, window, cx);
                        }),
                    )
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_row(index, window, cx)),
                    )
                    .children(guides)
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
                            .child(
                                div()
                                    .truncate()
                                    .line_height(px(17.))
                                    .when(depth == 0, |d| d.text_size(px(14.)))
                                    .when(
                                        depth == 0
                                            || matches!(
                                                state,
                                                Some(State::Unread | State::NeedsYou)
                                            ),
                                        |d| d.font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .when_some(color, |d, c| d.text_color(c))
                                    .when(faded || done, |d| d.text_color(p.ink3).opacity(0.6))
                                    .child(title),
                            )
                            .children(live),
                    )
                    .children(ended(&n.kind).map(|how| {
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(p.ink3)
                            .group_hover("row", |s| s.invisible())
                            .child(how)
                    }))
                    .children((hidden > 0).then(|| {
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(p.ink3)
                            .group_hover("row", |s| s.invisible())
                            .child(hidden.to_string())
                    }))
                    .children({
                        let asked = n.kind.is_page() || (cur && self.view.details);
                        // Tells a fresh result from an old one.
                        let idle = agent.filter(|_| !faded && state.is_none());
                        let since = match idle {
                            _ if asked => Some(n.created_at),
                            idle => idle.map(|a| rested(a, n.created_at)),
                        };
                        since.map(|since| {
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(p.ink2)
                                // The row's buttons take its place.
                                .group_hover("row", |s| s.invisible())
                                .child(age(since))
                        })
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
                    .children(
                        agent
                            // Elsewhere it takes room from the title.
                            .filter(|a| !faded && (cur || a.status == AgentStatus::Running))
                            .and_then(|a| track(a, p))
                            // The row's buttons take its place.
                            .map(|t| t.group_hover("row", |s| s.invisible())),
                    )
                    .children(tail)
                    .children(zones.into_iter().flatten())
                    // Over the drop zones, so that they take their clicks.
                    .child(tools);
                // The colour runs down the edge of everything in the project.
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .pl(px(9.))
                    .pr(px(8.))
                    .when(depth == 0, |d| d.pt(px(5.)))
                    .when(ends[row], |d| {
                        d.pb(px(6.)).border_b_1().border_color(p.line)
                    })
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(5.))
                            .bg(if faded { p.line } else { p.accent }),
                    )
                    .child(line)
            })
            .collect();
        let snoozed = self.snoozed_list(first + rows.len(), cx);
        let archived = self.archived_foot(cx);
        let settings = div()
            .id("settings-foot")
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .px(px(16.))
            .border_t_1()
            .border_color(p.line)
            .text_color(p.ink2)
            .cursor_pointer()
            .hover(|d| d.bg(p.sel))
            .child(icon(IconName::Settings, p.ink3))
            .child(div().flex_1().child("Settings"))
            .on_click(cx.listener(|this, _, window, cx| {
                let act = crate::keys::Act::Settings;
                let effects = this.view.run(act, replica!(this), &this.keymap);
                this.run(effects, window, cx);
                cx.notify();
            }));
        let tree = div()
            .id("tree")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .pb(px(8.))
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
            .children(snoozed)
            .children(archived);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.tree_head(cx))
            .child(tree)
            .children(self.find_foot())
            .child(settings)
    }
}
