//! Subagents and background commands: the header chip and its popup, and the
//! read-only column of one of them.

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::{ItemBody, Job, JobId, JobKind, JobState, NodeId, ToolContent};

use super::{App, age, hint, icon, replica};
use crate::theme::Palette;
use crate::view_state::jobs::JobRow;
use crate::view_state::{Col, View, ViewState};

/// Lines of a command's output shown in its column.
const COMMAND_LINES: usize = 500;

pub(super) fn job_icon(kind: JobKind) -> IconName {
    match kind {
        JobKind::Subagent => IconName::Bot,
        JobKind::Command => IconName::SquareTerminal,
    }
}

/// What a job's state looks like in a list.
fn mark(state: JobState, p: Palette) -> Div {
    let (text, color) = match state {
        JobState::Running => ("○", p.here),
        JobState::Done => ("✓", p.ink3),
        JobState::Failed => ("×", p.bad),
        JobState::Stopped => ("■", p.ink3),
    };
    div().flex_none().w(px(12.)).text_color(color).child(text)
}

pub(super) fn state_word(state: JobState) -> &'static str {
    match state {
        JobState::Running => "running",
        JobState::Done => "done",
        JobState::Failed => "failed",
        JobState::Stopped => "stopped",
    }
}

fn stop_button(id: impl Into<ElementId>, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |d| d.bg(p.sel))
        .child(icon(IconName::Square, p.bad).size(px(11.)))
}

impl App {
    fn job(&self, col: &Col) -> Option<&Job> {
        let View::Job(id) = &col.view else {
            return None;
        };
        replica!(self).jobs(&col.node).iter().find(|j| j.id == *id)
    }

    fn stop_job(&mut self, node: NodeId, job: JobId, window: &mut Window, cx: &mut Context<Self>) {
        self.run(ViewState::stop_job(node, job), window, cx);
        cx.notify();
    }

    fn open_job(&mut self, node: NodeId, job: JobId, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.position();
        self.view.show_job(node, job);
        window.focus(&self.focus, cx);
        self.reveal(before);
        cx.notify();
    }

    /// How many are running, in the header of the agent's chat.
    pub(super) fn job_chip(
        &self,
        i: usize,
        id: &NodeId,
        fg: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let jobs = replica!(self).jobs(id);
        if jobs.is_empty() {
            return None;
        }
        let running = jobs.iter().filter(|j| j.running()).count();
        let node = id.clone();
        let chip = div()
            .id(("jobs-chip", i))
            .test_support()
            .debug_selector(move || format!("jobs-chip-{i}"))
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(6.))
            .h(px(20.))
            .rounded(px(10.))
            .border_1()
            .border_color(fg.opacity(0.5))
            .text_size(px(12.))
            .text_color(fg)
            .cursor_pointer()
            .hover(move |d| d.bg(fg.opacity(0.2)))
            .map(|d| {
                if running > 0 {
                    d.child(icon(IconName::RefreshCw, fg).size(px(11.)))
                        .child(running.to_string())
                } else {
                    d.child(icon(IconName::Clock, fg).size(px(11.)))
                }
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.view.act = Some(i);
                let pressed = match event {
                    ClickEvent::Mouse(e) => Some(e.down.position),
                    _ => None,
                };
                // The press has already dismissed an open popup.
                let dismissed = this.jobs_dismissed.take();
                if dismissed.is_none() || dismissed != pressed {
                    this.view.jobs_menu = match this.view.jobs_menu.take() {
                        Some(m) if m.node == node => None,
                        _ => Some(crate::view_state::jobs::JobsMenu::new(node.clone())),
                    };
                }
                window.focus(&this.focus, cx);
                cx.notify();
            }));
        let open = self
            .view
            .jobs_menu
            .as_ref()
            .is_some_and(|m| m.node == *id && self.view.act == Some(i));
        let popup = open
            .then(|| self.jobs_popup(cx))
            .flatten()
            .map(|m| deferred(anchored().snap_to_window().child(m)));
        Some(
            div()
                .flex_none()
                .font_weight(FontWeight::NORMAL)
                .child(chip)
                .children(popup),
        )
    }

    fn jobs_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.palette;
        let menu = self.view.jobs_menu.as_ref()?;
        let node = menu.node.clone();
        let rows = menu.rows(replica!(self).jobs(&node));
        let cursor = menu.cursor.min(rows.len().saturating_sub(1));
        let rows: Vec<_> = rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let line = div()
                    .id(("job-row", i))
                    .test_support()
                    .debug_selector(move || format!("job-row-{i}"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(i == cursor, |d| d.bg(p.sel))
                    .hover(move |d| d.bg(p.sel))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let before = this.position();
                        this.view.pick_job_row(i, replica!(this));
                        window.focus(&this.focus, cx);
                        this.reveal(before);
                        cx.notify();
                    }));
                let twisty = |open: Option<bool>| {
                    let glyph = match open {
                        None => "",
                        Some(true) => "▾",
                        Some(false) => "▸",
                    };
                    div()
                        .id(("job-twisty", i))
                        .flex_none()
                        .w(px(12.))
                        .text_color(p.ink3)
                        .child(glyph)
                        .when(open.is_some(), |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.view.fold_job_row(i, None, replica!(this));
                                cx.notify();
                            }))
                        })
                };
                match row {
                    JobRow::Finished {
                        depth, count, open, ..
                    } => line
                        .pl(px(6. + 16. * depth as f32))
                        .text_color(p.ink3)
                        .child(twisty(Some(open)))
                        .child(format!("{count} finished")),
                    JobRow::Job {
                        depth,
                        job,
                        open,
                        live,
                    } => {
                        let when = if job.running() {
                            age(job.started_at)
                        } else {
                            state_word(job.state).to_owned()
                        };
                        let step = job.step.clone().filter(|_| job.running());
                        let (stopped, id) = (node.clone(), job.id.clone());
                        line.pl(px(6. + 16. * depth as f32))
                            .child(twisty(open))
                            .child(mark(job.state, p))
                            .child(icon(job_icon(job.kind), p.ink3).size(px(12.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(6.))
                                    // The name has its width first; the step gets
                                    // what is left.
                                    .child(
                                        div()
                                            .flex_none()
                                            .max_w_full()
                                            .truncate()
                                            .child(job.title.clone()),
                                    )
                                    .children(step.map(|s| {
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(p.ink3)
                                            .child(format!("· {s}"))
                                    })),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(p.ink3)
                                    .child(when),
                            )
                            .child(if live {
                                stop_button(("job-stop", i), p)
                                    .test_support()
                                    .debug_selector(move || format!("job-stop-{i}"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.stop_job(stopped.clone(), id.clone(), window, cx);
                                    }))
                                    .into_any_element()
                            } else {
                                div().flex_none().size(px(20.)).into_any_element()
                            })
                    }
                }
            })
            .collect();
        Some(
            div()
                .id("jobs")
                .test_support()
                .occlude()
                .w(px(420.))
                .p(px(4.))
                .bg(p.surface)
                .text_color(p.ink)
                .text_size(px(13.))
                .border_1()
                .border_color(p.edge)
                .rounded(px(8.))
                .shadow_lg()
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.jobs_dismissed = Some(event.position);
                    this.view.jobs_menu = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .px(px(6.))
                        .py(px(4.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink3)
                        .child("Subagents and commands"),
                )
                .child(
                    div()
                        .id("job-rows")
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(10.))
                        .px(px(6.))
                        .py(px(4.))
                        .child(hint("Enter", "open", p))
                        .child(hint("x", "stop", p))
                        .child(hint("h l", "fold", p))
                        .child(hint("Esc", "close", p)),
                ),
        )
    }

    /// Under a job column's header: where it was started from, and stop.
    fn job_path(&self, col: &Col, column: usize, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let job = self.job(col)?;
        let jobs = replica!(self).jobs(&col.node);
        let mut above = Vec::new();
        let mut parent = job.parent.as_ref();
        while let Some(up) = parent.and_then(|id| jobs.iter().find(|j| j.id == *id)) {
            above.push((Some(up.id.clone()), up.title.clone()));
            parent = up.parent.as_ref();
        }
        let agent = replica!(self).node(&col.node)?.title.clone();
        above.push((None, agent));
        let node = col.node.clone();
        let crumbs = above
            .into_iter()
            .rev()
            .enumerate()
            .flat_map(|(n, (up, title))| {
                let between = (n > 0).then(|| div().child("›").into_any_element());
                let node = node.clone();
                let crumb = div()
                    .id(("crumb", n))
                    .test_support()
                    .debug_selector(move || format!("crumb-{column}-{n}"))
                    .max_w(px(140.))
                    .truncate()
                    .cursor_pointer()
                    .hover(move |d| d.text_color(p.ink))
                    .child(title)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        match up.clone() {
                            Some(job) => this.open_job(node.clone(), job, window, cx),
                            None => {
                                let before = this.position();
                                this.view.show(node.clone());
                                this.reveal(before);
                                cx.notify();
                            }
                        }
                    }));
                between.into_iter().chain([crumb.into_any_element()])
            });
        let (stopped, id) = (col.node.clone(), job.id.clone());
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .px(px(24.))
                .pb(px(4.))
                .text_size(px(12.))
                .text_color(p.ink3)
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .overflow_hidden()
                        .gap(px(4.))
                        .children(crumbs)
                        .child(
                            div()
                                .flex_none()
                                .child(format!("· {}", state_word(job.state))),
                        ),
                )
                .child(div().ml_auto().flex_none().child("Read only"))
                .when(job.running(), |d| {
                    d.child(
                        stop_button(("stop-job", column), p)
                            .test_support()
                            .debug_selector(move || format!("stop-job-{column}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.stop_job(stopped.clone(), id.clone(), window, cx);
                            })),
                    )
                }),
        )
    }

    pub(super) fn job_column(
        &mut self,
        col: &Col,
        column: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = self.job_path(col, column, cx);
        let body = match self.job(col).map(|j| (j.kind, j.item.clone())) {
            Some((JobKind::Subagent, _)) => self.messages(col, "No messages yet.", cx),
            Some((JobKind::Command, item)) => self.command_output(col, item),
            None => div().flex_1(),
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(path)
            .child(body)
            .into_any_element()
    }

    fn command_output(&mut self, col: &Col, item: Option<lim_proto::ItemId>) -> Div {
        let p = self.palette;
        let handle = self.scroll_handle(col);
        // Stays on the newest output unless you have scrolled up from it.
        let following = handle.offset().y <= px(4.) - handle.max_offset().y;
        let replica = replica!(self);
        let content = replica.content(&col.node);
        let item = item.and_then(|id| content?.item(&id));
        let (command, output, exit) = match item.map(|i| &i.body) {
            Some(ItemBody::Tool(call)) => call
                .content
                .iter()
                .find_map(|c| match c {
                    ToolContent::Command {
                        command,
                        output,
                        exit_code,
                    } => Some((command.clone(), output.clone(), *exit_code)),
                    _ => None,
                })
                .unwrap_or_default(),
            _ => Default::default(),
        };
        let command = if command.is_empty() {
            self.job(col).map_or_else(String::new, |j| j.title.clone())
        } else {
            command
        };
        let len = output.len();
        if self.tails.insert(col.clone(), len) != Some(len) && following {
            handle.scroll_to_bottom();
        }
        let lines: Vec<_> = output.lines().collect();
        let cut = lines.len().saturating_sub(COMMAND_LINES);
        div().flex_1().min_h_0().child(
            div()
                .id("output")
                .test_support()
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&handle)
                .px(px(24.))
                .py(px(8.))
                .font_family(self.mono())
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(p.ink2)
                .child(div().text_color(p.ink).child(format!("$ {command}")))
                .when(cut > 0, |d| d.child(format!("... {cut} earlier lines")))
                .children(lines[cut..].iter().map(|l| div().child((*l).to_owned())))
                .when(output.is_empty(), |d| {
                    d.child(div().text_color(p.ink3).child("No output yet."))
                })
                .children(
                    exit.filter(|c| *c != 0)
                        .map(|c| div().text_color(p.bad).child(format!("exit {c}"))),
                ),
        )
    }
}
