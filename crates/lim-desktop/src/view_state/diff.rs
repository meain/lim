//! A review's diff as one continuous document: sections (walkthrough steps,
//! folders or turns), their files, the lines and what hangs under them.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use lim_core::Replica;
use lim_proto::*;

use super::review_doc;

/// Context lines git leaves around a change.
const CONTEXT: usize = 3;

/// One line of a diff.
#[derive(Clone, PartialEq, Debug)]
pub struct CodeLine {
    /// Index into [`Doc::files`].
    pub file: usize,
    pub path: String,
    /// In the old file; `None` for an added line.
    pub old: Option<u32>,
    /// In the new file; `None` for a removed line.
    pub new: Option<u32>,
    pub kind: LineKind,
    pub text: String,
    /// The bytes that differ from the line it replaced or was replaced by.
    pub words: Option<Range<usize>>,
}

impl CodeLine {
    /// The number a comment on it records.
    pub fn number(&self) -> u32 {
        self.new.or(self.old).unwrap_or(0)
    }

    pub fn side(&self) -> DiffSide {
        if self.kind == LineKind::Remove {
            DiffSide::Old
        } else {
            DiffSide::New
        }
    }
}

/// Where the cursor is, in terms that survive folding, unfolding and new
/// changes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum At {
    /// The header of a folded file.
    File { section: usize, path: String },
    Line {
        section: usize,
        path: String,
        old: Option<u32>,
        new: Option<u32>,
    },
    /// A comment whose lines are gone.
    Outdated(CommentId),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Row {
    /// Heads the list of comments on lines that have changed.
    OutdatedHead,
    Outdated(CommentId),
    Section(usize),
    File(usize),
    /// Unchanged lines left out: the file's `n`th gap, and how many lines if
    /// that is known.
    Gap {
        file: usize,
        n: usize,
        hidden: Option<u32>,
    },
    /// Index into [`Doc::lines`].
    Line(usize),
    /// A binary file or a bare rename.
    NoText(usize),
}

#[derive(Clone, PartialEq, Debug)]
pub struct File {
    pub path: String,
    pub change: FileChange,
    pub hash: String,
    pub section: usize,
    pub added: usize,
    pub removed: usize,
    pub comments: usize,
    pub viewed: bool,
    pub folded: bool,
    /// Its header.
    pub row: usize,
    /// Its first stop, if it has any.
    pub stop: Option<usize>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Section {
    /// Empty when there is nothing to say: one unnamed group.
    pub title: String,
    pub why: String,
    /// Other agents whose edits may be in this turn.
    pub shared_with: Vec<NodeId>,
    pub row: usize,
}

#[derive(Default, Debug)]
pub struct Doc {
    pub rows: Vec<Row>,
    pub lines: Vec<CodeLine>,
    pub files: Vec<File>,
    pub sections: Vec<Section>,
    /// Rows the cursor can be on, in order.
    pub stops: Vec<usize>,
    /// Stops where a run of changed lines starts.
    pub changes: Vec<usize>,
    /// Comments by the line (index into `lines`) they are shown under.
    pub threads: HashMap<usize, Vec<CommentId>>,
    /// Lines (indexes into `lines`) that have a comment.
    pub commented: HashSet<usize>,
    pub outdated: Vec<CommentId>,
    /// Files whose text is needed to show what is asked for.
    pub wanted: Vec<String>,
}

/// What of a column's state shapes the document.
pub struct Shape<'a> {
    /// 2 for the changes, 3 for the turns.
    pub tab: usize,
    pub folded: &'a HashMap<String, bool>,
    pub unfolded: &'a HashSet<(String, usize)>,
}

struct Group<'a> {
    title: String,
    why: String,
    shared_with: Vec<NodeId>,
    files: Vec<&'a FileDiff>,
}

/// The files up for review: the server's diff since the last accept, or failing
/// that whatever the written review or the turns hold.
fn current<'a>(replica: &'a Replica, node: &NodeId) -> Vec<&'a FileDiff> {
    if let Some(changes) = replica.content(node).and_then(|c| c.changes()) {
        return changes.files.iter().collect();
    }
    let steps = review_doc(replica, node).map_or(&[][..], |d| &d.steps);
    let turns = replica.content(node).map_or(&[][..], |c| c.turns());
    let mut files: Vec<&FileDiff> = steps.iter().flat_map(|s| &s.files).collect();
    if files.is_empty() {
        files = turns.iter().flat_map(|t| &t.files).collect();
    }
    let mut seen = HashSet::new();
    files.retain(|f| seen.insert(f.path.as_str()));
    files
}

fn groups<'a>(replica: &'a Replica, node: &NodeId, tab: usize) -> Vec<Group<'a>> {
    if tab == 3 {
        let turns = replica.content(node).map_or(&[][..], |c| c.turns());
        return turns
            .iter()
            .enumerate()
            .map(|(i, t)| Group {
                title: format!("Turn {}: {}", i + 1, t.prompt),
                why: t.summary.clone().unwrap_or_default(),
                shared_with: t.shared_with.clone(),
                files: t.files.iter().collect(),
            })
            .collect();
    }
    let group = |title: String, why: String, files| Group {
        title,
        why,
        shared_with: Vec::new(),
        files,
    };
    let mut left = current(replica, node);
    let steps = review_doc(replica, node).map_or(&[][..], |d| &d.steps);
    let mut groups = Vec::new();
    for step in steps {
        let mut files = Vec::new();
        for wanted in &step.files {
            if let Some(i) = left.iter().position(|f| f.path == wanted.path) {
                files.push(left.remove(i));
            }
        }
        if !files.is_empty() {
            groups.push(group(step.title.clone(), step.reason.clone(), files));
        }
    }
    if !groups.is_empty() {
        if !left.is_empty() {
            let why = "Not in the written walkthrough.".to_owned();
            groups.push(group("Other changes".into(), why, left));
        }
        return groups;
    }
    // No walkthrough: by folder.
    let folder = |f: &FileDiff| {
        f.path
            .rsplit_once('/')
            .map_or(String::new(), |(dir, _)| format!("{dir}/"))
    };
    left.sort_by_key(|f| (folder(f), f.path.clone()));
    let mut groups: Vec<Group> = Vec::new();
    for file in left {
        let title = folder(file);
        match groups.last_mut() {
            Some(g) if g.title == title => g.files.push(file),
            _ => groups.push(group(title, String::new(), vec![file])),
        }
    }
    groups
}

/// The changed middle of two lines that replace one another, or `None` if they
/// have too little in common for it to say anything.
fn words(a: &str, b: &str) -> Option<(Range<usize>, Range<usize>)> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut head: usize = a
        .chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len_utf8())
        .sum();
    // Not from the middle of a word.
    while a[..head].chars().next_back().is_some_and(word)
        && (a[head..].chars().next().is_some_and(word)
            || b[head..].chars().next().is_some_and(word))
    {
        head -= a[..head].chars().next_back().map_or(0, char::len_utf8);
    }
    let mut tail: usize = a[head..]
        .chars()
        .rev()
        .zip(b[head..].chars().rev())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len_utf8())
        .sum();
    while a[a.len() - tail..].chars().next().is_some_and(word)
        && (a[..a.len() - tail].chars().next_back().is_some_and(word)
            || b[..b.len() - tail].chars().next_back().is_some_and(word))
    {
        tail -= a[a.len() - tail..].chars().next().map_or(0, char::len_utf8);
    }
    let common = a[..head].trim().len() + a[a.len() - tail..].trim().len();
    (common > 1).then(|| (head..a.len() - tail, head..b.len() - tail))
}

/// Marks what differs in each removed line and the added line that replaced it.
fn mark_words(lines: &mut [CodeLine]) {
    let mut at = 0;
    while at < lines.len() {
        let removed = lines[at..]
            .iter()
            .take_while(|l| l.kind == LineKind::Remove)
            .count();
        if removed == 0 {
            at += 1;
            continue;
        }
        let added = lines[at + removed..]
            .iter()
            .take_while(|l| l.kind == LineKind::Add)
            .count();
        for i in 0..removed.min(added) {
            let (old, new) = (at + i, at + removed + i);
            if let Some((a, b)) = words(&lines[old].text, &lines[new].text) {
                lines[old].words = (!a.is_empty()).then_some(a);
                lines[new].words = (!b.is_empty()).then_some(b);
            }
        }
        at += removed + added;
    }
}

/// The lines of a comment's anchor among `lines`, as indexes into them.
fn find(lines: &[CodeLine], anchor: &Anchor) -> Option<Range<usize>> {
    let Anchor::Line {
        line, quote, side, ..
    } = anchor
    else {
        return None;
    };
    let quoted: Vec<&str> = quote.split('\n').collect();
    let starts = |l: &CodeLine| match side {
        Some(DiffSide::Old) => l.old == Some(*line),
        Some(DiffSide::New) => l.new == Some(*line),
        None => l.number() == *line,
    };
    (0..lines.len()).find_map(|i| {
        let here = lines.get(i..i + quoted.len())?;
        let same = starts(&here[0]) && here.iter().zip(&quoted).all(|(l, q)| l.text == *q);
        same.then_some(i..i + quoted.len())
    })
}

/// Unresolved comments on lines of code, oldest first.
pub fn line_comments<'a>(replica: &'a Replica, node: &NodeId) -> Vec<&'a Comment> {
    let all = replica.content(node).map_or(&[][..], |c| c.comments());
    all.iter()
        .filter(|c| !c.resolved && matches!(c.anchor, Anchor::Line { .. }))
        .collect()
}

/// Comments waiting to be sent with the verdict.
pub fn unsent<'a>(replica: &'a Replica, node: &NodeId) -> Vec<&'a Comment> {
    let mut comments = line_comments(replica, node);
    comments.retain(|c| !c.sent && c.author == Actor::User);
    comments
}

fn path_of(anchor: &Anchor) -> &str {
    match anchor {
        Anchor::Line { path, .. } => path,
        Anchor::Text { .. } | Anchor::Page { .. } => "",
    }
}

impl Doc {
    pub fn build(replica: &Replica, node: &NodeId, shape: &Shape) -> Self {
        let content = replica.content(node);
        let viewed = content.map(|c| c.viewed());
        let comments = line_comments(replica, node);
        let mut doc = Doc::default();
        let mut placed: HashSet<&CommentId> = HashSet::new();
        // Comments that may still be found once their file is loaded.
        let mut pending: HashSet<&CommentId> = HashSet::new();
        for group in groups(replica, node, shape.tab) {
            let section = doc.sections.len();
            doc.sections.push(Section {
                title: group.title,
                why: group.why,
                shared_with: group.shared_with,
                row: doc.rows.len(),
            });
            if !doc.sections[section].title.is_empty() {
                doc.rows.push(Row::Section(section));
            }
            for diff in group.files {
                let file = doc.files.len();
                let marked =
                    shape.tab == 2 && viewed.and_then(|v| v.get(&diff.path)) == Some(&diff.hash);
                let folded = *shape.folded.get(&diff.path).unwrap_or(&marked);
                let count = |kind| {
                    let lines = diff.hunks.iter().flat_map(|h| &h.lines);
                    lines.filter(|l| l.kind == kind).count()
                };
                let mine: Vec<&&Comment> = comments
                    .iter()
                    .filter(|c| path_of(&c.anchor) == diff.path)
                    .collect();
                doc.files.push(File {
                    path: diff.path.clone(),
                    change: diff.change,
                    hash: diff.hash.clone(),
                    section,
                    added: count(LineKind::Add),
                    removed: count(LineKind::Remove),
                    comments: mine.len(),
                    viewed: marked,
                    folded,
                    row: doc.rows.len(),
                    stop: None,
                });
                doc.rows.push(Row::File(file));
                // The whole file is the server's, as the changes end it: a
                // turn's diff may be older.
                let text = content
                    .and_then(|c| c.file(&diff.path))
                    .filter(|_| shape.tab == 2);
                let start = doc.lines.len();
                let mut rows = Vec::new();
                doc.body(file, diff, shape, text, &mine, &mut rows, &mut pending);
                let end = doc.lines.len();
                mark_words(&mut doc.lines[start..end]);
                for c in &mine {
                    if placed.contains(&c.id) {
                        continue;
                    }
                    if let Some(found) = find(&doc.lines[start..end], &c.anchor) {
                        placed.insert(&c.id);
                        let last = start + found.end - 1;
                        doc.threads.entry(last).or_default().push(c.id.clone());
                        doc.commented.extend(found.map(|i| start + i));
                    }
                }
                if folded {
                    doc.files[file].stop = Some(doc.stops.len());
                    doc.stops.push(doc.files[file].row);
                    // A folded file keeps no lines.
                    doc.lines.truncate(start);
                    doc.threads.retain(|i, _| *i < start);
                    doc.commented.retain(|i| *i < start);
                    continue;
                }
                let mut last_line: Option<usize> = None;
                for row in rows {
                    if let Row::Line(i) = row {
                        let stop = doc.stops.len();
                        doc.files[file].stop.get_or_insert(stop);
                        let changed = doc.lines[i].kind != LineKind::Context;
                        let after =
                            last_line.is_none_or(|p| doc.lines[p].kind == LineKind::Context);
                        if changed && after {
                            doc.changes.push(stop);
                        }
                        doc.stops.push(doc.rows.len());
                        last_line = Some(i);
                    } else {
                        last_line = None;
                    }
                    doc.rows.push(row);
                }
            }
        }
        if shape.tab == 2 {
            doc.outdated = comments
                .iter()
                .filter(|c| !placed.contains(&c.id) && !pending.contains(&c.id))
                .map(|c| c.id.clone())
                .collect();
        }
        doc.put_outdated_first();
        doc
    }

    /// The rows under a file's header.
    #[allow(clippy::too_many_arguments)]
    fn body<'a>(
        &mut self,
        file: usize,
        diff: &FileDiff,
        shape: &Shape,
        text: Option<&Arc<Vec<String>>>,
        comments: &[&&'a Comment],
        rows: &mut Vec<Row>,
        pending: &mut HashSet<&'a CommentId>,
    ) {
        if diff.hunks.is_empty() {
            rows.push(Row::NoText(file));
            return;
        }
        // Only a file that was there before has lines the diff leaves out.
        let gaps =
            shape.tab == 2 && matches!(diff.change, FileChange::Modified | FileChange::Renamed);
        // The next new and old line numbers not yet shown.
        let (mut new_at, mut old_at) = (1u32, 1u32);
        for (n, hunk) in diff.hunks.iter().enumerate() {
            if gaps && hunk.new_start > new_at {
                let range = new_at..hunk.new_start;
                self.gap(
                    file, n, diff, shape, text, range, old_at, comments, rows, pending,
                );
            }
            let (mut old, mut new) = (hunk.old_start, hunk.new_start);
            for l in &hunk.lines {
                let (o, w) = match l.kind {
                    LineKind::Add => (None, Some(new)),
                    LineKind::Remove => (Some(old), None),
                    LineKind::Context => (Some(old), Some(new)),
                };
                old += u32::from(o.is_some());
                new += u32::from(w.is_some());
                rows.push(Row::Line(self.lines.len()));
                self.lines.push(CodeLine {
                    file,
                    path: diff.path.clone(),
                    old: o,
                    new: w,
                    kind: l.kind,
                    text: l.text.clone(),
                    words: None,
                });
            }
            (old_at, new_at) = (old, new);
        }
        if !gaps {
            return;
        }
        // Whether there is more below is only certain with the text in hand.
        let trailing = diff.hunks.last().map_or(0, |h| {
            let tail = h.lines.iter().rev();
            tail.take_while(|l| l.kind == LineKind::Context).count()
        });
        let total = text.map(|t| t.len() as u32);
        let more = total.map_or(trailing >= CONTEXT, |t| t >= new_at);
        if more {
            let end = total.map_or(u32::MAX, |t| t + 1);
            let n = diff.hunks.len();
            self.gap(
                file,
                n,
                diff,
                shape,
                text,
                new_at..end,
                old_at,
                comments,
                rows,
                pending,
            );
        }
    }

    /// A run of unchanged lines, `range` in new line numbers: shown if unfolded
    /// or commented on, and otherwise a row that says so.
    #[allow(clippy::too_many_arguments)]
    fn gap<'a>(
        &mut self,
        file: usize,
        n: usize,
        diff: &FileDiff,
        shape: &Shape,
        text: Option<&Arc<Vec<String>>>,
        range: Range<u32>,
        old_at: u32,
        comments: &[&&'a Comment],
        rows: &mut Vec<Row>,
        pending: &mut HashSet<&'a CommentId>,
    ) {
        let commented: Vec<&&&Comment> = comments
            .iter()
            .filter(|c| {
                matches!(&c.anchor, Anchor::Line { line, side, .. }
                    if *side != Some(DiffSide::Old) && range.contains(line))
            })
            .collect();
        let open = !commented.is_empty() || shape.unfolded.contains(&(diff.path.clone(), n));
        if open && text.is_none() {
            self.wanted.push(diff.path.clone());
            pending.extend(commented.iter().map(|c| &c.id));
        }
        match text.filter(|_| open) {
            Some(text) => {
                let end = range.end.min(text.len() as u32 + 1);
                for new in range.start..end {
                    rows.push(Row::Line(self.lines.len()));
                    self.lines.push(CodeLine {
                        file,
                        path: diff.path.clone(),
                        old: Some(old_at + (new - range.start)),
                        new: Some(new),
                        kind: LineKind::Context,
                        text: text[new as usize - 1].clone(),
                        words: None,
                    });
                }
            }
            None => rows.push(Row::Gap {
                file,
                n,
                hidden: (range.end != u32::MAX).then(|| range.end - range.start),
            }),
        }
    }

    /// Moves the outdated comments to the top, as stops.
    fn put_outdated_first(&mut self) {
        if self.outdated.is_empty() {
            return;
        }
        let mut head = vec![Row::OutdatedHead];
        head.extend(self.outdated.iter().cloned().map(Row::Outdated));
        let by = head.len();
        let added = self.outdated.len();
        for stop in &mut self.stops {
            *stop += by;
        }
        self.stops.splice(0..0, 1..by);
        for stop in &mut self.changes {
            *stop += added;
        }
        for f in &mut self.files {
            f.row += by;
            f.stop = f.stop.map(|s| s + added);
        }
        for s in &mut self.sections {
            s.row += by;
        }
        self.rows.splice(0..0, head);
    }

    /// The section a row is in: that of the last file at or before it.
    fn section_of(&self, row: usize) -> usize {
        let before = self.files.iter().take_while(|f| f.row <= row);
        before.last().map_or(0, |f| f.section)
    }

    /// The file a stop is in.
    pub fn file_at(&self, stop: usize) -> Option<usize> {
        match self.rows.get(*self.stops.get(stop)?)? {
            Row::File(f) => Some(*f),
            Row::Line(i) => Some(self.lines[*i].file),
            _ => None,
        }
    }

    pub fn line_at(&self, stop: usize) -> Option<&CodeLine> {
        match self.rows.get(*self.stops.get(stop)?)? {
            Row::Line(i) => self.lines.get(*i),
            _ => None,
        }
    }

    pub fn at(&self, stop: usize) -> Option<At> {
        let row = *self.stops.get(stop)?;
        Some(match self.rows.get(row)? {
            Row::Outdated(id) => At::Outdated(id.clone()),
            Row::File(f) => At::File {
                section: self.files[*f].section,
                path: self.files[*f].path.clone(),
            },
            Row::Line(i) => {
                let l = &self.lines[*i];
                At::Line {
                    section: self.section_of(row),
                    path: l.path.clone(),
                    old: l.old,
                    new: l.new,
                }
            }
            _ => return None,
        })
    }

    /// The stop `at` names, or the nearest thing to it: the first stop for
    /// nothing, the file for a line that is gone.
    pub fn resolve(&self, at: Option<&At>) -> usize {
        let Some(at) = at else {
            // The first line of code, past any outdated comments.
            return self.outdated.len().min(self.stops.len().saturating_sub(1));
        };
        let exact = (0..self.stops.len()).find(|s| self.at(*s).as_ref() == Some(at));
        if let Some(stop) = exact {
            return stop;
        }
        let (section, path) = match at {
            At::File { section, path } | At::Line { section, path, .. } => (*section, path),
            At::Outdated(_) => return 0,
        };
        let same = |f: &&File| f.path == *path;
        let file = self
            .files
            .iter()
            .find(|f| same(f) && f.section == section)
            .or_else(|| self.files.iter().find(same));
        file.and_then(|f| f.stop).unwrap_or(0)
    }

    /// The comments under the cursor: those whose lines include it.
    pub fn comments_at(&self, replica: &Replica, node: &NodeId, stop: usize) -> Option<CommentId> {
        match self.rows.get(*self.stops.get(stop)?)? {
            Row::Outdated(id) => Some(id.clone()),
            Row::Line(i) => {
                if let Some(id) = self.threads.get(i).and_then(|t| t.first()) {
                    return Some(id.clone());
                }
                let file = self.lines[*i].file;
                let start = self.lines.iter().position(|l| l.file == file)?;
                let end = start
                    + self.lines[start..]
                        .iter()
                        .take_while(|l| l.file == file)
                        .count();
                line_comments(replica, node)
                    .into_iter()
                    .filter(|c| path_of(&c.anchor) == self.lines[*i].path)
                    .find(|c| {
                        find(&self.lines[start..end], &c.anchor)
                            .is_some_and(|r| r.contains(&(i - start)))
                    })
                    .map(|c| c.id.clone())
            }
            _ => None,
        }
    }

    /// Stops that have a comment to go to.
    pub fn comment_stops(&self) -> Vec<usize> {
        (0..self.stops.len())
            .filter(|s| match &self.rows[self.stops[*s]] {
                Row::Outdated(_) => true,
                Row::Line(i) => self.threads.contains_key(i),
                _ => false,
            })
            .collect()
    }

    /// The gap to open from `stop`: the nearest one above it in its file, else
    /// the nearest below.
    pub fn gap_near(&self, stop: usize) -> Option<(String, usize)> {
        let row = *self.stops.get(stop)?;
        let file = self.file_at(stop)?;
        let of = |r: &Row| match r {
            Row::Gap { file: f, n, .. } if *f == file => Some(*n),
            _ => None,
        };
        let above = self.rows[..row].iter().rev().find_map(of);
        let n = above.or_else(|| self.rows[row..].iter().find_map(of))?;
        Some((self.files[file].path.clone(), n))
    }
}
