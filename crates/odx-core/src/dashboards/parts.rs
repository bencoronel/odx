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
    /// Records behind each cell, to weigh averages when pivots merge.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub counts: Vec<u64>,
}

/// A table column's header and Odoo type, from the model's fields; computed columns carry their own.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct TableColumn {
    /// The field path as the spec lists it (and as the rows key it).
    pub name: String,
    /// The field's label; a path past a relation reads "Customer › name".
    pub label: String,
    /// Odoo field type (char, integer, float, monetary, date, datetime, many2one…); absent for a path.
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub field_type: Option<String>,
    /// A selection field's choices: (value, label), so the window shows labels instead of raw values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<(String, String)>>", optional))]
    pub selection: Vec<(String, String)>,
}

fn default_granularity() -> String {
    "day".into()
}

/// A KPI's trend: its measure grouped by a date field, the most recent 30 groups oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct KpiSparkline {
    /// A date or datetime field of the KPI's model.
    pub field: String,
    /// day (default), week, month, quarter or year.
    #[serde(default = "default_granularity")]
    pub granularity: String,
}

/// A model of an environment, for the editor's model picker.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ModelInfo {
    /// Technical name, e.g. "sale.order".
    pub model: String,
    /// Label, e.g. "Sales Order".
    pub name: String,
}

/// A field of a model, for the editor's field pickers and table headers.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct FieldInfo {
    pub name: String,
    pub label: String,
    /// Odoo field type: char, text, integer, float, monetary, boolean, date, datetime, selection, many2one…
    #[serde(rename = "type")]
    pub field_type: String,
    /// The related model of a relational field.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub relation: Option<String>,
    /// Stored fields can be grouped, sorted and summed; computed ones only read.
    pub stored: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub required: bool,
    /// A selection field's choices: (value, label).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<(String, String)>>", optional))]
    pub selection: Vec<(String, String)>,
}
