//! The view in a headless window: keys, fields, selection across messages and IME.

use std::time::Duration;

use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, EntityInputHandler as _, ListOffset,
    Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase,
    VisualTestContext, point, px, size,
};

use lim_proto::{AgentStatus, NodeKind};

use super::{App, Source};
use crate::backend::Backend;
use crate::config::Config;
use crate::fixture::LONG_CHAT;
use crate::view_state::{Col, View};

fn open(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::theme::apply(false, &Config::default(), cx);
    });
    let mut view = None;
    let window = cx.open_window(size(px(1440.), px(900.)), |window, cx| {
        let app = cx.new(|cx| {
            App::new(
                Source::Demo,
                Config::default(),
                None,
                std::time::Instant::now(),
                window,
                cx,
            )
        });
        view = Some(app.clone());
        Root::new(app, window, cx)
    });
    let window: AnyWindowHandle = window.into();
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    frame(cx);
    (view.unwrap(), cx)
}

/// With the chat, the plan and the review open, and the tree focused.
fn open_three(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
    let (view, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show("a1".into());
            app.view.show("plan".into());
            app.view.show_view("a7".into(), View::Review);
            app.view.act = None;
            app.run(Vec::new(), window, cx);
        })
    });
    frame(cx);
    frame(cx);
    (view, cx)
}

fn frame(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.render_frame(cx));
    cx.run_until_parked();
}

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    frame(cx);
}

fn item(view: &Entity<App>, ix: usize, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    view.read_with(cx, |app, _| {
        app.lists[&main_col("a1")].list.bounds_for_item(ix)
    })
}

fn main_col(node: &str) -> Col {
    Col {
        node: node.into(),
        view: View::Main,
    }
}

fn status(view: &Entity<App>, node: &str, cx: &mut VisualTestContext) -> AgentStatus {
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        replica
            .node(&node.into())
            .unwrap()
            .agent()
            .unwrap()
            .status
            .clone()
    })
}

fn cols(view: &Entity<App>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |app, _| {
        app.view.cols.iter().map(|c| c.node.to_string()).collect()
    })
}

#[gpui_kit::test]
fn keys_drive_the_window(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    keys(cx, "enter y");
    view.read_with(cx, |app, _| assert_eq!(app.view.act, Some(0)));
    assert_eq!(status(&view, "a1", cx), AgentStatus::Running);
}

#[gpui_kit::test]
fn typing_does_not_navigate_and_ime_text_is_marked(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l l c");
    cx.simulate_input("jk ");
    let input = view.read_with(cx, |app, _| app.comment.clone());
    view.read_with(cx, |app, _| {
        assert!(app.view.writing.is_some() && app.view.pending.is_empty())
    });
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "にほん", None, window, cx);
            assert!(input.marked_text_range(window, cx).is_some());
            input.replace_text_in_range(None, "日本", window, cx);
            assert!(input.marked_text_range(window, cx).is_none());
            assert_eq!(input.value().as_ref(), "jk 日本");
        })
    });
    keys(cx, "escape");
    view.read_with(cx, |app, _| {
        assert_eq!((app.view.writing.clone(), app.view.act), (None, Some(1)))
    });
    keys(cx, "j");
    view.read_with(cx, |app, _| {
        assert_eq!(app.view.state(&app.view.cols[1]).cursor, 1)
    });
}

#[gpui_kit::test]
fn a_task_is_made_and_an_agent_started_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    keys(cx, "space h space c n");
    cx.simulate_input("Ship the thing");
    keys(cx, "enter");
    assert_eq!(cols(&view, cx).len(), 1);
    // Directory, message.
    keys(cx, "space c a");
    cx.simulate_input("/tmp");
    keys(cx, "enter");
    cx.simulate_input("Build it");
    keys(cx, "enter");
    view.read_with(cx, |app, _| {
        assert!(app.view.overlay.is_none());
        let replica = app.backend.replica().unwrap();
        let note = replica
            .walk()
            .find(|(_, n)| n.title == "Ship the thing")
            .unwrap()
            .1;
        assert_eq!(note.kind, NodeKind::Note);
        let agent = replica.node(&replica.children(Some(&note.id))[0]).unwrap();
        assert_eq!(agent.agent().unwrap().cwd, "/tmp");
        assert_eq!(app.view.cols.len(), 2);
    });
}

#[gpui_kit::test]
fn a_message_is_typed_and_answered(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l y i");
    cx.simulate_input("go on");
    keys(cx, "enter");
    view.read_with(cx, |app, _| {
        let items = app.backend.replica().unwrap().items(&"a1".into());
        assert!(items.iter().any(|i| i.body.text() == "go on"));
        assert_eq!(app.view.act, Some(0));
    });
    // Keys navigate again once it is sent.
    keys(cx, "q");
    assert_eq!(cols(&view, cx), ["plan", "a7"]);
}

/// What was copied: as text, and as HTML if that was copied too.
fn copied(cx: &mut VisualTestContext) -> (String, Option<String>) {
    let item = cx.update(|_, cx| cx.read_from_clipboard()).unwrap();
    (item.text().unwrap(), item.metadata().cloned())
}

/// Clicks what has `selector`.
fn click_on(selector: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::none());
    frame(cx);
}

#[gpui_kit::test]
fn a_draft_is_copied_and_changed_on_this_device_only(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    view.update_in(cx, |app, window, cx| {
        app.view.show("a5".into());
        app.run(Vec::new(), window, cx);
    });
    frame(cx);
    frame(cx);
    assert!(cx.debug_bounds("draft").is_some());
    assert!(cx.debug_bounds("draft-open").is_some());
    keys(cx, "Y");
    let (text, html) = copied(cx);
    assert!(
        text.starts_with("We can keep events in **SQLite**:"),
        "{text}"
    );
    let html = html.expect("formatted");
    assert!(
        html.contains("<b>SQLite</b>:</p><p>&nbsp;</p><ul><li>one file"),
        "{html}"
    );

    click_on("draft-edit", cx);
    view.update_in(cx, |app, window, cx| assert!(app.typing(window, cx)));
    keys(cx, "cmd-a");
    cx.simulate_input("Mine.");
    keys(cx, "escape");
    frame(cx);
    view.update_in(cx, |app, window, cx| {
        assert!(!app.typing(window, cx));
        assert!(app.letter.is_none());
        let items = app.backend.replica().unwrap().items(&"a5".into());
        assert!(!items.iter().any(|i| i.body.text().contains("Mine.")));
    });
    assert!(cx.debug_bounds("draft-edited").is_some());
    keys(cx, "Y");
    assert_eq!(copied(cx).0, "Mine.");
    click_on("draft-markdown", cx);
    assert_eq!(copied(cx), ("Mine.".into(), None));
}

#[gpui_kit::test]
fn a_message_is_copied_with_its_formatting(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    view.update_in(cx, |app, window, cx| {
        app.view.show("a5".into());
        app.run(Vec::new(), window, cx);
    });
    frame(cx);
    frame(cx);
    let menu = |cx: &mut VisualTestContext, entry: &'static str| {
        let at = view.read_with(cx, |app, _| {
            let list = &app.lists.values().next().unwrap().list;
            let bounds = list.bounds_for_item(1).unwrap();
            point(bounds.left() + px(40.), bounds.top() + px(6.))
        });
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        frame(cx);
        click_on(entry, cx);
    };
    menu(cx, "menu-copy");
    let (text, html) = copied(cx);
    assert!(
        text.starts_with("SQLite in WAL mode") && html.is_none(),
        "{text}"
    );
    menu(cx, "menu-copy-formatted");
    let (again, html) = copied(cx);
    assert_eq!(again, text);
    assert!(html.unwrap().contains("<p>SQLite in WAL mode"));
}

/// What is in the message box of `node`.
fn draft(view: &Entity<App>, node: &str, cx: &VisualTestContext) -> String {
    view.read_with(cx, |app, cx| {
        app.inputs[&lim_proto::NodeId::from(node)]
            .read(cx)
            .value()
            .to_string()
    })
}

#[gpui_kit::test]
fn slash_commands_are_filled_in_and_sent(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l y i");
    cx.simulate_input("/");
    frame(cx);
    assert!(cx.debug_bounds("slash-list").is_some());
    cx.simulate_input("rev");
    // review, reviewable, security-review.
    keys(cx, "down down down down tab");
    assert_eq!(draft(&view, "a1", cx), "/review ");
    frame(cx);
    assert!(cx.debug_bounds("slash-list").is_none());
    assert!(cx.debug_bounds("slash-hint").is_some());
    cx.simulate_input("12");
    frame(cx);
    assert!(cx.debug_bounds("slash-hint").is_none());
    keys(cx, "enter");
    let said = |view: &Entity<App>, cx: &VisualTestContext, text: &str| {
        view.read_with(cx, |app, _| {
            let items = app.backend.replica().unwrap().items(&"a1".into());
            items.iter().any(|i| i.body.text() == text)
        })
    };
    assert!(said(&view, cx, "/review 12"));

    // Enter fills in part of a name, and sends a whole one.
    keys(cx, "i");
    cx.simulate_input("/com");
    keys(cx, "enter");
    assert_eq!(draft(&view, "a1", cx), "/commit ");
    keys(cx, "backspace enter");
    assert!(said(&view, cx, "/commit"));
    assert_eq!(draft(&view, "a1", cx), "");

    // Escape closes the list first, then leaves the box.
    keys(cx, "i");
    cx.simulate_input("/com");
    keys(cx, "escape");
    frame(cx);
    assert!(cx.debug_bounds("slash-list").is_none());
    view.update_in(cx, |app, window, cx| assert!(app.typing(window, cx)));
    cx.simulate_input("m");
    frame(cx);
    assert!(cx.debug_bounds("slash-list").is_some(), "typing opens it");
    keys(cx, "escape escape");
    view.update_in(cx, |app, window, cx| assert!(!app.typing(window, cx)));
}

#[gpui_kit::test]
fn slash_commands_wait_for_the_input_method(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l y i");
    cx.simulate_input("/com");
    view.update_in(cx, |app, window, cx| {
        let input = app.inputs[&lim_proto::NodeId::from("a1")].clone();
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "に", None, window, cx)
        });
        let tab = gpui_kit::Keystroke::parse("tab").unwrap();
        assert!(!app.intercept(&tab, window, cx));
    });
}

#[gpui_kit::test]
fn a_new_agent_can_begin_with_a_slash_command(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    keys(cx, "space c a");
    cx.simulate_input("/tmp");
    keys(cx, "enter");
    // OpenCode has no reviewable.
    keys(cx, "secondary-1");
    keys(cx, "down enter");
    cx.simulate_input("/rev");
    frame(cx);
    assert!(cx.debug_bounds("slash-list").is_some());
    keys(cx, "enter");
    view.read_with(cx, |app, _| {
        assert_eq!(app.view.overlay.as_ref().unwrap().query, "/review ");
    });
    keys(cx, "enter");
    view.read_with(cx, |app, _| {
        assert!(app.view.overlay.is_none());
        let replica = app.backend.replica().unwrap();
        let sent = replica.walk().any(|(_, n)| {
            replica
                .items(&n.id)
                .iter()
                .any(|i| i.body.text().trim() == "/review")
        });
        assert!(
            sent,
            "{:?}",
            replica
                .items(&"a1".into())
                .iter()
                .rev()
                .take(2)
                .collect::<Vec<_>>()
        );
    });
}

#[gpui_kit::test]
fn the_editor_saves_on_escape(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l l e");
    cx.simulate_input("hello ");
    keys(cx, "escape");
    view.read_with(cx, |app, _| {
        let note = app.backend.replica().unwrap().note(&"plan".into()).unwrap();
        assert!(note.markdown.contains("hello"), "{}", note.markdown);
        assert_eq!(note.revision, 2);
        assert!(app.view.editing.is_none());
    });
}

#[gpui_kit::test]
fn long_chat_opens_at_the_end(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    assert!(item(&view, LONG_CHAT - 1, cx).is_some());
    assert!(item(&view, 0, cx).is_none(), "the list is virtualized");
}

/// Drags from the start of message `from` to the end of message `to`.
fn drag(view: &Entity<App>, from: usize, to: usize, cx: &mut VisualTestContext) {
    let a = item(view, from, cx).expect("first message is laid out");
    let b = item(view, to, cx).expect("last message is laid out");
    let start = point(a.left() + px(26.), a.top() + px(4.));
    let end = point(b.right() - px(30.), b.bottom() - px(12.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    frame(cx);
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    frame(cx);
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    frame(cx);
}

fn selected(view: &Entity<App>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |app, _| app.selected_text().unwrap_or_default())
}

#[gpui_kit::test]
fn selection_spans_messages_survives_scrolling_and_copies(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    drag(&view, LONG_CHAT - 3, LONG_CHAT - 1, cx);
    let text = selected(&view, cx);
    assert!(text.contains("token bucket"), "{text}");
    assert!(text.contains("invite_buckets"), "{text}");
    keys(cx, "cmd-c");
    let clipboard = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(clipboard, Some(text.clone()));
    view.update(cx, |app, cx| {
        app.lists[&main_col("a1")].list.scroll_to(ListOffset {
            item_ix: LONG_CHAT - 100,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    frame(cx);
    assert_eq!(selected(&view, cx), text);
    // Shift-click far above extends over everything in between.
    let target = item(&view, LONG_CHAT - 99, cx).expect("laid out");
    cx.simulate_click(
        point(target.left() + px(26.), target.top() + px(4.)),
        Modifiers::shift(),
    );
    frame(cx);
    let long = selected(&view, cx);
    assert!(
        long.contains("#4901") && long.contains("#4990"),
        "{}",
        long.len()
    );
    // And the keys still work with the clicked row gone.
    keys(cx, "l =");
    view.read_with(cx, |app, _| assert!(app.view.wide.is_some()));
}

/// Sends one trackpad step over the note and returns (strip x, note y).
fn swipe(
    view: &Entity<App>,
    (x, y): (f32, f32),
    touch_phase: TouchPhase,
    cx: &mut VisualTestContext,
) -> (Pixels, Pixels) {
    let plan = Col {
        node: "plan".into(),
        view: View::Main,
    };
    let position = view.read_with(cx, |app, _| app.scrolls[&plan].bounds().center());
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(x), px(y))),
        touch_phase,
        ..Default::default()
    });
    frame(cx);
    view.read_with(cx, |app, _| {
        (app.strip.offset().x, app.scrolls[&plan].offset().y)
    })
}

#[gpui_kit::test]
fn a_swipe_moves_only_the_strip_or_only_the_column(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    // Short, so that the note can scroll; three columns overflow the strip.
    cx.simulate_resize(size(px(1300.), px(300.)));
    frame(cx);
    let start = view.read_with(cx, |app, _| app.strip.offset().x);
    let (x, y) = swipe(&view, (-3., -20.), TouchPhase::Started, cx);
    assert_eq!(x, start, "a vertical swipe leaves the strip");
    assert!(y < px(0.));
    let (x, y2) = swipe(&view, (-40., -5.), TouchPhase::Moved, cx);
    assert_eq!((x, y2), (start, y - px(5.)), "drift stays locked");
    swipe(&view, (0., 0.), TouchPhase::Ended, cx);
    let (x, y3) = swipe(&view, (-20., -3.), TouchPhase::Started, cx);
    assert_eq!(
        (x, y3),
        (start - px(20.), y2),
        "the next swipe goes sideways"
    );
}

/// Turns a mouse wheel one notch at `at` and returns (strip x, note y).
fn wheel(
    view: &Entity<App>,
    at: Point<Pixels>,
    y: f32,
    shift: bool,
    cx: &mut VisualTestContext,
) -> (Pixels, Pixels) {
    let plan = Col {
        node: "plan".into(),
        view: View::Main,
    };
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Lines(point(0., y)),
        modifiers: Modifiers {
            shift,
            ..Default::default()
        },
        ..Default::default()
    });
    frame(cx);
    view.read_with(cx, |app, _| {
        (app.strip.offset().x, app.scrolls[&plan].offset().y)
    })
}

#[gpui_kit::test]
fn a_wheel_steps_the_strip_from_a_header_or_with_shift(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    cx.simulate_resize(size(px(1300.), px(300.)));
    view.update(cx, |app, cx| {
        app.strip.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    frame(cx);
    let plan = Col {
        node: "plan".into(),
        view: View::Main,
    };
    let (body, width) = view.read_with(cx, |app, _| {
        (app.scrolls[&plan].bounds(), app.column_width.unwrap())
    });
    let head = point(body.center().x, body.top() - px(17.));
    let (x, y) = wheel(&view, body.center(), -1., false, cx);
    assert_eq!(x, px(0.), "a plain wheel over text scrolls the column");
    assert!(y < px(0.));
    let (x, y2) = wheel(&view, head, -0.1, false, cx);
    assert_eq!((x, y2), (px(-width), y), "over a header it moves the strip");
    let (x, _) = wheel(&view, head, 0.1, false, cx);
    assert_eq!(x, px(0.));
    let (x, y3) = wheel(&view, body.center(), -0.1, true, cx);
    assert_eq!((x, y3), (px(-width), y), "and so does Shift anywhere");
}

#[gpui_kit::test]
fn a_new_column_is_scrolled_into_view(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "space a");
    cx.simulate_input("burst");
    keys(cx, "enter");
    frame(cx);
    assert_eq!(cols(&view, cx), ["a1", "plan", "a7", "a2"]);
    view.read_with(cx, |app, _| {
        let column = app.strip.bounds_for_item(3).unwrap();
        let right = column.right() + app.strip.offset().x;
        assert!(right <= app.strip.bounds().right() + px(1.), "{right:?}");
    });
}

#[gpui_kit::test]
fn dragging_a_header_reorders_the_columns(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    view.update(cx, |app, cx| {
        app.strip.scroll_to_item(0);
        cx.notify();
    });
    frame(cx);
    let (first, second) = view.read_with(cx, |app, _| {
        let item = |i| app.strip.bounds_for_item(i).unwrap();
        (item(0), item(1))
    });
    let head = point(first.left() + px(60.), first.top() + px(19.));
    let target = second.center();
    cx.simulate_mouse_down(head, MouseButton::Left, Modifiers::none());
    frame(cx);
    for to in [point(head.x + px(20.), head.y), target] {
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        frame(cx);
    }
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    frame(cx);
    assert_eq!(cols(&view, cx), ["plan", "a1", "a7"]);
    view.read_with(cx, |app, _| assert_eq!(app.view.act, Some(1)));
}

#[gpui_kit::test]
fn every_view_renders(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    for k in [
        // The review tabs with code open, a comment, and send back.
        "l l l enter",
        "2 . j c",
        "escape 3 . .",
        "x",
        "escape",
        // Chats, tool details, a question, the meters and the other theme.
        "h h o",
        "escape n n d",
        "space t",
        "space f",
        // The leader menu, palette, help, lists and questions.
        "space",
        "escape space space",
        "escape ?",
        "escape space a",
        "escape space s",
        "escape space m",
        "escape D",
        "escape space c s",
        "escape space q",
        "escape space d",
        "escape space l",
    ] {
        keys(cx, k);
    }
    // A widget and a file in columns.
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show("load".into());
            app.view.show("lim".into());
            app.run(Vec::new(), window, cx);
        })
    });
    frame(cx);
    view.read_with(cx, |app, _| assert_eq!(app.view.cols.len(), 6));
}

/// Keys go straight from one step to the next, as a fast typist sends them.
#[gpui_kit::test]
fn no_key_is_lost_between_starting_an_agent_and_typing_to_it(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    cx.simulate_keystrokes("space c a enter");
    cx.simulate_input("write");
    frame(cx);
    view.read_with(cx, |app, cx| {
        let prompt = app.area.read(cx).value();
        assert_eq!(prompt.as_ref(), "write");
    });
    // Sent empty: the new chat takes what is typed next.
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.area.update(cx, |i, cx| i.set_value("", window, cx))
        })
    });
    keys(cx, "enter");
    cx.simulate_input("write");
    frame(cx);
    view.read_with(cx, |app, cx| {
        let id = app.view.active().unwrap().node.clone();
        assert_eq!(app.inputs[&id].read(cx).value().as_ref(), "write");
    });
}

#[gpui_kit::test]
fn an_overflowing_strip_has_equal_columns(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    view.read_with(cx, |app, _| {
        let width = app.column_width.unwrap();
        assert_eq!(width, (1440. - 272.) / 2.);
    });
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_move(at, None, Modifiers::default());
    frame(cx);
    cx.simulate_click(at, Modifiers::default());
    frame(cx);
}

#[gpui_kit::test]
fn a_column_closes_and_maximizes_by_mouse(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l");
    click(cx, "more-0");
    click(cx, "menu-wide");
    view.read_with(cx, |app, _| {
        assert_eq!(app.view.wide.as_ref(), Some(&app.view.cols[0]));
        assert!(app.menu.is_none());
    });
    click(cx, "more-0");
    click(cx, "more-0");
    view.read_with(cx, |app, _| assert!(app.menu.is_none()));
    click(cx, "more-0");
    keys(cx, "escape");
    view.read_with(cx, |app, _| {
        assert!(app.menu.is_none());
        assert_eq!(app.view.act, Some(0));
    });
    click(cx, "close-0");
    assert_eq!(cols(&view, cx), ["plan", "a7"]);
}

#[gpui_kit::test]
fn a_maximized_column_stays_on_screen(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l l l");
    view.read_with(cx, |app, _| assert_eq!(app.view.act, Some(2)));
    click(cx, "more-2");
    click(cx, "menu-wide");
    frame(cx);
    let right = cx.debug_bounds("close-2").unwrap().right();
    assert!(
        right <= px(1440.),
        "close button is off screen at {right:?}"
    );
}

#[gpui_kit::test]
fn a_finished_turn_leads_to_its_review(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show("a7".into());
            app.run(Vec::new(), window, cx);
        })
    });
    frame(cx);
    click(cx, "review-turn-2");
    view.read_with(cx, |app, _| {
        assert_eq!(app.view.cols.last().unwrap().view, View::Review)
    });
}

#[gpui_kit::test]
fn the_header_finds_things_and_goes_to_what_waits(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    click(cx, "needs-you");
    assert_eq!(cols(&view, cx), ["a1"]);
    click(cx, "find");
    view.read_with(cx, |app, _| assert!(app.view.overlay.is_some()));
}

/// A step comes many times a minute, so it redraws only what shows it.
#[gpui_kit::test]
fn a_step_shows_in_the_tree_and_under_the_chat(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show("a2".into());
            app.run(Vec::new(), window, cx);
            let Backend::Demo(demo) = &mut app.backend else {
                unreachable!()
            };
            demo.apply(&lim_proto::Envelope::new(
                None,
                lim_proto::Timestamp(0),
                lim_proto::Event::AgentStepped {
                    node: "a2".into(),
                    step: "Reading burst_test.go".into(),
                },
            ));
            app.poll(window, cx);
        })
    });
    frame(cx);
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        let step = &replica.node(&"a2".into()).unwrap().agent().unwrap().step;
        assert_eq!(step.as_deref(), Some("Reading burst_test.go"));
    });
}

fn right_click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_move(at, None, Modifiers::default());
    frame(cx);
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    frame(cx);
}

#[gpui_kit::test]
fn clicking_a_column_marks_its_node_in_the_tree(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l");
    for (column, node) in [("column-1", "plan"), ("column-0", "a1")] {
        click(cx, column);
        view.read_with(cx, |app, _| {
            let items = app.view.items(app.backend.replica().unwrap());
            assert_eq!(items[app.view.cur], node.into());
        });
    }
}

#[gpui_kit::test]
fn the_tree_is_resized_by_its_edge(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    let drag = |cx: &mut VisualTestContext, x: f32| {
        let from = cx.debug_bounds("tree-edge").unwrap().center();
        let to = point(px(x), from.y);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        frame(cx);
        // The first move starts the drag, the next ones are followed.
        for _ in 0..2 {
            cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
            frame(cx);
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        frame(cx);
    };
    let width = |cx: &mut VisualTestContext| view.read_with(cx, |app, _| app.view.tree_width);
    drag(cx, 400.);
    assert_eq!(width(cx), Some(400));
    drag(cx, 20.);
    assert_eq!(width(cx), Some(180));
    drag(cx, 1400.);
    assert_eq!(width(cx), Some(1080));
}

#[gpui_kit::test]
fn a_row_is_managed_from_its_menu_without_opening_it(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l");
    let before = view.read_with(cx, |app, _| (app.view.act, app.view.cur));
    right_click(cx, "row-1");
    click(cx, "menu-rename");
    view.read_with(cx, |app, _| {
        assert!(app.menu.is_none());
        assert!(matches!(
            app.view.overlay.as_ref().map(|o| &o.kind),
            Some(crate::overlay::Kind::Rename(_))
        ));
        assert_eq!((app.view.act, app.view.cur), before);
    });
    keys(cx, "escape");
    right_click(cx, "row-1");
    keys(cx, "escape");
    view.read_with(cx, |app, _| assert!(app.menu.is_none()));
    assert_eq!(cols(&view, cx).len(), 3, "a right click opens nothing");
}

#[gpui_kit::test]
fn the_more_button_of_a_row_toggles_its_menu(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    for expected in [true, false, true] {
        let at = cx.debug_bounds("row-0").unwrap().center();
        cx.simulate_mouse_move(at, None, Modifiers::default());
        frame(cx);
        click(cx, "row-more-0");
        view.read_with(cx, |app, _| assert_eq!(app.menu.is_some(), expected));
    }
    assert!(cols(&view, cx).is_empty(), "the row did not open");
}

fn plan(view: &Entity<App>, cx: &mut VisualTestContext) -> lim_proto::NoteDoc {
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        replica.note(&"plan".into()).unwrap().clone()
    })
}

/// An agent rewrites the plan.
fn agent_edits(view: &Entity<App>, change: (&str, &str), cx: &mut VisualTestContext) {
    let note = plan(view, cx);
    assert!(note.markdown.contains(change.0));
    let event = lim_proto::Event::NoteRevised {
        node: "plan".into(),
        note: lim_proto::NoteDoc {
            revision: note.revision + 1,
            markdown: note.markdown.replace(change.0, change.1),
        },
        by: lim_proto::Actor::Agent { node: "a1".into() },
    };
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            let Backend::Demo(demo) = &mut app.backend else {
                unreachable!()
            };
            demo.apply(&lim_proto::Envelope::new(
                None,
                lim_proto::Timestamp(0),
                event,
            ));
            app.poll(window, cx);
        })
    });
    frame(cx);
}

fn later(cx: &mut VisualTestContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    frame(cx);
}

/// Everything stays where it was when a unit turns into a field and back.
#[gpui_kit::test]
fn writing_in_a_unit_does_not_move_the_page(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    let names = [
        "para-0", "para-1", "para-2", "para-3", "para-4", "para-5", "para-6", "para-7", "para-8",
    ];
    let places = |cx: &mut VisualTestContext| names.map(|n| cx.debug_bounds(n).unwrap());
    let before = places(cx);
    for name in names {
        click(cx, name);
        frame(cx);
        assert!(cx.debug_bounds("unit-field").is_some(), "{name}");
        assert_eq!(places(cx), before, "{name}");
    }
    keys(cx, "escape");
    assert_eq!(places(cx), before);
    assert!(cx.debug_bounds("unit-field").is_none());
    assert_eq!(plan(&view, cx).revision, 1);
}

#[gpui_kit::test]
fn the_caret_goes_where_the_unit_was_clicked(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    let at = cx.debug_bounds("para-1").unwrap();
    // Left of the second line.
    let at = point(at.left() + px(9.), at.bottom() - px(8.));
    cx.simulate_click(at, Modifiers::default());
    frame(cx);
    let caret = view.read_with(cx, |app, cx| app.editor.read(cx).selected_range().start);
    assert!(caret > 20, "{caret}");
    // Down to the same place in the next unit, then up again.
    keys(cx, "down");
    view.read_with(cx, |app, cx| {
        assert!(app.editor.read(cx).value().starts_with("Each workspace"));
        assert_eq!(app.editor.read(cx).selected_range(), 0..0);
    });
    keys(cx, "up");
    let back = view.read_with(cx, |app, cx| app.editor.read(cx).selected_range().start);
    assert_eq!(back, caret);
}

#[gpui_kit::test]
fn a_word_can_be_composed_while_an_agent_edits(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    click(cx, "para-1");
    keys(cx, "end");
    let editor = view.read_with(cx, |app, _| app.editor.clone());
    let compose = |text: &str, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            editor.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, text, None, window, cx)
            })
        });
        frame(cx);
    };
    compose("に", cx);
    agent_edits(&view, ("## Steps", "New line.\n\n## Steps"), cx);
    agent_edits(&view, ("# Invite", "Above.\n\n# Invite"), cx);
    compose("にほん", cx);
    cx.update(|window, cx| {
        editor.update(cx, |i, cx| {
            assert!(i.marked_text_range(window, cx).is_some());
            i.replace_text_in_range(None, "日本", window, cx)
        })
    });
    frame(cx);
    later(cx, 1100);
    let note = plan(&view, cx);
    assert!(note.markdown.contains("日本"), "{}", note.markdown);
    assert!(note.markdown.contains("New line."));
    assert!(note.markdown.starts_with("Above."));
    assert_eq!(note.revision, 4);
    view.read_with(cx, |app, cx| {
        assert!(app.editor.read(cx).value().contains("日本"))
    });
}

#[gpui_kit::test]
fn a_list_is_written_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    keys(cx, "l l G k i");
    view.update_in(cx, |app, window, cx| {
        app.write(&"plan".into(), 8, None, window, cx)
    });
    frame(cx);
    keys(cx, "enter");
    cx.simulate_input("ship it");
    keys(cx, "enter tab");
    cx.simulate_input("tell people");
    keys(cx, "enter enter enter");
    cx.simulate_input("Done.");
    keys(cx, "escape");
    let end = "- [ ] test bursts and the refill\n- [ ] ship it\n  - [ ] tell people\n\nDone.";
    let note = plan(&view, cx);
    assert!(note.markdown.ends_with(end), "{}", note.markdown);
    // One undo stack for the note, also when nothing is being written in.
    for _ in 0..20 {
        keys(cx, "cmd-z");
    }
    later(cx, 1100);
    let start = plan(&view, cx).markdown;
    assert!(start.ends_with("refill"), "{start}");
}

/// Saved a second after the last key, and every few seconds while typing.
#[gpui_kit::test]
fn a_note_saves_itself(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    click(cx, "para-1");
    cx.simulate_input("a");
    later(cx, 900);
    assert_eq!(plan(&view, cx).revision, 1);
    later(cx, 200);
    assert_eq!(plan(&view, cx).revision, 2);
    for _ in 0..20 {
        cx.simulate_input("b");
        later(cx, 500);
    }
    let saves = plan(&view, cx).revision;
    assert!((3..=4).contains(&saves), "{saves}");
}

#[gpui_kit::test]
fn the_same_line_changed_by_both_is_offered(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    click(cx, "para-1");
    cx.simulate_input("Mine. ");
    agent_edits(&view, ("Limit how", "Bound how"), cx);
    view.read_with(cx, |app, cx| {
        assert!(app.editor.read(cx).value().contains("Mine."))
    });
    click(cx, "use-theirs-0");
    later(cx, 1100);
    let note = plan(&view, cx);
    assert!(note.markdown.contains("Bound how") && !note.markdown.contains("Mine."));
    assert!(cx.debug_bounds("use-theirs-0").is_none());
}

#[gpui_kit::test]
fn a_checkbox_is_ticked_with_the_mouse(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    let row = cx.debug_bounds("para-7").unwrap();
    cx.simulate_click(row.origin + point(px(16.), px(11.)), Modifiers::default());
    view.read_with(cx, |app, _| {
        let note = app.backend.replica().unwrap().note(&"plan".into()).unwrap();
        assert!(note.markdown.contains("- [x] check"), "{}", note.markdown);
        assert_eq!(note.revision, 2);
    });
}

#[gpui_kit::test]
fn the_recipient_is_picked_with_tab_or_the_pointer(cx: &mut TestAppContext) {
    use crate::view_state::comments::Recipient;
    let (view, cx) = open_three(cx);
    let to = |cx: &mut VisualTestContext| {
        view.update(cx, |app, _| {
            app.view.picker().map(|p| (p.to.clone(), p.open))
        })
    };
    keys(cx, "l l c");
    let first = to(cx).unwrap();
    keys(cx, "tab");
    let next = to(cx).unwrap();
    assert!(next.0 != first.0 && next.1, "{next:?}");
    keys(cx, "escape");
    assert_eq!(to(cx), Some((next.0, false)));
    click(cx, "to");
    click(cx, "to-nobody");
    assert_eq!(to(cx), Some((Recipient::Nobody, false)));
}

#[gpui_kit::test]
fn a_thread_card_is_replied_to_resolved_and_reopened(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    click(cx, "answer-0");
    view.read_with(cx, |app, _| {
        assert!(matches!(
            app.view.writing,
            Some(crate::view_state::Writing::Reply { .. })
        ));
    });
    cx.simulate_input("and then?");
    keys(cx, "enter");
    let replies = |cx: &mut VisualTestContext| {
        view.read_with(cx, |app, _| {
            let content = app.backend.replica().unwrap().content(&"plan".into());
            content.unwrap().comments()[0].replies.len()
        })
    };
    assert_eq!(replies(cx), 2);
    click(cx, "resolve-0");
    assert!(cx.debug_bounds("thread-0").is_none());
    click(cx, "resolved");
    click(cx, "reopen-0");
    assert!(cx.debug_bounds("thread-0").is_some());
    assert!(cx.debug_bounds("resolved").is_none());
}

#[gpui_kit::test]
fn headers_and_paragraphs_have_menus(cx: &mut TestAppContext) {
    let (view, cx) = open_three(cx);
    right_click(cx, "para-1");
    click(cx, "menu-comment");
    view.read_with(cx, |app, _| {
        assert_eq!(app.view.act, Some(1));
        assert!(matches!(
            app.view.writing,
            Some(crate::view_state::Writing::Block { .. })
        ));
    });
    keys(cx, "escape");
    right_click(cx, "para-1");
    click(cx, "menu-copy");
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert!(copied.is_some_and(|t| !t.is_empty()));
    right_click(cx, "more-1");
    click(cx, "menu-close");
    assert_eq!(cols(&view, cx), ["a1", "a7"]);
}

/// Gives the fixture's reviewed agent one added file of `count` lines.
fn big_changes(view: &Entity<App>, count: usize, cx: &mut VisualTestContext) {
    let lines = (0..count)
        .map(|n| lim_proto::DiffLine {
            kind: lim_proto::LineKind::Add,
            text: format!("line {n}"),
        })
        .collect();
    let changes = lim_proto::Changes {
        end: "big".into(),
        files: vec![lim_proto::FileDiff {
            path: "big.rs".into(),
            old_path: None,
            change: lim_proto::FileChange::Added,
            hunks: vec![lim_proto::Hunk {
                old_start: 0,
                new_start: 1,
                lines,
            }],
            hash: "big".into(),
        }],
    };
    view.update(cx, |app, cx| {
        let crate::backend::Backend::Demo(demo) = &mut app.backend else {
            panic!("the demo backend");
        };
        demo.apply_event(lim_proto::Event::ChangesChanged {
            node: "a7".into(),
            changes,
        });
        cx.notify();
    });
}

/// The fixture's review on its changes tab, alone in a wide window.
fn open_changes(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
    let (view, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show_view("a7".into(), View::Review);
            app.run(Vec::new(), window, cx);
        })
    });
    frame(cx);
    keys(cx, "2");
    frame(cx);
    (view, cx)
}

#[gpui_kit::test]
fn the_diff_scrolls_to_the_cursor_through_thousands_of_lines(cx: &mut TestAppContext) {
    let (view, cx) = open_changes(cx);
    big_changes(&view, 5_000, cx);
    frame(cx);
    keys(cx, "g");
    frame(cx);
    assert!(cx.debug_bounds("line-0").is_some());
    assert!(
        cx.debug_bounds("line-4999").is_none(),
        "only what shows is drawn"
    );
    keys(cx, "shift-g");
    frame(cx);
    assert!(cx.debug_bounds("line-4999").is_some());
}

#[gpui_kit::test]
fn command_enter_asks_the_agent_at_once(cx: &mut TestAppContext) {
    let (view, cx) = open_changes(cx);
    keys(cx, "j c");
    cx.simulate_input("why this?");
    keys(cx, "cmd-enter");
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        let comments = replica.content(&"a7".into()).unwrap().comments();
        assert_eq!(comments.len(), 1);
        assert!(comments[0].sent, "not held for the verdict");
        assert!(app.view.writing.is_none());
    });
    keys(cx, "c");
    cx.simulate_input("and this");
    keys(cx, "enter");
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        let comments = replica.content(&"a7".into()).unwrap().comments();
        assert!(!comments[1].sent);
    });
}

/// What was typed into terminals, in order.
fn typed(view: &Entity<App>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |app, _| match &app.backend {
        Backend::Demo(demo) => demo.typed.iter().map(|(_, data)| data.as_str()).collect(),
        _ => unreachable!("the tests run on the demo"),
    })
}

fn open_terminal(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
    let (view, cx) = open(cx);
    keys(cx, "space h space c e enter");
    frame(cx);
    (view, cx)
}

/// The command of the terminal in the only column.
fn command(view: &Entity<App>, cx: &mut VisualTestContext) -> Option<String> {
    view.read_with(cx, |app, _| {
        let node = app.backend.replica().unwrap().node(&app.view.cols[0].node);
        match &node.unwrap().kind {
            NodeKind::Terminal(info) => info.command.clone(),
            _ => unreachable!("a terminal was opened"),
        }
    })
}

#[gpui_kit::test]
fn the_offered_shell_starts_as_it_is(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal(cx);
    assert_eq!(command(&view, cx), None);
}

#[gpui_kit::test]
fn typing_replaces_the_offered_shell(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    keys(cx, "space h space c e");
    cx.simulate_input("htop");
    keys(cx, "enter");
    assert_eq!(command(&view, cx).as_deref(), Some("htop"));
}

#[gpui_kit::test]
fn a_new_terminal_takes_every_key_until_left(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal(cx);
    assert_eq!(cols(&view, cx).len(), 1);
    cx.simulate_input("ls q");
    keys(cx, "enter escape ctrl-c up tab");
    assert_eq!(typed(&view, cx), "ls q\r\x1b\x03\x1b[A\t");
    assert_eq!(cols(&view, cx).len(), 1, "q was typed, not run");

    // Out of typing, the column's keys work again.
    keys(cx, "cmd-escape q");
    assert!(cols(&view, cx).is_empty());
    assert_eq!(typed(&view, cx), "ls q\r\x1b\x03\x1b[A\t");
}

#[gpui_kit::test]
fn a_terminal_scrolls_back_and_returns_when_typed_into(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal(cx);
    keys(cx, "cmd-escape k");
    frame(cx);
    let back = |view: &Entity<App>, cx: &mut VisualTestContext| {
        view.read_with(cx, |app, _| {
            let node = app.view.cols[0].node.clone();
            let content = app.backend.replica().unwrap().content(&node).unwrap();
            content.scrollback().is_some()
        })
    };
    assert!(back(&view, cx), "the lines above were asked for");
    keys(cx, "i");
    cx.simulate_input("x");
    frame(cx);
    assert!(!back(&view, cx), "typing goes to the newest line");
    assert_eq!(typed(&view, cx), "x");
}

#[gpui_kit::test]
fn a_selection_in_a_terminal_is_copied(cx: &mut TestAppContext) {
    let (_, cx) = open_terminal(cx);
    let grid = cx.debug_bounds("terminal-0").expect("the grid is drawn");
    // Inside the padding, along the first row.
    let start = grid.origin + point(px(13.), px(12.));
    let end = point(grid.origin.x + grid.size.width - px(20.), start.y);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
    frame(cx);
    keys(cx, "cmd-c");
    let copied = cx.read_from_clipboard().and_then(|i| i.text());
    assert_eq!(copied.as_deref(), Some("~/dev/src/lim $ make test"));
}

fn job_states(view: &Entity<App>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        replica
            .jobs(&"a2".into())
            .iter()
            .map(|j| format!("{} {:?}", j.id, j.state))
            .collect()
    })
}

/// The agent with subagents, alone and focused.
fn open_jobs(cx: &mut TestAppContext) -> (Entity<App>, &mut VisualTestContext) {
    let (view, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show("a2".into());
            app.run(Vec::new(), window, cx);
        })
    });
    frame(cx);
    frame(cx);
    (view, cx)
}

#[gpui_kit::test]
fn the_chip_lists_jobs_and_one_opens_in_its_own_column(cx: &mut TestAppContext) {
    let (view, cx) = open_jobs(cx);
    click(cx, "jobs-chip-0");
    assert!(view.read_with(cx, |app, _| app.view.jobs_menu.is_some()));
    // The chip closes what it opened.
    click(cx, "jobs-chip-0");
    assert!(view.read_with(cx, |app, _| app.view.jobs_menu.is_none()));

    click(cx, "jobs-chip-0");
    // The first row is the running subagent.
    click(cx, "job-row-0");
    assert_eq!(cols(&view, cx), ["a2", "a2"]);
    view.read_with(cx, |app, _| {
        assert!(app.view.jobs_menu.is_none());
        let replica = app.backend.replica().unwrap();
        // Its transcript is not the agent's.
        assert_eq!(replica.job_items(&"a2".into(), &"load".into()).len(), 4);
        assert!(replica.items(&"a2".into()).iter().all(|i| i.job.is_none()));
    });
}

#[gpui_kit::test]
fn keys_walk_the_jobs_and_stop_one_with_those_under_it(cx: &mut TestAppContext) {
    let (view, cx) = open_jobs(cx);
    keys(cx, "space b x");
    assert_eq!(
        job_states(&view, cx),
        ["load Stopped", "cmd Stopped", "docs Stopped", "lint Done"]
    );
    // Both are finished now, so the top level is one fold.
    keys(cx, "l j enter");
    assert_eq!(cols(&view, cx), ["a2", "a2"]);
    keys(cx, "q");
    assert_eq!(cols(&view, cx), ["a2"]);
}

#[gpui_kit::test]
fn the_popup_shows_when_asked_for_from_elsewhere(cx: &mut TestAppContext) {
    let (view, cx) = open_jobs(cx);
    // From a job's column, and with the tree focused.
    keys(cx, "space b enter space b");
    assert!(cx.debug_bounds("job-row-0").is_some());
    keys(cx, "escape");
    cx.update(|_, cx| view.update(cx, |app, _| app.view.act = None));
    frame(cx);
    keys(cx, "space b");
    assert!(cx.debug_bounds("job-row-0").is_some());
}

#[gpui_kit::test]
fn a_command_opens_on_its_output_and_can_be_stopped_there(cx: &mut TestAppContext) {
    let (view, cx) = open_jobs(cx);
    keys(cx, "space b j enter");
    assert_eq!(cols(&view, cx), ["a2", "a2"]);
    assert!(cx.debug_bounds("stop-job-1").is_some());
    keys(cx, "x");
    assert_eq!(job_states(&view, cx)[1], "cmd Stopped");
    assert!(cx.debug_bounds("stop-job-1").is_none());
}

#[gpui_kit::test]
fn slash_searches_the_tree_and_escape_leaves_the_cursor_there(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let found = |cx: &mut VisualTestContext| {
        view.read_with(cx, |app, _| {
            app.view.focused_id(app.backend.replica().unwrap())
        })
    };
    cx.simulate_keystrokes("/");
    frame(cx);
    cx.simulate_input("research");
    frame(cx);
    assert_eq!(found(cx), Some("research".into()));
    cx.simulate_keystrokes("enter down up escape");
    frame(cx);
    view.read_with(cx, |app, _| assert!(app.view.find.is_none()));
    assert_eq!(found(cx), Some("research".into()));

    // The header opens it too, and the tree's keys are back afterwards.
    click(cx, "tree-find");
    view.read_with(cx, |app, _| assert!(app.view.find.is_some()));
    cx.simulate_keystrokes("escape j");
    assert_ne!(found(cx), Some("research".into()));
}

#[gpui_kit::test]
fn a_pasted_image_shows_under_the_field_and_goes_with_the_message(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show("a1".into());
            app.run(Vec::new(), window, cx);
        })
    });
    frame(cx);
    frame(cx);
    keys(cx, "i");
    // One red pixel.
    let png = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
    )
    .unwrap();
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&image));
    keys(cx, "cmd-v");
    frame(cx);
    assert!(cx.debug_bounds("detach-0").is_some());
    // Its button takes it off again.
    click(cx, "detach-0");
    frame(cx);
    assert!(cx.debug_bounds("detach-0").is_none());

    keys(cx, "cmd-v");
    keys(cx, "enter");
    frame(cx);
    assert!(cx.debug_bounds("detach-0").is_none(), "they went with it");
    cx.run_until_parked();
    frame(cx);
    assert!(cx.debug_bounds("picture-0").is_some(), "drawn in the chat");
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        let sent = replica
            .items(&"a1".into())
            .iter()
            .any(|i| i.body.text().starts_with("[screenshot](lim-attachment:"));
        assert!(
            sent,
            "{:?}",
            replica
                .items(&"a1".into())
                .iter()
                .rev()
                .take(2)
                .collect::<Vec<_>>()
        );
    });
}

#[gpui_kit::test]
fn a_new_agents_first_message_takes_images(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    keys(cx, "space c a");
    // The folder, then the message.
    keys(cx, "enter");
    let prompt = |app: &App| {
        let kind = app.view.overlay.as_ref().map(|o| &o.kind);
        matches!(kind, Some(crate::overlay::Kind::Prompt(_)))
    };
    assert!(
        view.read_with(cx, |app, _| prompt(app)),
        "asks for a message"
    );
    frame(cx);
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, b"png".to_vec());
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&image));
    keys(cx, "cmd-v");
    frame(cx);
    assert!(cx.debug_bounds("detach-0").is_some());
    keys(cx, "enter");
    frame(cx);
    view.read_with(cx, |app, _| {
        assert!(app.view.overlay.is_none(), "{:?}", app.attached.len());
        assert!(app.attached.is_empty());
    });
}

#[gpui_kit::test]
fn what_is_snoozed_is_listed_under_the_tree_and_woken_there(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    assert!(cx.debug_bounds("snoozed").is_none());
    keys(cx, "space k s");
    keys(cx, "enter");
    frame(cx);
    assert!(cx.debug_bounds("snoozed").is_some());
    assert!(cx.debug_bounds("wake-0").is_none());
    click(cx, "snoozed");
    frame(cx);
    click(cx, "wake-0");
    frame(cx);
    assert!(cx.debug_bounds("snoozed").is_none());
    view.read_with(cx, |app, _| {
        let replica = app.backend.replica().unwrap();
        assert!(crate::view_state::ViewState::snoozed(replica).is_empty());
    });
}

#[gpui_kit::test]
fn words_selected_in_a_page_are_commented_on_beside_it(cx: &mut TestAppContext) {
    use super::page::{PageEvent, Selected};
    let (view, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            app.view.show("report".into());
            app.run(Vec::new(), window, cx);
        })
    });
    frame(cx);
    // Nothing to show takes no room.
    assert!(cx.debug_bounds("rail").is_none());
    cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            let selected = Selected {
                quote: "each minute".into(),
                prefix: "Requests accepted ".into(),
                suffix: ". The bars".into(),
            };
            let event = PageEvent::Selected(main_col("report"), Some(selected));
            app.page_event(event, window, cx);
        })
    });
    frame(cx);
    click(cx, "comment-selection");
    cx.simulate_input("per minute of what?");
    keys(cx, "enter");
    let comments = |cx: &mut VisualTestContext| {
        view.read_with(cx, |app, _| {
            let content = app.backend.replica().unwrap().content(&"report".into());
            content.unwrap().comments().to_vec()
        })
    };
    let made = comments(cx);
    assert!(
        matches!(&made[..], [c] if c.anchor.quote() == "each minute"),
        "{made:?}"
    );
    assert!(cx.debug_bounds("thread-0").is_some());
    assert!(cx.debug_bounds("comment-selection").is_none());
    keys(cx, "v");
    assert!(comments(cx)[0].resolved);
    assert!(cx.debug_bounds("rail").is_none());
    keys(cx, "z");
    assert!(cx.debug_bounds("thread-0").is_some());
}

#[gpui_kit::test]
fn selected_terminal_output_is_sent_with_a_note(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let node = cx.update(|window, cx| {
        view.update(cx, |app, cx| {
            let command = lim_proto::Command::AddNode {
                parent: Some("ship".into()),
                index: None,
                title: "Shell".into(),
                node: lim_proto::NewNode::Terminal {
                    cwd: String::new(),
                    command: None,
                },
            };
            let effects = vec![crate::view_state::Effect::Send {
                command: Box::new(command),
                open: true,
            }];
            app.run(effects, window, cx);
            app.poll(window, cx);
            app.view.active().unwrap().node.clone()
        })
    });
    frame(cx);
    assert!(cx.debug_bounds("quote-output").is_none());
    // A double click selects the word under it.
    let at = cx.debug_bounds("terminal-0").unwrap().origin + point(px(20.), px(12.));
    for click_count in [1, 2] {
        cx.simulate_event(gpui_kit::MouseDownEvent {
            position: at,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(gpui_kit::MouseUpEvent {
            position: at,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count,
        });
    }
    frame(cx);
    click(cx, "quote-output");
    cx.simulate_input("what is this?");
    keys(cx, "enter");
    view.read_with(cx, |app, _| {
        assert!(app.view.writing.is_none());
        let replica = app.backend.replica().unwrap();
        let said = replica.items(&"a1".into()).iter().any(|i| {
            let text = i.body.text();
            text.starts_with("From the terminal \"") && text.ends_with("what is this?")
        });
        assert!(said, "{node} {:?}", replica.items(&"a1".into()).last());
    });
    assert!(cx.debug_bounds("quote-output").is_none());
}
