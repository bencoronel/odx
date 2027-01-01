//! MCP tools for inspecting, creating, patching, running and deleting Odx dashboards.
use crate::{
    clients::{Capability, ClientIdentity},
    dashboards::{
        CONFLICT, Dashboard, DashboardDraft, DashboardParam, DashboardWidget, ParamKind,
        ViewScheduleDraft, WidgetSpec,
    },
    execution::{Core, DesktopRequest},
    output::{ErrorCode, Outcome, ToolError, ToolOutput},
    tools::args::{Args, common},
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

fn param_env(p: &DashboardParam) -> Option<&String> {
    match &p.kind {
        ParamKind::Record { environment_id, .. } => Some(environment_id),
        _ => None,
    }
}

/// A widget reading an environment this client is not granted: the client sees and changes only its layout.
fn foreign(client: &ClientIdentity, w: &DashboardWidget) -> bool {
    w.environment_ids
        .iter()
        .any(|e| !client.environment_ids.contains(e))
}

/// A dashboard is listed unless everything it reads (or monitors) is on ungranted environments.
pub(super) fn visible(client: &ClientIdentity, d: &Dashboard) -> bool {
    let mut envs = d
        .widgets
        .iter()
        .flat_map(|w| &w.environment_ids)
        .chain(d.params.iter().filter_map(param_env))
        .chain(d.schedule.iter().flat_map(|s| &s.environment_ids))
        .peekable();
    envs.peek().is_none() || envs.any(|e| client.environment_ids.contains(e))
}

fn ungranted(what: String) -> ToolError {
    ToolError::new(
        ErrorCode::Forbidden,
        format!("{what} reads an environment not granted to this client"),
        Outcome::NotSent,
    )
}

/// Resolves the environments widgets read (by id or name) to ids. A client may add only
/// environments it is granted; ungranted ones a saved widget reads are kept while its spec is unchanged.
fn resolve_widget_envs(
    granted: &[crate::config::Environment],
    widgets: &mut [DashboardWidget],
    existing: Option<&Dashboard>,
) -> Result<(), ToolError> {
    for w in widgets.iter_mut() {
        let id = w.id.trim().to_owned();
        let old = existing.and_then(|d| d.widgets.iter().find(|old| old.id == id));
        let kept: Vec<String> = old
            .into_iter()
            .flat_map(|o| &o.environment_ids)
            .filter(|e| !granted.iter().any(|g| g.id == **e))
            .cloned()
            .collect();
        let resolve = |raw: &str| -> Result<String, ToolError> {
            let raw = raw.trim();
            if kept.iter().any(|k| k == raw) {
                return Ok(raw.to_owned());
            }
            granted
                .iter()
                .find(|e| e.is_called(raw))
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
        if let Some(old) = old
            && !kept.is_empty()
        {
            if w.spec != old.spec {
                return Err(ungranted(format!("widget {id} cannot change its spec: it")));
            }
            // dashboard_get hides them, so a resend without them keeps them.
            for e in kept {
                if !w.environment_ids.contains(&e) {
                    w.environment_ids.push(e);
                }
            }
        }
    }
    Ok(())
}

/// Saved widgets on ungranted environments that a save leaves out stay where they were.
fn keep_foreign_widgets(
    client: &ClientIdentity,
    widgets: &mut Vec<DashboardWidget>,
    existing: Option<&Dashboard>,
) {
    for (i, old) in existing
        .into_iter()
        .flat_map(|d| d.widgets.iter().enumerate())
    {
        if foreign(client, old) && !widgets.iter().any(|w| w.id.trim() == old.id) {
            widgets.insert(i.min(widgets.len()), old.clone());
        }
    }
}

/// Record parameters name their environment by name or id; a client may pick only granted ones.
/// A saved parameter on an ungranted environment stays as it is, also when left out.
fn resolve_param_envs(
    client: &ClientIdentity,
    granted: &[crate::config::Environment],
    params: &mut Vec<DashboardParam>,
    existing: Option<&Dashboard>,
) -> Result<(), ToolError> {
    let saved = existing.map(|d| d.params.as_slice()).unwrap_or_default();
    let is_foreign =
        |p: &DashboardParam| param_env(p).is_some_and(|e| !client.environment_ids.contains(e));
    for p in params.iter_mut() {
        if let Some(old) = saved
            .iter()
            .find(|old| old.id == p.id.trim() && is_foreign(old))
        {
            // dashboard_get blanks the environment: compare the rest.
            let mut same = p.clone();
            same.id = old.id.clone();
            if let (ParamKind::Record { environment_id, .. }, Some(env)) =
                (&mut same.kind, param_env(old))
            {
                environment_id.clone_from(env);
            }
            if same != *old {
                return Err(ungranted(format!("parameter {} cannot change: it", old.id)));
            }
            *p = old.clone();
            continue;
        }
        if let ParamKind::Record { environment_id, .. } = &mut p.kind {
            let raw = environment_id.trim().to_owned();
            *environment_id = granted
                .iter()
                .find(|e| e.is_called(&raw))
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
    for old in saved {
        if is_foreign(old) && !params.iter().any(|p| p.id == old.id) {
            params.push(old.clone());
        }
    }
    Ok(())
}

fn schedule_draft(s: Option<crate::dashboards::ViewSchedule>) -> Option<ViewScheduleDraft> {
    s.map(|s| ViewScheduleDraft {
        enabled: s.enabled,
        environment_ids: s.environment_ids,
        interval_minutes: s.interval_minutes,
        alert_on: s.alert_on,
    })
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
        if let Some(found) = envs.iter().find(|e| e.is_called(raw)) {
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
        if arguments.get("dashboard").is_some() {
            if arguments.get("tag").is_some() {
                return Err(ToolError::invalid(
                    "tag filters the list; it cannot be used with dashboard",
                ));
            }
            return self.tool_dashboard_get(client, arguments).await;
        }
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
            .filter(|d| visible(client, d))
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

    /// A dashboard this client may see, by id or name.
    async fn visible_dashboard(
        &self,
        client: &ClientIdentity,
        reference: &str,
    ) -> Result<Dashboard, ToolError> {
        self.dashboard(reference)
            .await
            .map_err(ToolError::from)?
            .filter(|d| visible(client, d))
            .ok_or_else(|| {
                ToolError::invalid(format!(
                    "no dashboard {reference}; list available dashboards with dashboards"
                ))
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
        let mut found = self.visible_dashboard(client, &reference).await?;
        // Ungranted environments stay hidden, as in dashboards: so do the specs of widgets reading them.
        let hidden: Vec<bool> = found.widgets.iter().map(|w| foreign(client, w)).collect();
        for w in &mut found.widgets {
            w.environment_ids
                .retain(|id| client.environment_ids.contains(id));
        }
        for p in &mut found.params {
            if let ParamKind::Record { environment_id, .. } = &mut p.kind
                && !client.environment_ids.contains(environment_id)
            {
                environment_id.clear();
            }
        }
        if let Some(s) = found.schedule.as_mut() {
            s.environment_ids
                .retain(|id| client.environment_ids.contains(id));
            s.last_runs
                .retain(|r| client.environment_ids.contains(&r.environment_id));
        }
        let mut data = serde_json::to_value(found)
            .map_err(|e| ToolError::invalid(format!("serialize dashboard: {e}")))?;
        if let Some(widgets) = data.get_mut("widgets").and_then(Value::as_array_mut) {
            for (w, hide) in widgets.iter_mut().zip(hidden) {
                if hide {
                    let kind = w["spec"]["kind"].clone();
                    w["spec"] = json!({ "kind": kind });
                    w["hidden"] = json!(
                        "reads an environment not granted to this client; dashboard_save keeps it when left out"
                    );
                }
            }
        }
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
        let expected_updated_at = args.str_opt("expected_updated_at")?;
        let widgets_val = args
            .raw("widgets")
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let mut widgets: Vec<DashboardWidget> = serde_json::from_value(widgets_val)
            .map_err(|e| ToolError::invalid(format!("invalid widgets: {e}")))?;
        let pages_val = args.raw("pages");
        let params_val = args.raw("params");

        let existing = match id.as_deref() {
            Some(dash_id) => self
                .dashboard(dash_id)
                .await
                .map_err(ToolError::from)?
                .filter(|d| d.id == dash_id),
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
        let mut params: Vec<DashboardParam> = match params_val {
            Some(v) => serde_json::from_value(v)
                .map_err(|e| ToolError::invalid(format!("invalid params: {e}")))?,
            None => existing
                .as_ref()
                .map(|d| d.params.clone())
                .unwrap_or_default(),
        };
        let granted = self.environments_for_client(client).await?;
        resolve_widget_envs(&granted, &mut widgets, existing.as_ref())?;
        resolve_param_envs(client, &granted, &mut params, existing.as_ref())?;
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
        keep_foreign_widgets(client, &mut widgets, existing.as_ref());
        // Omitted settings keep their saved values; the schedule is desktop-only.
        let monitor_widget_id = monitor_widget_id
            .or_else(|| existing.as_ref().and_then(|d| d.monitor_widget_id.clone()));
        // What was kept above was read from this version: a concurrent change makes the save a conflict.
        let expected_updated_at =
            expected_updated_at.or_else(|| existing.as_ref().map(|d| d.updated_at.to_rfc3339()));
        let schedule = schedule_draft(existing.and_then(|d| d.schedule));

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
                    schedule,
                    monitor_widget_id,
                    expected_updated_at,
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
            "updated_at": saved.updated_at,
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
        let index = if args.has("index") {
            Some(args.int("index", 0, 0, i64::from(u32::MAX))? as usize)
        } else {
            None
        };
        let widget_raw = args.raw("widget");
        let granted = self.environments_for_client(client).await?;
        // Read, change and save; a concurrent save in between is a conflict, so read again and redo.
        let mut attempt = 0;
        loop {
            attempt += 1;
            let dash = self.visible_dashboard(client, &reference).await?;
            let (draft, affected_id) = patch_widgets(
                client,
                &granted,
                dash,
                &action,
                widget_id.as_deref(),
                index,
                widget_raw.clone(),
            )?;
            match self.save_dashboard_as(draft, Some("agent")).await {
                Err(e) if e.code() == CONFLICT && attempt < 3 => continue,
                Err(e) => return Err(ToolError::from(e)),
                Ok(saved) => {
                    let _ = self.send_desktop(DesktopRequest::ViewsChanged);
                    return Ok(ToolOutput::compact(json!({
                        "saved": true,
                        "dashboard_id": saved.id,
                        "widget_id": affected_id,
                        "widgets": saved.widgets.len(),
                    })));
                }
            }
        }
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
        let offset = args.int(
            "offset",
            0,
            0,
            i64::from(crate::dashboards::MAX_ARTIFACT_QUERY_OFFSET),
        )? as u32;
        if offset > 0 && widget_id.is_none() {
            return Err(ToolError::invalid("offset requires widget_id"));
        }
        let params: std::collections::BTreeMap<String, Value> = match args.raw("params") {
            Some(v) => serde_json::from_value(v)
                .map_err(|e| ToolError::invalid(format!("params must be an object: {e}")))?,
            None => Default::default(),
        };
        let found = self.visible_dashboard(client, &reference).await?;

        // Every environment the run reads must be granted to this client.
        for w in &found.widgets {
            if widget_id.as_deref().is_some_and(|id| id != w.id) {
                continue;
            }
            if foreign(client, w) {
                return Err(ungranted(format!("widget {}", w.id)));
            }
        }

        let data = if let Some(wid) = widget_id {
            let res = self
                .run_dashboard_widget_as(&found.id, &wid, &params, offset, Some(client))
                .await
                .map_err(ToolError::from)?;
            serde_json::to_value(res)
                .map_err(|e| ToolError::invalid(format!("serialize widget result: {e}")))?
        } else {
            let res = self
                .run_dashboard_as(&found.id, &params, Some(client))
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
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("dashboard_delete", arguments)?;
        let reference = args.str("dashboard")?;
        let found = self.visible_dashboard(client, &reference).await?;
        if let Some(w) = found.widgets.iter().find(|w| foreign(client, w)) {
            return Err(ungranted(format!("cannot delete: widget {}", w.id)));
        }
        if let Some(p) = found
            .params
            .iter()
            .find(|p| param_env(p).is_some_and(|e| !client.environment_ids.contains(e)))
        {
            return Err(ungranted(format!("cannot delete: parameter {}", p.id)));
        }
        // The last version stays among the revisions, so the user can restore it.
        self.delete_dashboard_as(&found.id, "agent")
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

/// One patch of `dash`'s widgets, as the draft that saves it (expecting the version read).
fn patch_widgets(
    client: &ClientIdentity,
    granted: &[crate::config::Environment],
    mut dash: Dashboard,
    action: &str,
    widget_id: Option<&str>,
    index: Option<usize>,
    widget_raw: Option<Value>,
) -> Result<(DashboardDraft, String), ToolError> {
    let not_found = |wid: &str, dash: &Dashboard| {
        ToolError::invalid(format!("widget {wid} not found in dashboard {}", dash.name))
    };
    let affected_id: String = match action {
        "upsert" => {
            let raw = widget_raw
                .ok_or_else(|| ToolError::invalid("widget is required for action=upsert"))?;
            let mut widget: DashboardWidget = serde_json::from_value(raw)
                .map_err(|e| ToolError::invalid(format!("invalid widget: {e}")))?;
            widget.id = widget.id.trim().to_owned();
            if widget.id.is_empty() {
                widget.id = Uuid::new_v4().to_string();
            }
            resolve_widget_envs(granted, std::slice::from_mut(&mut widget), Some(&dash))?;
            let wid = widget.id.clone();
            let at = match dash.widgets.iter().position(|w| w.id == wid) {
                Some(pos) => {
                    dash.widgets.remove(pos);
                    index.unwrap_or(pos)
                }
                None => index.unwrap_or(usize::MAX),
            };
            dash.widgets.insert(at.min(dash.widgets.len()), widget);
            wid
        }
        "remove" => {
            let wid = widget_id
                .ok_or_else(|| ToolError::invalid("widget_id is required for action=remove"))?;
            let pos = dash
                .widgets
                .iter()
                .position(|w| w.id == wid)
                .ok_or_else(|| not_found(wid, &dash))?;
            if foreign(client, &dash.widgets[pos]) {
                return Err(ungranted(format!("cannot remove: widget {wid}")));
            }
            dash.widgets.remove(pos);
            wid.to_owned()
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
                .ok_or_else(|| not_found(wid, &dash))?;
            let item = dash.widgets.remove(pos);
            dash.widgets
                .insert(target_idx.min(dash.widgets.len()), item);
            wid.to_owned()
        }
        other => {
            return Err(ToolError::invalid(format!(
                "unsupported action {other}; expected upsert, remove, or move"
            )));
        }
    };
    let draft = DashboardDraft {
        expected_updated_at: Some(dash.updated_at.to_rfc3339()),
        schedule: schedule_draft(dash.schedule),
        pages: dash.pages,
        params: dash.params,
        id: Some(dash.id),
        name: dash.name,
        description: dash.description,
        tags: dash.tags,
        widgets: dash.widgets,
        monitor_widget_id: dash.monitor_widget_id,
    };
    Ok((draft, affected_id))
}
