//! Validation of dashboards, widgets and artifact datasets before they are saved or run.
use super::{
    ArtifactDataset, ArtifactDatasetKind, DashboardDraft, DashboardWidget, KpiAggregate,
    MAX_ARTIFACT_DATASETS, MAX_ARTIFACT_HEIGHT, MAX_ARTIFACT_HTML_LEN, MAX_ARTIFACT_MODELS,
    MAX_CHART_LIMIT, MAX_DASHBOARD_DESCRIPTION, MAX_DASHBOARD_NAME, MAX_DASHBOARD_TAGS,
    MAX_MARKDOWN_LEN, MAX_WIDGET_DESCRIPTION, MAX_WIDGET_ENVIRONMENTS, MAX_WIDGET_TITLE,
    MAX_WIDGETS_PER_DASHBOARD, MIN_ARTIFACT_HEIGHT, ParamKind, WidgetAction, WidgetSpec,
    expr::Expr,
    params::{validate_pages, validate_params},
    template::Template,
};
use crate::{
    error::{OdxError, Result},
    tools::args::{valid_field_path, valid_model, validate_domain},
    views::{MAX_INTERVAL_MINUTES, MAX_VIEW_LIMIT, MIN_INTERVAL_MINUTES},
};
use serde_json::Value;

const MIN_WIDGET_HEIGHT: u32 = 120;
const MAX_WIDGET_HEIGHT: u32 = 1600;

fn valid_simple_field(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 120
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn valid_groupby_expr(raw: &str) -> bool {
    let s = raw.trim();
    let mut parts = s.split(':');
    let Some(field) = parts.next() else {
        return false;
    };
    if !valid_simple_field(field) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(gran) => {
            parts.next().is_none()
                && matches!(gran, "day" | "week" | "month" | "quarter" | "year" | "hour")
        }
    }
}

fn valid_dataset_name(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn validate_domain_value(domain: &Value) -> Result<()> {
    let Some(items) = domain.as_array() else {
        return Err(OdxError::validation(
            "validation.dashboard.domain_invalid",
            "domain must be a JSON array",
        ));
    };
    validate_domain(items)
        .map_err(|msg| OdxError::validation("validation.dashboard.domain_invalid", msg))
}

fn validate_aggregate(agg: &KpiAggregate) -> Result<()> {
    match agg {
        KpiAggregate::Count => Ok(()),
        KpiAggregate::Sum { field } | KpiAggregate::Avg { field } => {
            if !valid_simple_field(field) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid aggregate field name",
                ));
            }
            Ok(())
        }
    }
}

/// Checks one dataset or live query of an Artifact widget.
pub(crate) fn validate_dataset(ds: &ArtifactDataset) -> Result<()> {
    if !valid_dataset_name(&ds.name) {
        return Err(OdxError::validation(
            "validation.dashboard.widget_invalid",
            "invalid artifact dataset name",
        ));
    }
    if !valid_model(ds.model.trim()) {
        return Err(OdxError::validation(
            "validation.dashboard.model_invalid",
            "invalid Odoo model name",
        ));
    }
    validate_domain_value(&ds.domain)?;
    if ds.limit < 1 || ds.limit > MAX_VIEW_LIMIT {
        return Err(OdxError::validation(
            "validation.dashboard.limit_invalid",
            "limit must be between 1 and 500",
        ));
    }
    match ds.kind {
        ArtifactDatasetKind::SearchRead => {
            if ds.fields.iter().any(|f| !valid_field_path(f.trim())) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid field name",
                ));
            }
        }
        ArtifactDatasetKind::ReadGroup => {
            if ds.groupby.iter().any(|g| !valid_groupby_expr(g)) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid groupby expression",
                ));
            }
            if ds.fields.iter().any(|f| {
                let s = f.trim();
                let mut parts = s.split(':');
                let Some(name) = parts.next() else {
                    return true;
                };
                if !valid_simple_field(name) {
                    return true;
                }
                match parts.next() {
                    None => false,
                    Some(op) => {
                        parts.next().is_some()
                            || !matches!(op, "sum" | "avg" | "min" | "max" | "count")
                    }
                }
            }) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid aggregate field name",
                ));
            }
        }
        ArtifactDatasetKind::SearchCount => {}
    }
    Ok(())
}

pub fn validate_widget(widget: &DashboardWidget) -> Result<()> {
    let title = widget.title.trim();
    if title.is_empty() || title.chars().count() > MAX_WIDGET_TITLE {
        return Err(OdxError::validation(
            "validation.dashboard.widget_invalid",
            "widget title must be 1 to 120 characters",
        ));
    }
    if widget.description.trim().chars().count() > MAX_WIDGET_DESCRIPTION {
        return Err(OdxError::validation(
            "validation.dashboard.widget_invalid",
            "widget description is limited to 300 characters",
        ));
    }
    if widget.col_span < 1 || widget.col_span > 12 {
        return Err(OdxError::validation(
            "validation.dashboard.widget_invalid",
            "widget col_span must be between 1 and 12",
        ));
    }
    if widget
        .col_start
        .is_some_and(|start| start < 1 || start + widget.col_span > 13)
    {
        return Err(invalid_widget(
            "widget col_start must keep the widget within 12 columns",
        ));
    }
    if widget
        .height
        .is_some_and(|h| !(MIN_WIDGET_HEIGHT..=MAX_WIDGET_HEIGHT).contains(&h))
    {
        return Err(invalid_widget(
            "widget height must be between 120 and 1600 pixels",
        ));
    }
    if widget.environment_ids.len() > MAX_WIDGET_ENVIRONMENTS {
        return Err(OdxError::validation(
            "validation.dashboard.widget_invalid",
            "a widget can read at most 10 environments",
        ));
    }
    match &widget.spec {
        WidgetSpec::Kpi {
            model,
            domain,
            aggregate,
            ..
        } => {
            if !valid_model(model.trim()) {
                return Err(OdxError::validation(
                    "validation.dashboard.model_invalid",
                    "invalid Odoo model name",
                ));
            }
            validate_domain_value(domain)?;
            validate_aggregate(aggregate)?;
        }
        WidgetSpec::Table {
            model,
            domain,
            fields,
            limit,
            ..
        } => {
            if !valid_model(model.trim()) {
                return Err(OdxError::validation(
                    "validation.dashboard.model_invalid",
                    "invalid Odoo model name",
                ));
            }
            validate_domain_value(domain)?;
            if fields.iter().any(|f| !valid_field_path(f.trim())) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid field name",
                ));
            }
            if *limit < 1 || *limit > MAX_VIEW_LIMIT {
                return Err(OdxError::validation(
                    "validation.dashboard.limit_invalid",
                    "limit must be between 1 and 500",
                ));
            }
        }
        WidgetSpec::Chart {
            model,
            domain,
            groupby,
            measure,
            limit,
            ..
        } => {
            if !valid_model(model.trim()) {
                return Err(OdxError::validation(
                    "validation.dashboard.model_invalid",
                    "invalid Odoo model name",
                ));
            }
            validate_domain_value(domain)?;
            // No groupby: one bar per environment.
            if !groupby.trim().is_empty() && !valid_groupby_expr(groupby) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid groupby expression",
                ));
            }
            validate_aggregate(measure)?;
            if *limit < 1 || *limit > MAX_CHART_LIMIT {
                return Err(OdxError::validation(
                    "validation.dashboard.limit_invalid",
                    "chart limit must be between 1 and 100",
                ));
            }
        }
        WidgetSpec::Pivot {
            model,
            domain,
            rows,
            columns,
            measure,
            limit,
        } => {
            if !valid_model(model.trim()) {
                return Err(invalid_widget("invalid Odoo model name"));
            }
            validate_domain_value(domain)?;
            if !valid_groupby_expr(rows)
                || (!columns.trim().is_empty() && !valid_groupby_expr(columns))
            {
                return Err(invalid_widget("invalid pivot groupby expression"));
            }
            validate_aggregate(measure)?;
            if *limit < 1 || *limit > MAX_CHART_LIMIT {
                return Err(invalid_widget("pivot limit must be between 1 and 100"));
            }
        }
        WidgetSpec::Text { template, datasets } => {
            if template.len() > MAX_MARKDOWN_LEN {
                return Err(invalid_widget("text template exceeds 20,000 bytes"));
            }
            Template::parse(template).map_err(|e| {
                OdxError::validation(
                    "validation.dashboard.widget_invalid",
                    format!("template: {e}"),
                )
            })?;
            validate_datasets(widget, datasets)?;
        }
        WidgetSpec::Markdown { content } => {
            if content.len() > MAX_MARKDOWN_LEN {
                return Err(OdxError::validation(
                    "validation.dashboard.widget_invalid",
                    "markdown content exceeds 20,000 bytes",
                ));
            }
        }
        WidgetSpec::Artifact {
            datasets,
            html,
            height,
            allowed_models,
        } => {
            if html.len() > MAX_ARTIFACT_HTML_LEN {
                return Err(OdxError::validation(
                    "validation.dashboard.artifact_too_large",
                    "artifact HTML exceeds 512,000 bytes",
                ));
            }
            if *height < MIN_ARTIFACT_HEIGHT || *height > MAX_ARTIFACT_HEIGHT {
                return Err(OdxError::validation(
                    "validation.dashboard.widget_invalid",
                    "artifact height must be between 120 and 1200 px",
                ));
            }
            if datasets.len() > MAX_ARTIFACT_DATASETS {
                return Err(OdxError::validation(
                    "validation.dashboard.widget_invalid",
                    "an artifact can have at most 10 datasets",
                ));
            }
            if allowed_models.len() > MAX_ARTIFACT_MODELS
                || allowed_models.iter().any(|m| !valid_model(m.trim()))
            {
                return Err(OdxError::validation(
                    "validation.dashboard.model_invalid",
                    "allowed_models takes at most 30 valid Odoo model names",
                ));
            }
            validate_datasets(widget, datasets)?;
        }
    }
    validate_extras(&widget.spec)
}

fn invalid_widget(msg: &'static str) -> OdxError {
    OdxError::validation("validation.dashboard.widget_invalid", msg)
}

fn validate_datasets(widget: &DashboardWidget, datasets: &[ArtifactDataset]) -> Result<()> {
    if datasets.len() > MAX_ARTIFACT_DATASETS {
        return Err(invalid_widget("a widget can have at most 10 datasets"));
    }
    for ds in datasets {
        validate_dataset(ds)?;
        if let Some(env) = ds.environment_id.as_deref().map(str::trim)
            && !env.is_empty()
            && !widget.environment_ids.iter().any(|e| e.trim() == env)
        {
            return Err(invalid_widget(
                "a dataset's environment must be one of the widget's environment_ids",
            ));
        }
    }
    Ok(())
}

/// Computed columns and series of tables and charts.
fn validate_extras(spec: &WidgetSpec) -> Result<()> {
    match spec {
        WidgetSpec::Table { columns, .. } => {
            if columns.len() > 20 {
                return Err(invalid_widget(
                    "a table can have at most 20 computed columns",
                ));
            }
            for c in columns {
                if !valid_simple_field(&c.name) || c.label.chars().count() > 60 {
                    return Err(invalid_widget("invalid computed column name or label"));
                }
                for src in std::iter::once(c.expr.as_str()).chain(c.tone.as_deref()) {
                    Expr::parse(src).map_err(|e| {
                        OdxError::validation(
                            "validation.dashboard.widget_invalid",
                            format!("column {}: {e}", c.name),
                        )
                    })?;
                }
            }
        }
        WidgetSpec::Chart {
            series_groupby: Some(s),
            ..
        } if !valid_groupby_expr(s) => {
            return Err(invalid_widget("invalid series groupby expression"));
        }
        _ => {}
    }
    Ok(())
}

/// A widget's page, action and comparison refer to pages and parameters of its dashboard.
fn validate_references(draft: &DashboardDraft, widget: &DashboardWidget) -> Result<()> {
    let page_exists = |p: &str| draft.pages.iter().any(|x| x.id == p.trim());
    let param = |p: &str| draft.params.iter().find(|x| x.id == p.trim());
    if widget.page.as_deref().is_some_and(|p| !page_exists(p)) {
        return Err(invalid_widget("widget page does not exist"));
    }
    match &widget.action {
        Some(WidgetAction::SetParam {
            param: p,
            page,
            field,
        }) => {
            if param(p).is_none() || page.as_deref().is_some_and(|p| !page_exists(p)) {
                return Err(invalid_widget(
                    "action refers to a missing parameter or page",
                ));
            }
            if field.as_deref().is_some_and(|f| !valid_simple_field(f)) {
                return Err(invalid_widget("invalid action field"));
            }
        }
        Some(WidgetAction::OpenPage { page }) if !page_exists(page) => {
            return Err(invalid_widget("action refers to a missing page"));
        }
        _ => {}
    }
    if let WidgetSpec::Kpi {
        compare_param: Some(p),
        ..
    } = &widget.spec
        && !param(p).is_some_and(|x| matches!(x.kind, ParamKind::Month))
    {
        return Err(invalid_widget("compare_param must be a month parameter"));
    }
    Ok(())
}

impl DashboardDraft {
    pub fn validate(&self) -> Result<()> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > MAX_DASHBOARD_NAME {
            return Err(OdxError::validation(
                "validation.dashboard.name_invalid",
                "dashboard name must be 1 to 120 characters",
            ));
        }
        if self.description.trim().chars().count() > MAX_DASHBOARD_DESCRIPTION {
            return Err(OdxError::validation(
                "validation.dashboard.description_too_long",
                "dashboard description is limited to 300 characters",
            ));
        }
        if self.tags.len() > MAX_DASHBOARD_TAGS {
            return Err(OdxError::validation(
                "validation.dashboard.too_many_tags",
                "a dashboard can have at most 20 tags",
            ));
        }
        if self.widgets.len() > MAX_WIDGETS_PER_DASHBOARD {
            return Err(OdxError::validation(
                "validation.dashboard.too_many_widgets",
                "a dashboard can have at most 30 widgets",
            ));
        }
        validate_pages(&self.pages)?;
        validate_params(&self.params)?;
        let mut ids = std::collections::HashSet::new();
        for widget in &self.widgets {
            validate_widget(widget)?;
            validate_references(self, widget)?;
            let id = widget.id.trim();
            if !id.is_empty() && !ids.insert(id) {
                return Err(OdxError::validation(
                    "validation.dashboard.widget_invalid",
                    "widget ids must be unique within a dashboard",
                ));
            }
        }
        if let Some(schedule) = &self.schedule {
            if schedule.interval_minutes < MIN_INTERVAL_MINUTES
                || schedule.interval_minutes > MAX_INTERVAL_MINUTES
            {
                return Err(OdxError::validation(
                    "validation.dashboard.interval_invalid",
                    "schedule interval must be between 5 minutes and 7 days",
                ));
            }
            if schedule.enabled && schedule.environment_ids.is_empty() {
                return Err(OdxError::validation(
                    "validation.dashboard.schedule_environments_required",
                    "select at least one environment for an enabled monitor",
                ));
            }
        }
        Ok(())
    }
}
