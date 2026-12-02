//! MCP tools for inspecting, creating, patching, running and deleting Odx dashboards.
use crate::{
    clients::{Capability, ClientIdentity},
    dashboards::{Dashboard, DashboardDraft, DashboardWidget, WidgetSpec},
    execution::Core,
    output::{ErrorCode, Outcome, ToolError, ToolOutput},
    tools::{
        args::{Args, common},
        terminal::DesktopRequest,
    },
    views::ViewScheduleDraft,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// Clients without odoo:write-request may create dashboards but not change existing ones.
pub(crate) fn require_overwrite_grant(
    client: &ClientIdentity,
    existing: bool,
) -> Result<(), ToolError> {
    if existing && !client.capabilities.contains(&Capability::OdooWriteRequest) {
        return Err(ToolError::new(
            ErrorCode::Forbidden,
            "changing an existing dashboard needs the odoo:write-request capability; omit id to create a new one",
            Outcome::NotSent,
        ));
    }
    Ok(())
}

/// Resolves the environments widgets read (by id or name) to ids. A client may add only
/// environments it is granted; ones a widget already read are kept as they are.
fn resolve_widget_envs(
    granted: &[crate::config::Environment],
    widgets: &mut [DashboardWidget],
    existing: Option<&Dashboard>,
) -> Result<(), ToolError> {
    for w in widgets.iter_mut() {
        let id = w.id.clone();
        let kept: Vec<String> = existing
            .and_then(|d| d.widgets.iter().find(|old| old.id == id))
            .map(|old| old.environment_ids.clone())
            .unwrap_or_default();
        let resolve = |raw: &str| -> Result<String, ToolError> {
            let raw = raw.trim();
            if kept.iter().any(|k| k == raw) {
                return Ok(raw.to_owned());
            }
            granted
                .iter()
                .find(|e| e.id == raw || e.name.eq_ignore_ascii_case(raw))
                .map(|e| e.id.clone())
                .ok_or_else(|| {
                    ToolError::new(
                        ErrorCode::Forbidden,
                        format!(
                            "widget {id} reads {raw}, an unknown environment or one not granted to this client; list environments with envs"
                        ),
                        Outcome::NotSent,
                    )
                })
        };
        w.environment_ids = w
            .environment_ids
            .iter()
            .map(|e| resolve(e))
            .collect::<Result<_, _>>()?;
        if let WidgetSpec::Artifact { datasets, .. } | WidgetSpec::Text { datasets, .. } =
            &mut w.spec
        {
            for ds in datasets {
                if let Some(env) = ds.environment_id.as_deref() {
                    ds.environment_id = Some(resolve(env)?);
                }
            }
        }
    }
    Ok(())
}

/// Record parameters name their environment by name or id; a client may pick only granted ones,
/// and keeps one a parameter already had.
fn resolve_param_envs(
    granted: &[crate::config::Environment],
    params: &mut [crate::dashboards::DashboardParam],
    existing: Option<&Dashboard>,
) -> Result<(), ToolError> {
    for p in params.iter_mut() {
        let kept = existing
            .and_then(|d| d.params.iter().find(|old| old.id == p.id))
            .and_then(|old| match &old.kind {
                crate::dashboards::ParamKind::Record { environment_id, .. } => {
                    Some(environment_id.clone())
                }
                _ => None,
            });
        if let crate::dashboards::ParamKind::Record { environment_id, .. } = &mut p.kind {
            let raw = environment_id.trim().to_owned();
            if kept.as_deref() == Some(raw.as_str()) {
                continue;
            }
            *environment_id = granted
                .iter()
                .find(|e| e.id == raw || e.name.eq_ignore_ascii_case(&raw))
                .map(|e| e.id.clone())
                .ok_or_else(|| {
                    ToolError::new(
                        ErrorCode::Forbidden,
                        format!(
                            "parameter {} reads {raw}, an unknown environment or one not granted to this client; list environments with envs",
                            p.id
                        ),
                        Outcome::NotSent,
                    )
                })?;
        }
    }
    Ok(())
}

impl Core {
    async fn resolve_env_id_optional(
        &self,
        client: &ClientIdentity,
        env_ref: Option<&str>,
    ) -> Result<Option<String>, ToolError> {
        let Some(raw) = env_ref.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let envs = self.environments_for_client(client).await?;
        if let Some(found) = envs
            .iter()
            .find(|e| e.id == raw || e.name.eq_ignore_ascii_case(raw))
        {
            return Ok(Some(found.id.clone()));
        }
        Err(ToolError::invalid(format!(
            "unknown or ungranted environment {raw}; list available environments with envs"
        )))
    }

    async fn environments_for_client(
        &self,
        client: &ClientIdentity,
    ) -> Result<Vec<crate::config::Environment>, ToolError> {
        let s = self.inner.lock().await;
        let v = s.vault().map_err(ToolError::from)?;
        Ok(v.data()
            .environments
            .iter()
            .filter(|e| client.environment_ids.contains(&e.id))
            .cloned()
            .collect())
    }

    pub(crate) async fn tool_dashboards(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("dashboards", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let tag = args.text("tag")?.map(|s| s.trim().to_lowercase());
        let list = self.dashboards().await.map_err(ToolError::from)?;
        let names: std::collections::BTreeMap<String, String> = self
            .environments_for_client(client)
            .await?
            .into_iter()
            .map(|e| (e.id, e.name))
            .collect();
        let data: Vec<Value> = list
            .into_iter()
            .filter(|d| {
                tag.as_deref()
                    .is_none_or(|t| d.tags.iter().any(|dt| dt.to_lowercase() == t))
            })
            .map(|d| {
                let schedule = d.schedule.map(|s| {
                    let runs: Vec<_> = s
                        .last_runs
                        .into_iter()
                        .filter(|r| client.environment_ids.contains(&r.environment_id))
                        .collect();
                    json!({
                        "enabled": s.enabled,
                        "interval_minutes": s.interval_minutes,
                        "alert_on": s.alert_on,
                        "last_run_at": s.last_run_at,
                        "last_runs": runs,
                    })
                });
                let widgets: Vec<Value> = d
                    .widgets
                    .iter()
                    .map(|w| {
                        let kind = match &w.spec {
                            crate::dashboards::WidgetSpec::Kpi { .. } => "kpi",
                            crate::dashboards::WidgetSpec::Table { .. } => "table",
                            crate::dashboards::WidgetSpec::Chart { .. } => "chart",
                            crate::dashboards::WidgetSpec::Markdown { .. } => "markdown",
                            crate::dashboards::WidgetSpec::Artifact { .. } => "artifact",
                            crate::dashboards::WidgetSpec::Pivot { .. } => "pivot",
                            crate::dashboards::WidgetSpec::Text { .. } => "text",
                        };
                        let environments: Vec<&str> = w
                            .environment_ids
                            .iter()
                            .filter_map(|id| names.get(id).map(String::as_str))
                            .collect();
                        json!({
                            "id": w.id,
                            "title": w.title,
                            "kind": kind,
                            "col_span": w.col_span,
                            "environments": environments,
                        })
                    })
                    .collect();
                json!({
                    "id": d.id,
                    "name": d.name,
                    "description": d.description,
                    "tags": d.tags,
                    "widgets": widgets,
                    "schedule": schedule,
                })
            })
            .collect();
        Ok(ToolOutput {
            data: Value::Array(data),
            meta: Map::new(),
            format,
            trunc,
        })
    }

    pub(crate) async fn tool_dashboard_get(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("dashboard_get", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let reference = args.str("dashboard")?;
        let list = self.dashboards().await.map_err(ToolError::from)?;
        let mut found = list
            .into_iter()
            .find(|d| d.id == reference || d.name.eq_ignore_ascii_case(&reference))
            .ok_or_else(|| {
                ToolError::invalid(format!(
                    "no dashboard {reference}; list available dashboards with dashboards"
                ))
            })?;
        // Ungranted environments stay hidden, as in dashboards.
        for w in &mut found.widgets {
            w.environment_ids
                .retain(|id| client.environment_ids.contains(id));
        }
        if let Some(s) = found.schedule.as_mut() {
            s.environment_ids
                .retain(|id| client.environment_ids.contains(id));
            s.last_runs
                .retain(|r| client.environment_ids.contains(&r.environment_id));
        }
        let data = serde_json::to_value(found)
            .map_err(|e| ToolError::invalid(format!("serialize dashboard: {e}")))?;
        Ok(ToolOutput {
            data,
            meta: Map::new(),
            format,
            trunc,
        })
    }

    pub(crate) async fn tool_dashboard_save(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("dashboard_save", arguments)?;
        let id = args.str_opt("id")?;
        let name = args.str("name")?;
        let description = args.text("description")?.unwrap_or_default();
        let tags = match args.array("tags")? {
            Some(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let s = item
                        .as_str()
                        .ok_or_else(|| ToolError::invalid("tags must be an array of strings"))?;
                    out.push(s.to_owned());
                }
                out
            }
            None => Vec::new(),
        };
        let default_env_raw = args.str_opt("default_env")?;
        let monitor_widget_id = args.str_opt("monitor_widget_id")?;
        let widgets_val = args
            .raw("widgets")
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let widgets: Vec<DashboardWidget> = serde_json::from_value(widgets_val)
            .map_err(|e| ToolError::invalid(format!("invalid widgets: {e}")))?;
        let pages_val = args.raw("pages");
        let params_val = args.raw("params");

        let existing = match id.as_deref() {
            Some(dash_id) => self
                .dashboards()
                .await
                .map_err(ToolError::from)?
                .into_iter()
                .find(|d| d.id == dash_id),
            None => None,
        };
        require_overwrite_grant(client, existing.is_some())?;
        // Omitted pages and parameters keep their saved values.
        let pages = match pages_val {
            Some(v) => serde_json::from_value(v)
                .map_err(|e| ToolError::invalid(format!("invalid pages: {e}")))?,
            None => existing
                .as_ref()
                .map(|d| d.pages.clone())
                .unwrap_or_default(),
        };
        let mut params: Vec<crate::dashboards::DashboardParam> = match params_val {
            Some(v) => serde_json::from_value(v)
                .map_err(|e| ToolError::invalid(format!("invalid params: {e}")))?,
            None => existing
                .as_ref()
                .map(|d| d.params.clone())
                .unwrap_or_default(),
        };
        let mut widgets = widgets;
        let granted = self.environments_for_client(client).await?;
        resolve_widget_envs(&granted, &mut widgets, existing.as_ref())?;
        resolve_param_envs(&granted, &mut params, existing.as_ref())?;
        // default_env fills the widgets that name no environment.
        if let Some(env) = self
            .resolve_env_id_optional(client, default_env_raw.as_deref())
            .await?
        {
            for w in &mut widgets {
                if w.environment_ids.is_empty() && !matches!(w.spec, WidgetSpec::Markdown { .. }) {
                    w.environment_ids.push(env.clone());
                }
            }
        }
        // Omitted settings keep their saved values; the schedule is desktop-only.
        let monitor_widget_id = monitor_widget_id
            .or_else(|| existing.as_ref().and_then(|d| d.monitor_widget_id.clone()));
        let existing_schedule = existing
            .and_then(|d| d.schedule)
            .map(|s| ViewScheduleDraft {
                enabled: s.enabled,
                environment_ids: s.environment_ids,
                interval_minutes: s.interval_minutes,
                alert_on: s.alert_on,
            });

        let saved = self
            .save_dashboard_as(
                DashboardDraft {
                    pages,
                    params,
                    id,
                    name,
                    description,
                    tags,
                    widgets,
                    schedule: existing_schedule,
                    monitor_widget_id,
                },
                Some("agent"),
            )
            .await
            .map_err(ToolError::from)?;
        let _ = self.send_desktop(DesktopRequest::ViewsChanged);
        Ok(ToolOutput::compact(json!({
            "saved": true,
            "id": saved.id,
            "name": saved.name,
            "widgets": saved.widgets.len(),
        })))
    }

    pub(crate) async fn tool_dashboard_patch_widget(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("dashboard_patch_widget", arguments)?;
        let reference = args.str("dashboard")?;
        let action = args.str("action")?;
        let widget_id = args.str_opt("widget_id")?;
        let index = args
            .raw("index")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize);
        let widget_raw = args.raw("widget");

        let list = self.dashboards().await.map_err(ToolError::from)?;
        let mut dash = list
            .into_iter()
            .find(|d| d.id == reference || d.name.eq_ignore_ascii_case(&reference))
            .ok_or_else(|| {
                ToolError::invalid(format!(
                    "no dashboard {reference}; list available dashboards with dashboards"
                ))
            })?;

        let affected_id: String = match action.as_str() {
            "upsert" => {
                let raw = widget_raw
                    .ok_or_else(|| ToolError::invalid("widget is required for action=upsert"))?;
                let mut widget: DashboardWidget = serde_json::from_value(raw)
                    .map_err(|e| ToolError::invalid(format!("invalid widget: {e}")))?;
                if widget.id.trim().is_empty() {
                    widget.id = Uuid::new_v4().to_string();
                }
                let granted = self.environments_for_client(client).await?;
                resolve_widget_envs(&granted, std::slice::from_mut(&mut widget), Some(&dash))?;
                let wid = widget.id.clone();
                if let Some(pos) = dash.widgets.iter().position(|w| w.id == wid) {
                    dash.widgets[pos] = widget;
                    if let Some(target_idx) = index {
                        let item = dash.widgets.remove(pos);
                        let clamped = target_idx.min(dash.widgets.len());
                        dash.widgets.insert(clamped, item);
                    }
                } else if let Some(target_idx) = index {
                    let clamped = target_idx.min(dash.widgets.len());
                    dash.widgets.insert(clamped, widget);
                } else {
                    dash.widgets.push(widget);
                }
                wid
            }
            "remove" => {
                let wid = widget_id
                    .ok_or_else(|| ToolError::invalid("widget_id is required for action=remove"))?;
                let before = dash.widgets.len();
                dash.widgets.retain(|w| w.id != wid);
                if dash.widgets.len() == before {
                    return Err(ToolError::invalid(format!(
                        "widget {wid} not found in dashboard {}",
                        dash.name
                    )));
                }
                wid
            }
            "move" => {
                let wid = widget_id
                    .ok_or_else(|| ToolError::invalid("widget_id is required for action=move"))?;
                let target_idx =
                    index.ok_or_else(|| ToolError::invalid("index is required for action=move"))?;
                let pos = dash
                    .widgets
                    .iter()
                    .position(|w| w.id == wid)
                    .ok_or_else(|| {
                        ToolError::invalid(format!(
                            "widget {wid} not found in dashboard {}",
                            dash.name
                        ))
                    })?;
                let item = dash.widgets.remove(pos);
                let clamped = target_idx.min(dash.widgets.len());
                dash.widgets.insert(clamped, item);
                wid
            }
            other => {
                return Err(ToolError::invalid(format!(
                    "unsupported action {other}; expected upsert, remove, or move"
                )));
            }
        };

        let schedule = dash.schedule.map(|s| ViewScheduleDraft {
            enabled: s.enabled,
            environment_ids: s.environment_ids,
            interval_minutes: s.interval_minutes,
            alert_on: s.alert_on,
        });
        let saved = self
            .save_dashboard_as(
                DashboardDraft {
                    pages: dash.pages,
                    params: dash.params,
                    id: Some(dash.id),
                    name: dash.name,
                    description: dash.description,
                    tags: dash.tags,
                    widgets: dash.widgets,
                    schedule,
                    monitor_widget_id: dash.monitor_widget_id,
                },
                Some("agent"),
            )
            .await
            .map_err(ToolError::from)?;
        let _ = self.send_desktop(DesktopRequest::ViewsChanged);
        Ok(ToolOutput::compact(json!({
            "saved": true,
            "dashboard_id": saved.id,
            "widget_id": affected_id,
            "widgets": saved.widgets.len(),
        })))
    }

    pub(crate) async fn tool_dashboard_run(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("dashboard_run", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let reference = args.str("dashboard")?;
        let widget_id = args.str_opt("widget_id")?;
        let params: std::collections::BTreeMap<String, Value> = match args.raw("params") {
            Some(v) => serde_json::from_value(v)
                .map_err(|e| ToolError::invalid(format!("params must be an object: {e}")))?,
            None => Default::default(),
        };

        let list = self.dashboards().await.map_err(ToolError::from)?;
        let found = list
            .into_iter()
            .find(|d| d.id == reference || d.name.eq_ignore_ascii_case(&reference))
            .ok_or_else(|| {
                ToolError::invalid(format!(
                    "no dashboard {reference}; list available dashboards with dashboards"
                ))
            })?;

        // Every environment the run reads must be granted to this client.
        for w in &found.widgets {
            if widget_id.as_deref().is_some_and(|id| id != w.id) {
                continue;
            }
            if w.environment_ids
                .iter()
                .any(|id| !client.environment_ids.contains(id))
            {
                return Err(ToolError::new(
                    ErrorCode::Forbidden,
                    format!(
                        "widget {} reads an environment not granted to this client",
                        w.id
                    ),
                    Outcome::NotSent,
                ));
            }
        }

        let data = if let Some(wid) = widget_id {
            let res = self
                .run_dashboard_widget(&found.id, &wid, &params)
                .await
                .map_err(ToolError::from)?;
            serde_json::to_value(res)
                .map_err(|e| ToolError::invalid(format!("serialize widget result: {e}")))?
        } else {
            let res = self
                .run_dashboard(&found.id, &params)
                .await
                .map_err(ToolError::from)?;
            serde_json::to_value(res)
                .map_err(|e| ToolError::invalid(format!("serialize dashboard result: {e}")))?
        };

        Ok(ToolOutput {
            data,
            meta: Map::new(),
            format,
            trunc,
        })
    }

    pub(crate) async fn tool_dashboard_delete(
        &self,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("dashboard_delete", arguments)?;
        let reference = args.str("dashboard")?;
        let list = self.dashboards().await.map_err(ToolError::from)?;
        let found = list
            .into_iter()
            .find(|d| d.id == reference || d.name.eq_ignore_ascii_case(&reference))
            .ok_or_else(|| {
                ToolError::invalid(format!(
                    "no dashboard {reference}; list available dashboards with dashboards"
                ))
            })?;
        self.delete_dashboard(&found.id)
            .await
            .map_err(ToolError::from)?;
        let _ = self.send_desktop(DesktopRequest::ViewsChanged);
        Ok(ToolOutput::compact(json!({
            "deleted": true,
            "id": found.id,
            "name": found.name,
        })))
    }
}
