//! A note being written in: one unit at a time, with one undo stack, saved
//! now and then while others may change the note too.

use std::ops::Range;

use crate::merge::{self, Clash, Splice};
use crate::units::{self, Kind, Task, Unit};

/// Typing with a longer pause than this starts another undo step.
const PAUSE: u64 = 1000;

/// Undoes or redoes one edit.
#[derive(Clone, Debug)]
struct Step {
    splice: Splice,
    /// Where the caret goes.
    caret: usize,
    /// Made by typing, so more typing may join it.
    typed: bool,
    /// Tidying up that is undone along with the step before it.
    quiet: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Draft {
    text: String,
    /// The server's text that `text` started from, and its revision.
    base: String,
    revision: u64,
    /// The text of a save that has not been answered.
    sent: Option<String>,
    /// The text of a save that failed, or whose answer was lost.
    unsure: Option<String>,
    /// The unit being written in, without the indentation before it.
    region: Option<Range<usize>>,
    /// The selection within the region, as offsets in the text.
    selection: Range<usize>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    typed_at: u64,
    clashes: Vec<Clash>,
}

/// Where the caret goes in a unit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Caret {
    Start,
    End,
}

/// `at` after `splice`; text put right there pushes it along if `along`.
fn shift(at: usize, splice: &Splice, along: bool) -> usize {
    let Range { start, end } = splice.range;
    if at > end || at == end && (along || start < end) {
        at - (end - start) + splice.text.len()
    } else {
        at.min(start)
    }
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn newlines(text: &str) -> usize {
    text.matches('\n').count()
}

/// The marks before the text of a unit: list marker with checkbox, hashes or
/// quote sign.
fn prefix(value: &str) -> usize {
    let spaces = |at: usize| at + value[at..].len() - value[at..].trim_start_matches(' ').len();
    if let Some(mark) = units::marker(value) {
        let len = mark.len();
        return match units::checkbox(&value[len..]) {
            Some(_) => spaces(len + 3).min(len + 4),
            None => len,
        };
    }
    let hashes = value.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && value[hashes..].starts_with(' ') {
        return spaces(hashes);
    }
    if value.starts_with('>') {
        return spaces(1);
    }
    0
}

/// The marker of the item after one that starts with `mark`.
fn next_marker(mark: &str) -> String {
    let mark = mark.trim_end();
    let digits = mark.trim_end_matches(['.', ')']);
    match digits.parse::<u64>() {
        Ok(n) => format!("{}{} ", n + 1, &mark[digits.len()..]),
        Err(_) => format!("{mark} "),
    }
}

impl Draft {
    pub fn new(revision: u64, markdown: &str) -> Self {
        Self {
            text: markdown.into(),
            base: markdown.into(),
            revision,
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn writing(&self) -> bool {
        self.region.is_some()
    }

    /// The text of the unit being written in.
    pub fn value(&self) -> &str {
        self.region.clone().map_or("", |r| &self.text[r])
    }

    /// The selection in [`Draft::value`].
    pub fn selection(&self) -> Range<usize> {
        let start = self.region.as_ref().map_or(0, |r| r.start);
        self.selection.start.saturating_sub(start)..self.selection.end.saturating_sub(start)
    }

    /// The units to show and which of them is written in. That one is a unit
    /// of its own even while its text would run on into others.
    pub fn units(&self) -> (Vec<Unit>, Option<usize>) {
        let mut all = units::units(&self.text);
        let Some(region) = self.region.clone() else {
            return (all, None);
        };
        let whole = |u: &Unit| {
            u.range.end == region.end
                && u.range.start <= region.start
                && blank(&self.text[u.range.start..region.start])
        };
        if let Some(i) = all.iter().position(whole) {
            return (all, Some(i));
        }
        let own = units::units(&self.text[region.clone()]);
        let mut unit = Unit {
            range: region.clone(),
            kind: own.first().map_or(Kind::Paragraph, |u| u.kind),
            depth: 0,
            task: None,
            number: None,
        };
        let empty = own.is_empty();
        if empty
            && !all
                .iter()
                .any(|u| overlap(&u.range, &region) || u.range.contains(&region.start))
        {
            let i = all.partition_point(|u| u.range.start < region.start);
            all.insert(i, unit);
            return (all, Some(i));
        }
        let mut out = units::units(&self.text[..region.start]);
        let at = out.len();
        let upto = units::units(&self.text[..region.end]);
        unit.depth = upto.last().map_or(0, |u| u.depth);
        out.push(unit);
        out.extend(
            units::units(&self.text[region.end..])
                .into_iter()
                .map(|mut u| {
                    u.range = u.range.start + region.end..u.range.end + region.end;
                    u.task = u.task.map(|t| Task {
                        at: t.at + region.end,
                        ..t
                    });
                    u
                }),
        );
        (out, Some(at))
    }

    /// Starts writing in unit `i`, or in an empty one if the note has none.
    pub fn begin(&mut self, i: usize, caret: Caret) {
        self.leave();
        let all = units::units(&self.text);
        let Some(unit) = all.get(i).or(all.last()) else {
            let end = self.text.len();
            self.select(end..end);
            self.region = Some(end..end);
            return;
        };
        let region = self.inner(unit);
        let at = match caret {
            Caret::Start => region.start,
            Caret::End => region.end,
        };
        self.region = Some(region);
        self.select(at..at);
    }

    /// Stops writing. An empty unit goes.
    pub fn leave(&mut self) {
        let Some(region) = self.region.clone() else {
            return;
        };
        if blank(&self.text[region.clone()]) {
            let all = units::units(&self.text);
            let next = all.partition_point(|u| u.range.start < region.start);
            let above = next.checked_sub(1).map(|i| &all[i]);
            let gap = above.map_or(0, |u| u.range.end)
                ..all.get(next).map_or(self.text.len(), |u| u.range.start);
            let want = match (above, all.get(next)) {
                (Some(a), Some(b)) if a.kind == Kind::Item && b.kind == Kind::Item => "\n",
                (Some(_), Some(_)) => "\n\n",
                (Some(_), None) if self.text.ends_with('\n') => "\n",
                _ => "",
            };
            if gap.start <= gap.end && self.text[gap.clone()] != *want {
                let caret = gap.start;
                self.edit(gap, want, caret);
                if let Some(step) = self.undo.last_mut() {
                    step.quiet = true;
                }
            }
        }
        self.region = None;
    }

    /// The text of the unit was changed to `value` by typing at `now`, in
    /// milliseconds.
    pub fn typed(&mut self, value: &str, selection: Range<usize>, now: u64) {
        let Some(region) = self.region.clone() else {
            return;
        };
        let old = &self.text[region.clone()];
        let same = |a: &str, b: &str| {
            let pairs = a.chars().zip(b.chars());
            pairs
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len_utf8())
                .sum::<usize>()
        };
        let head = same(old, value);
        let (old_rest, new_rest) = (&old[head..], &value[head..]);
        let pairs = old_rest.chars().rev().zip(new_rest.chars().rev());
        let tail: usize = pairs
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let range = region.start + head..region.end - tail;
        let new = &new_rest[..new_rest.len() - tail];
        if !range.is_empty() || !new.is_empty() {
            let joins = now.saturating_sub(self.typed_at) < PAUSE && !new.contains('\n');
            self.typed_at = now;
            let new = new.to_string();
            self.type_over(range, &new, joins);
        }
        self.region = Some(region.start..region.start + value.len());
        self.select(region.start + selection.start..region.start + selection.end);
        // Pasted paragraphs become units; writing goes on in the last.
        if units::units(value).len() > 1 {
            self.settle();
        }
    }

    /// Moves the caret or the selection.
    pub fn moved(&mut self, selection: Range<usize>) {
        if let Some(region) = &self.region {
            let start = region.start;
            self.select(start + selection.start..start + selection.end);
        }
    }

    /// Enter. False if it is a plain newline here.
    pub fn enter(&mut self) -> bool {
        let Some(region) = self.region.clone() else {
            return false;
        };
        let value = self.value().to_string();
        let (all, at) = self.units();
        let Some(at) = at else { return false };
        let selected = self.selection();
        let caret = selected.end;
        let indent = self.indent(region.start).to_string();
        match all[at].kind {
            Kind::Fence => {
                let mut lines = value.lines();
                let open = lines.next().unwrap_or_default();
                let sign = open.chars().next().unwrap_or('`');
                let fence: String = open.chars().take_while(|c| *c == sign).collect();
                let last = lines.last();
                if last.is_none() && caret == value.len() {
                    let text = format!("\n{indent}\n{indent}{fence}");
                    let caret = region.end + 1 + indent.len();
                    self.edit(region.end..region.end, &text, caret);
                    self.region = Some(region.start..region.end + text.len());
                    self.select(caret..caret);
                    return true;
                }
                let closed = last.is_some_and(|l| l.trim().starts_with(&fence));
                if !closed || caret != value.len() {
                    return false;
                }
                self.split(selected, &indent, "");
            }
            Kind::Table | Kind::Code => {
                // An empty line at the end leaves it.
                if caret != value.len() || !value.ends_with('\n') {
                    return false;
                }
                let end = value.trim_end().len();
                self.split(end..caret, &indent, "");
            }
            Kind::Item => {
                let start = prefix(&value);
                if blank(&value[start..]) {
                    if all[at].depth > 0 {
                        return self.tab(true);
                    }
                    self.end_list(&all, at);
                    return true;
                }
                let mark = units::marker(&value).unwrap_or("- ");
                let task = units::checkbox(&value[mark.len()..]).is_some();
                let mut mark = next_marker(mark);
                if task {
                    mark += "[ ] ";
                }
                let mut indent = indent;
                // Under an item with others in it, the new one goes first.
                let child = all.get(at + 1).filter(|u| u.depth > all[at].depth);
                if let Some(child) = child.filter(|u| u.kind == Kind::Item)
                    && caret == value.len()
                {
                    let inner = self.inner(child);
                    let source = &self.text[inner.clone()];
                    let sign = units::marker(source).unwrap_or("- ").trim_end();
                    mark = format!("{sign} ");
                    if child.task.is_some() {
                        mark += "[ ] ";
                    }
                    indent = self.indent(inner.start).to_string();
                }
                let above = at.checked_sub(1).map(|i| &all[i]);
                let loose = above.is_some_and(|u| {
                    u.kind == Kind::Item
                        && newlines(&self.text[u.range.end..all[at].range.start]) > 1
                });
                let newline = if loose { "\n\n" } else { "\n" };
                let from = selected.start.max(start);
                self.split_with(from..caret.max(start), &format!("{newline}{indent}{mark}"));
            }
            _ if blank(&value) => {}
            _ if caret == 0 => {
                let text = format!("\n\n{indent}");
                self.edit(region.start..region.start, &text, region.start);
                self.region = Some(region.start..region.start);
                self.select(region.start..region.start);
            }
            Kind::Quote if !blank(&value[caret..]) => {
                let rest = value[caret..].trim_start();
                let sign = if rest.starts_with('>') { "" } else { "> " };
                self.split(selected, &indent, sign);
            }
            _ => self.split(selected, &indent, ""),
        }
        true
    }

    /// Backspace. False if it deletes as usual.
    pub fn backspace(&mut self) -> bool {
        let Some(region) = self.region.clone() else {
            return false;
        };
        if self.selection != (region.start..region.start) {
            return false;
        }
        let (all, at) = self.units();
        let Some(at) = at else { return false };
        let raw = |kind: Kind| matches!(kind, Kind::Fence | Kind::Table | Kind::Code);
        let value = self.value();
        let Some(above) = at.checked_sub(1).map(|i| all[i].clone()) else {
            if blank(value)
                && let Some(below) = all.get(at + 1)
            {
                let end = below.range.start;
                self.edit(0..end, "", 0);
                self.settle_at(0);
            }
            return true;
        };
        let end = above.range.end;
        if blank(value) {
            self.edit(end..region.end, "", end);
        } else if raw(above.kind) || raw(all[at].kind) {
            return true;
        } else {
            let text = region.start + prefix(value);
            self.edit(end..text, "", end);
        }
        self.settle_at(end);
        true
    }

    /// Tab, or Shift-Tab if `out`. False if it is an indent as usual.
    pub fn tab(&mut self, out: bool) -> bool {
        let Some(region) = self.region.clone() else {
            return false;
        };
        let (all, at) = self.units();
        let Some(at) = at else { return false };
        let own = &all[at];
        match own.kind {
            Kind::Item => {}
            Kind::Fence | Kind::Table | Kind::Code => return false,
            _ => return true,
        }
        let column = |u: &Unit| self.indent(self.inner(u).start).len();
        let wanted = if out {
            own.depth.checked_sub(1)
        } else {
            Some(own.depth)
        };
        let above = all[..at]
            .iter()
            .rev()
            .take_while(|u| u.depth >= wanted.unwrap_or(0));
        let above = above.clone().find(|u| Some(u.depth) == wanted);
        let Some(above) = above.filter(|u| u.kind == Kind::Item) else {
            return true;
        };
        let old = self.indent(region.start).len();
        let new = match out {
            true => column(above),
            false => {
                let source = &self.text[self.inner(above)];
                column(above) + units::marker(source).map_or(2, str::len)
            }
        };
        // What is in the item moves with it.
        let inside = all[at + 1..].iter().take_while(|u| u.depth > own.depth);
        let end = inside.last().map_or(region.end, |u| u.range.end);
        let start = region.start - old;
        let moved: Vec<String> = self.text[start..end]
            .split('\n')
            .map(|line| {
                let space = line.len() - line.trim_start_matches([' ', '\t']).len();
                if blank(line) {
                    line.to_string()
                } else {
                    " ".repeat((space + new).saturating_sub(old)) + &line[space..]
                }
            })
            .collect();
        let selected = self.selection();
        let head = start + new;
        self.edit(start..end, &moved.join("\n"), head + selected.end);
        self.settle_at(head + selected.end);
        true
    }

    /// Goes on to the unit above or below. False at the ends of the note.
    pub fn step(&mut self, down: bool) -> bool {
        let (all, at) = self.units();
        let Some(at) = at else { return false };
        let target = if down {
            all.get(at + 1)
        } else {
            at.checked_sub(1).map(|i| &all[i])
        };
        let Some(target) = target else {
            return false;
        };
        let after = self.text.len() - target.range.start;
        self.leave();
        // Leaving may have closed a gap above the target.
        let start = if down {
            self.text.len() - after
        } else {
            target.range.start
        };
        let now = units::units(&self.text);
        let i = now.iter().position(|u| u.range.start >= start);
        self.begin(i.unwrap_or(0), if down { Caret::Start } else { Caret::End });
        true
    }

    pub fn undo(&mut self) -> bool {
        self.replay(true)
    }

    pub fn redo(&mut self) -> bool {
        self.replay(false)
    }

    /// Turns a checkbox over.
    pub fn tick(&mut self, task: Task) {
        let shown = self.text.get(task.at..task.at + 1);
        if !matches!(shown, Some(" " | "x" | "X")) {
            return;
        }
        let (region, selection) = (self.region.clone(), self.selection.clone());
        let mark = if task.done { " " } else { "x" };
        self.edit(task.at..task.at + 1, mark, task.at);
        (self.region, self.selection) = (region, selection);
    }

    // Saving and other people's changes.

    /// Whether there is something to save.
    pub fn dirty(&self) -> bool {
        self.text != *self.sent.as_ref().unwrap_or(&self.base)
    }

    /// Whether a save has not been answered.
    pub fn saving(&self) -> bool {
        self.sent.is_some()
    }

    /// The revision and the text to save, unless a save is on its way.
    pub fn save(&mut self) -> Option<(u64, String)> {
        if self.sent.is_some() || self.text == self.base {
            return None;
        }
        self.sent = Some(self.text.clone());
        Some((self.revision, self.text.clone()))
    }

    /// The save was answered. What the note is now follows in
    /// [`Draft::arrived`], as others may have changed it too.
    pub fn saved(&mut self, ok: bool) {
        match self.sent.take() {
            Some(sent) if ok => self.base = sent,
            sent => self.unsure = sent,
        }
    }

    /// The revision that [`Draft::text`] has taken in.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The note changed on the server. While a save is on its way the text is
    /// left alone, as it may be that save.
    pub fn arrived(&mut self, revision: u64, markdown: &str) {
        if self.sent.is_some() {
            return;
        }
        // The answer to a save was lost, not the save.
        if let Some(unsure) = self.unsure.take()
            && unsure == markdown
        {
            self.base = unsure;
        }
        let merged = merge::merge(&self.base, &self.text, markdown);
        let mut hit = false;
        for splice in &merged.splices {
            splice.apply(&mut self.text);
            self.clashes.retain(|c| !overlap(&c.mine, &splice.range));
            for clash in &mut self.clashes {
                clash.mine =
                    shift(clash.mine.start, splice, true)..shift(clash.mine.end, splice, false);
            }
            if let Some(region) = &mut self.region {
                hit |= overlap(region, &splice.range);
                // Lines put above it end in a newline, those below start with one.
                let above = splice.text.ends_with('\n');
                let was = region.start;
                let end = above && region.start == region.end;
                *region = shift(region.start, splice, above)..shift(region.end, splice, end);
                region.end = region.end.max(region.start);
                let caret = |at| shift(at, splice, above && at == was);
                self.selection = caret(self.selection.start)..caret(self.selection.end);
            }
            rebase(&mut self.undo, splice);
            rebase(&mut self.redo, splice);
        }
        for clash in merged.clashes {
            self.clashes
                .retain(|c| !overlap(&c.mine, &clash.mine) && c.mine != clash.mine);
            self.clashes.push(clash);
        }
        self.base = markdown.into();
        self.revision = revision;
        if hit {
            self.settle();
        }
    }

    /// The places others changed too, with their text.
    pub fn clashes(&self) -> &[Clash] {
        &self.clashes
    }

    /// Settles clash `i`: with their text, or by keeping mine.
    pub fn resolve(&mut self, i: usize, theirs: bool) {
        if i >= self.clashes.len() {
            return;
        }
        let clash = self.clashes.remove(i);
        if theirs {
            let caret = clash.mine.start + clash.theirs.len();
            let region = self.region.clone();
            let inside = region.is_some_and(|r| overlap(&r, &clash.mine) || r == clash.mine);
            self.edit(clash.mine, &clash.theirs, caret);
            if inside {
                self.settle_at(caret);
            }
        }
    }

    // Helpers.

    /// The range of `unit` without the indentation before it.
    fn inner(&self, unit: &Unit) -> Range<usize> {
        let source = &self.text[unit.range.clone()];
        let space = source.len() - source.trim_start_matches([' ', '\t']).len();
        unit.range.start + space..unit.range.end
    }

    /// The whitespace before `at` on its line.
    fn indent(&self, at: usize) -> &str {
        let line = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let before = &self.text[line..at];
        if blank(before) { before } else { "" }
    }

    fn select(&mut self, range: Range<usize>) {
        self.selection = range;
    }

    /// Writes on in the unit that has the caret.
    fn settle(&mut self) {
        self.settle_at(self.selection.end);
    }

    fn settle_at(&mut self, at: usize) {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        let all = units::units(&self.text);
        let unit = all
            .iter()
            .find(|u| u.range.start <= at && at <= u.range.end);
        let region = unit.map_or(at..at, |u| self.inner(u));
        let at = at.max(region.start);
        self.region = Some(region);
        self.select(at..at);
    }

    /// Replaces part of the text as one undo step.
    fn edit(&mut self, range: Range<usize>, text: &str, caret: usize) {
        let before = self.selection.end;
        let splice = Splice {
            range,
            text: text.into(),
        };
        let back = self.apply(&splice, before);
        if let Some(region) = &mut self.region {
            *region = shift(region.start, &splice, false)..shift(region.end, &splice, true);
        }
        self.redo.clear();
        self.undo.push(back);
        self.select(caret..caret);
    }

    /// Like [`Draft::edit`], joining the last step if it `joins`.
    fn type_over(&mut self, range: Range<usize>, text: &str, joins: bool) {
        let before = self.selection.end;
        let splice = Splice {
            range: range.clone(),
            text: text.into(),
        };
        let mut back = self.apply(&splice, before);
        back.typed = true;
        self.redo.clear();
        if joins && let Some(last) = self.undo.last_mut().filter(|s| s.typed) {
            let mine = last.splice.range.clone();
            if range.end == mine.end && range.start >= mine.start {
                last.splice.range.end = range.start + text.len();
                return;
            }
            if text.is_empty() && mine.is_empty() && range.end == mine.start {
                last.splice.range = range.start..range.start;
                last.splice.text.insert_str(0, &back.splice.text);
                return;
            }
        }
        self.undo.push(back);
    }

    /// Changes the text and returns what takes it back.
    fn apply(&mut self, splice: &Splice, caret: usize) -> Step {
        let old = self.text[splice.range.clone()].to_string();
        splice.apply(&mut self.text);
        for clash in &mut self.clashes {
            let mine = shift(clash.mine.start, splice, false)..shift(clash.mine.end, splice, true);
            clash.mine = mine.start..mine.end.max(mine.start);
        }
        let start = splice.range.start;
        Step {
            splice: Splice {
                range: start..start + splice.text.len(),
                text: old,
            },
            caret,
            typed: false,
            quiet: false,
        }
    }

    fn replay(&mut self, back: bool) -> bool {
        let mut done = false;
        loop {
            let from = if back { &mut self.undo } else { &mut self.redo };
            let Some(step) = from.pop() else { break };
            let after = step.splice.range.start + step.splice.text.len();
            let mut other = self.apply(&step.splice, after);
            other.quiet = step.quiet;
            let caret = if back { step.caret } else { after };
            if back {
                self.redo.push(other);
            } else {
                self.undo.push(other);
            }
            done = true;
            if self.region.is_some() {
                self.settle_at(caret);
            }
            let more = match back {
                true => step.quiet,
                false => self.redo.last().is_some_and(|s| s.quiet),
            };
            if !more {
                break;
            }
        }
        done
    }

    /// Splits the unit where `cut` of its text was: a new one after it.
    fn split(&mut self, cut: Range<usize>, indent: &str, sign: &str) {
        self.split_with(cut, &format!("\n\n{indent}{sign}"));
    }

    fn split_with(&mut self, cut: Range<usize>, between: &str) {
        let Some(region) = self.region.clone() else {
            return;
        };
        let value = &self.text[region.clone()];
        // The new unit does not start with the space after the last word.
        let spaces = value[cut.end..].len() - value[cut.end..].trim_start_matches(' ').len();
        let rest = blank(&value[cut.end..]);
        let mut text = between.to_string();
        let caret = region.start + cut.start + between.len();
        // An empty paragraph must not run on into what is below.
        let below = &self.text[region.end..];
        let gap = below.len() - below.trim_start().len();
        if rest && between.starts_with("\n\n") && gap < below.len() && newlines(&below[..gap]) < 2 {
            text.push('\n');
        }
        let end = region.start + cut.end + spaces;
        let tail = region.end - end;
        self.edit(region.start + cut.start..end, &text, caret);
        let start = caret - between.trim_start().len();
        self.region = Some(start..caret + tail);
        self.select(caret..caret);
    }

    /// An empty item at the top level becomes a paragraph after the list.
    fn end_list(&mut self, all: &[Unit], at: usize) {
        let Some(region) = self.region.clone() else {
            return;
        };
        let above = at.checked_sub(1).map(|i| all[i].range.end);
        let below = all.get(at + 1).map(|u| u.range.start);
        let gap = |text: &str| match newlines(text) {
            0 | 1 => "\n\n".to_string(),
            _ => text.to_string(),
        };
        let start = above.unwrap_or(0);
        let head = above.map_or(String::new(), |end| gap(&self.text[end..region.start]));
        let caret = start + head.len();
        let (end, tail) = match below {
            Some(below) => (below, gap(&self.text[region.end..below])),
            None => (region.end, String::new()),
        };
        self.edit(start..end, &(head + &tail), caret);
        self.region = Some(caret..caret);
        self.select(caret..caret);
    }
}

/// Lets steps be taken after someone else's `splice`. The steps from the first
/// that it touches on are lost.
fn rebase(steps: &mut Vec<Step>, splice: &Splice) {
    let mut other = splice.clone();
    for i in (0..steps.len()).rev() {
        let step = &mut steps[i];
        let own = step.splice.clone();
        if overlap(&own.range, &other.range) {
            steps.drain(..=i);
            return;
        }
        let ahead = other.range.end <= own.range.start && other.range != own.range;
        let moved = |at: usize| {
            if ahead {
                at - other.range.len() + other.text.len()
            } else {
                at
            }
        };
        step.splice.range = moved(own.range.start)..moved(own.range.end);
        let back = |at: usize| {
            if ahead {
                at
            } else {
                at - own.range.len() + own.text.len()
            }
        };
        other.range = back(other.range.start)..back(other.range.end);
        step.caret = shift(step.caret, &other, ahead);
    }
}

#[cfg(test)]
mod tests;
