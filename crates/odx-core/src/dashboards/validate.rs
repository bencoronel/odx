//! Validation of dashboards, widgets and artifact datasets before they are saved or run.
use super::{
    ArtifactDataset, ArtifactDatasetKind, DashboardDraft, DashboardWidget, KpiAggregate,
    MAX_ARTIFACT_DATASETS, MAX_ARTIFACT_HEIGHT, MAX_ARTIFACT_HTML_LEN, MAX_ARTIFACT_MODELS,
    MAX_CHART_LIMIT, MAX_DASHBOARD_DESCRIPTION, MAX_DASHBOARD_NAME, MAX_DASHBOARD_TAGS,
    MAX_INTERVAL_MINUTES, MAX_MARKDOWN_LEN, MAX_WIDGET_DESCRIPTION, MAX_WIDGET_ENVIRONMENTS,
    MAX_WIDGET_TITLE, MAX_WIDGETS_PER_DASHBOARD, MIN_ARTIFACT_HEIGHT, MIN_INTERVAL_MINUTES,
    ParamKind, WidgetAction, WidgetSpec,
    expr::Expr,
    params::{validate_pages, validate_params},
    template::Template,
};
use crate::{
    error::{OdxError, Result},
    odoo::vocabulary::{
        valid_aggregate, valid_field_path, valid_groupby, valid_model, validate_domain,
    },
    views::MAX_VIEW_LIMIT,
};
use serde_json::Value;

const MIN_WIDGET_HEIGHT: u32 = 120;
const MAX_WIDGET_HEIGHT: u32 = 1600;
const MAX_KPI_SUFFIX: usize = 32;
const MAX_TAG_LEN: usize = 40;
const MAX_FIELDS: usize = 50;
const MAX_GROUPBY_FIELDS: usize = 20;
const MAX_ORDER_LEN: usize = 256;
/// The whole dashboard as JSON, as large as all its kept revisions (`MAX_REVISIONS_BYTES`).
pub(crate) const MAX_DASHBOARD_BYTES: usize = 4 * 1024 * 1024;

fn valid_simple_field(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 120
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn valid_order_with(order: Option<&str>, nulls_ok: bool, field_ok: impl Fn(&str) -> bool) -> bool {
    let Some(raw) = order.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if raw.len() > MAX_ORDER_LEN {
        return false;
    }
    raw.split(',').all(|part| {
        let mut tokens: Vec<&str> = part.split_whitespace().collect();
        if nulls_ok
            && let [.., n, pos] = tokens.as_slice()
            && n.eq_ignore_ascii_case("nulls")
            && matches!(pos.to_ascii_lowercase().as_str(), "first" | "last")
        {
            tokens.truncate(tokens.len() - 2);
        }
        match tokens.as_slice() {
            [f] => field_ok(f),
            [f, dir] => field_ok(f) && matches!(dir.to_ascii_lowercase().as_str(), "asc" | "desc"),
            _ => false,
        }
    })
}

fn valid_table_order(order: Option<&str>) -> bool {
    // Saved views carry Odoo's `nulls first|last`, which search_read accepts.
    valid_order_with(order, true, valid_simple_field)
}

fn valid_group_order(order: Option<&str>) -> bool {
    valid_order_with(order, false, |f| valid_aggregate(f) || valid_groupby(f))
}

/// A read_group groupby (`field` or `field:granularity`), as the read_group tool accepts it.
fn valid_groupby_expr(raw: &str) -> bool {
    valid_groupby(raw.trim())
}

/// The model and domain every Odoo-reading widget has.
fn validate_source(model: &str, domain: &Value) -> Result<()> {
    if !valid_model(model.trim()) {
        return Err(OdxError::validation(
            "validation.dashboard.model_invalid",
            "invalid Odoo model name",
        ));
    }
    validate_domain_value(domain)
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
    validate_source(&ds.model, &ds.domain)?;
    if ds.limit < 1 || ds.limit > MAX_VIEW_LIMIT {
        return Err(OdxError::validation(
            "validation.dashboard.limit_invalid",
            "limit must be between 1 and 500",
        ));
    }
    match ds.kind {
        ArtifactDatasetKind::SearchRead => {
            if ds.fields.len() > MAX_FIELDS || ds.fields.iter().any(|f| !valid_field_path(f.trim()))
            {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "dataset takes at most 50 valid field names",
                ));
            }
            if !valid_table_order(ds.order.as_deref()) {
                return Err(invalid_widget("invalid dataset order clause"));
            }
        }
        ArtifactDatasetKind::ReadGroup => {
            if ds.groupby.len() > MAX_GROUPBY_FIELDS
                || ds.groupby.iter().any(|g| !valid_groupby_expr(g))
            {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid groupby expression",
                ));
            }
            if ds.fields.len() > MAX_FIELDS || ds.fields.iter().any(|f| !valid_aggregate(f.trim()))
            {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid aggregate field name",
                ));
            }
            if !valid_group_order(ds.order.as_deref()) {
                return Err(invalid_widget("invalid dataset order clause"));
            }
        }
        ArtifactDatasetKind::SearchCount => {
            if !valid_table_order(ds.order.as_deref()) {
                return Err(invalid_widget("invalid dataset order clause"));
            }
        }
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
        .is_some_and(|start| start < 1 || start.saturating_add(widget.col_span) > 13)
    {
        return Err(invalid_widget(
            "widget col_start must keep the widget within 12 columns",
        ));
    }
    if widget
        .row_start
        .is_some_and(|start| !(1..=500).contains(&start))
    {
        return Err(invalid_widget("widget row_start must be between 1 and 500"));
    }
    if widget
        .height
        .is_some_and(|h| !(MIN_WIDGET_HEIGHT..=MAX_WIDGET_HEIGHT).contains(&h))
    {
        return Err(invalid_widget(
            "widget height must be between 120 and 1600 pixels",
        ));
    }
    if widget.refresh_minutes.is_some_and(|m| m > 60) {
        return Err(invalid_widget(
            "widget refresh_minutes must be between 0 and 60",
        ));
    }
    crate::extensions::clean_css(widget.css.as_deref(), crate::extensions::MAX_WIDGET_CSS)
        .map_err(|e| OdxError::validation("validation.dashboard.widget_invalid", e.to_string()))?;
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
            suffix,
            target,
            sparkline,
            ..
        } => {
            validate_source(model, domain)?;
            validate_aggregate(aggregate)?;
            if suffix.trim().chars().count() > MAX_KPI_SUFFIX {
                return Err(invalid_widget("kpi suffix is limited to 32 characters"));
            }
            match target {
                None | Some(Value::Number(_)) => {}
                Some(Value::String(src)) => {
                    Expr::parse(src).map_err(|e| {
                        OdxError::validation(
                            "validation.dashboard.widget_invalid",
                            format!("target: {e}"),
                        )
                    })?;
                }
                Some(_) => return Err(invalid_widget("target must be a number or an expression")),
            }
            if let Some(line) = sparkline
                && (!valid_simple_field(&line.field)
                    || !["day", "week", "month", "quarter", "year"]
                        .contains(&line.granularity.as_str()))
            {
                return Err(invalid_widget(
                    "sparkline needs a date field and a granularity of day, week, month, quarter or year",
                ));
            }
        }
        WidgetSpec::Table {
            model,
            domain,
            fields,
            order,
            limit,
            ..
        } => {
            validate_source(model, domain)?;
            // No fields reads the model's default columns, as a table from a saved view does.
            if fields.len() > MAX_FIELDS || fields.iter().any(|f| !valid_field_path(f.trim())) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "table allows up to 50 valid field names",
                ));
            }
            if !valid_table_order(order.as_deref()) {
                return Err(invalid_widget("invalid table order clause"));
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
            order,
            ..
        } => {
            validate_source(model, domain)?;
            // No groupby: one bar per environment.
            if !groupby.trim().is_empty() && !valid_groupby_expr(groupby) {
                return Err(OdxError::validation(
                    "validation.dashboard.fields_invalid",
                    "invalid groupby expression",
                ));
            }
            validate_aggregate(measure)?;
            if !valid_group_order(order.as_deref()) {
                return Err(invalid_widget("invalid chart order clause"));
            }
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
            validate_source(model, domain)?;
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
                return Err(invalid_template(
                    "exceeds 20,000 bytes",
                    "text template exceeds 20,000 bytes",
                ));
            }
            Template::parse(template)
                .map_err(|e| invalid_template(&e.to_string(), format!("template: {e}")))?;
            validate_datasets(widget, datasets)?;
        }
        WidgetSpec::Markdown { content, .. } => {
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
            plugin,
        } => {
            if plugin
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 64)
            {
                return Err(invalid_widget("plugin must be a plugin id"));
            }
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

/// A text widget's template error; the window shows `reason`.
fn invalid_template(reason: &str, message: impl Into<String>) -> OdxError {
    OdxError::validation_with_params(
        "validation.dashboard.template_invalid",
        serde_json::json!({ "reason": reason }),
        message,
    )
}

fn validate_datasets(widget: &DashboardWidget, datasets: &[ArtifactDataset]) -> Result<()> {
    if datasets.len() > MAX_ARTIFACT_DATASETS {
        return Err(invalid_widget("a widget can have at most 10 datasets"));
    }
    let mut names = std::collections::HashSet::new();
    for ds in datasets {
        validate_dataset(ds)?;
        if !names.insert(ds.name.trim()) {
            return Err(invalid_widget(
                "dataset names must be unique within a widget",
            ));
        }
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
            let mut names = std::collections::HashSet::new();
            for c in columns {
                if !valid_simple_field(&c.name) || c.label.chars().count() > 60 {
                    return Err(invalid_widget("invalid computed column name or label"));
                }
                if !names.insert(c.name.trim()) {
                    return Err(invalid_widget(
                        "computed column names must be unique within a table",
                    ));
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
        && !param(p)
            .is_some_and(|x| matches!(x.kind, ParamKind::Month | ParamKind::DateRange { .. }))
    {
        return Err(invalid_widget(
            "compare_param must be a month or date range parameter",
        ));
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
        if self
            .tags
            .iter()
            .any(|t| t.trim().chars().count() > MAX_TAG_LEN)
        {
            return Err(OdxError::validation(
                "validation.dashboard.tag_too_long",
                "each dashboard tag is limited to 40 characters",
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
        // The schedule is left out: it is small and bounded.
        let size = serde_json::to_vec(&(
            &self.name,
            &self.description,
            &self.tags,
            &self.pages,
            &self.params,
            &self.widgets,
        ))?
        .len();
        if size > MAX_DASHBOARD_BYTES {
            return Err(OdxError::validation(
                "validation.dashboard.too_large",
                "a dashboard is limited to 4 MiB of JSON",
            ));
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base_draft(widgets: Vec<DashboardWidget>) -> DashboardDraft {
        serde_json::from_value(json!({
            "name": "Valid",
            "widgets": widgets
        }))
        .unwrap()
    }

    #[test]
    fn rejects_duplicate_datasets_columns_bad_orders_and_oversized_bounds() {
        // Empty Table.fields (a table from a saved view) and `nulls last` orders accepted.
        let empty_fields: DashboardWidget = serde_json::from_value(json!({
            "id": "t", "title": "T", "spec": {"kind": "table", "model": "res.partner", "fields": [],
                "order": "date desc nulls last, id"}
        }))
        .unwrap();
        assert!(validate_widget(&empty_fields).is_ok());

        // > 50 fields rejected.
        let many_fields: Vec<String> = (0..51).map(|i| format!("f_{i}")).collect();
        let too_many_fields: DashboardWidget = serde_json::from_value(json!({
            "id": "t", "title": "T", "spec": {"kind": "table", "model": "res.partner", "fields": many_fields}
        }))
        .unwrap();
        assert!(validate_widget(&too_many_fields).is_err());

        // Duplicate computed column names rejected.
        let dup_cols: DashboardWidget = serde_json::from_value(json!({
            "id": "t", "title": "T", "spec": {
                "kind": "table", "model": "res.partner", "fields": ["name"],
                "columns": [{"name": "c", "expr": "1"}, {"name": "c", "expr": "2"}]
            }
        }))
        .unwrap();
        assert!(validate_widget(&dup_cols).is_err());

        // Duplicate dataset names rejected in Artifact and Text.
        let dup_ds: DashboardWidget = serde_json::from_value(json!({
            "id": "a", "title": "A", "spec": {
                "kind": "artifact", "html": "<div/>",
                "datasets": [
                    {"name": "d1", "kind": "search_count", "model": "res.partner"},
                    {"name": "d1", "kind": "search_count", "model": "res.users"}
                ]
            }
        }))
        .unwrap();
        assert!(validate_widget(&dup_ds).is_err());

        let dup_text_ds: DashboardWidget = serde_json::from_value(json!({
            "id": "tx", "title": "Tx", "spec": {
                "kind": "text", "template": "{{d1}}",
                "datasets": [
                    {"name": "d1", "kind": "search_count", "model": "res.partner"},
                    {"name": "d1", "kind": "search_count", "model": "res.users"}
                ]
            }
        }))
        .unwrap();
        assert!(validate_widget(&dup_text_ds).is_err());

        // Unsafe order clauses rejected; valid ones accepted.
        let bad_table_order: DashboardWidget = serde_json::from_value(json!({
            "id": "t", "title": "T", "spec": {
                "kind": "table", "model": "res.partner", "fields": ["name"], "order": "name; drop"
            }
        }))
        .unwrap();
        assert!(validate_widget(&bad_table_order).is_err());

        let good_table_order: DashboardWidget = serde_json::from_value(json!({
            "id": "t", "title": "T", "spec": {
                "kind": "table", "model": "res.partner", "fields": ["name"], "order": "name asc, id desc"
            }
        }))
        .unwrap();
        assert!(validate_widget(&good_table_order).is_ok());

        let good_chart_order: DashboardWidget = serde_json::from_value(json!({
            "id": "c", "title": "C", "spec": {
                "kind": "chart", "model": "res.partner", "groupby": "create_date:month",
                "order": "create_date:month desc"
            }
        }))
        .unwrap();
        assert!(validate_widget(&good_chart_order).is_ok());

        let bad_chart_order: DashboardWidget = serde_json::from_value(json!({
            "id": "c", "title": "C", "spec": {
                "kind": "chart", "model": "res.partner", "groupby": "state", "order": "state nulls last"
            }
        }))
        .unwrap();
        assert!(validate_widget(&bad_chart_order).is_err());

        // KPI suffix bound.
        let long_suffix: DashboardWidget = serde_json::from_value(json!({
            "id": "k", "title": "K", "spec": {
                "kind": "kpi", "model": "res.partner", "suffix": "x".repeat(33)
            }
        }))
        .unwrap();
        assert!(validate_widget(&long_suffix).is_err());

        // Tag length bound.
        let mut d = base_draft(vec![]);
        d.tags = vec!["a".repeat(41)];
        assert!(d.validate().is_err());

        // ParamOption value/label bounds.
        let mut d2 = base_draft(vec![]);
        d2.params = serde_json::from_value(json!([{
            "id": "s", "label": "S", "kind": "select",
            "options": [{"value": "", "label": "Empty"}]
        }]))
        .unwrap();
        assert!(d2.validate().is_err());
    }

    #[test]
    fn rejects_a_dashboard_over_the_total_size_cap() {
        let artifact = |id: usize| -> DashboardWidget {
            serde_json::from_value(json!({
                "id": format!("a{id}"), "title": "A",
                "spec": {"kind": "artifact", "html": "x".repeat(MAX_ARTIFACT_HTML_LEN), "datasets": []}
            }))
            .unwrap()
        };
        assert!(
            base_draft((0..8).map(artifact).collect())
                .validate()
                .is_ok()
        );
        let err = base_draft((0..9).map(artifact).collect())
            .validate()
            .unwrap_err();
        assert_eq!(err.code(), "validation.dashboard.too_large");
    }

    #[test]
    fn a_broken_template_tells_the_window_why_and_mcp_clients_as_before() {
        let widget: DashboardWidget = serde_json::from_value(json!({
            "id": "w", "title": "T", "col_span": 6, "environment_ids": [],
            "spec": {"kind": "text", "template": "{{#if x}}never closed", "datasets": []}
        }))
        .unwrap();
        let error = validate_widget(&widget).unwrap_err();
        assert_eq!(error.code(), "validation.dashboard.template_invalid");
        let reason = error.ui_params()["reason"].as_str().unwrap().to_owned();
        assert!(!reason.is_empty());
        let tool = crate::output::ToolError::from(error);
        assert_eq!(tool.message, format!("template: {reason}"));
        assert_eq!(tool.envelope("r")["error"]["code"], "invalid_arguments");
        assert!(!tool.envelope("r").to_string().contains("template_invalid"));
    }
}
