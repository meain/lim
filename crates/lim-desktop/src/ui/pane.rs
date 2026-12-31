//! The parts of the window that are drawn again on their own: the tree, each
//! column and the status line.
//!
//! `cx.notify()` in [`App`] still redraws everything, so forgetting about panes
//! is slow but never wrong. What happens many times a second, such as text
//! streaming in, says instead which panes it changed. The rest of the window
//! (what [`App`] draws itself) is redrawn along with any pane.

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::*;

use lim_proto::NodeId;

use super::App;
use crate::view_state::{Changed, Col};

#[derive(Clone)]
enum Part {
    Tree,
    Column(Col),
    Status,
}

pub(super) struct Pane {
    app: WeakEntity<App>,
    part: Part,
    _app_changed: Subscription,
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drawn = self.app.update(cx, |app, cx| match &self.part {
            Part::Tree => app.sidebar(cx).into_any_element(),
            Part::Status => app.status_line().into_any_element(),
            Part::Column(col) => match app.view.cols.iter().position(|c| c == col) {
                Some(i) => app.column(i, window, cx),
                None => Empty.into_any_element(),
            },
        });
        drawn.unwrap_or_else(|_| Empty.into_any_element())
    }
}

pub(super) struct Panes {
    tree: Entity<Pane>,
    status: Entity<Pane>,
    columns: HashMap<Col, Entity<Pane>>,
}

fn pane(part: Part, cx: &mut Context<App>) -> Entity<Pane> {
    let app = cx.entity();
    cx.new(|cx| Pane {
        app: app.downgrade(),
        part,
        _app_changed: cx.observe(&app, |_, _, cx| cx.notify()),
    })
}

/// Drawn from the last frame unless it was notified, moved or resized.
fn cached(pane: &Entity<Pane>) -> impl IntoElement + use<> {
    pane.clone().cached(StyleRefinement::default().size_full())
}

impl Panes {
    pub(super) fn new(cx: &mut Context<App>) -> Self {
        Self {
            tree: pane(Part::Tree, cx),
            status: pane(Part::Status, cx),
            columns: HashMap::new(),
        }
    }
}

impl App {
    pub(super) fn tree_pane(&self) -> impl IntoElement + use<> {
        cached(&self.panes.tree)
    }

    pub(super) fn status_pane(&self) -> impl IntoElement + use<> {
        self.panes.status.clone()
    }

    pub(super) fn column_pane(
        &mut self,
        col: &Col,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let columns = &mut self.panes.columns;
        let column = columns
            .entry(col.clone())
            .or_insert_with(|| pane(Part::Column(col.clone()), cx));
        cached(column)
    }

    /// Lets go of the panes of closed columns.
    pub(super) fn drop_panes(&mut self) {
        let cols = &self.view.cols;
        self.panes.columns.retain(|c, _| cols.contains(c));
    }

    /// Redraws the columns that show something of `node`.
    pub(super) fn redraw_node(&self, node: &NodeId, cx: &mut Context<Self>) {
        for (col, pane) in &self.panes.columns {
            if col.node == *node {
                pane.update(cx, |_, cx| cx.notify());
            }
        }
    }

    pub(super) fn redraw_tree(&self, cx: &mut Context<Self>) {
        self.panes.tree.update(cx, |_, cx| cx.notify());
    }

    pub(super) fn redraw_columns(&self, cx: &mut Context<Self>) {
        for pane in self.panes.columns.values() {
            pane.update(cx, |_, cx| cx.notify());
        }
    }

    /// Redraws the status line, and with it what is not in a pane.
    pub(super) fn redraw_status(&self, cx: &mut Context<Self>) {
        self.panes.status.update(cx, |_, cx| cx.notify());
    }

    /// Redraws what a change of the view state shows in.
    pub(super) fn redraw_changed(&self, changed: &Changed, cx: &mut Context<Self>) {
        let Changed::Some { tree, columns } = changed else {
            return cx.notify();
        };
        if *tree {
            self.panes.tree.update(cx, |_, cx| cx.notify());
        }
        for col in columns {
            if let Some(pane) = self.panes.columns.get(col) {
                pane.update(cx, |_, cx| cx.notify());
            }
        }
        self.redraw_status(cx);
    }
}
