//! How long frames take, with real text and no window on screen. Not part of
//! the normal run:
//!
//!   cargo test --release -p lim-desktop -- --ignored --nocapture frame_times
//!
//! Compare numbers from the same machine in the same minute only.

use std::time::{Duration, Instant};

use gpui_kit::assets::AllAssets;
use gpui_kit::base::Root;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Entity, HeadlessAppContext, InputEvent as _, KeyDownEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    ScrollDelta, ScrollEvent, point, px, size,
};
use lim_proto::*;

use super::{App, Source};
use crate::backend::Backend;
use crate::config::Config;
use crate::view_state::{Effect, View};

/// `LIM_BENCH=tree` runs only the scenarios with "tree" in their name, and
/// `LIM_FRAMES` draws more of each, to profile one.
fn setting(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

struct Bench {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    app: Entity<App>,
}

const PROSE: &str = "The limiter keeps **one window** per workspace, so `Check` only reads the \
    row it needs.\n\n- it counts first\n- then it adds, under the same lock\n\n```rust\nfn check(\
    id: &str) -> bool {\n    window.count(id) < LIMIT\n}\n```\n\nWhat is left is the handler: it \
    answers 429 when the limit is reached, and the test for that is next.\n\n";

fn message(id: String, text: &str) -> Item {
    item(
        id,
        ItemBody::Message {
            role: Role::Agent,
            text: text.into(),
        },
    )
}

fn item(id: String, body: ItemBody) -> Item {
    Item {
        id: id.into(),
        turn: None,
        at: Timestamp(0),
        job: None,
        body,
    }
}

/// Sixty more agents in the tree, three long chats, a note and a review.
fn open(width: f32, height: f32) -> Bench {
    let mut cx = HeadlessAppContext::with_platform(
        std::sync::Arc::new(gpui_platform_apple::AppleTextSystem::new()),
        std::sync::Arc::new(AllAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply(false, &Config::default(), cx);
    });
    let mut app = None;
    let window = cx
        .open_window(size(px(width), px(height)), |window, cx| {
            let view = cx.new(|cx| {
                let config = Config::default();
                App::new(Source::Demo, config, None, Instant::now(), window, cx)
            });
            app = Some(view.clone());
            cx.new(|cx| Root::new(view, window, cx))
        })
        .unwrap();
    let mut bench = Bench {
        cx,
        window: window.into(),
        app: app.unwrap(),
    };
    bench.frame();
    for n in 0..60 {
        let node = bench.with(|app, _, _| {
            let mut node = app.replica_for_bench().node(&"a2".into()).unwrap().clone();
            node.id = format!("extra-{n}").into();
            node.parent = (n % 4 != 0).then(|| format!("extra-{}", n - n % 4).into());
            node.title = format!("Agent number {n} with a longer name");
            node
        });
        bench.event(Event::NodeAdded { node, index: None });
    }
    for node in ["extra-0", "extra-1", "extra-2"] {
        for n in 0..150 {
            let id = format!("{node}-{n}");
            let item = if n % 5 == 4 {
                message(id, &PROSE.repeat(2))
            } else {
                let call = ToolCall {
                    title: format!("Read file {n}"),
                    kind: ToolKind::Read,
                    status: ToolStatus::Done,
                    content: Vec::new(),
                };
                self::item(id, ItemBody::Tool(call))
            };
            let node = node.into();
            bench.event(Event::ItemAdded { node, item });
        }
    }
    bench.with(|app, window, cx| {
        for node in ["extra-0", "extra-1", "extra-2", "plan"] {
            app.view.show(node.into());
        }
        app.view.show_view("a7".into(), View::Review);
        app.view.act = Some(0);
        app.run(Vec::new(), window, cx);
    });
    for _ in 0..4 {
        bench.frame();
    }
    bench
}

impl App {
    fn replica_for_bench(&self) -> &lim_core::Replica {
        self.backend.replica().unwrap()
    }
}

impl Bench {
    fn with<R>(
        &mut self,
        f: impl FnOnce(&mut App, &mut gpui_kit::Window, &mut gpui_kit::Context<App>) -> R,
    ) -> R {
        let app = self.app.clone();
        self.cx
            .update_window(self.window, |_, window, cx| {
                app.update(cx, |app, cx| f(app, window, cx))
            })
            .unwrap()
    }

    /// Takes an event in as if the server had sent it.
    fn event(&mut self, event: Event) {
        self.with(|app, window, cx| {
            let Backend::Demo(demo) = &mut app.backend else {
                unreachable!()
            };
            demo.apply_event(event);
            app.poll(window, cx);
        });
    }

    /// Draws what is out of date, as the display link would.
    fn frame(&mut self) {
        self.cx.run_until_parked();
        self.cx
            .update_window(self.window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    fn key(&mut self, key: &'static str) {
        let event = KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        self.send(event.to_platform_input());
    }

    fn send(&mut self, event: PlatformInput) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
    }

    /// Turns the wheel over the column of `node`.
    fn wheel(&mut self, name: &str, node: &str, x: f32, y: f32) {
        self.with(|app, _, cx| {
            let at = app.view.cols.iter().position(|c| c.node == node.into());
            app.strip.scroll_to_item(at.unwrap());
            cx.notify();
        });
        self.frame();
        self.frame();
        let position = self.with(|app, _, _| {
            let strip = app.strip.bounds();
            let at = app.view.cols.iter().position(|c| c.node == node.into());
            let column = app.strip.bounds_for_item(at.unwrap()).unwrap();
            let x = (column.center() + app.strip.offset()).x;
            assert!(strip.left() < x && x < strip.right(), "{name}: {x}");
            point(x, strip.center().y)
        });
        // Another gesture: one keeps to the axis it began on.
        std::thread::sleep(Duration::from_millis(200));
        self.time(name, |b, n| {
            let turn = if n % 60 < 30 { 1. } else { -1. };
            let event = ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(x * turn), px(y * turn))),
                ..Default::default()
            };
            b.send(event.to_platform_input());
        });
    }

    fn time(&mut self, name: &str, mut change: impl FnMut(&mut Self, usize)) {
        if setting("LIM_BENCH").is_some_and(|only| !name.contains(&only)) {
            return;
        }
        let frames = setting("LIM_FRAMES").map_or(120, |n| n.parse().unwrap());
        let mut took: Vec<Duration> = (0..frames)
            .map(|n| {
                let start = Instant::now();
                // Draws the window by itself, if that made it out of date.
                change(self, n);
                self.cx.run_until_parked();
                start.elapsed()
            })
            .collect();
        took.sort();
        println!(
            "{name:<36} median {:>7.2} ms   p95 {:>7.2} ms",
            took[frames / 2].as_secs_f64() * 1000.,
            took[frames * 95 / 100].as_secs_f64() * 1000.
        );
    }
}

#[test]
#[ignore = "a measurement"]
fn frame_times() {
    let mut b = open(1800., 1000.);
    let node = || NodeId::from("extra-0");
    b.event(Event::ItemAdded {
        node: node(),
        item: message("live".into(), ""),
    });
    let words: Vec<&str> = PROSE.split_inclusive(' ').collect();
    b.time("text streams into one chat", |b, n| {
        b.event(Event::TextAppended {
            node: node(),
            item: "live".into(),
            text: words[n % words.len()].into(),
        })
    });
    b.time("a tool call moves on", |b, n| {
        let call = ToolCall {
            title: "cargo test".into(),
            kind: ToolKind::Execute,
            status: ToolStatus::Running,
            content: vec![ToolContent::Text {
                text: "ok\n".repeat(n * 10),
            }],
        };
        b.event(Event::ItemUpdated {
            node: node(),
            item: item("call".into(), ItemBody::Tool(call)),
        })
    });
    b.time("an agent's usage changes", |b, n| {
        b.event(Event::UsageUpdated {
            node: "extra-9".into(),
            usage: Usage {
                context_used: Some(n as u64),
                context_window: Some(200_000),
                ..Usage::default()
            },
        })
    });
    // Columns: three chats, the plan, then the review.
    b.wheel("a wheel over a chat", "extra-0", 0., 40.);
    b.with(|app, window, cx| {
        app.view.act = Some(0);
        app.run(Vec::new(), window, cx);
    });
    b.time("a held key scrolls a chat", |b, n| {
        b.key(if n % 60 < 30 { "k" } else { "j" })
    });
    b.time("switching columns", |b, n| {
        b.key(if n % 8 < 4 { "l" } else { "h" })
    });
    b.with(|app, window, cx| {
        app.view.focus_tree();
        app.run(Vec::new(), window, cx);
    });
    b.time("moving in the tree", |b, n| {
        b.key(if n % 40 < 20 { "j" } else { "k" })
    });
    b.with(|app, window, cx| {
        app.view.act = Some(0);
        app.run(vec![Effect::FocusInput], window, cx);
    });
    b.time("typing a message", |b, _| {
        b.with(|app, window, cx| {
            let input = app.input(&"extra-0".into(), window, cx);
            input.update(cx, |i, cx| i.insert("w", window, cx));
        })
    });
    b.with(|app, window, cx| window.focus(&app.focus, cx));
    b.wheel("the strip scrolls", "extra-1", 1., 0.);
    b.with(|app, window, cx| {
        app.view.wide = app.view.cols.last().cloned();
        app.view.act = Some(4);
        app.run(Vec::new(), window, cx);
    });
    b.key("2");
    let lines = (0..5000).map(|n| DiffLine {
        kind: LineKind::Add,
        text: format!("    let value_{n} = compute(input, {n});"),
    });
    let hunk = Hunk {
        old_start: 0,
        new_start: 1,
        lines: lines.collect(),
    };
    let file = FileDiff {
        path: "big.rs".into(),
        old_path: None,
        change: FileChange::Added,
        hunks: vec![hunk],
        hash: "big".into(),
    };
    b.event(Event::ChangesChanged {
        node: "a7".into(),
        changes: Changes {
            end: "big".into(),
            files: vec![file],
        },
    });
    for _ in 0..4 {
        b.frame();
    }
    b.wheel("a wheel over a diff of 5000 lines", "a7", 0., -40.);
    b.time("a held key moves in that diff", |b, _| b.key("j"));
    b.time("text streams beside that diff", |b, n| {
        b.event(Event::TextAppended {
            node: node(),
            item: "live".into(),
            text: words[n % words.len()].into(),
        })
    });
    b.time("everything is drawn again", |b, _| {
        b.with(|_, _, cx| cx.notify());
    });
}

/// Panes that are not told of a change go on showing what was. After each step
/// of a session, what is on screen has to be what a full redraw gives.
#[test]
fn kept_panes_show_what_a_full_redraw_would() {
    crate::fixture::STOPPED.set(Some(crate::fixture::now()));
    let mut b = open(800., 500.);
    let check = |b: &mut Bench, step: &str| {
        // Scrolling to what moved can take a frame more.
        b.frame();
        b.frame();
        let kept = b.cx.capture_screenshot(b.window).unwrap();
        b.with(|_, window, _| window.refresh());
        b.cx.run_until_parked();
        let whole = b.cx.capture_screenshot(b.window).unwrap();
        if kept.as_raw() == whole.as_raw() {
            return kept;
        }
        let differ = kept.enumerate_pixels().zip(whole.pixels());
        let differ: Vec<_> = differ
            .filter(|((_, _, a), b)| a != b)
            .map(|((x, y, _), _)| (x, y))
            .collect();
        assert!(
            differ.is_empty(),
            "stale after {step}: {} pixels from {:?} to {:?}",
            differ.len(),
            differ[0],
            differ[differ.len() - 1],
        );
        kept
    };
    let first = check(&mut b, "opening");
    let live = || Event::ItemAdded {
        node: "extra-0".into(),
        item: message("live".into(), "It **began**"),
    };
    let node = || NodeId::from("extra-0");
    let status = |node: &str, status| Event::AgentStatusChanged {
        node: node.into(),
        status,
    };
    let steps: Vec<(&str, Event)> = vec![
        ("a new message", live()),
        (
            "streamed text",
            Event::TextAppended {
                node: node(),
                item: "live".into(),
                text: " and went on.\n\n- one\n- two\n".into(),
            },
        ),
        ("an agent runs", status("extra-0", AgentStatus::Running)),
        (
            "a step",
            Event::AgentStepped {
                node: node(),
                step: "Reading limiter.go".into(),
            },
        ),
        ("another waits", status("extra-9", AgentStatus::Waiting)),
        (
            "usage",
            Event::UsageUpdated {
                node: node(),
                usage: Usage {
                    context_used: Some(90_000),
                    context_window: Some(200_000),
                    cost_usd: Some(1.5),
                    ..Usage::default()
                },
            },
        ),
        (
            "a new name",
            Event::NodeRenamed {
                node: node(),
                title: "Renamed".into(),
            },
        ),
        ("it stops", status("extra-0", AgentStatus::Idle)),
        (
            "a row archived",
            Event::NodeArchived {
                node: "extra-4".into(),
                archived: true,
            },
        ),
        (
            "a message rewritten",
            Event::ItemUpdated {
                node: node(),
                item: message("live".into(), "Something else"),
            },
        ),
    ];
    for (step, event) in steps {
        b.event(event);
        check(&mut b, step);
    }
    // Between columns and rows, in a note, a chat and a diff, over the palette,
    // the dashboard, the leader menu and both themes.
    let keys = "h h j j l l l k k l j j l 2 j j j v j k ] [ o m z z x 1 j enter j = = \
                h h h h h j j k h l space escape d d g shift-g ? escape i escape \
                space t space t space f shift-n n";
    for (n, key) in keys.split_whitespace().enumerate() {
        b.key(key);
        check(&mut b, &format!("key {n}, {key}"));
    }
    b.with(|app, window, cx| app.run(vec![Effect::ToggleTheme], window, cx));
    let dark = check(&mut b, "the other theme");
    assert!(first != dark, "the screenshots show something");
    b.with(|app, window, cx| {
        let input = app.input(&"extra-0".into(), window, cx);
        input.update(cx, |i, cx| i.insert("typed", window, cx));
    });
    check(&mut b, "typing");
    // The pointer shows the tools of what is under it.
    for (x, y) in [
        (100., 200.),
        (100., 350.),
        (400., 20.),
        (500., 300.),
        (700., 60.),
    ] {
        let event = MouseMoveEvent {
            position: point(px(x), px(y)),
            ..Default::default()
        };
        b.send(event.to_platform_input());
        check(&mut b, "the pointer moved");
    }
    for (x, y) in [(300., 250.), (500., 250.), (750., 250.)] {
        let position = point(px(x), px(y));
        for turn in [60., -30.] {
            // Past the gesture before.
            std::thread::sleep(Duration::from_millis(160));
            let event = ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), px(turn))),
                ..Default::default()
            };
            b.send(event.to_platform_input());
            check(&mut b, "the wheel");
        }
        for button in [MouseButton::Left, MouseButton::Right] {
            let (modifiers, click_count) = (Default::default(), 1);
            let down = MouseDownEvent {
                button,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            };
            b.send(down.to_platform_input());
            check(&mut b, "a press");
            let up = MouseUpEvent {
                button,
                position,
                modifiers,
                click_count,
            };
            b.send(up.to_platform_input());
            check(&mut b, "a click");
        }
        b.key("escape");
        check(&mut b, "a menu closed");
    }
    // A terminal: opened, typed into, left and scrolled.
    for key in "escape space c e enter l s enter cmd-escape k k j g shift-g h l".split_whitespace()
    {
        b.key(key);
        check(&mut b, &format!("{key} at a terminal"));
    }
    b.with(|app, _, _| assert_eq!(app.terms.len(), 1));

    // Text streams in as an hour passes: the ages in the tree move on too.
    let hour = crate::fixture::now().0 + 3_600_000;
    crate::fixture::STOPPED.set(Some(Timestamp(hour)));
    let before = b.cx.capture_screenshot(b.window).unwrap();
    b.event(Event::UsageUpdated {
        node: node(),
        usage: Usage::default(),
    });
    let after = check(&mut b, "an hour");
    assert!(before != after, "the ages are shown");
}
