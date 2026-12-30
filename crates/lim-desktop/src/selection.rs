//! Text selection across chat messages.
//!
//! gpui-kit's window selection only covers text that is painted, so in a virtualized
//! transcript it is lost as soon as a selected message scrolls away. This one is kept as
//! offsets into the messages' markdown source, which do not depend on what is on screen.

use std::ops::Range;

use lim_proto::{Item, ItemBody};

use crate::view_state::Col;

/// Message index and byte offset into its source.
pub type Pos = (usize, usize);

#[derive(Clone, PartialEq, Debug)]
pub struct Selection {
    pub chat: Col,
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    fn ends(&self) -> (Pos, Pos) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// The selected part of message `ix`, which is `len` bytes long.
    pub fn range_in(&self, ix: usize, len: usize) -> Option<Range<usize>> {
        let ((first, from), (last, to)) = self.ends();
        if ix < first || ix > last {
            return None;
        }
        let start = if ix == first { from.min(len) } else { 0 };
        let end = if ix == last { to.min(len) } else { len };
        (start < end).then_some(start..end)
    }

    /// What goes on the clipboard: the markdown source of the selection.
    pub fn text(&self, items: &[Item], hidden: impl Fn(usize) -> bool) -> String {
        let ((first, _), (last, _)) = self.ends();
        (first..=last.min(items.len().saturating_sub(1)))
            .filter(|&ix| !hidden(ix))
            .filter_map(|ix| {
                let body = &items[ix].body;
                let range = self.range_in(ix, body.text().len())?;
                let part = body.text().get(range)?;
                Some(match body {
                    ItemBody::Tool(_) => format!("▸ {part}"),
                    _ => part.to_string(),
                })
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view_state::View;
    use lim_proto::{Role, Timestamp};

    fn msg(text: &str) -> Item {
        Item {
            id: text.into(),
            turn: None,
            at: Timestamp(0),
            body: ItemBody::Message {
                role: Role::Agent,
                text: text.into(),
            },
            job: None,
        }
    }

    #[test]
    fn copies_partial_ends_and_whole_middle_in_either_direction() {
        let msgs = [msg("hello world"), msg("middle"), msg("the end")];
        let forward = Selection {
            chat: Col {
                node: "a1".into(),
                view: View::Main,
            },
            anchor: (0, 6),
            head: (2, 3),
        };
        assert_eq!(forward.text(&msgs, |_| false), "world\n\nmiddle\n\nthe");
        let back = Selection {
            chat: Col {
                node: "a1".into(),
                view: View::Main,
            },
            anchor: (2, 3),
            head: (0, 6),
        };
        assert_eq!(back.text(&msgs, |_| false), forward.text(&msgs, |_| false));
        assert_eq!(forward.text(&msgs, |ix| ix == 1), "world\n\nthe");
        assert_eq!(forward.range_in(3, 9), None);
    }
}
