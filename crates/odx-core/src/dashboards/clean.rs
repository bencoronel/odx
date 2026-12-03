//! Whitespace and blanks trimmed from a widget before it is saved.
use super::{ArtifactDataset, DashboardWidget, WidgetAction, WidgetSpec};
use serde_json::Value;
use uuid::Uuid;

fn trim_opt(v: &mut Option<String>) {
    *v = v
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
}

/// Trimmed, without blanks (and without repeats with `unique`).
fn trim_list(v: &mut Vec<String>, unique: bool) {
    let mut out: Vec<String> = Vec::with_capacity(v.len());
    for s in v.iter().map(|s| s.trim()) {
        let repeated = unique && out.iter().any(|x| x == s);
        if !s.is_empty() && !repeated {
            out.push(s.to_owned());
        }
    }
    *v = out;
}

pub(super) fn trim(s: &mut String) {
    *s = s.trim().to_owned();
}

fn clean_dataset(ds: &mut ArtifactDataset) {
    trim(&mut ds.name);
    trim(&mut ds.model);
    trim_list(&mut ds.fields, false);
    trim_list(&mut ds.groupby, false);
    trim_opt(&mut ds.order);
    trim_opt(&mut ds.environment_id);
}

pub(super) fn clean_widget(mut w: DashboardWidget) -> DashboardWidget {
    trim(&mut w.id);
    if w.id.is_empty() {
        w.id = Uuid::new_v4().to_string();
    }
    trim(&mut w.title);
    trim(&mut w.description);
    trim_list(&mut w.environment_ids, true);
    trim_opt(&mut w.page);
    trim_opt(&mut w.css);
    match &mut w.action {
        Some(WidgetAction::SetParam { param, field, page }) => {
            trim(param);
            trim_opt(field);
            trim_opt(page);
        }
        Some(WidgetAction::OpenPage { page }) => trim(page),
        Some(WidgetAction::OpenRecord) | None => {}
    }
    match &mut w.spec {
        WidgetSpec::Kpi {
            model,
            suffix,
            compare_param,
            target,
            sparkline,
            ..
        } => {
            trim(model);
            trim(suffix);
            trim_opt(compare_param);
            if let Some(Value::String(src)) = target {
                trim(src);
            }
            if let Some(line) = sparkline {
                trim(&mut line.field);
                trim(&mut line.granularity);
            }
        }
        WidgetSpec::Table {
            model,
            fields,
            order,
            ..
        } => {
            trim(model);
            trim_list(fields, false);
            trim_opt(order);
        }
        WidgetSpec::Chart {
            model,
            groupby,
            order,
            series_groupby,
            ..
        } => {
            trim(model);
            trim(groupby);
            trim_opt(order);
            trim_opt(series_groupby);
        }
        // Markdown reads nothing; a section header spans the row.
        WidgetSpec::Markdown { section, .. } => {
            w.environment_ids.clear();
            if *section {
                (w.col_span, w.col_start) = (12, None);
            }
        }
        WidgetSpec::Pivot {
            model,
            rows,
            columns,
            ..
        } => {
            trim(model);
            trim(rows);
            trim(columns);
        }
        WidgetSpec::Text { datasets, .. } => datasets.iter_mut().for_each(clean_dataset),
        WidgetSpec::Artifact {
            datasets,
            allowed_models,
            plugin,
            ..
        } => {
            trim_list(allowed_models, true);
            if let Some(id) = plugin {
                *id = id.trim().to_owned();
            }
            datasets.iter_mut().for_each(clean_dataset);
        }
    }
    w
}
