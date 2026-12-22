//! Widgets that agents put in the tree and on the dashboard.

use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Widget {
    pub blocks: Vec<WidgetBlock>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WidgetBlock {
    Markdown {
        text: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Metric {
        label: String,
        value: String,
    },
    /// `value` is between 0 and 1.
    Progress {
        label: String,
        value: f64,
    },
    /// Pressing a button sends `prompt` to the agent that owns the widget.
    Buttons {
        buttons: Vec<WidgetButton>,
    },
    /// From a newer server; not shown.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct WidgetButton {
    pub label: String,
    pub prompt: String,
}
