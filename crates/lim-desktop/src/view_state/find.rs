//! Searching the tree by title. The rows stay where they are: the cursor jumps
//! between those that match and the rest are dimmed.

use std::ops::Range;

use super::*;

#[derive(Clone, PartialEq, Debug)]
pub struct Find {
    pub query: String,
    /// The node the cursor was on, where looking starts.
    from: Option<NodeId>,
}

/// Where the words of `query` are in `title`, ignoring case. None unless every
/// word is there.
pub fn hits(title: &str, query: &str) -> Option<Vec<Range<usize>>> {
    // Lowercasing can change lengths, so each byte says which character it was.
    let mut low = String::new();
    let mut of = Vec::new();
    for (at, c) in title.char_indices() {
        for l in c.to_lowercase() {
            low.push(l);
            of.extend(std::iter::repeat_n(at..at + c.len_utf8(), l.len_utf8()));
        }
    }
    let mut found = Vec::new();
    for word in query.to_lowercase().split_whitespace() {
        let before = found.len();
        found.extend(
            low.match_indices(word)
                .map(|(i, m)| of[i].start..of[i + m.len() - 1].end),
        );
        if found.len() == before {
            return None;
        }
    }
    found.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in found {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    (!merged.is_empty()).then_some(merged)
}

impl ViewState {
    /// Takes the keyboard to the tree and starts looking from its cursor.
    pub fn open_find(&mut self, replica: &Replica) {
        self.focus_tree();
        self.dashboard = false;
        let from = self.items(replica).get(self.cur).cloned();
        self.find = Some(Find {
            query: String::new(),
            from,
        });
    }

    /// Every row that matches, folded away or not, in tree order, and where
    /// looking starts among them.
    fn matches<'a>(&self, replica: &'a Replica) -> (Vec<&'a NodeId>, usize) {
        let Some(find) = &self.find else {
            return Default::default();
        };
        let unfolded = Self {
            show_archived: self.show_archived,
            ..Self::default()
        };
        let mut start = 0;
        let mut passed = false;
        let mut out = Vec::new();
        for (_, n) in unfolded.visible(replica) {
            if !passed && find.from.as_ref() == Some(&n.id) {
                passed = true;
                start = out.len();
            }
            if hits(&n.title, &find.query).is_some() {
                out.push(&n.id);
            }
        }
        // Past the last one is the first again.
        let start = if start < out.len() { start } else { 0 };
        (out, start)
    }

    /// Which match the cursor is on, counted from one, and how many there are.
    pub fn find_count(&self, replica: &Replica) -> (Option<usize>, usize) {
        let (matches, _) = self.matches(replica);
        let at = self.items(replica).get(self.cur).cloned();
        let on = matches.iter().position(|id| Some(*id) == at.as_ref());
        (on.map(|i| i + 1), matches.len())
    }

    /// Puts the cursor on a row, unfolding down to it.
    fn jump(&mut self, id: &NodeId, replica: &Replica) {
        let path = replica.path(id);
        for parent in &path[..path.len().saturating_sub(1)] {
            self.closed.remove(&parent.id);
        }
        self.put_cursor(id, replica);
    }

    /// Jumps to the first match from where looking started.
    pub fn find_typed(&mut self, query: &str, replica: &Replica) {
        let Some(find) = &mut self.find else {
            return;
        };
        find.query = query.to_owned();
        let from = find.from.clone();
        let (matches, start) = self.matches(replica);
        if let Some(id) = matches.get(start).copied().cloned() {
            self.jump(&id, replica);
        } else if let Some(from) = from {
            self.put_cursor(&from, replica);
        }
    }

    /// Jumps to the next match, or the one before, going round.
    pub fn find_step(&mut self, down: bool, replica: &Replica) {
        let (matches, start) = self.matches(replica);
        let len = matches.len();
        if len == 0 {
            return;
        }
        let at = self.items(replica).get(self.cur).cloned();
        let to = match matches.iter().position(|id| Some(*id) == at.as_ref()) {
            Some(i) => (i + if down { 1 } else { len - 1 }) % len,
            None => start,
        };
        let id = matches[to].clone();
        self.jump(&id, replica);
    }
}
