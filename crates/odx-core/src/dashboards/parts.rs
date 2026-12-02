//! Pieces native widgets share: click actions, computed table columns and pivot rows.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What clicking a widget's row, bar or value does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum WidgetAction {
    /// Sets a parameter from the clicked table row's `field` (a many2one gives its id) or the clicked
    /// chart point or pivot row, then opens `page` when given.
    SetParam {
        param: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        field: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        page: Option<String>,
    },
    OpenPage {
        page: String,
    },
    /// Opens the clicked table row's record in Odoo.
    OpenRecord,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum ColumnFormat {
    #[default]
    Text,
    Number,
    Percent,
    Currency,
    /// A 0–100 value drawn as a bar.
    Progress,
}

/// A table column computed per row with an expression over the row's fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ComputedColumn {
    pub name: String,
    #[serde(default)]
    pub label: String,
    pub expr: String,
    #[serde(default)]
    pub format: ColumnFormat,
    /// An expression giving "ok", "warn" or "danger" to color the cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub tone: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PivotRow {
    pub label: String,
    /// The raw group value (a record id for a many2one), for click actions.
    #[cfg_attr(test, ts(type = "unknown"))]
    pub key: Value,
    pub cells: Vec<f64>,
    pub total: f64,
}
