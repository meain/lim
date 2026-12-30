//! Folding the tool calls and thoughts that lead up to a message.
//!
//! Once a message follows them they are hidden behind a number beside it. A call still
//! running stays out, as does a turn's last run until something is said.

use std::collections::HashSet;

use lim_proto::{Item, ItemBody, ToolKind, ToolStatus};

fn is_message(item: &Item) -> bool {
    matches!(item.body, ItemBody::Message { .. })
}

/// The message that item `ix` is folded behind. `live` items are never folded.
pub fn behind(items: &[Item], live: impl Fn(&Item) -> bool, ix: usize) -> Option<usize> {
    let item = items.get(ix)?;
    if is_message(item) || live(item) {
        return None;
    }
    (ix + 1..items.len()).find(|&i| is_message(&items[i]))
}

/// Where the calls and thoughts just before item `end` start.
pub fn start(items: &[Item], end: usize) -> usize {
    items[..end]
        .iter()
        .rposition(is_message)
        .map_or(0, |i| i + 1)
}

/// What is folded behind message `ix`.
pub fn run(items: &[Item], live: impl Fn(&Item) -> bool, ix: usize) -> Vec<&Item> {
    if !items.get(ix).is_some_and(is_message) {
        return Vec::new();
    }
    items[start(items, ix)..ix]
        .iter()
        .filter(|item| !live(item))
        .collect()
}

pub fn running(item: &Item) -> bool {
    matches!(&item.body, ItemBody::Tool(call)
        if matches!(call.status, ToolStatus::Pending | ToolStatus::Running))
}

/// What a run did, as "Thought, read 2 files, ran 1 command".
pub fn summary(run: &[&Item]) -> String {
    let calls = |kind: ToolKind| {
        run.iter().filter_map(move |item| match &item.body {
            ItemBody::Tool(call) if call.kind == kind => Some(call.title.as_str()),
            _ => None,
        })
    };
    // Reading one file twice is still one file.
    let distinct = |kind| calls(kind).collect::<HashSet<_>>().len();
    let thought = run
        .iter()
        .any(|item| matches!(item.body, ItemBody::Thought { .. }));
    let mut parts = Vec::new();
    if thought {
        parts.push("thought".to_owned());
    }
    for (n, verb, one, many) in [
        (calls(ToolKind::Search).count(), "searched", "time", "times"),
        (distinct(ToolKind::Read), "read", "file", "files"),
        (distinct(ToolKind::Edit), "edited", "file", "files"),
        (
            calls(ToolKind::Execute).count(),
            "ran",
            "command",
            "commands",
        ),
        (calls(ToolKind::Fetch).count(), "fetched", "page", "pages"),
        (calls(ToolKind::Other).count(), "used", "tool", "tools"),
    ] {
        if n > 0 {
            parts.push(format!("{verb} {n} {}", if n == 1 { one } else { many }));
        }
    }
    let mut text = parts.join(", ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// How long something took, in milliseconds.
pub fn took(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 if s % 60 == 0 => format!("{}m", s / 60),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lim_proto::{Role, Timestamp, ToolCall};

    fn item(body: ItemBody) -> Item {
        Item {
            id: "i".into(),
            turn: None,
            at: Timestamp(0),
            body,
            job: None,
        }
    }

    fn msg() -> Item {
        item(ItemBody::Message {
            role: Role::Agent,
            text: "m".into(),
        })
    }

    fn call(kind: ToolKind, title: &str, status: ToolStatus) -> Item {
        item(ItemBody::Tool(ToolCall {
            title: title.into(),
            kind,
            status,
            content: Vec::new(),
        }))
    }

    #[test]
    fn times_are_short() {
        let of = |s: i64| took(s * 1000);
        assert_eq!([of(9), of(540), of(340)], ["9s", "9m", "5m 40s"]);
        assert_eq!(of(3720), "1h 2m");
    }

    #[test]
    fn a_run_folds_behind_the_message_after_it() {
        use ToolKind::{Execute, Read};
        use ToolStatus::{Done, Running};
        let items = [
            msg(),
            item(ItemBody::Thought { text: "t".into() }),
            call(Read, "Read a", Done),
            call(Execute, "sleep", Running),
            call(Read, "Read a", Done),
            msg(),
            call(Read, "Read b", Done),
        ];
        let at = |ix| behind(&items, running, ix);
        assert_eq!(
            (at(0), at(1), at(2), at(3), at(4)),
            (None, Some(5), Some(5), None, Some(5))
        );
        // Nothing has been said after the last one.
        assert_eq!(at(6), None);
        let folded = run(&items, running, 5);
        assert_eq!(folded.len(), 3);
        assert_eq!(summary(&folded), "Thought, read 1 file");
        assert!(run(&items, running, 0).is_empty());
    }
}
