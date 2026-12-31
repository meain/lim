//! What is open, kept in a file beside the data so that a restart changes
//! nothing on screen. View state is the client's own: the server never sees it.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use lim_core::Replica;
use lim_proto::NodeId;
use serde::{Deserialize, Serialize};

use crate::ui::letters::{Edits, node_of};
use crate::view_state::{Col, View, ViewState};

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    columns: Vec<Column>,
    /// The column with the keyboard; `None` for the tree.
    focus: Option<usize>,
    /// The column widened to the whole strip.
    wide: Option<usize>,
    collapsed: Vec<NodeId>,
    details: bool,
    show_archived: bool,
    show_snoozed: bool,
    asleep: HashSet<NodeId>,
    woken: HashSet<NodeId>,
    tree_width: Option<u32>,
    /// Kept, so that what happens while the window is closed is marked too.
    known: Option<HashMap<NodeId, u64>>,
    unseen: HashSet<NodeId>,
    letters: Edits,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct Column {
    node: NodeId,
    review: bool,
}

impl Saved {
    pub fn of(view: &ViewState) -> Self {
        let mut collapsed: Vec<_> = view.closed.iter().cloned().collect();
        collapsed.sort_by_key(ToString::to_string);
        // A subagent's column is not kept: its job may be gone by then.
        let kept: Vec<_> = view
            .cols
            .iter()
            .filter(|c| !matches!(c.view, View::Job(_)))
            .collect();
        let index = |c: &Col| kept.iter().position(|k| *k == c);
        Self {
            columns: kept
                .iter()
                .map(|c| Column {
                    node: c.node.clone(),
                    review: c.view == View::Review,
                })
                .collect(),
            focus: view.act.and_then(|a| index(view.cols.get(a)?)),
            wide: view.wide.as_ref().and_then(index),
            collapsed,
            details: view.details,
            show_archived: view.show_archived,
            show_snoozed: view.show_snoozed,
            asleep: view.asleep.clone(),
            woken: view.woken.clone(),
            tree_width: view.tree_width,
            known: view.known.clone(),
            unseen: view.unseen.clone(),
            letters: view.letters.clone(),
        }
    }

    /// Puts it back, leaving out what no longer exists.
    pub fn restore(&self, view: &mut ViewState, replica: &Replica) {
        let col = |c: &Column| Col {
            node: c.node.clone(),
            view: if c.review { View::Review } else { View::Main },
        };
        let exists = |c: &&Column| replica.node(&c.node).is_some();
        view.cols = self.columns.iter().filter(exists).map(col).collect();
        let at = |i: Option<usize>| {
            let wanted = col(self.columns.get(i?)?);
            view.cols.iter().position(|c| *c == wanted)
        };
        let (focus, wide) = (at(self.focus), at(self.wide));
        view.act = focus;
        view.wide = wide.map(|i| view.cols[i].clone());
        view.closed = self
            .collapsed
            .iter()
            .filter(|n| replica.node(n).is_some())
            .cloned()
            .collect();
        view.details = self.details;
        view.show_archived = self.show_archived;
        view.show_snoozed = self.show_snoozed;
        view.asleep.clone_from(&self.asleep);
        view.woken.clone_from(&self.woken);
        view.tree_width = self.tree_width;
        view.known.clone_from(&self.known);
        view.unseen.clone_from(&self.unseen);
        let mut letters = self.letters.clone();
        Arc::make_mut(&mut letters).retain(|key, _| replica.node(&node_of(key).into()).is_some());
        view.letters = letters;
        view.opened = view.act.is_some();
    }

    /// Nothing, when there is no file or it cannot be read.
    pub fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    /// Replaces the file in one step.
    pub fn store(&self, path: &Path) -> std::io::Result<()> {
        let partial = path.with_extension("tmp");
        std::fs::write(&partial, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(partial, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::Fixture;

    #[test]
    fn what_was_open_comes_back_without_what_is_gone() {
        let replica = Fixture::default().replica();
        let mut view = ViewState::new();
        view.show("plan".into());
        view.show("gone".into());
        view.show_view("a1".into(), View::Review);
        view.wide = view.cols.last().cloned();
        view.closed.insert("plan".into());
        view.tree_width = Some(320);
        view.show_archived = true;
        view.notice(&replica);
        view.unseen.insert("plan".into());
        Arc::make_mut(&mut view.letters).insert("plan:1f".into(), "mine".into());
        Arc::make_mut(&mut view.letters).insert("gone:1f".into(), "mine".into());
        let path = std::env::temp_dir().join(format!("lim-view-{}.json", std::process::id()));
        Saved::of(&view).store(&path).unwrap();

        let mut back = ViewState::new();
        Saved::load(&path).unwrap().restore(&mut back, &replica);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(back.cols, [view.cols[0].clone(), view.cols[2].clone()]);
        assert_eq!(back.act, Some(1));
        assert_eq!(back.wide, Some(view.cols[2].clone()));
        assert!(back.closed.contains("plan"));
        assert_eq!(back.tree_width, Some(320));
        assert!(back.show_archived);
        assert_eq!(back.known, view.known);
        assert!(back.unseen.contains("plan"));
        assert_eq!(back.letters.keys().collect::<Vec<_>>(), ["plan:1f"]);
    }
}
