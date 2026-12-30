//! The menus of actions: on a right click, on a row's buttons and on a column's
//! "more". Every entry has an icon and, where there is one, its key.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{AgentStatus, AskKind, MarkColor, NodeId, NodeKind, TerminalStatus};

use super::{App, icon, replica};
use crate::keys::Act;
use crate::view_state::{Col, ColumnKind, EMOJI, Effect, View, column_kind};

/// What a menu is about.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Target {
    /// A row of the tree.
    Row(NodeId),
    /// The "add inside" button of a row.
    Add(NodeId),
    /// The empty part of the tree.
    Tree,
    /// An entry of the inbox.
    Ask(NodeId),
    /// A column's header.
    Head(Col),
    /// A column's "more" button: everything the column can do.
    More(Col),
    /// A paragraph of a note.
    Block(Col, usize),
    /// A line of a diff.
    Line(Col, usize),
}

pub(super) struct Menu {
    pub target: Target,
    /// Where it was asked for; `None` hangs under the column's button.
    pub at: Option<Point<Pixels>>,
}

#[derive(Clone)]
enum Run {
    Act(Act),
    Open,
    Copy(String),
    Emoji(&'static str),
}

#[derive(Clone)]
struct Entry {
    run: Run,
    label: &'static str,
    icon: IconName,
}

fn entry(act: Act, label: &'static str, icon: IconName) -> Entry {
    Entry {
        run: Run::Act(act),
        label,
        icon,
    }
}

fn new_entries() -> Vec<Entry> {
    vec![
        entry(Act::NewTask, "New task", IconName::SquareCheck),
        entry(Act::NewNote, "New note", IconName::NotebookText),
        entry(Act::NewAgent, "Start an agent", IconName::Bot),
        entry(Act::NewTerminal, "New terminal", IconName::SquareTerminal),
    ]
}

impl App {
    /// Opens the menu of `target` at the pointer.
    pub(super) fn open_menu(
        &mut self,
        target: Target,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // So that Escape reaches it, whatever was being typed in.
        window.focus(&self.focus, cx);
        self.menu = Some(Menu {
            target,
            at: Some(at),
        });
        cx.notify();
    }

    /// Opens or closes the menu of a button. The press on the button has
    /// already dismissed the menu if it was this one, which is not reopened.
    pub(super) fn toggle_menu(
        &mut self,
        target: Target,
        at: Option<Point<Pixels>>,
        event: &ClickEvent,
        cx: &mut Context<Self>,
    ) {
        let pressed = match event {
            ClickEvent::Mouse(e) => Some(e.down.position),
            _ => None,
        };
        let dismissed = self.dismissed.take();
        let same_press = dismissed.is_some_and(|(t, p)| t == target && Some(p) == pressed);
        let open = self.menu.as_ref().is_some_and(|m| m.target == target);
        self.menu = (!open && !same_press).then_some(Menu { target, at });
        cx.notify();
    }

    pub(super) fn menu_target(&self) -> Option<&Target> {
        self.menu.as_ref().map(|m| &m.target)
    }

    fn column_of(&self, col: &Col) -> Option<usize> {
        self.view.cols.iter().position(|c| c == col)
    }

    /// The groups of a menu, drawn with a line between them.
    fn entries(&self, target: &Target) -> Vec<Vec<Entry>> {
        let replica = replica!(self);
        let pin = |id: &NodeId| {
            if replica.node(id).is_some_and(|n| n.pinned) {
                entry(Act::Pin, "Unpin", IconName::PinOff)
            } else {
                entry(Act::Pin, "Pin to dashboard", IconName::Pin)
            }
        };
        let rename = entry(Act::Rename, "Rename", IconName::Pencil);
        let move_node = entry(Act::MoveNode, "Move to...", IconName::FolderInput);
        // What is inside something archived comes back with it, not by itself.
        let archive = |id: &NodeId| match replica.node(id) {
            Some(n) if n.archived => Some(entry(Act::Archive, "Restore", IconName::Archive)),
            _ if replica.is_archived(id) => None,
            _ => Some(entry(Act::Archive, "Archive", IconName::Archive)),
        };
        let delete = entry(Act::Delete, "Delete", IconName::Trash);
        // What only this kind of node can do.
        let own = |id: &NodeId| match replica.node(id).map(|n| &n.kind) {
            Some(NodeKind::Agent(agent)) => {
                let mut own = vec![entry(Act::Review, "Review the change", IconName::FileDiff)];
                match agent.status {
                    AgentStatus::Starting | AgentStatus::Running | AgentStatus::Waiting => {
                        own.push(entry(Act::Interrupt, "Stop the agent", IconName::Square))
                    }
                    AgentStatus::Failed { .. } | AgentStatus::Interrupted => {
                        own.push(entry(Act::Resume, "Resume the agent", IconName::Play))
                    }
                    AgentStatus::Idle => {}
                }
                own
            }
            Some(NodeKind::Terminal(t)) if t.status != TerminalStatus::Running => {
                vec![entry(Act::Reload, "Start again", IconName::RefreshCw)]
            }
            Some(NodeKind::Task { done }) => vec![
                entry(
                    Act::ToggleDone,
                    if *done { "Mark not done" } else { "Mark done" },
                    IconName::SquareCheck,
                ),
                entry(Act::NewNote, "Add note inside", IconName::Plus),
                entry(Act::NewAgent, "Start agent on this task", IconName::Bot),
            ],
            _ => Vec::new(),
        };
        match target {
            Target::Row(id) if replica.node(id).is_some() => vec![
                vec![rename, move_node, pin(id)],
                own(id),
                archive(id).into_iter().chain([delete]).collect(),
            ],
            Target::Row(_) => Vec::new(),
            Target::Add(_) => vec![new_entries()],
            Target::Tree => vec![
                new_entries(),
                vec![entry(
                    Act::Archived,
                    if self.view.show_archived {
                        "Hide archived"
                    } else {
                        "Show archived"
                    },
                    IconName::Archive,
                )],
            ],
            Target::Ask(id) => {
                let mut answers = Vec::new();
                match replica.ask_of(id).map(|a| &a.kind) {
                    Some(AskKind::Permission { options, .. }) => {
                        if options.iter().any(|o| o.kind.allows()) {
                            answers.push(entry(Act::Approve, "Approve", IconName::Check));
                        }
                        if options.iter().any(|o| !o.kind.allows()) {
                            answers.push(entry(Act::Reject, "Reject", IconName::Close));
                        }
                    }
                    Some(AskKind::Review { .. }) => answers.extend([
                        entry(Act::Approve, "Accept", IconName::Check),
                        entry(Act::Reject, "Send back", IconName::Close),
                    ]),
                    // A question is answered in its chat.
                    _ => {}
                }
                let open = Entry {
                    run: Run::Open,
                    label: "Open the agent",
                    icon: IconName::ArrowRight,
                };
                vec![answers, vec![open]]
            }
            Target::Head(col) | Target::More(col) => {
                let Some(i) = self.column_of(col) else {
                    return Vec::new();
                };
                let more = matches!(target, Target::More(_));
                let mut place = vec![if self.view.wide.as_ref() == Some(col) {
                    entry(Act::Wide, "Restore width", IconName::Minimize2)
                } else {
                    entry(Act::Wide, "Maximize", IconName::Maximize2)
                }];
                if i > 0 {
                    place.push(entry(Act::MoveLeft, "Move left", IconName::ArrowLeft));
                }
                if i + 1 < self.view.cols.len() {
                    place.push(entry(Act::MoveRight, "Move right", IconName::ArrowRight));
                }
                // A review shares its node with the chat, which is where the node is managed.
                let main = col.view == View::Main;
                if !more {
                    let node = if main {
                        [rename].into_iter().chain(archive(&col.node)).collect()
                    } else {
                        Vec::new()
                    };
                    let close = entry(Act::CloseColumn, "Close column", IconName::Close);
                    return vec![place, node, vec![close]];
                }
                let kind = column_kind(replica, col);
                let node = replica.node(&col.node);
                let mut content = Vec::new();
                match (kind, node.map(|n| &n.kind)) {
                    (ColumnKind::Chat, Some(NodeKind::Agent(_))) => {
                        content = own(&col.node);
                        content.extend([
                            entry(Act::SetModel, "Change model", IconName::Cpu),
                            entry(Act::SetMode, "Change mode", IconName::SlidersHorizontal),
                            entry(Act::Details, "Show details", IconName::Info),
                            entry(Act::Expand, "Show tool details", IconName::ChevronsUpDown),
                        ]);
                    }
                    (ColumnKind::Note, kind) => {
                        content.push(entry(Act::EditNote, "Edit markdown", IconName::SquarePen));
                        if matches!(kind, Some(NodeKind::Task { .. })) {
                            content.push(entry(
                                Act::ToggleDone,
                                "Toggle task done",
                                IconName::SquareCheck,
                            ));
                        }
                    }
                    (ColumnKind::Terminal, _) => content = own(&col.node),
                    (ColumnKind::Page, _) => content.extend([
                        if self.view.state(col).source {
                            entry(Act::Source, "Show page", IconName::Globe)
                        } else {
                            entry(Act::Source, "Show source", IconName::Code)
                        },
                        entry(Act::Reload, "Reload the page", IconName::RefreshCw),
                        entry(Act::Browser, "Open in the browser", IconName::ExternalLink),
                    ]),
                    _ => {}
                }
                let manage = if main {
                    [pin(&col.node), rename, move_node]
                        .into_iter()
                        .chain(archive(&col.node))
                        .chain([delete])
                        .collect()
                } else {
                    Vec::new()
                };
                vec![place, content, manage]
            }
            Target::Block(col, block) => {
                let Some(source) = self.block_source(col, *block) else {
                    return Vec::new();
                };
                let copy = Entry {
                    run: Run::Copy(source),
                    label: "Copy paragraph",
                    icon: IconName::Copy,
                };
                vec![
                    vec![copy],
                    vec![
                        entry(Act::Comment, "Comment", IconName::MessageSquare),
                        entry(Act::EditNote, "Edit markdown", IconName::SquarePen),
                    ],
                ]
            }
            Target::Line(col, line) => {
                let doc = self.view.doc(replica, col);
                let text = doc.line_at(*line).map(|l| l.text.clone());
                let Some(text) = text else {
                    return Vec::new();
                };
                let copy = Entry {
                    run: Run::Copy(text),
                    label: "Copy line",
                    icon: IconName::Copy,
                };
                vec![
                    vec![copy],
                    vec![entry(Act::Comment, "Comment", IconName::MessageSquare)],
                ]
            }
        }
    }

    fn block_source(&self, col: &Col, block: usize) -> Option<String> {
        let markdown = &replica!(self).note(&col.node)?.markdown;
        let range = crate::blocks::body(markdown).get(block)?.clone();
        Some(markdown[range].to_owned())
    }

    fn run_entry(&mut self, target: Target, run: Run, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let act = match run {
            Run::Copy(text) => return self.run(vec![Effect::Copy(text)], window, cx),
            Run::Open => {
                if let Target::Ask(id) = target {
                    let before = self.position();
                    let effects = self.view.show_need(id, replica!(self));
                    self.run(effects, window, cx);
                    self.reveal(before);
                }
                return;
            }
            Run::Act(act) => act,
            Run::Emoji(emoji) => {
                if let Some(node) = self.marked_by(&target) {
                    let effects = self.view.mark_emoji(node, emoji.into(), replica!(self));
                    self.run(effects, window, cx);
                }
                return;
            }
        };
        let on = match target {
            Target::Row(id) | Target::Add(id) | Target::Ask(id) => Some(id),
            Target::Tree => None,
            Target::Head(col) | Target::More(col) => {
                use Act::*;
                // Marking is of the node, whatever its column shows.
                if matches!(
                    act,
                    MarkRed | MarkGreen | MarkPurple | MarkTeal | MarkPink | MarkEmoji | MarkClear
                ) {
                    let effects =
                        self.view
                            .run_on(Some(col.node), act, replica!(self), &self.keymap);
                    window.focus(&self.focus, cx);
                    return self.run(effects, window, cx);
                }
                if let Some(i) = self.column_of(&col) {
                    self.act_in(i, act, window, cx);
                }
                return;
            }
            Target::Block(col, block) => {
                if let Some(i) = self.column_of(&col) {
                    self.view.state_mut(&col).cursor = block;
                    self.act_in(i, act, window, cx);
                }
                return;
            }
            Target::Line(col, line) => {
                if let Some(i) = self.column_of(&col) {
                    let at = self.view.doc(replica!(self), &col).at(line);
                    self.view.state_mut(&col).at = at;
                    self.act_in(i, act, window, cx);
                }
                return;
            }
        };
        let before = self.position();
        let effects = self.view.run_on(on, act, replica!(self), &self.keymap);
        window.focus(&self.focus, cx);
        self.run(effects, window, cx);
        self.reveal(before);
    }

    /// The node a menu can mark.
    fn marked_by(&self, target: &Target) -> Option<NodeId> {
        let id = match target {
            Target::Row(id) => id,
            Target::More(col) if col.view == View::Main => &col.node,
            _ => return None,
        };
        replica!(self).node(id).map(|n| n.id.clone())
    }

    /// The swatches and emoji of a menu that can mark its node.
    fn marks(&self, target: &Target, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let cell = |name: String, run: Run, cx: &mut Context<Self>| {
            let target = target.clone();
            let selector = name.clone();
            div()
                .id(SharedString::from(name))
                .test_support()
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |d| d.bg(p.sel))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run_entry(target.clone(), run.clone(), window, cx);
                }))
        };
        let act = |act: Act, cx: &mut Context<Self>| {
            cell(format!("menu-{}", act.name()), Run::Act(act), cx)
        };
        use Act::*;
        let colors: Vec<_> = [MarkRed, MarkGreen, MarkPurple, MarkTeal, MarkPink]
            .into_iter()
            .zip(MarkColor::ALL)
            .map(|(a, color)| {
                act(a, cx).child(div().size(px(14.)).rounded_full().bg(p.mark(color)))
            })
            .collect();
        let clear = act(MarkClear, cx).child(icon(IconName::Close, p.ink3));
        let emoji: Vec<_> = EMOJI
            .iter()
            .enumerate()
            .map(|(i, (emoji, _))| {
                cell(format!("menu-emoji-{i}"), Run::Emoji(emoji), cx).child(*emoji)
            })
            .collect();
        let other = act(MarkEmoji, cx).child(icon(IconName::Ellipsis, p.ink2));
        let line = || div().flex().items_center().gap(px(4.)).px(px(4.));
        div()
            .child(line().children(colors).child(clear))
            .child(line().gap(px(2.)).children(emoji).child(other))
    }

    /// The open menu, drawn. `None` when there is nothing left to offer.
    pub(super) fn menu_box(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.palette;
        let target = self.menu_target()?.clone();
        let groups: Vec<_> = self
            .entries(&target)
            .into_iter()
            .filter(|g| !g.is_empty())
            .collect();
        if groups.is_empty() {
            return None;
        }
        let mut marks = self.marked_by(&target).map(|_| self.marks(&target, cx));
        let mut rows = Vec::new();
        let last = groups.len() - 1;
        for (g, group) in groups.into_iter().enumerate() {
            if g == last
                && let Some(marks) = marks.take()
            {
                rows.push(div().my(px(4.)).h(px(1.)).bg(p.line).into_any_element());
                rows.push(marks.into_any_element());
            }
            if g > 0 {
                rows.push(div().my(px(4.)).h(px(1.)).bg(p.line).into_any_element());
            }
            for Entry {
                run,
                label,
                icon: glyph,
            } in group
            {
                let (name, key) = match &run {
                    Run::Act(act) => (act.name(), self.keymap.shortest(*act)),
                    Run::Open => ("open", "Enter".to_owned()),
                    Run::Copy(_) => ("copy", String::new()),
                    // Drawn by `marks`, never as a row.
                    Run::Emoji(_) => ("emoji", String::new()),
                };
                let bad = matches!(run, Run::Act(Act::Delete));
                let target = target.clone();
                let row = div()
                    .id(SharedString::from(format!("menu-{name}")))
                    .test_support()
                    .debug_selector(move || format!("menu-{name}"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(bad, |d| d.text_color(p.bad))
                    .hover(move |d| d.bg(p.sel))
                    .child(icon(glyph, if bad { p.bad } else { p.ink2 }))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(div().text_size(px(12.)).text_color(p.ink3).child(key))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run_entry(target.clone(), run.clone(), window, cx);
                    }));
                rows.push(row.into_any_element());
            }
        }
        let shown = target;
        Some(
            div()
                .id("menu")
                .test_support()
                .occlude()
                .w(px(276.))
                .p(px(4.))
                .bg(p.surface)
                .text_color(p.ink)
                .font_weight(FontWeight::NORMAL)
                .border_1()
                .border_color(p.edge)
                .rounded(px(8.))
                .shadow_lg()
                .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.dismissed = Some((shown.clone(), event.position));
                    this.menu = None;
                    cx.notify();
                }))
                .children(rows),
        )
    }

    /// The menu that hangs where it was asked for, over everything else.
    pub(super) fn floating_menu(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        let at = self.menu.as_ref()?.at?;
        let menu = self.menu_box(cx)?;
        Some(deferred(
            anchored().position(at).snap_to_window().child(menu),
        ))
    }
}
