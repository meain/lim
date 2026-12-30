//! Merging a note that two people changed, line by line.

use std::ops::Range;

use similar::{Algorithm, DiffOp, capture_diff_slices};

/// Replaces `range` of a text with `text`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Splice {
    pub range: Range<usize>,
    pub text: String,
}

impl Splice {
    pub fn apply(&self, to: &mut String) {
        to.replace_range(self.range.clone(), &self.text);
    }
}

/// A place both changed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Clash {
    /// The lines in the merged text, which are mine.
    pub mine: Range<usize>,
    pub theirs: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Merge {
    /// What to do to my text to take in theirs, each on the result of the last.
    pub splices: Vec<Splice>,
    pub clashes: Vec<Clash>,
}

/// Lines of a text, without their newlines.
struct Lines<'a> {
    text: &'a str,
    lines: Vec<&'a str>,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let lines: Vec<_> = text.split('\n').collect();
        let mut at = 0;
        let start = |line: &&str| {
            let start = at;
            at += line.len() + 1;
            start
        };
        let starts = lines.iter().map(start).collect();
        Self {
            text,
            lines,
            starts,
        }
    }

    /// The bytes of some lines, without the newline after the last.
    fn bytes(&self, lines: Range<usize>) -> Range<usize> {
        if lines.is_empty() {
            let at = self.starts.get(lines.start).copied();
            let at = at.unwrap_or(self.text.len());
            return at..at;
        }
        let last = lines.end - 1;
        self.starts[lines.start]..self.starts[last] + self.lines[last].len()
    }

    /// What to do to this text to have `with` instead of some of its lines.
    fn replace(&self, lines: Range<usize>, with: &[&str]) -> Splice {
        let mut range = self.bytes(lines.clone());
        let mut text = with.join("\n");
        let at_end = lines.end == self.lines.len();
        if lines.is_empty() {
            // New lines bring a newline of their own.
            if at_end {
                text.insert(0, '\n');
            } else {
                text.push('\n');
            }
        } else if with.is_empty() {
            // Lines that go take theirs along.
            if !at_end {
                range.end += 1;
            } else if range.start > 0 {
                range.start -= 1;
            }
        }
        Splice { range, text }
    }
}

struct Hunk {
    base: Range<usize>,
    new: Range<usize>,
}

fn hunks(base: &[&str], new: &[&str]) -> Vec<Hunk> {
    capture_diff_slices(Algorithm::Myers, base, new)
        .into_iter()
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .flat_map(|op| {
            let (base, new) = (op.old_range(), op.new_range());
            // As many lines as before: each was changed by itself.
            let single = base.len() == new.len();
            let count = if single { base.len() } else { 1 };
            (0..count).map(move |i| match single {
                true => Hunk {
                    base: base.start + i..base.start + i + 1,
                    new: new.start + i..new.start + i + 1,
                },
                false => Hunk {
                    base: base.clone(),
                    new: new.clone(),
                },
            })
        })
        .collect()
}

/// Merges what `theirs` changed in `base` into `mine`. Where both changed the
/// same lines mine stay, and theirs are handed over as a clash.
pub fn merge(base: &str, mine: &str, theirs: &str) -> Merge {
    if base == theirs || mine == theirs {
        return Merge::default();
    }
    let (base, me, them) = (Lines::new(base), Lines::new(mine), Lines::new(theirs));
    let ours = hunks(&base.lines, &me.lines);
    let others = hunks(&base.lines, &them.lines);
    let (mut a, mut b) = (ours.iter().peekable(), others.iter().peekable());
    let mut out = Merge::default();
    // How far the lines of mine, and of theirs, are from those of the base.
    let (mut off_a, mut off_b) = (0_isize, 0_isize);
    // How much longer the merged text is than mine so far.
    let mut grown = 0_isize;
    let shift = |at: usize, by: isize| at.checked_add_signed(by).unwrap_or(0);
    loop {
        let start = match (a.peek(), b.peek()) {
            (Some(a), Some(b)) => a.base.start.min(b.base.start),
            (Some(a), None) => a.base.start,
            (None, Some(b)) => b.base.start,
            (None, None) => break,
        };
        // Everything that overlaps, starting from the first change.
        let mut span = start..start;
        let (mut from_a, mut from_b) = (Vec::new(), Vec::new());
        let joins = |span: &Range<usize>, first: bool, h: &Hunk| {
            if first {
                h.base.start == span.start
            } else if h.base.is_empty() || span.is_empty() {
                // Lines added at the edge of a change do not touch it.
                h.base.start == span.start && h.base.is_empty() == span.is_empty()
                    || span.start < h.base.start && h.base.start < span.end
            } else {
                h.base.start < span.end
            }
        };
        loop {
            let first = from_a.is_empty() && from_b.is_empty();
            // An insertion comes before a change that starts where it is.
            let a_first = match (a.peek(), b.peek()) {
                (Some(a), Some(b)) => (a.base.start, a.base.end) <= (b.base.start, b.base.end),
                (Some(_), None) => true,
                _ => false,
            };
            let next = if a_first { a.peek() } else { b.peek() };
            let Some(next) = next.filter(|h| joins(&span, first, h)) else {
                break;
            };
            span.end = span.end.max(next.base.end);
            if a_first {
                from_a.extend(a.next());
            } else {
                from_b.extend(b.next());
            }
        }
        let grow = |hunks: &[&Hunk]| -> isize {
            let by = |h: &&Hunk| h.new.len() as isize - h.base.len() as isize;
            hunks.iter().map(by).sum()
        };
        let (more_a, more_b) = (grow(&from_a), grow(&from_b));
        let in_a = shift(span.start, off_a)..shift(span.end, off_a + more_a);
        let in_b = shift(span.start, off_b)..shift(span.end, off_b + more_b);
        off_a += more_a;
        off_b += more_b;
        let theirs = &them.lines[in_b.clone()];
        if from_b.is_empty() || me.lines[in_a.clone()] == *theirs {
            continue;
        }
        let both_added = span.is_empty() && !from_a.is_empty();
        if from_a.is_empty() || both_added {
            // Two additions are both kept, mine first.
            let at = if both_added { in_a.end..in_a.end } else { in_a };
            let mut splice = me.replace(at, theirs);
            splice.range = shift(splice.range.start, grown)..shift(splice.range.end, grown);
            grown += splice.text.len() as isize - splice.range.len() as isize;
            out.splices.push(splice);
        } else {
            let mine = me.bytes(in_a);
            out.clashes.push(Clash {
                mine: shift(mine.start, grown)..shift(mine.end, grown),
                theirs: them.text[them.bytes(in_b)].into(),
            });
        }
    }
    out
}

/// `mine` with `merge` applied.
pub fn merged(mine: &str, merge: &Merge) -> String {
    let mut text = mine.to_string();
    for splice in &merge.splices {
        splice.apply(&mut text);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(base: &str, mine: &str, theirs: &str) -> (String, Vec<(String, String)>) {
        let m = merge(base, mine, theirs);
        let text = merged(mine, &m);
        let clashes = m.clashes.iter();
        let clashes = clashes.map(|c| (text[c.mine.clone()].to_string(), c.theirs.clone()));
        let clashes = clashes.collect();
        (text, clashes)
    }

    #[test]
    fn changes_in_different_places_are_both_kept() {
        assert_eq!(
            join("a\n\nb\n\nc", "a1\n\nb\n\nc", "a\n\nb\n\nc1\n\nd"),
            ("a1\n\nb\n\nc1\n\nd".into(), vec![])
        );
        // Neighbouring lines are different places.
        assert_eq!(join("- a\n- b", "- a1\n- b", "- a\n- b1").0, "- a1\n- b1");
        assert_eq!(join("a\nb\nc", "a\nb\nc1", "a\nc").0, "a\nc1");
        assert_eq!(join("a\nb", "a1\nb", "a").0, "a1");
    }

    #[test]
    fn the_same_place_is_mine_with_theirs_offered() {
        assert_eq!(
            join("x\na\ny", "x\nmine\ny", "new\nx\ntheirs\ny1"),
            (
                "new\nx\nmine\ny1".into(),
                vec![("mine".into(), "theirs".into())]
            )
        );
        assert_eq!(
            join("x\na", "x\nmine", "x"),
            ("x\nmine".into(), vec![("mine".into(), String::new())])
        );
        assert_eq!(join("a", "b", "b"), ("b".into(), vec![]));
    }

    #[test]
    fn lines_added_at_the_same_place_are_both_kept() {
        assert_eq!(
            join("- a\n", "- a\n- mine\n", "- a\n- theirs\n"),
            ("- a\n- mine\n- theirs\n".into(), vec![])
        );
    }

    /// Whatever happens, a side alone wins outright, and what only one side
    /// changed is in the result.
    #[test]
    fn nothing_is_lost() {
        let mut seed = 11_u64;
        let mut next = move |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for round in 0..20_000 {
            let base: Vec<String> = (0..next(7)).map(|i| format!("l{i}")).collect();
            let mut edit = |who: &str| {
                let mut lines = base.clone();
                for n in 0..next(4) {
                    let at = next(lines.len() + 1);
                    match next(3) {
                        0 => lines.insert(at, format!("{who}{n}é")),
                        1 if at < lines.len() => lines[at] = format!("{who}{n}"),
                        _ if at < lines.len() => drop(lines.remove(at)),
                        _ => {}
                    }
                }
                lines.join("\n")
            };
            let (mine, theirs) = (edit("m"), edit("t"));
            let base = base.join("\n");
            let (text, clashes) = join(&base, &mine, &theirs);
            assert_eq!(join(&base, &mine, &base).0, mine);
            assert_eq!(join(&base, &base, &theirs).0, theirs, "{round} {base:?}");
            for line in mine.split('\n').filter(|l| l.starts_with('m')) {
                assert!(text.contains(line), "{base:?} {mine:?} {theirs:?} {text:?}");
            }
            for line in theirs.split('\n').filter(|l| l.starts_with('t')) {
                assert!(
                    text.contains(line) || clashes.iter().any(|c| c.1.contains(line)),
                    "{base:?} {mine:?} {theirs:?} {text:?} {clashes:?}"
                );
            }
        }
    }
}
