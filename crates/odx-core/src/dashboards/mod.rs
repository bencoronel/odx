//! Declarative Odoo dashboards with native widgets (KPI, Table, Chart, Markdown)
//! and sandboxed Artifact widgets fed by policy-checked datasets.
mod compose;
mod history;
pub use history::DashboardRevision;
mod expr;
mod params;
mod parts;
mod run;
mod template;
mod validate;
use crate::{
    error::{OdxError, Result},
    execution::Core,
    views::{SavedView, ViewSchedule, ViewScheduleDraft},
};
use chrono::{DateTime, Utc};
pub(crate) use params::ParamContext;
pub use params::{DashboardPage, DashboardParam, ParamKind, ParamOption};
pub use parts::{ColumnFormat, ComputedColumn, PivotRow, WidgetAction};
pub(crate) use run::TableQuery;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;
pub(crate) use validate::validate_dataset;

pub const MAX_DASHBOARDS: usize = 200;
pub const MAX_DASHBOARD_NAME: usize = 120;
pub const MAX_DASHBOARD_DESCRIPTION: usize = 300;
pub const MAX_DASHBOARD_TAGS: usize = 20;
pub const MAX_WIDGETS_PER_DASHBOARD: usize = 30;
pub const MAX_WIDGET_TITLE: usize = 120;
pub const MAX_WIDGET_DESCRIPTION: usize = 300;
pub const MAX_MARKDOWN_LEN: usize = 20_000;
pub const MAX_ARTIFACT_HTML_LEN: usize = 512_000;
/// Models an artifact may query live through `odx.query`, besides its datasets' models.
pub const MAX_ARTIFACT_MODELS: usize = 30;
/// Environments one widget may read (and compare).
pub const MAX_WIDGET_ENVIRONMENTS: usize = 10;
/// Deepest page a live artifact query may ask for.
pub const MAX_ARTIFACT_QUERY_OFFSET: u32 = 100_000;
pub const MAX_ARTIFACT_DATASETS: usize = 10;
pub const MAX_CHART_LIMIT: u32 = 100;
pub const MIN_ARTIFACT_HEIGHT: u32 = 120;
pub const MAX_ARTIFACT_HEIGHT: u32 = 1200;

fn empty_array() -> Value {
    Value::Array(Vec::new())
}

fn default_limit() -> u32 {
    50
}

fn default_chart_limit() -> u32 {
    12
}

fn default_col_span() -> u8 {
    6
}

fn default_artifact_height() -> u32 {
    360
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum KpiAggregate {
    #[default]
    Count,
    Sum {
        field: String,
    },
    Avg {
        field: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum KpiFormat {
    #[default]
    Number,
    Currency,
    Percent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum ChartType {
    #[default]
    Bar,
    HorizontalBar,
    Line,
    Donut,
    /// Bars stacked by `series_groupby` (or by environment).
    StackedBar,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum ArtifactDatasetKind {
    #[default]
    SearchRead,
    ReadGroup,
    SearchCount,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ArtifactDataset {
    pub name: String,
    #[serde(default)]
    pub kind: ArtifactDatasetKind,
    pub model: String,
    #[serde(default = "empty_array")]
    #[cfg_attr(test, ts(type = "unknown[]"))]
    pub domain: Value,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub groupby: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub order: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    /// Environment the dataset reads: one of the widget's `environment_ids` (the first when omitted).
    #[serde(
        default,
        alias = "environment",
        skip_serializing_if = "Option::is_none"
    )]
    #[cfg_attr(test, ts(optional))]
    pub environment_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum WidgetSpec {
    Kpi {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        #[serde(default)]
        aggregate: KpiAggregate,
        #[serde(default)]
        format: KpiFormat,
        #[serde(default)]
        suffix: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        warn_above: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        err_above: Option<f64>,
        /// A month parameter: the KPI also shows its value for the month before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        compare_param: Option<String>,
    },
    Table {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        #[serde(default)]
        fields: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        order: Option<String>,
        #[serde(default = "default_limit")]
        limit: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(test, ts(as = "Option<Vec<ComputedColumn>>", optional))]
        columns: Vec<ComputedColumn>,
    },
    Chart {
        #[serde(default)]
        chart_type: ChartType,
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        groupby: String,
        #[serde(default)]
        measure: KpiAggregate,
        #[serde(default = "default_chart_limit")]
        limit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        order: Option<String>,
        /// A second groupby: one series per value (stacked with `stacked_bar`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        series_groupby: Option<String>,
    },
    /// A grouped table: one row per `rows` group, one column per `columns` group (or per environment).
    Pivot {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        rows: String,
        #[serde(default)]
        columns: String,
        #[serde(default)]
        measure: KpiAggregate,
        #[serde(default = "default_chart_limit")]
        limit: u32,
    },
    /// Markdown rendered from a template over datasets (counts, lists) and parameters.
    Text {
        template: String,
        #[serde(default)]
        datasets: Vec<ArtifactDataset>,
    },
    Markdown {
        content: String,
    },
    Artifact {
        #[serde(default)]
        datasets: Vec<ArtifactDataset>,
        html: String,
        #[serde(default = "default_artifact_height")]
        height: u32,
        /// Extra models the artifact may read live with `odx.query` (its datasets' models are always allowed).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
        allowed_models: Vec<String>,
    },
}

/// A read the artifact asks for at run time (`odx.query`); same shape as a dataset, plus paging.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ArtifactQuery {
    #[serde(default)]
    pub kind: ArtifactDatasetKind,
    pub model: String,
    #[serde(default = "empty_array")]
    #[cfg_attr(test, ts(type = "unknown[]"))]
    pub domain: Value,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub groupby: Vec<String>,
    #[serde(default)]
    pub order: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
    /// Id or name of one of the widget's environments; the first one when omitted.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub environment: Option<String>,
}

/// Reads a list of environment ids, or the single `environment_id` older dashboards stored.
fn one_or_many<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(Option<String>),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(one) => one.into_iter().collect(),
        OneOrMany::Many(many) => many,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct DashboardWidget {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_col_span")]
    pub col_span: u8,
    /// First grid column (1-12); the widget flows after the previous one when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub col_start: Option<u8>,
    /// Fixed height in pixels; the content fits it. Grows with the content when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub height: Option<u32>,
    /// Environments the widget reads. A dashboard has no environment of its own: each widget
    /// names one or more, and with several its data compares them.
    #[serde(default, alias = "environment_id", deserialize_with = "one_or_many")]
    pub environment_ids: Vec<String>,
    /// The page the widget sits on; the first page when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub action: Option<WidgetAction>,
    pub spec: WidgetSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct Dashboard {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Legacy: older dashboards had one environment; loading moves it into their widgets.
    #[serde(default, skip_serializing)]
    #[cfg_attr(test, ts(skip))]
    pub default_environment_id: Option<String>,
    #[serde(default)]
    pub pages: Vec<DashboardPage>,
    #[serde(default)]
    pub params: Vec<DashboardParam>,
    #[serde(default)]
    pub widgets: Vec<DashboardWidget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub schedule: Option<ViewSchedule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub monitor_widget_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct DashboardDraft {
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pages: Vec<DashboardPage>,
    #[serde(default)]
    pub params: Vec<DashboardParam>,
    #[serde(default)]
    pub widgets: Vec<DashboardWidget>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub schedule: Option<ViewScheduleDraft>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub monitor_widget_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ChartPoint {
    pub label: String,
    /// The raw group value (a record id for a many2one), for click actions.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(type = "unknown", optional))]
    pub key: Option<Value>,
    /// The environment of this point when a grouped chart compares several.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub series: Option<String>,
    pub value: f64,
    #[cfg_attr(test, ts(as = "u32"))]
    pub count: u64,
}

/// An environment a widget run read.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct WidgetEnvironment {
    pub id: String,
    pub name: String,
}

/// A KPI value in one environment.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct KpiValue {
    pub environment: String,
    pub value: f64,
    #[cfg_attr(test, ts(as = "u32"))]
    pub count: u64,
    /// The value for the month before, with `compare_param`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub previous: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum WidgetRunData {
    /// One value per environment, in the widget's order.
    Kpi {
        values: Vec<KpiValue>,
    },
    /// With several environments each row carries its environment name in `_environment`.
    Table {
        #[cfg_attr(test, ts(type = "Array<Record<string, unknown>>"))]
        rows: Vec<Value>,
        #[cfg_attr(test, ts(as = "u32"))]
        total_count: u64,
    },
    Chart {
        points: Vec<ChartPoint>,
        #[cfg_attr(test, ts(as = "u32"))]
        total_count: u64,
    },
    Markdown {
        content: String,
    },
    Pivot {
        columns: Vec<String>,
        rows: Vec<PivotRow>,
        column_totals: Vec<f64>,
        total: f64,
    },
    Text {
        content: String,
    },
    Artifact {
        #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
        datasets: BTreeMap<String, Value>,
        html: String,
    },
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct WidgetRunResult {
    pub widget_id: String,
    /// The environments the run read, in the widget's order.
    pub environments: Vec<WidgetEnvironment>,
    /// Environments that failed while others answered, as "name: error".
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub data: Option<WidgetRunData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub error: Option<String>,
    #[cfg_attr(test, ts(as = "u32"))]
    pub duration_ms: u64,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct DashboardRunResult {
    pub dashboard_id: String,
    pub widgets: Vec<WidgetRunResult>,
    #[cfg_attr(test, ts(as = "u32"))]
    pub duration_ms: u64,
    pub at: DateTime<Utc>,
}

impl Dashboard {
    /// Migrate a legacy SavedView into a single-table Dashboard while preserving its ID and schedule.
    pub fn from_saved_view(view: SavedView) -> Self {
        let widget = DashboardWidget {
            action: None,
            page: None,
            id: "main".into(),
            title: view.name.clone(),
            description: view.description.clone(),
            col_span: 12,
            col_start: None,
            height: None,
            environment_ids: Vec::new(),
            spec: WidgetSpec::Table {
                columns: Vec::new(),
                model: view.model,
                domain: view.domain,
                fields: view.fields,
                order: view.order,
                limit: view.limit,
            },
        };
        Self {
            pages: Vec::new(),
            params: Vec::new(),
            id: view.id,
            name: view.name,
            description: view.description,
            tags: Vec::new(),
            default_environment_id: None,
            widgets: vec![widget],
            schedule: view.schedule,
            monitor_widget_id: Some("main".into()),
            created_at: view.created_at,
            updated_at: view.updated_at,
        }
    }

    /// Project a dashboard with a table widget back to a legacy SavedView for backward compatibility.
    pub fn as_saved_view(&self) -> Option<SavedView> {
        let table = self.widgets.iter().find_map(|w| match &w.spec {
            WidgetSpec::Table {
                model,
                domain,
                fields,
                order,
                limit,
                ..
            } => Some((model, domain, fields, order, *limit)),
            _ => None,
        })?;
        Some(SavedView {
            id: self.id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            model: table.0.clone(),
            domain: table.1.clone(),
            fields: table.2.clone(),
            order: table.3.clone(),
            limit: table.4,
            schedule: self.schedule.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }

    /// Update the first Table widget (the one `as_saved_view` exposes) from a legacy view, keeping
    /// every other widget. Returns false when the dashboard has no Table widget to update.
    pub(crate) fn apply_saved_view(&mut self, view: SavedView) -> bool {
        let Some(widget) = self
            .widgets
            .iter_mut()
            .find(|w| matches!(w.spec, WidgetSpec::Table { .. }))
        else {
            return false;
        };
        widget.spec = WidgetSpec::Table {
            columns: Vec::new(),
            model: view.model,
            domain: view.domain,
            fields: view.fields,
            order: view.order,
            limit: view.limit,
        };
        self.name = view.name;
        self.description = view.description;
        self.schedule = view.schedule;
        self.updated_at = view.updated_at;
        true
    }

    /// Older dashboards ran every widget on one environment: give it to the widgets that name none.
    pub(crate) fn move_default_environment_into_widgets(&mut self) {
        let Some(env) = self.default_environment_id.take() else {
            return;
        };
        for w in &mut self.widgets {
            if w.environment_ids.is_empty() && !matches!(w.spec, WidgetSpec::Markdown { .. }) {
                w.environment_ids.push(env.clone());
            }
        }
    }

    /// Select the widget used for scheduled monitor counting.
    pub(crate) fn monitor_widget(&self) -> Option<&DashboardWidget> {
        if let Some(id) = self.monitor_widget_id.as_deref()
            && let Some(found) = self.widgets.iter().find(|w| w.id == id)
        {
            return Some(found);
        }
        self.widgets.iter().find(|w| {
            matches!(
                w.spec,
                WidgetSpec::Table { .. } | WidgetSpec::Kpi { .. } | WidgetSpec::Chart { .. }
            )
        })
    }
}

fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in tags {
        let t = raw.trim();
        if !t.is_empty()
            && !out
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(t))
        {
            out.push(t.to_owned());
        }
    }
    out
}

fn clean_widget(mut w: DashboardWidget) -> DashboardWidget {
    if w.id.trim().is_empty() {
        w.id = Uuid::new_v4().to_string();
    } else {
        w.id = w.id.trim().to_owned();
    }
    w.title = w.title.trim().to_owned();
    w.description = w.description.trim().to_owned();
    let mut envs: Vec<String> = Vec::new();
    for e in w.environment_ids.iter().map(|e| e.trim()) {
        if !e.is_empty() && !envs.iter().any(|x| x == e) {
            envs.push(e.to_owned());
        }
    }
    w.environment_ids = envs;
    w.page = w
        .page
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    match &mut w.spec {
        WidgetSpec::Kpi { model, suffix, .. } => {
            *model = model.trim().to_owned();
            *suffix = suffix.trim().to_owned();
        }
        WidgetSpec::Table {
            model,
            fields,
            order,
            ..
        } => {
            *model = model.trim().to_owned();
            *fields = fields
                .iter()
                .map(|f| f.trim().to_owned())
                .filter(|f| !f.is_empty())
                .collect();
            *order = order
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        WidgetSpec::Chart {
            model,
            groupby,
            order,
            ..
        } => {
            *model = model.trim().to_owned();
            *groupby = groupby.trim().to_owned();
            *order = order
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        WidgetSpec::Markdown { .. } | WidgetSpec::Text { .. } => {}
        WidgetSpec::Pivot {
            model,
            rows,
            columns,
            ..
        } => {
            *model = model.trim().to_owned();
            *rows = rows.trim().to_owned();
            *columns = columns.trim().to_owned();
        }
        WidgetSpec::Artifact {
            datasets,
            allowed_models,
            ..
        } => {
            let mut models: Vec<String> = Vec::new();
            for m in allowed_models.iter().map(|m| m.trim()) {
                if !m.is_empty() && !models.iter().any(|x| x == m) {
                    models.push(m.to_owned());
                }
            }
            *allowed_models = models;
            for ds in datasets {
                ds.name = ds.name.trim().to_owned();
                ds.model = ds.model.trim().to_owned();
                ds.fields = ds
                    .fields
                    .iter()
                    .map(|f| f.trim().to_owned())
                    .filter(|f| !f.is_empty())
                    .collect();
                ds.groupby = ds
                    .groupby
                    .iter()
                    .map(|g| g.trim().to_owned())
                    .filter(|g| !g.is_empty())
                    .collect();
                ds.order = ds
                    .order
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                ds.environment_id = ds
                    .environment_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
        }
    }
    w
}

impl Core {
    pub async fn dashboards(&self) -> Result<Vec<Dashboard>> {
        let s = self.inner.lock().await;
        Ok(s.vault()?.data().dashboards.clone())
    }

    pub async fn save_dashboard(&self, draft: DashboardDraft) -> Result<Dashboard> {
        self.save_dashboard_as(draft, None).await
    }

    /// Saves; when `revision` names what replaces it, the previous version is kept to restore.
    pub(crate) async fn save_dashboard_as(
        &self,
        draft: DashboardDraft,
        revision: Option<&str>,
    ) -> Result<Dashboard> {
        draft.validate()?;
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let now = Utc::now();
        let widgets: Vec<DashboardWidget> = draft.widgets.into_iter().map(clean_widget).collect();
        let tags = clean_tags(&draft.tags);
        // A monitor pointing at a removed widget is cleared; monitor_widget() then picks the first data widget.
        let monitor_widget_id = draft
            .monitor_widget_id
            .as_deref()
            .map(str::trim)
            .filter(|id| widgets.iter().any(|w| w.id == *id))
            .map(str::to_owned);

        let mut saved = None;
        v.update(|data| {
            let existing = draft
                .id
                .as_deref()
                .and_then(|id| data.dashboards.iter().position(|item| item.id == id));
            if existing.is_none() && data.dashboards.len() >= MAX_DASHBOARDS {
                return Err(OdxError::validation(
                    "validation.dashboard.limit_reached",
                    "maximum number of dashboards reached",
                ));
            }
            let prev_schedule = existing.and_then(|i| data.dashboards[i].schedule.clone());
            let schedule = draft.schedule.as_ref().map(|s| ViewSchedule {
                enabled: s.enabled,
                environment_ids: s.environment_ids.clone(),
                interval_minutes: s.interval_minutes,
                alert_on: s.alert_on.clone(),
                last_run_at: prev_schedule.as_ref().and_then(|p| p.last_run_at),
                last_runs: prev_schedule.map(|p| p.last_runs).unwrap_or_default(),
            });
            let dashboard = Dashboard {
                pages: draft.pages.clone(),
                params: draft.params.clone(),
                id: draft
                    .id
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| Uuid::new_v4().to_string()),
                name: draft.name.trim().to_owned(),
                description: draft.description.trim().to_owned(),
                tags: tags.clone(),
                default_environment_id: None,
                widgets: widgets.clone(),
                schedule,
                monitor_widget_id: monitor_widget_id.clone(),
                created_at: existing
                    .map(|i| data.dashboards[i].created_at)
                    .unwrap_or(now),
                updated_at: now,
            };
            if let Some(i) = existing {
                let previous = std::mem::replace(&mut data.dashboards[i], dashboard.clone());
                if let Some(by) = revision {
                    history::push_revision(data, previous, by, now);
                }
            } else {
                data.dashboards.push(dashboard.clone());
            }
            saved = Some(dashboard);
            Ok(())
        })?;
        saved.ok_or(OdxError::Persistence)
    }

    pub async fn delete_dashboard(&self, id: &str) -> Result<()> {
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        v.update(|data| {
            data.dashboards.retain(|item| item.id != id);
            data.dashboard_revisions.retain(|r| r.dashboard_id != id);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn older_dashboards_move_their_environment_into_widgets() {
        let mut d: Dashboard = serde_json::from_value(json!({
            "id": "d", "name": "Old", "default_environment_id": "env-1",
            "widgets": [
                {"id": "a", "title": "A", "spec": {"kind": "kpi", "model": "res.partner"}},
                {"id": "b", "title": "B", "environment_id": "env-2",
                 "spec": {"kind": "kpi", "model": "res.partner"}},
                {"id": "m", "title": "M", "spec": {"kind": "markdown", "content": "x"}}
            ],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        d.move_default_environment_into_widgets();
        assert_eq!(d.widgets[0].environment_ids, ["env-1"]);
        assert_eq!(
            d.widgets[1].environment_ids,
            ["env-2"],
            "a pinned widget keeps its own"
        );
        assert!(
            d.widgets[2].environment_ids.is_empty(),
            "markdown reads nothing"
        );
        let stored = serde_json::to_value(&d).unwrap();
        assert!(stored.get("default_environment_id").is_none());
    }

    #[tokio::test]
    async fn dashboards_persist_and_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("vault.sqlite3");
        let core = Core::new(path.clone()).unwrap();
        core.create("fixture password").await.unwrap();

        let created = core
            .save_dashboard(DashboardDraft {
                pages: Vec::new(),
                params: Vec::new(),
                id: None,
                name: "Acme Operations".into(),
                description: "Client health".into(),
                tags: vec!["acme".into(), "ACME".into(), "prod".into()],
                widgets: vec![
                    DashboardWidget {
                        action: None,
                        page: None,
                        id: "kpi-1".into(),
                        title: "Draft invoices".into(),
                        description: String::new(),
                        col_span: 4,
                        col_start: None,
                        height: None,
                        environment_ids: Vec::new(),
                        spec: WidgetSpec::Kpi {
                            compare_param: None,
                            model: "account.move".into(),
                            domain: json!([["state", "=", "draft"]]),
                            aggregate: KpiAggregate::Count,
                            format: KpiFormat::Number,
                            suffix: String::new(),
                            warn_above: Some(10.0),
                            err_above: Some(50.0),
                        },
                    },
                    DashboardWidget {
                        action: None,
                        page: None,
                        id: "chart-1".into(),
                        title: "Sales by month".into(),
                        description: String::new(),
                        col_span: 8,
                        col_start: None,
                        height: None,
                        environment_ids: Vec::new(),
                        spec: WidgetSpec::Chart {
                            series_groupby: None,
                            chart_type: ChartType::Bar,
                            model: "sale.order".into(),
                            domain: json!([]),
                            groupby: "date_order:month".into(),
                            measure: KpiAggregate::Sum {
                                field: "amount_total".into(),
                            },
                            limit: 12,
                            order: None,
                        },
                    },
                    DashboardWidget {
                        action: None,
                        page: None,
                        id: "art-1".into(),
                        title: "Custom summary".into(),
                        description: String::new(),
                        col_span: 12,
                        col_start: None,
                        height: None,
                        environment_ids: Vec::new(),
                        spec: WidgetSpec::Artifact {
                            datasets: vec![ArtifactDataset {
                                name: "partners".into(),
                                environment_id: None,
                                kind: ArtifactDatasetKind::SearchCount,
                                model: "res.partner".into(),
                                domain: json!([]),
                                fields: vec![],
                                groupby: vec![],
                                order: None,
                                limit: 50,
                            }],
                            html: "<div>Hello</div>".into(),
                            height: 300,
                            allowed_models: vec![],
                        },
                    },
                ],
                schedule: None,
                monitor_widget_id: Some("kpi-1".into()),
            })
            .await
            .unwrap();

        assert_eq!(created.tags, vec!["acme", "prod"]);
        assert_eq!(created.widgets.len(), 3);

        core.lock().await;
        drop(core);

        let reopened = Core::new(path).unwrap();
        reopened.unlock("fixture password").await.unwrap();
        let list = reopened.dashboards().await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, created.id);
        assert_eq!(list[0].widgets.len(), 3);
        reopened.delete_dashboard(&created.id).await.unwrap();
        assert!(reopened.dashboards().await.unwrap().is_empty());
    }
    fn table_widget(id: &str) -> DashboardWidget {
        DashboardWidget {
            action: None,
            page: None,
            id: id.into(),
            title: "Orders".into(),
            description: String::new(),
            col_span: 12,
            col_start: None,
            height: None,
            environment_ids: Vec::new(),
            spec: WidgetSpec::Table {
                columns: Vec::new(),
                model: "sale.order".into(),
                domain: json!([]),
                fields: vec!["name".into()],
                order: None,
                limit: 50,
            },
        }
    }

    fn markdown_widget(id: &str) -> DashboardWidget {
        DashboardWidget {
            action: None,
            page: None,
            id: id.into(),
            title: "Notes".into(),
            description: String::new(),
            col_span: 12,
            col_start: None,
            height: None,
            environment_ids: Vec::new(),
            spec: WidgetSpec::Markdown {
                content: "hello".into(),
            },
        }
    }

    fn draft(widgets: Vec<DashboardWidget>, monitor: Option<&str>) -> DashboardDraft {
        DashboardDraft {
            pages: Vec::new(),
            params: Vec::new(),
            id: None,
            name: "Ops".into(),
            description: String::new(),
            tags: vec![],
            widgets,
            schedule: None,
            monitor_widget_id: monitor.map(str::to_owned),
        }
    }

    #[test]
    fn widget_layout_stays_inside_the_grid() {
        let mut w = markdown_widget("m");
        (w.col_span, w.col_start, w.height) = (4, Some(9), Some(300));
        assert!(validate::validate_widget(&w).is_ok());
        w.col_start = Some(10);
        assert!(validate::validate_widget(&w).is_err());
        (w.col_start, w.height) = (None, Some(50));
        assert!(validate::validate_widget(&w).is_err());
    }

    #[test]
    fn legacy_views_migrate_into_single_table_dashboards() {
        let data: crate::config::VaultData = serde_json::from_value(json!({
            "environments": [],
            "global_context": {},
            "views": [{
                "id": "v1",
                "name": "Late orders",
                "model": "sale.order",
                "domain": [["state", "=", "sale"]],
                "fields": ["name"],
                "limit": 20,
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-02T00:00:00Z"
            }]
        }))
        .unwrap();
        assert_eq!(data.dashboards.len(), 1);
        let dash = &data.dashboards[0];
        assert_eq!(dash.id, "v1");
        assert_eq!(dash.monitor_widget_id.as_deref(), Some("main"));
        let view = dash.as_saved_view().unwrap();
        assert_eq!((view.model.as_str(), view.limit), ("sale.order", 20));
        let stored = serde_json::to_value(&data).unwrap();
        assert!(
            stored.get("views").is_none(),
            "legacy views are not written back"
        );
    }

    #[tokio::test]
    async fn saving_a_legacy_view_keeps_the_other_widgets() {
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fixture password").await.unwrap();
        let dash = core
            .save_dashboard(draft(
                vec![markdown_widget("notes"), table_widget("orders")],
                None,
            ))
            .await
            .unwrap();
        core.save_view(crate::views::SavedViewDraft {
            id: Some(dash.id.clone()),
            name: "Ops v2".into(),
            description: String::new(),
            model: "account.move".into(),
            domain: json!([]),
            fields: vec![],
            order: None,
            limit: 10,
            schedule: None,
        })
        .await
        .unwrap();
        let after = core.dashboards().await.unwrap().remove(0);
        assert_eq!(after.name, "Ops v2");
        assert_eq!(after.widgets.len(), 2);
        assert!(matches!(after.widgets[0].spec, WidgetSpec::Markdown { .. }));
        assert!(
            matches!(&after.widgets[1].spec, WidgetSpec::Table { model, .. } if model == "account.move")
        );
    }

    #[tokio::test]
    async fn duplicate_widget_ids_are_rejected_and_stale_monitors_cleared() {
        let err = draft(vec![table_widget("a"), markdown_widget("a")], None)
            .validate()
            .unwrap_err();
        assert!(err.to_string().contains("unique"), "{err}");

        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fixture password").await.unwrap();
        let saved = core
            .save_dashboard(draft(vec![table_widget("a")], Some("gone")))
            .await
            .unwrap();
        assert_eq!(saved.monitor_widget_id, None);
    }
}
