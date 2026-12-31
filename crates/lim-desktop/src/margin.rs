//! A note's units, and which of them its open comments are beside.

use lim_core::Replica;
use lim_core::units::{self, Unit};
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
        Anchor::Text { start, quote, .. } => units::place(markdown, units, quote, *start),
        Anchor::Line { .. } | Anchor::Page { .. } => None,
    }
}
