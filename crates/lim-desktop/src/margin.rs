//! A note's units, which of them its open comments are beside, and where the
//! text drawn for one is in the note.

use std::ops::Range;

use lim_core::Replica;
use lim_core::units::{self, Kind, Unit};
use lim_proto::{Anchor, Comment, CommentId, NodeId};

pub struct Margin<'a> {
    pub markdown: &'a str,
    pub units: Vec<Unit>,
    /// Open comments with the unit each is on.
    placed: Vec<(usize, &'a Comment)>,
    /// Open comments whose text is gone, listed under the note.
    pub lost: Vec<&'a Comment>,
    /// Resolved comments, listed last when asked for.
    pub resolved: Vec<&'a Comment>,
}

impl<'a> Margin<'a> {
    pub fn new(replica: &'a Replica, node: &NodeId) -> Option<Self> {
        let content = replica.content(node)?;
        let markdown = content.note()?.markdown.as_str();
        let units = units::units(markdown);
        Some(Self::of(markdown, units, content.comments(), None))
    }

    /// The same for a note that is being written in. The comments `pinned` to
    /// a unit stay there although their text changes.
    pub fn of(
        markdown: &'a str,
        units: Vec<Unit>,
        comments: &'a [Comment],
        pinned: Option<(usize, &[CommentId])>,
    ) -> Self {
        let (mut placed, mut lost) = (Vec::new(), Vec::new());
        let text = |c: &&Comment| matches!(c.anchor, Anchor::Text { .. });
        let resolved = comments.iter().filter(|c| c.resolved).filter(text);
        let resolved = resolved.collect();
        for comment in comments.iter().filter(|c| !c.resolved) {
            let pinned = pinned.filter(|(_, ids)| ids.contains(&comment.id));
            let unit = pinned.map(|(i, _)| i);
            match unit.or_else(|| unit_of(markdown, &units, &comment.anchor)) {
                Some(i) => placed.push((i, comment)),
                None => lost.push(comment),
            }
        }
        Self {
            markdown,
            units,
            placed,
            lost,
            resolved,
        }
    }

    /// How many places the cursor can be: the units, then the lost comments,
    /// then the resolved ones if they are `shown`.
    pub fn stops(&self, shown: bool) -> usize {
        let resolved = if shown { self.resolved.len() } else { 0 };
        self.units.len() + self.lost.len() + resolved
    }

    pub fn source(&self, unit: usize) -> Option<&'a str> {
        Some(&self.markdown[self.units.get(unit)?.range.clone()])
    }

    /// The comments at one of the stops.
    pub fn comments(&self, stop: usize) -> Vec<&'a Comment> {
        let after = stop.checked_sub(self.units.len());
        let after = after.and_then(|i| self.lost.iter().chain(&self.resolved).nth(i));
        let placed = self.placed.iter().filter(|(i, _)| *i == stop);
        placed.map(|(_, c)| *c).chain(after.copied()).collect()
    }

    pub fn has_comments(&self) -> bool {
        !self.placed.is_empty()
    }
}

/// The unit `anchor` is on now.
pub fn unit_of(markdown: &str, units: &[Unit], anchor: &Anchor) -> Option<usize> {
    match anchor {
        Anchor::Text { start, quote, .. } => {
            // Words that are where they were may be said elsewhere too.
            let here = markdown.get(*start..*start + quote.len());
            let holds = |u: &Unit| u.range.contains(start);
            let still = (here == Some(quote.as_str()) && !quote.trim().is_empty())
                .then(|| units.iter().position(holds))
                .flatten();
            still.or_else(|| units::place(markdown, units, quote, *start))
        }
        Anchor::Line { .. } | Anchor::Page { .. } => None,
    }
}

/// Where in `unit` the words a comment quotes are, if it is on only some of it.
pub fn phrase(markdown: &str, unit: &Unit, anchor: &Anchor) -> Option<Range<usize>> {
    let Anchor::Text { start, quote, .. } = anchor else {
        return None;
    };
    let source = &markdown[unit.range.clone()];
    if quote.trim().is_empty() || source.len() <= quote.len() {
        return None;
    }
    let found = source.match_indices(quote.as_str());
    let found = found.map(|(at, _)| unit.range.start + at);
    let at = found.min_by_key(|at| at.abs_diff(*start))?;
    Some(at..at + quote.len())
}

/// What is drawn for a unit. It is not quite its source: a heading loses its
/// marks, a nested item its indentation, and a numbered one is counted.
pub struct Drawn {
    pub text: String,
    /// Parts of the text, each with where in the note it is from.
    parts: Vec<(Range<usize>, Range<usize>)>,
}

impl Drawn {
    pub fn new(markdown: &str, unit: &Unit) -> Self {
        let source = &markdown[unit.range.clone()];
        let base = unit.range.start;
        let mut drawn = Self {
            text: String::new(),
            parts: Vec::new(),
        };
        if let Kind::Heading(_) = unit.kind {
            let text = source.trim_start().trim_start_matches('#').trim();
            let at = text.as_ptr() as usize - source.as_ptr() as usize;
            drawn.copy(text, base + at);
            return drawn;
        }
        let space = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
        // Alone, a nested item would be code.
        let cut = space(source);
        let code = unit.kind == Kind::Code;
        let mut at = base;
        for (n, line) in source.split_inclusive('\n').enumerate() {
            let mut body = line.strip_suffix('\n').unwrap_or(line);
            let skip = space(body).min(cut);
            if code {
                body = body.strip_suffix('\r').unwrap_or(body);
                drawn.text.push_str("    ");
            }
            let mut kept = &body[skip..];
            let mut from = at + skip;
            if let (0, Some(number)) = (n, unit.number) {
                let digits = kept.bytes().take_while(u8::is_ascii_digit).count();
                let number = number.to_string();
                let start = drawn.text.len();
                drawn.text.push_str(&number);
                drawn
                    .parts
                    .push((start..drawn.text.len(), from..from + digits));
                kept = &kept[digits..];
                from += digits;
            }
            drawn.copy(kept, from);
            if code {
                drawn.text.push('\n');
            } else if line.ends_with('\n') {
                drawn.copy("\n", at + line.len() - 1);
            }
            at += line.len();
        }
        drawn
    }

    fn copy(&mut self, text: &str, from: usize) {
        let start = self.text.len();
        self.text.push_str(text);
        if !text.is_empty() {
            self.parts
                .push((start..self.text.len(), from..from + text.len()));
        }
    }

    /// The range of the note that `range` of the text is from.
    pub fn to_note(&self, range: Range<usize>) -> Option<Range<usize>> {
        map(self.parts.iter().map(|(d, n)| (d, n)), range)
    }

    /// The range of the text drawn from `range` of the note.
    pub fn to_drawn(&self, range: Range<usize>) -> Option<Range<usize>> {
        map(self.parts.iter().map(|(d, n)| (n, d)), range)
    }
}

/// `range` carried over parts that each go from the first range to the second.
fn map<'a>(
    parts: impl Iterator<Item = (&'a Range<usize>, &'a Range<usize>)>,
    range: Range<usize>,
) -> Option<Range<usize>> {
    let mut out: Option<Range<usize>> = None;
    for (from, to) in parts {
        if from.end <= range.start || from.start >= range.end {
            continue;
        }
        // Offsets inside a part are kept where its two sides are as long.
        let linear = from.len() == to.len();
        let start = match range.start.checked_sub(from.start) {
            Some(into) if linear => to.start + into,
            _ => to.start,
        };
        let end = if linear && range.end < from.end {
            to.start + (range.end - from.start)
        } else {
            to.end
        };
        out = Some(out.map_or(start, |o| o.start)..end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Selecting `words`, the `nth` time they are drawn in unit `unit`, gives
    /// the same words of the note, and back.
    fn round(markdown: &str, unit: usize, words: &str, nth: usize) -> Range<usize> {
        let units = units::units(markdown);
        let drawn = Drawn::new(markdown, &units[unit]);
        let (at, _) = drawn.text.match_indices(words).nth(nth).unwrap();
        let note = drawn.to_note(at..at + words.len()).unwrap();
        assert_eq!(&markdown[note.clone()], words, "{:?}", drawn.text);
        assert_eq!(drawn.to_drawn(note.clone()), Some(at..at + words.len()));
        note
    }

    #[test]
    fn words_are_found_in_the_note_from_what_is_drawn() {
        round("## The  limit ##\n", 0, "limit", 0);
        let nested = "- top\n  - nested item\n    goes on here\n";
        round(nested, 1, "item", 0);
        round(nested, 1, "goes on", 0);
        // Shown as 9 and 10, so what follows the number has moved.
        let numbered = "9. a\n1. the tenth one\n";
        assert!(
            Drawn::new(numbered, &units::units(numbered)[1])
                .text
                .starts_with("10. ")
        );
        round(numbered, 1, "tenth", 0);
        round("text\n\n    let a = 1;\n    let b = a;\n", 1, "b = a", 0);
        round("- [ ] check 日本 twice, check 日本\n", 0, "check 日本", 1);
    }

    #[test]
    fn a_comment_on_words_stays_on_them() {
        let markdown = "go\n\nlet it go and go\n";
        let note = round(markdown, 1, "go", 1);
        let anchor = Anchor::Text {
            revision: 1,
            start: note.start,
            end: note.end,
            quote: "go".into(),
        };
        let all = units::units(markdown);
        // Not the unit that is just these words.
        assert_eq!(unit_of(markdown, &all, &anchor), Some(1));
        assert_eq!(phrase(markdown, &all[1], &anchor), Some(note.clone()));
        // Written below it, or a little above it, since.
        for (before, after) in [("", "\nmore go\n"), ("x\n\n", "")] {
            let edited = format!("{before}{markdown}{after}");
            let all = units::units(&edited);
            let unit = all
                .iter()
                .find(|u| edited[u.range.clone()].starts_with("let"));
            let at = phrase(&edited, unit.unwrap(), &anchor).unwrap();
            assert_eq!(at, note.start + before.len()..note.end + before.len());
        }
        // Words said once are found however far they went.
        let once = Anchor::Text {
            revision: 1,
            start: markdown.find("and").unwrap(),
            end: markdown.find("and").unwrap() + 3,
            quote: "and".into(),
        };
        let longer = format!("{}\n\n{markdown}", "long ".repeat(40));
        let all = units::units(&longer);
        assert_eq!(unit_of(&longer, &all, &once), Some(2));
        assert!(phrase(&longer, &all[2], &once).is_some());
    }
}
