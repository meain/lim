//! A note as units: the pieces the cursor moves over, that are commented on
//! and that are written in one at a time.
//!
//! Units cover the markdown up to the whitespace between them, so a unit can
//! be replaced without touching any other byte.

use std::ops::Range;

/// What a unit is, for drawing it and for writing in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Its level, from 1.
    Heading(u8),
    Paragraph,
    /// One list item, without the items nested in it.
    Item,
    Quote,
    Table,
    /// Code between lines of backticks or tildes.
    Fence,
    /// Code by being indented.
    Code,
}

/// The checkbox of a list item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Task {
    /// Byte offset in the note of the character between the brackets.
    pub at: usize,
    pub done: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unit {
    /// In bytes, from the start of its first line to the end of its last,
    /// without the newline.
    pub range: Range<usize>,
    pub kind: Kind,
    /// How many list items it is inside.
    pub depth: usize,
    pub task: Option<Task>,
    /// What a numbered item is shown with, whatever the source says.
    pub number: Option<u64>,
}

struct Line<'a> {
    start: usize,
    text: &'a str,
}

impl Line<'_> {
    fn end(&self) -> usize {
        self.start + self.text.len()
    }

    fn blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// The column its text starts in.
    fn indent(&self) -> usize {
        let mut column = 0;
        for c in self.text.chars() {
            match c {
                ' ' => column += 1,
                '\t' => column += 4 - column % 4,
                _ => break,
            }
        }
        column
    }

    fn trimmed(&self) -> &str {
        self.text.trim_start_matches([' ', '\t'])
    }
}

/// The marker of a list item with the spaces after it, such as `- ` or `12. `.
pub fn marker(trimmed: &str) -> Option<&str> {
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    let rest = &trimmed[digits..];
    let sign = rest.chars().next()?;
    let ok = match digits {
        0 => matches!(sign, '-' | '*' | '+'),
        1..=9 => matches!(sign, '.' | ')'),
        _ => false,
    };
    if !ok || rule(trimmed) {
        return None;
    }
    let after = &rest[1..];
    let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
    if spaces == 0 && !after.is_empty() {
        return None;
    }
    // More than four spaces are code inside the item.
    let spaces = if spaces > 4 { 1 } else { spaces };
    Some(&trimmed[..digits + 1 + spaces])
}

/// The checkbox at the start of an item's text: whether it is ticked.
pub fn checkbox(text: &str) -> Option<bool> {
    let done = match text.get(..3)? {
        "[ ]" => false,
        "[x]" | "[X]" => true,
        _ => return None,
    };
    (text.len() == 3 || text[3..].starts_with([' ', '\t'])).then_some(done)
}

/// A line across, such as `---`.
fn rule(trimmed: &str) -> bool {
    let mut chars = trimmed.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else {
        return false;
    };
    matches!(first, '-' | '*' | '_') && {
        let mut more = 0;
        chars.all(|c| {
            more += 1;
            c == first
        }) && more >= 2
    }
}

fn heading(trimmed: &str) -> Option<u8> {
    let level = trimmed.bytes().take_while(|b| *b == b'#').count();
    let rest = &trimmed[level..];
    ((1..=6).contains(&level) && (rest.is_empty() || rest.starts_with([' ', '\t'])))
        .then_some(level as u8)
}

/// The character and length of the fence that `trimmed` opens.
fn fence(trimmed: &str) -> Option<(char, usize)> {
    let sign = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = trimmed.chars().take_while(|c| *c == sign).count();
    let info = &trimmed[len..];
    (len >= 3 && !(sign == '`' && info.contains('`'))).then_some((sign, len))
}

fn closes((sign, len): (char, usize), trimmed: &str) -> bool {
    let run = trimmed.chars().take_while(|c| *c == sign).count();
    run >= len && trimmed[run..].trim().is_empty()
}

/// The row of dashes under the header of a table.
fn delimiter(trimmed: &str) -> bool {
    trimmed.contains('-')
        && trimmed.contains('|')
        && trimmed
            .chars()
            .all(|c| matches!(c, '-' | '|' | ':' | ' ' | '\t'))
}

/// Splits `markdown`. Nothing but whitespace lies between the units.
pub fn units(markdown: &str) -> Vec<Unit> {
    let mut lines = Vec::new();
    let mut at = 0;
    for line in markdown.split_inclusive('\n') {
        let text = line.strip_suffix('\n').unwrap_or(line);
        let text = text.strip_suffix('\r').unwrap_or(text);
        lines.push(Line { start: at, text });
        at += line.len();
    }
    // The line after the fence that line `i` opens.
    let past_fence = |i: usize, open| {
        let close = (i + 1..lines.len()).find(|&j| closes(open, lines[j].trimmed()));
        close.map_or_else(
            // Never closed: it runs to the last line with text.
            || (i..lines.len()).rfind(|&j| !lines[j].blank()).unwrap_or(i) + 1,
            |j| j + 1,
        )
    };
    let is_table = |i: usize| {
        lines[i].text.contains('|') && lines.get(i + 1).is_some_and(|l| delimiter(l.trimmed()))
    };
    // Whether line `i` begins something, even right under a paragraph.
    let starts = |i: usize| {
        let t = lines[i].trimmed();
        heading(t).is_some()
            || fence(t).is_some()
            || t.starts_with('>')
            || marker(t).is_some()
            || is_table(i)
    };

    let mut out: Vec<Unit> = Vec::new();
    // The columns where the text of the enclosing items starts.
    let mut lists: Vec<usize> = Vec::new();
    // The number of the last item at each depth.
    let mut numbers: Vec<Option<u64>> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        if line.blank() {
            i += 1;
            continue;
        }
        let indent = line.indent();
        while lists.last().is_some_and(|column| indent < *column) {
            lists.pop();
        }
        let depth = lists.len();
        let base = lists.last().copied().unwrap_or(0);
        let trimmed = line.trimmed();
        // Text this far in is code, whatever it looks like.
        let code = indent >= base + 4;
        let from = i;
        let (mut task, mut number) = (None, None);
        let kind = if code {
            i += 1;
            while i < lines.len() && !lines[i].blank() && lines[i].indent() >= base + 4 {
                i += 1;
            }
            Kind::Code
        } else if let Some(open) = fence(trimmed) {
            i = past_fence(i, open);
            Kind::Fence
        } else if let Some(level) = heading(trimmed) {
            i += 1;
            Kind::Heading(level)
        } else if trimmed.starts_with('>') {
            i += 1;
            while i < lines.len() && !lines[i].blank() {
                if !lines[i].trimmed().starts_with('>') && starts(i) {
                    break;
                }
                i += 1;
            }
            Kind::Quote
        } else if let Some(mark) = marker(trimmed) {
            let text = &trimmed[mark.len()..];
            task = checkbox(text).map(|done| Task {
                at: line.end() - text.len() + 1,
                done,
            });
            let column = indent + mark.chars().count() + usize::from(!mark.ends_with([' ', '\t']));
            lists.push(column);
            let own = mark.trim_end().trim_end_matches(['.', ')']).parse::<u64>();
            numbers.truncate(depth + 1);
            numbers.resize(depth + 1, None);
            number = own
                .ok()
                .map(|own| numbers[depth].map_or(own, |last| last + 1));
            numbers[depth] = number;
            i += 1;
            i = fence(text).map_or(i, |open| past_fence(i - 1, open));
            // What follows is part of it while it is indented to its text, or
            // carries on the paragraph.
            while i < lines.len() {
                let next = lines[i].trimmed();
                if lines[i].blank() {
                    let after = (i..lines.len()).find(|&j| !lines[j].blank());
                    let Some(j) = after.filter(|&j| {
                        lines[j].indent() >= column && marker(lines[j].trimmed()).is_none()
                    }) else {
                        break;
                    };
                    i = j;
                } else if marker(next).is_some() && lines[i].indent() < column + 4 {
                    break;
                } else if lines[i].indent() >= column {
                    i = fence(next).map_or(i + 1, |open| past_fence(i, open));
                } else if starts(i) || rule(next) || lines[i - 1].blank() {
                    break;
                } else {
                    i += 1;
                }
            }
            Kind::Item
        } else if is_table(i) {
            i += 2;
            while i < lines.len() && !lines[i].blank() && lines[i].text.contains('|') {
                i += 1;
            }
            Kind::Table
        } else {
            i += 1;
            // Dashes under text make a heading of it, so they stay with it.
            while i < lines.len() && !lines[i].blank() && !starts(i) {
                i += 1;
            }
            Kind::Paragraph
        };
        if kind != Kind::Item {
            numbers.truncate(depth);
        }
        out.push(Unit {
            range: lines[from].start..lines[i - 1].end(),
            kind,
            depth,
            task,
            number,
        });
    }
    out
}

/// The heading that titles the note, if it starts with one.
pub fn title(markdown: &str) -> Option<&str> {
    let first = units(markdown).into_iter().next()?;
    let text = markdown[first.range].trim_start();
    (first.kind == Kind::Heading(1)).then(|| text[1..].trim())
}

/// `markdown` with the checkbox of `task` turned over.
pub fn tick(markdown: &str, task: Task) -> String {
    let mut out = markdown.to_string();
    out.replace_range(task.at..=task.at, if task.done { " " } else { "x" });
    out
}

/// Ticking a step is not a change to what was commented on.
fn unticked(text: &str) -> String {
    text.replace("[x]", "[ ]").replace("[X]", "[ ]")
}

/// Which unit a comment on `quote` is about: the one holding that text,
/// nearest to where it was. None if the text is gone.
pub fn place(markdown: &str, units: &[Unit], quote: &str, start: usize) -> Option<usize> {
    if quote.trim().is_empty() {
        return units.iter().position(|u| u.range.contains(&start));
    }
    let quote = unticked(quote);
    let markdown = unticked(markdown);
    let near = |i: &usize| units[*i].range.start.abs_diff(start);
    let whole = (0..units.len()).filter(|&i| markdown[units[i].range.clone()] == quote);
    whole.min_by_key(near).or_else(|| {
        let found = markdown.match_indices(&quote).map(|(at, _)| at);
        let at = found.min_by_key(|at| at.abs_diff(start))?;
        // A quote may begin with the space before a unit.
        let text = at + (quote.len() - quote.trim_start().len());
        units
            .iter()
            .position(|u| u.range.start <= text && text < u.range.end)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(md: &str) -> Vec<(Kind, usize, &str)> {
        let all = units(md).into_iter();
        all.map(|u| (u.kind, u.depth, &md[u.range])).collect()
    }

    #[test]
    fn each_kind_is_a_unit() {
        use Kind::*;
        let md = "# T\nunder it\nstill\n\n> q\n> r\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n````md\n```\n\nx\n```\n````\n## H\n---\n";
        assert_eq!(
            split(md),
            [
                (Heading(1), 0, "# T"),
                (Paragraph, 0, "under it\nstill"),
                (Quote, 0, "> q\n> r"),
                (Table, 0, "| a | b |\n|---|---|\n| 1 | 2 |"),
                (Fence, 0, "````md\n```\n\nx\n```\n````"),
                (Heading(2), 0, "## H"),
                (Paragraph, 0, "---"),
            ]
        );
        assert_eq!(title(md), Some("T"));
        assert_eq!(title("text\n\n# T"), None);
    }

    #[test]
    fn list_items_are_units_with_what_is_in_them() {
        use Kind::*;
        let md = "Steps:\n- one\nlazy\n- two\n\n  more\n\n  ```\n  - code\n  ```\n  - in two\n    1. deep\n\n  after\n- \n\nend\n    - code";
        assert_eq!(
            split(md),
            [
                (Paragraph, 0, "Steps:"),
                (Item, 0, "- one\nlazy"),
                (Item, 0, "- two\n\n  more\n\n  ```\n  - code\n  ```"),
                (Item, 1, "  - in two"),
                (Item, 2, "    1. deep"),
                (Paragraph, 1, "  after"),
                (Item, 0, "- "),
                (Paragraph, 0, "end"),
                (Code, 0, "    - code"),
            ]
        );
    }

    #[test]
    fn numbers_count_on() {
        let md = "3. a\n1. b\n   7) x\n9. c\n\ntext\n\n5. d";
        let numbers: Vec<_> = units(md).iter().map(|u| u.number).collect();
        assert_eq!(numbers, [Some(3), Some(4), Some(7), Some(5), None, Some(5)]);
    }

    #[test]
    fn units_and_gaps_give_back_every_byte() {
        let parts = [
            "- a",
            "  - [ ] é",
            "\n",
            "\n\n",
            "```",
            "~~~~",
            "> q",
            "| a |",
            "|--|",
            "# h",
            "\t- t",
            "\r\n",
            "   ",
            "1. x",
            "word",
            "***",
            "日本",
            "- ",
            "    code",
        ];
        let mut seed = 7_u64;
        for _ in 0..20_000 {
            let mut md = String::new();
            for _ in 0..12 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                md += parts[(seed >> 33) as usize % parts.len()];
                if seed >> 40 & 1 == 0 {
                    md.push('\n');
                }
            }
            let mut at = 0;
            for unit in units(&md) {
                assert!(md[at..unit.range.start].trim().is_empty(), "{md:?}");
                assert!(!md[unit.range.clone()].trim().is_empty(), "{md:?}");
                at = unit.range.end;
                if let Some(task) = unit.task {
                    assert_eq!(tick(&md, task).len(), md.len());
                }
            }
            assert!(md[at..].trim().is_empty(), "{md:?}");
        }
    }

    #[test]
    fn ticking_changes_only_the_box() {
        let md = "- [ ] a\n  - [X] b [ ]\n- [y] c\n1. [ ] d\n";
        let all = units(md);
        let tasks: Vec<_> = all.iter().map(|u| u.task).collect();
        assert_eq!(
            tick(md, tasks[0].unwrap()),
            "- [x] a\n  - [X] b [ ]\n- [y] c\n1. [ ] d\n"
        );
        assert_eq!(
            tick(md, tasks[1].unwrap()),
            "- [ ] a\n  - [ ] b [ ]\n- [y] c\n1. [ ] d\n"
        );
        assert!(tasks[2].is_none());
        assert!(tasks[3].is_some_and(|t| !t.done));
    }

    #[test]
    fn a_comment_follows_its_text() {
        let at = |md: &str, quote: &str, start| place(md, &units(md), quote, start);
        // Text above it grew.
        assert_eq!(at("new\n\nlonger\n\ntarget", "target", 0), Some(2));
        // The offset chooses between equals.
        assert_eq!(at("- x\n- y\n- x", "- x", 7), Some(2));
        assert_eq!(at("- x\n- y\n- x", "- x", 1), Some(0));
        // A whole unit is meant before a part of another.
        assert_eq!(at("- ab\n- a", "- a", 0), Some(1));
        assert_eq!(at("- ab\n- c", "- a", 5), Some(0));
        // Older comments quoted whole lists.
        assert_eq!(at("p\n\n- a\n- b", "- a\n- b", 0), Some(1));
        // Ticking keeps it, rewriting loses it.
        assert_eq!(at("- [x] do it", "- [ ] do it", 0), Some(0));
        assert_eq!(at("- [x] did it", "- [ ] do it", 0), None);
    }
}
