//! Older dashboard shapes: legacy saved views (single-table dashboards) and a dashboard-wide environment.
use super::*;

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
            row_start: None,
            refresh_minutes: None,
            hide_header: false,
            css: None,
            height: None,
            environment_ids: Vec::new(),
            spec: WidgetSpec::Table {
                totals: false,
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
        let (columns, totals) = match &mut widget.spec {
            WidgetSpec::Table {
                columns, totals, ..
            } => (std::mem::take(columns), *totals),
            _ => (Vec::new(), false),
        };
        widget.spec = WidgetSpec::Table {
            totals,
            columns,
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
}
