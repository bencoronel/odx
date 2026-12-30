//! Plugin commands: reviewing and editing plugins, and the bridge their pages call.
use super::AppError;
use crate::files::{MAX_EXPORT, downloads_dir, export_name_with, write_new};
use odx_core::Core;
use serde_json::Value;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn plugins_list(core: State<'_, Arc<Core>>) -> Result<Vec<odx_core::Plugin>, AppError> {
    core.plugins().await.map_err(AppError::from)
}
/// Saving from the window (an imported file) keeps a plugin off until the user turns it on.
#[tauri::command]
pub async fn plugin_save(
    draft: odx_core::PluginDraft,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::Plugin, AppError> {
    core.save_plugin(draft).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_delete(id: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.delete_plugin(&id).await.map_err(AppError::from)
}
/// Only the window turns a plugin on or off, after the user reviewed its permissions.
#[tauri::command]
pub async fn plugin_enable(
    id: String,
    enabled: bool,
    reviewed: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::Plugin, AppError> {
    // Turning on needs the version the user reviewed; turning off never waits.
    match (enabled, reviewed) {
        (true, Some(reviewed)) => core.enable_reviewed_plugin(&id, &reviewed).await,
        (true, None) => return Err(AppError::new("app.invalid_input")),
        (false, _) => core.set_plugin_enabled(&id, false).await,
    }
    .map_err(AppError::from)
}
/// A read a plugin page makes; the core checks the plugin is on, may read and names the model.
#[tauri::command]
pub async fn plugin_query(
    id: String,
    query: odx_core::ArtifactQuery,
    core: State<'_, Arc<Core>>,
) -> Result<Value, AppError> {
    core.plugin_query(&id, query).await.map_err(AppError::from)
}
/// A write a plugin asked for, after the user confirmed it in the window.
#[tauri::command]
pub async fn plugin_write(
    id: String,
    call: odx_core::ShellCall,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::ShellResult, AppError> {
    core.plugin_write(&id, call).await.map_err(AppError::tool)
}
#[tauri::command]
pub async fn plugin_storage_get(id: String, core: State<'_, Arc<Core>>) -> Result<Value, AppError> {
    core.plugin_storage(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_storage_set(
    id: String,
    value: Value,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_plugin_storage(&id, value)
        .await
        .map_err(AppError::from)
}
/// A plugin's call to one of its hosts; the core makes it, records it and adds its secrets.
#[tauri::command]
pub async fn plugin_fetch(
    id: String,
    request: odx_core::PluginFetch,
    core: State<'_, Arc<Core>>,
) -> Result<Value, AppError> {
    core.plugin_fetch(&id, request)
        .await
        .map_err(AppError::from)
}
/// Names only: secret values never come back to the window.
#[tauri::command]
pub async fn plugin_secret_names(
    id: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<String>, AppError> {
    core.plugin_secret_names(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_secrets_set(
    id: String,
    secrets: std::collections::BTreeMap<String, Option<String>>,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<String>, AppError> {
    core.set_plugin_secrets(&id, secrets)
        .await
        .map_err(AppError::from)
}
/// An event a plugin page emits: queued for agents. Its destination runs with `plugin_event_run`.
#[tauri::command]
pub async fn plugin_emit(
    id: String,
    name: String,
    data: Value,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EmittedEvent, AppError> {
    core.emit_plugin_event(&id, &name, data)
        .await
        .map_err(AppError::from)
}
/// `program` and `args` are what the user was shown: refused when the destination changed since.
#[tauri::command]
pub async fn plugin_event_run(
    event_id: String,
    program: String,
    args: Vec<String>,
    remember: bool,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.run_plugin_event(&event_id, &program, &args, remember)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_event_decline(
    event_id: String,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.decline_plugin_event(&event_id)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_events_view(
    id: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::PluginEventsView, AppError> {
    core.plugin_events_view(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_events_clear(id: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.clear_plugin_events(&id).await.map_err(AppError::from)
}
/// Only the window sets where an event goes: neither plugins nor agents choose a program.
#[tauri::command]
pub async fn plugin_event_route_set(
    id: String,
    event: String,
    program: String,
    args: Vec<String>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_event_route(&id, &event, &program, args)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_event_route_delete(
    id: String,
    event: String,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.delete_event_route(&id, &event)
        .await
        .map_err(AppError::from)
}
/// Delete the persistent browser profile stored for a plugin's credential flow (or all flows of that plugin).
#[tauri::command]
pub async fn plugin_clear_credential_profile(
    id: String,
    flow_id: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<bool, AppError> {
    core.clear_credential_profile(&id, flow_id.as_deref())
        .map_err(AppError::from)
}
/// A plugin record action clicked in a table window: the main window opens the plugin with those rows.
/// Only a turned-on plugin's action for that model, so a table window can do nothing else through it.
#[tauri::command]
pub async fn plugin_open(
    id: String,
    action: String,
    model: String,
    ids: Vec<i64>,
    environment_id: Option<String>,
    app: tauri::AppHandle,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    let plugin = core
        .plugins()
        .await
        .map_err(AppError::from)?
        .into_iter()
        .find(|p| p.id == id && p.enabled)
        .ok_or_else(|| AppError::new("app.invalid_input"))?;
    if !plugin
        .actions
        .iter()
        .any(|a| a.id == action && a.model.as_deref() == Some(model.as_str()))
        || ids.is_empty()
        || ids.len() > 10_000
        || (!plugin.environments.is_empty()
            && environment_id
                .as_ref()
                .is_some_and(|id| !plugin.environments.contains(id)))
    {
        return Err(AppError::new("app.invalid_input"));
    }
    crate::desktop::open_plugin_and_show(
        &app,
        serde_json::json!({ "id": id, "context": { "action": action, "model": model, "ids": ids, "environment_id": environment_id } }),
    );
    Ok(())
}
/// A read method a plugin page calls; the core checks it is a read, on one of its models, in its environments.
#[tauri::command]
pub async fn plugin_call(
    id: String,
    call: odx_core::ShellCall,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::ShellResult, AppError> {
    core.plugin_call(&id, call).await.map_err(AppError::tool)
}
/// The user's choice: new code keeps the plugin on while its reach stays the same.
#[tauri::command]
pub async fn plugin_code_updates(
    id: String,
    on: bool,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::Plugin, AppError> {
    core.set_plugin_code_updates(&id, on)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_revisions(
    id: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::Plugin>, AppError> {
    core.plugin_revisions(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn plugin_restore(
    id: String,
    revision: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::Plugin, AppError> {
    core.restore_plugin_revision(&id, &revision, None)
        .await
        .map_err(AppError::from)
}
/// Bytes a plugin saves (`odx.saveFile` with base64) to the downloads folder without overwriting; returns the path.
#[tauri::command]
pub async fn plugin_save_file(name: String, base64: String) -> Result<String, AppError> {
    let (stem, ext) = export_name_with(
        &name,
        &[
            "pdf", "png", "jpg", "jpeg", "xlsx", "docx", "zip", "xml", "csv", "json", "html",
            "txt", "md",
        ],
    )
    .ok_or_else(|| AppError::new("app.invalid_input"))?;
    let bytes =
        odx_core::decode_plugin_file(&base64).map_err(|_| AppError::new("app.invalid_input"))?;
    if bytes.len() > MAX_EXPORT {
        return Err(AppError::new("app.invalid_input"));
    }
    let home = odx_core::home_dir().ok_or_else(|| AppError::new("system.operation_failed"))?;
    let config = odx_core::config_dir(&home);
    let path = write_new(&downloads_dir(&home, &config), stem, ext, &bytes)
        .map_err(|_| AppError::new("system.operation_failed"))?;
    Ok(path.display().to_string())
}
/// A line a plugin page logged (an uncaught error, console output, a refused call), for `plugin_logs`.
#[tauri::command]
pub fn plugin_log(id: String, level: String, message: String, core: State<'_, Arc<Core>>) {
    core.plugin_log(&id, &level, &message);
}
/// A bridge health check result reported by an active plugin page (`odx.reportHealthCheck`).
#[tauri::command]
pub async fn plugin_report_health_check(
    id: String,
    environment: String,
    check_id: String,
    status: odx_core::HealthCheckStatus,
    label: Option<String>,
    detail: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::HealthCheckResult, AppError> {
    core.report_plugin_health_check(&id, &environment, &check_id, status, label, detail)
        .await
        .map_err(AppError::from)
}
/// A bridge environment fact reported by an active plugin page (`odx.reportFact`).
#[tauri::command]
pub async fn plugin_report_fact(
    id: String,
    environment: String,
    key: String,
    value: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentFactValue, AppError> {
    core.report_plugin_fact(&id, &environment, &key, &value)
        .await
        .map_err(AppError::from)
}
/// Compute (respecting TTL, or forcing with refresh) the computed environment facts of one environment.
#[tauri::command]
pub async fn environment_facts_get(
    environment_id: String,
    refresh: bool,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::EnvironmentFactValue>, AppError> {
    core.environment_facts(&environment_id, refresh)
        .await
        .map_err(AppError::from)
}
/// Cached computed facts for every environment, keyed by environment id.
#[tauri::command]
pub async fn environment_facts_cached(
    core: State<'_, Arc<Core>>,
) -> Result<std::collections::BTreeMap<String, Vec<odx_core::EnvironmentFactValue>>, AppError> {
    core.cached_environment_facts_all()
        .await
        .map_err(AppError::from)
}
/// Resolved external links of a plugin for one environment, optionally rendered for one record.
#[tauri::command]
pub async fn plugin_links_resolve(
    environment_id: String,
    model: Option<String>,
    record_id: Option<i64>,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::ResolvedPluginLink>, AppError> {
    let record = match (model, record_id) {
        (Some(model), Some(id)) => Some((model, id)),
        (None, None) => None,
        _ => return Err(AppError::new("app.invalid_input")),
    };
    core.resolve_plugin_links(
        &environment_id,
        record.as_ref().map(|(model, id)| (model.as_str(), *id)),
    )
    .await
    .map_err(AppError::from)
}
/// Environment-level external links of every environment, keyed by environment id.
#[tauri::command]
pub async fn plugin_links_resolve_all(
    core: State<'_, Arc<Core>>,
) -> Result<std::collections::BTreeMap<String, Vec<odx_core::ResolvedPluginLink>>, AppError> {
    core.resolve_all_plugin_links()
        .await
        .map_err(AppError::from)
}
/// Fetch a declarative HTTP environment source and return its diff against the vault.
#[tauri::command]
pub async fn plugin_source_fetch(
    plugin_id: String,
    source_id: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentSourceDiff, AppError> {
    core.fetch_environment_source(&plugin_id, &source_id)
        .await
        .map_err(AppError::from)
}
/// Validate bridge-supplied environment source drafts (rejecting secrets) and return a diff.
#[tauri::command]
pub async fn plugin_source_diff(
    plugin_id: String,
    source_id: String,
    drafts: Vec<Value>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentSourceDiff, AppError> {
    core.diff_bridge_environment_source(&plugin_id, &source_id, drafts)
        .await
        .map_err(AppError::from)
}
/// Apply only the user-selected imports, updates and removals from an environment source diff.
#[tauri::command]
pub async fn plugin_source_apply(
    apply: odx_core::EnvironmentSourceApply,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentSourceApplyReport, AppError> {
    core.apply_environment_source(apply)
        .await
        .map_err(AppError::from)
}
/// The fields of one of a plugin's models; the core checks it is on, may read and names the model.
#[tauri::command]
pub async fn plugin_fields(
    id: String,
    environment: String,
    model: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::FieldInfo>, AppError> {
    core.plugin_fields(&id, &environment, &model)
        .await
        .map_err(AppError::from)
}
/// A desktop notification from a turned-on plugin, titled with its name; clicking it opens its page.
#[tauri::command]
pub async fn plugin_notify(
    id: String,
    message: String,
    app: tauri::AppHandle,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    let plugin = core
        .plugins()
        .await
        .map_err(AppError::from)?
        .into_iter()
        .find(|p| p.id == id && p.enabled)
        .ok_or_else(|| AppError::new("app.invalid_input"))?;
    let body: String = message.trim().chars().take(300).collect();
    if body.is_empty() {
        return Err(AppError::new("app.invalid_input"));
    }
    crate::desktop::notify_plugin(
        &app,
        format!("{} · {}", crate::APP_NAME, plugin.name),
        body,
        &plugin.id,
    );
    Ok(())
}
/// Plugin health checks of one environment, each cached for its own interval; never re-tests the connection.
#[tauri::command]
pub async fn environment_health_checks(
    environment_id: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::HealthCheckResult>, AppError> {
    core.run_plugin_health_checks(&environment_id)
        .await
        .map_err(AppError::from)
}
