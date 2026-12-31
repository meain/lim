//! The window with the schedules: the list on the left; when, the runs and the
//! chosen run on the right.

use chrono::{Local, TimeZone as _};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use lim_proto::{RunOutcome, Schedule, ScheduleRun, Timestamp};

use super::column::button;
use super::{App, hint, icon, replica};
use crate::theme::Palette;
use crate::view_state::schedules::{Schedules, last_failed, outcome_word, when};
use crate::view_state::{Effect, ViewState};

fn moment(at: Timestamp) -> String {
    let at = Local.timestamp_millis_opt(at.0).single();
    at.map_or_else(String::new, |t| t.format("%a %-d %b, %H:%M").to_string())
}

/// What stands for a run in the row of them.
fn glyph(run: &ScheduleRun, p: Palette) -> (&'static str, Hsla) {
    match (run.ended_at, run.outcome) {
        (None, _) => ("…", p.here),
        (_, Some(RunOutcome::Found)) => ("!", p.need),
        (_, Some(RunOutcome::SameAsBefore)) => ("=", p.ink3),
        (_, Some(RunOutcome::Nothing)) => ("·", p.ink3),
        (_, Some(RunOutcome::Failed)) => ("×", p.bad),
        (_, Some(RunOutcome::Skipped)) => ("–", p.ink3),
        (_, Some(RunOutcome::Unknown) | None) => ("?", p.ink2),
    }
}

type Do = fn(&mut ViewState, &lim_core::Replica) -> Vec<Effect>;

impl App {
    fn schedule_act(&mut self, act: Do, window: &mut Window, cx: &mut Context<Self>) {
        let effects = act(&mut self.view, replica!(self));
        self.run(effects, window, cx);
        cx.notify();
    }

    pub(super) fn schedules_window(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = self.palette;
        let open = self.view.schedules.as_ref()?;
        let replica = replica!(self);
        let chosen = open.schedule(replica);
        let rows = replica.schedules().iter().enumerate().map(|(i, s)| {
            let cur = chosen.is_some_and(|c| c.id == s.id);
            let going = s.runs.iter().any(|r| r.ended_at.is_none());
            let id = s.id.clone();
            let dot = || div().flex_none().size(px(8.)).rounded_full();
            div()
                .id(("schedule", i))
                .test_support()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(cur, |d| d.bg(p.sel))
                .when(!s.enabled, |d| d.text_color(p.ink3))
                .child(icon(IconName::Clock, p.ink3))
                .child(div().flex_1().min_w_0().truncate().child(s.title.clone()))
                .when(!s.enabled, |d| {
                    d.child(div().text_size(px(12.)).child("off"))
                })
                .when(going, |d| d.child(dot().border_2().border_color(p.here)))
                .when(!going && last_failed(s), |d| d.child(dot().bg(p.bad)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view.schedules = Some(Schedules {
                        picked: Some(id.clone()),
                        run: None,
                    });
                    cx.notify();
                }))
        });
        let list = div()
            .id("schedule-list")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(230.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .p(px(8.))
            .child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Schedules"),
            )
            .children(rows)
            .child(
                button("schedule-new", "New schedule", "n", false, p)
                    .test_support()
                    .mt(px(8.))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let act = crate::keys::Act::NewSchedule;
                        let effects = this.view.run(act, replica!(this), &this.keymap);
                        this.run(effects, window, cx);
                    })),
            );
        let right = match chosen {
            Some(s) => self.schedule_details(s, open, cx),
            None => div()
                .text_color(p.ink3)
                .child("A schedule starts an agent at set times and keeps what each run came to."),
        };
        let panel = div()
            .id("schedules")
            .test_support()
            .w(px(800.))
            .max_w_full()
            .flex()
            .flex_col()
            .bg(p.surface)
            .border_1()
            .border_color(p.edge)
            .rounded(px(10.))
            .shadow_lg()
            .occlude()
            .child(
                div().flex().child(list).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(300.))
                        .border_l_1()
                        .border_color(p.line)
                        .p(px(16.))
                        .child(right),
                ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(p.line)
                    .child(hint("j k", "schedule", p))
                    .child(hint("h l", "run", p))
                    .child(hint("Ctrl-D", "delete", p))
                    .child(hint("Esc", "close", p)),
            );
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(96.))
                .px(px(16.))
                .child(
                    div()
                        .id("schedules-shade")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view.schedules = None;
                            cx.notify();
                        })),
                )
                .child(panel),
        )
    }

    fn schedule_details(&self, s: &Schedule, open: &Schedules, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let harness = self.view.start.harnesses.iter();
        let harness = harness.clone().find(|h| h.id == s.agent.harness);
        let mode = s.agent.mode.as_ref().map(|id| {
            let known = harness.and_then(|h| h.modes.iter().find(|m| m.id == *id));
            known.map_or_else(|| id.clone(), |m| m.label.clone())
        });
        let next = match s.next_run {
            Some(at) if s.enabled => format!("Next {}", moment(at)),
            _ => "Off".into(),
        };
        let skips = (!s.catch_up).then(|| "Missed runs are skipped".to_owned());
        let about = [Some(when(&s.cron)), Some(next), mode, skips]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("  ·  ");
        let at = open.run_at(s);
        let runs = s.runs.iter().enumerate().map(|(i, run)| {
            let (mark, color) = glyph(run, p);
            let cur = at == Some(i);
            let when = run.at;
            div()
                .id(("run", i))
                .test_support()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded(px(4.))
                .border_1()
                .border_color(if cur { p.here } else { p.line })
                .when(cur, |d| d.bg(p.sel))
                .text_color(color)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .child(mark)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(open) = &mut this.view.schedules {
                        open.run = Some(when);
                    }
                    cx.notify();
                }))
        });
        let run = at.and_then(|i| s.runs.get(i));
        let going = s.runs.iter().any(|r| r.ended_at.is_none());
        let act = |id: &'static str, label: &'static str, key: &'static str, act: Do| {
            button(id, label, key, false, p)
                .test_support()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.schedule_act(act, window, cx);
                }))
        };
        let muted = |text: String| div().text_size(px(12.)).text_color(p.ink3).child(text);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(s.title.clone()),
                    )
                    .child(muted(about)),
            )
            .when(s.runs.is_empty(), |d| {
                d.child(muted("It has not run yet.".into()))
            })
            .when(!s.runs.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(3.)).children(runs))
                    .child(muted(
                        "!  found    =  same as before    ·  nothing    ×  failed    \
                         ?  did not say    –  skipped"
                            .into(),
                    ))
            })
            .children(run.map(|run| {
                let hand = if run.by_hand { ", by hand" } else { "" };
                let failed = run.outcome == Some(RunOutcome::Failed);
                let summary = run.summary.clone().filter(|s| !s.is_empty());
                div()
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(moment(run.at)),
                            )
                            .child(
                                div()
                                    .text_color(if failed { p.bad } else { p.ink2 })
                                    .child(format!("{}{hand}", outcome_word(run))),
                            ),
                    )
                    .children(summary.map(|s| div().mt(px(4.)).line_height(px(20.)).child(s)))
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .when(run.is_some_and(|r| r.agent.is_some()), |d| {
                        d.child(act(
                            "run-open",
                            "Open the run",
                            "Enter",
                            ViewState::open_run,
                        ))
                    })
                    .when(!going, |d| {
                        d.child(act("schedule-run", "Run now", "r", ViewState::run_schedule))
                    })
                    .child(act("schedule-edit", "Edit", "e", ViewState::edit_schedule))
                    .child(act(
                        "schedule-toggle",
                        if s.enabled { "Turn off" } else { "Turn on" },
                        "o",
                        ViewState::toggle_schedule,
                    ))
                    .child(act(
                        "schedule-catch-up",
                        if s.catch_up {
                            "Skip missed runs"
                        } else {
                            "Catch up missed runs"
                        },
                        "c",
                        ViewState::toggle_catch_up,
                    )),
            )
    }
}
