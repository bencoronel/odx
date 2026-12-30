use odx_core::{Capability, Core, EnvironmentDraft, WriteMode};
use serde_json::Value;
use std::sync::Arc;
use tauri::State;
use zeroize::Zeroizing;

pub use crate::error::AppError;
use crate::files::{MAX_EXPORT, RecordRef, downloads_dir, export_name_with, write_new, xdg_open};

type Services<'a> = State<'a, Arc<crate::services::Services>>;

#[tauri::command]
pub async fn vault_status(core: State<'_, Arc<Core>>) -> Result<&'static str, AppError> {
    Ok(core.status().await)
}
#[tauri::command]
pub async fn vault_create(password: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    let password = Zeroizing::new(password);
    let result = core.create(&password).await.map_err(AppError::from);
    drop(password);
    result
}
#[tauri::command]
pub async fn vault_unlock(password: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    let password = Zeroizing::new(password);
    let result = core.unlock(&password).await.map_err(AppError::from);
    drop(password);
    result
}
// Always `app.password_change_failed` on purpose: the cause (wrong current password, vault error) must not leak.
#[tauri::command]
pub async fn vault_change_password(
    current_password: String,
    new_password: String,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    let current_password = Zeroizing::new(current_password);
    let new_password = Zeroizing::new(new_password);
    core.change_password(&current_password, &new_password)
        .await
        .map_err(|_| AppError::new("app.password_change_failed"))
}
#[tauri::command]
pub async fn vault_reset(core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.reset().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn vault_lock(app: tauri::AppHandle) -> Result<(), AppError> {
    // The same path as sleep and screen lock: one lock at a time, after the window saves its Terminal.
    crate::desktop::lock(&app).await;
    Ok(())
}
#[tauri::command]
pub async fn activity_list(
    cursor: Option<odx_core::ActivityCursor>,
    filter: odx_core::ActivityFilter,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::ActivityPage, AppError> {
    core.activity(cursor, filter).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn activity_detail(
    request_id: String,
    core: State<'_, Arc<Core>>,
) -> Result<Option<odx_core::AuditDetails>, AppError> {
    core.activity_details(request_id)
        .await
        .map_err(AppError::from)
}
/// Table windows only repeat a read to add a column: never a confirmed write or an agent's identity.
fn window_may_call(label: &str, call: &odx_core::ShellCall) -> bool {
    label == "main" || !(call.confirmed || call.client_id.is_some())
}
/// Run blocking work off the async runtime; a join failure is an operation failure.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| AppError::new("system.operation_failed"))
}
/// Desktop-only admin Shell with coded errors.
#[tauri::command]
pub async fn shell_call(
    call: odx_core::ShellCall,
    window: tauri::Window,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::ShellResult, AppError> {
    if !window_may_call(window.label(), &call) {
        return Err(AppError::tool(odx_core::ToolError::invalid(
            "only the main window can confirm writes or act for a client",
        )));
    }
    core.shell_call(call).await.map_err(AppError::tool)
}
#[tauri::command]
pub async fn shell_history_list(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::HistoryEntry>, AppError> {
    core.shell_history().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn shell_history_add(
    command: String,
    environment: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.shell_history_add(&command, environment)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn shell_history_clear(core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.shell_history_clear().await.map_err(AppError::from)
}
/// Shell tabs saved in the vault; `None` before the first save.
#[tauri::command]
pub async fn shell_sessions_load(core: State<'_, Arc<Core>>) -> Result<Option<String>, AppError> {
    core.shell_sessions().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn shell_sessions_save(data: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.shell_sessions_save(&data)
        .await
        .map_err(AppError::from)
}
/// Open the saved environment URL by ID. Arbitrary URLs and credentials are excluded.
#[tauri::command]
pub async fn environment_open_url(
    id: String,
    record: Option<RecordRef>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    let record = record.as_ref().map(|r| (r.model.as_str(), r.id));
    xdg_open(&core.web_url(&id, record).await?)
}
/// Open a web link from dashboard content in the system browser; only plain http(s) URLs pass.
#[tauri::command]
pub fn open_external(url: String) -> Result<(), AppError> {
    if !external_url_ok(&url) {
        return Err(AppError::new("app.invalid_input"));
    }
    xdg_open(&url)
}
/// A plain http(s) URL with a host part, short, without spaces or control characters.
fn external_url_ok(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty())
        && url.len() <= 2048
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}
/// Keeps an artifact document for its frame; the frame loads it from the `odx-artifact:` scheme.
#[tauri::command]
pub fn artifact_document(
    html: String,
    docs: State<'_, crate::artifact_docs::ArtifactDocs>,
) -> Result<String, AppError> {
    if html.len() > crate::artifact_docs::MAX_DOC_BYTES {
        return Err(AppError::new("app.invalid_input"));
    }
    Ok(docs.put(html))
}
#[tauri::command]
pub async fn themes_list(core: State<'_, Arc<Core>>) -> Result<Vec<odx_core::Theme>, AppError> {
    core.themes().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn theme_save(
    draft: odx_core::ThemeDraft,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::Theme, AppError> {
    core.save_theme(draft).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn theme_delete(id: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.delete_theme(&id).await.map_err(AppError::from)
}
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
    core.restore_plugin_revision(&id, &revision, "user")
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
/// Release page for installs the updater cannot replace (.deb, .rpm, development builds).
#[tauri::command]
pub fn updates_open_releases() -> Result<(), AppError> {
    xdg_open("https://github.com/bencoronel/odx/releases")
}
/// Save shell output to the downloads folder without overwriting; returns the path.
#[tauri::command]
pub async fn shell_export(name: String, content: String) -> Result<String, AppError> {
    // The desktop also saves artifact snapshots as HTML.
    let (stem, ext) = export_name_with(&name, &["csv", "json", "html", "txt", "md"])
        .ok_or_else(|| AppError::new("app.invalid_input"))?;
    if content.len() > MAX_EXPORT {
        return Err(AppError::new("app.invalid_input"));
    }
    let home = odx_core::home_dir().ok_or_else(|| AppError::new("system.operation_failed"))?;
    let config = odx_core::config_dir(&home);
    let path = write_new(
        &downloads_dir(&home, &config),
        stem,
        ext,
        content.as_bytes(),
    )
    .map_err(|_| AppError::new("system.operation_failed"))?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub async fn service_status(
    services: Services<'_>,
    core: State<'_, Arc<Core>>,
) -> Result<crate::services::ServiceStatus, AppError> {
    Ok(services.status(&core).await)
}
#[tauri::command]
pub fn mcp_disconnect(core: State<'_, Arc<Core>>, id: u64) -> bool {
    core.close_connection(id)
}
#[tauri::command]
pub async fn environments_list(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::EnvironmentView>, AppError> {
    core.environments().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_save(
    draft: EnvironmentDraft,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentView, AppError> {
    core.save_environment(draft).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_update(
    id: String,
    draft: EnvironmentDraft,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentView, AppError> {
    core.update_environment(&id, draft)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_clone(
    id: String,
    new_name: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentView, AppError> {
    core.clone_environment(&id, &new_name)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_delete(
    id: String,
    confirmed: bool,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.delete_environment(&id, confirmed)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_check(
    id: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::HealthReport, AppError> {
    core.check_environment(&id).await.map_err(AppError::from)
}
/// Run the plugin credential flow linked to environment `id` and store the credential in the vault.
#[tauri::command]
pub async fn environment_sign_in(
    id: String,
    app: tauri::AppHandle,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::CredentialFlowOutcome, AppError> {
    use tauri::Manager;
    let desktop = app.state::<Arc<crate::desktop::Desktop>>().inner().clone();
    let _guard = crate::desktop::ActiveFlowGuard::acquire(desktop, &id).map_err(AppError::from)?;
    let driver = crate::desktop::TauriBrowserDriver::new(app);
    core.run_credential_flow(&id, Some(&driver))
        .await
        .map_err(AppError::from)
}
/// Chain plugin credential flows sequentially across `ids`, emitting live progress events.
#[tauri::command]
pub async fn environments_sign_in_batch(
    ids: Vec<String>,
    app: tauri::AppHandle,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::BatchSignInReport, AppError> {
    use tauri::{Emitter, Manager};
    let desktop = app.state::<Arc<crate::desktop::Desktop>>().inner().clone();
    let (_guard, cancel_rx) =
        crate::desktop::BatchSignInGuard::acquire(desktop).map_err(AppError::from)?;
    let driver = crate::desktop::TauriBrowserDriver::new(app.clone());
    core.run_credential_batch(&ids, Some(&driver), cancel_rx, move |progress| {
        let _ = app.emit("credential-batch-progress", &progress);
    })
    .await
    .map_err(AppError::from)
}
/// Cancel an active batch sign-in run (closes any open sign-in window and skips remaining environments).
#[tauri::command]
pub fn environments_sign_in_batch_cancel(app: tauri::AppHandle) -> bool {
    use tauri::Manager;
    let desktop = app.state::<Arc<crate::desktop::Desktop>>();
    crate::desktop::cancel_batch_sign_in(&desktop)
}
#[tauri::command]
pub async fn environment_check_draft(
    draft: EnvironmentDraft,
    proxy: Option<odx_core::proxy::EnvironmentProxyInput>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::HealthReport, AppError> {
    let proxy = proxy.unwrap_or(odx_core::proxy::EnvironmentProxyInput::Inherit);
    core.check_draft_with_proxy(draft, proxy)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_databases(
    url: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<String>, AppError> {
    core.list_databases(&url).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_tags_set(
    id: String,
    tags: Vec<String>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentView, AppError> {
    core.set_environment_tags(&id, &tags)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_organization_set(
    id: String,
    project: Option<String>,
    stage: Option<odx_core::Stage>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::EnvironmentView, AppError> {
    core.set_environment_organization(&id, project.as_deref(), stage)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn clients_list(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::ClientView>, AppError> {
    core.clients().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn client_update(
    id: String,
    label: String,
    // `None` includes all current and future environments.
    environment_ids: Option<Vec<String>>,
    capabilities: Vec<Capability>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::ClientView, AppError> {
    let scope = environment_ids.map_or(odx_core::ClientScope::All, Into::into);
    core.update_client(&id, &label, scope, capabilities)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_write_mode(
    id: String,
    mode: WriteMode,
    minutes: Option<u32>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_write_mode(&id, mode, minutes)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn approvals_list(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::PendingApproval>, AppError> {
    core.approvals().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn approval_decide(
    id: String,
    approve: bool,
    reason: Option<String>,
    app: tauri::AppHandle,
    core: State<'_, Arc<Core>>,
) -> Result<Value, AppError> {
    let result = if approve {
        core.decide(&id, true).await
    } else {
        core.reject(&id, reason).await
    }
    .map_err(AppError::from)?;
    crate::desktop::refresh_tray_state(&app, &core).await;
    if core
        .approvals()
        .await
        .map_or(true, |pending| pending.is_empty())
    {
        crate::desktop::set_tray_attention(&app, false);
        crate::desktop::clear_window_attention(&app);
    }
    Ok(result)
}
#[tauri::command]
pub async fn rules_list(
    environment_id: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::RuleView>, AppError> {
    core.rules(environment_id.as_deref())
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn rule_save(
    draft: odx_core::RuleDraft,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::RuleView, AppError> {
    core.save_rule(draft).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn rule_delete(id: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.delete_rule(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn rule_packs_list(
    environment_id: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::RulePackView>, AppError> {
    core.rule_packs(environment_id.as_deref())
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn rule_pack_set_enabled(
    plugin_id: String,
    pack_id: String,
    environment_id: Option<String>,
    enabled: bool,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::RulePackView>, AppError> {
    core.set_rule_pack_enabled(&plugin_id, &pack_id, environment_id.as_deref(), enabled)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn views_list(core: State<'_, Arc<Core>>) -> Result<Vec<odx_core::SavedView>, AppError> {
    core.views().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn view_save(
    draft: odx_core::SavedViewDraft,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::SavedView, AppError> {
    core.save_view(draft).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn view_delete(id: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.delete_view(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn view_run(
    id: String,
    environment_id: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::ViewRunResult, AppError> {
    core.run_view(&id, &environment_id)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn dashboards_list(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::Dashboard>, AppError> {
    core.dashboards().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn dashboard_save(
    draft: odx_core::DashboardDraft,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::Dashboard, AppError> {
    core.save_dashboard(draft).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn dashboard_delete(id: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.delete_dashboard(&id).await.map_err(AppError::from)
}
/// Replaced versions of a dashboard (desktop and agent edits), newest first.
#[tauri::command]
pub async fn dashboard_revisions(
    id: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::DashboardRevision>, AppError> {
    core.dashboard_revisions(&id).await.map_err(AppError::from)
}
/// Puts a kept version back; the current one is kept in its place.
#[tauri::command]
pub async fn dashboard_restore_revision(
    id: String,
    replaced_at: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::Dashboard, AppError> {
    core.restore_dashboard_revision(&id, &replaced_at)
        .await
        .map_err(AppError::from)
}
/// Records a dashboard's record parameter can take, searched by name (read-only).
#[tauri::command]
pub async fn dashboard_param_options(
    id: String,
    param_id: String,
    query: String,
    params: Option<std::collections::BTreeMap<String, Value>>,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::ParamOption>, AppError> {
    core.param_options_with_params(&id, &param_id, &query, &params.unwrap_or_default())
        .await
        .map_err(AppError::from)
}
/// A read-only query an Artifact widget makes while it runs; the core checks the widget's models.
#[tauri::command]
pub async fn dashboard_artifact_query(
    id: String,
    widget_id: String,
    query: odx_core::ArtifactQuery,
    core: State<'_, Arc<Core>>,
) -> Result<serde_json::Value, AppError> {
    core.artifact_query(&id, &widget_id, query)
        .await
        .map_err(AppError::from)
}
/// Runs one widget; `offset` pages a table (load more).
#[tauri::command]
pub async fn dashboard_run_widget(
    id: String,
    widget_id: String,
    params: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    offset: Option<u32>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::WidgetRunResult, AppError> {
    core.run_dashboard_widget(
        &id,
        &widget_id,
        &params.unwrap_or_default(),
        offset.unwrap_or(0),
    )
    .await
    .map_err(AppError::from)
}
/// Deleted dashboards that can still be restored (the last version of each), newest first.
#[tauri::command]
pub async fn dashboards_deleted(
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::DashboardRevision>, AppError> {
    core.deleted_dashboards().await.map_err(AppError::from)
}
/// Models of an environment matching `query`, for the widget editor (read-only).
#[tauri::command]
pub async fn dashboard_models(
    environment_id: String,
    query: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::ModelInfo>, AppError> {
    core.dashboard_models(&environment_id, &query)
        .await
        .map_err(AppError::from)
}
/// Fields of a model on an environment, for the widget editor (read-only).
#[tauri::command]
pub async fn dashboard_fields(
    environment_id: String,
    model: String,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<odx_core::FieldInfo>, AppError> {
    core.dashboard_fields(&environment_id, &model)
        .await
        .map_err(AppError::from)
}

#[tauri::command]
pub async fn headers_get(
    environment_id: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::headers::HeaderSettings, AppError> {
    core.header_settings(environment_id.as_deref())
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn headers_set(
    environment_id: Option<String>,
    headers: Vec<odx_core::headers::HeaderEntry>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_headers(environment_id.as_deref(), headers)
        .await
        .map_err(AppError::from)
}

/// Named proxies with credential placeholders.
#[tauri::command]
pub async fn proxies_get(
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::proxy::ProxiesView, AppError> {
    core.proxies().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn proxy_save(
    id: Option<String>,
    proxy: odx_core::proxy::ProxyInput,
    core: State<'_, Arc<Core>>,
) -> Result<String, AppError> {
    core.save_proxy(id, proxy).await.map_err(AppError::from)
}
/// Reach an environment URL through an unsaved proxy.
#[tauri::command]
pub async fn proxy_test(
    id: Option<String>,
    proxy: odx_core::proxy::ProxyInput,
    url: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::proxy::ProxyTestReport, AppError> {
    core.test_proxy(id, proxy, &url)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn tag_colors_get(
    core: State<'_, Arc<Core>>,
) -> Result<std::collections::BTreeMap<String, String>, AppError> {
    core.tag_colors().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn tag_color_set(
    tag: String,
    color: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_tag_color(&tag, color.as_deref())
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn proxy_delete(id: String, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.delete_proxy(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn proxy_default_set(
    id: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_default_proxy(id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_proxy_get(
    id: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::proxy::EnvironmentProxyView, AppError> {
    core.environment_proxy(&id).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn environment_proxy_set(
    id: String,
    proxy: odx_core::proxy::EnvironmentProxyInput,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_environment_proxy(&id, proxy)
        .await
        .map_err(AppError::from)
}

#[tauri::command]
pub async fn context_get(
    environment_id: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::context::ContextSettings, AppError> {
    core.context_settings(environment_id.as_deref())
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn context_set(
    environment_id: Option<String>,
    entries: Vec<odx_core::context::ContextEntry>,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    core.set_context(environment_id.as_deref(), entries)
        .await
        .map_err(AppError::from)
}

#[tauri::command]
pub async fn environment_favicon_image(
    id: String,
    url: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::favicon::FaviconImage, AppError> {
    core.favicon_image(&id, &url).await.map_err(AppError::from)
}

#[tauri::command]
pub async fn environment_favicon_page(
    id: String,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::favicon::FaviconPage, AppError> {
    core.favicon_page(&id).await.map_err(AppError::from)
}
/// Install-and-restart path for updates: lock and drain like Quit, then relaunch.
#[tauri::command]
pub fn desktop_restart(app: tauri::AppHandle) {
    crate::desktop::quit(&app, true);
}
/// Expose tray and notification availability to the window.
#[tauri::command]
pub fn desktop_status(
    desktop: State<'_, Arc<crate::desktop::Desktop>>,
) -> crate::desktop::DesktopStatus {
    desktop.status()
}
/// Settings are editable only from the window, never API/MCP clients.
#[tauri::command]
pub async fn settings_get(core: State<'_, Arc<Core>>) -> Result<odx_core::SettingsView, AppError> {
    core.settings().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn settings_save(
    settings: odx_core::Settings,
    core: State<'_, Arc<Core>>,
) -> Result<odx_core::SettingsView, AppError> {
    core.save_settings(settings).await.map_err(AppError::from)
}
#[tauri::command]
pub async fn mcp_json_get(core: State<'_, Arc<Core>>) -> Result<bool, AppError> {
    core.mcp_json().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn mcp_json_set(on: bool, core: State<'_, Arc<Core>>) -> Result<(), AppError> {
    core.set_mcp_json(on).await.map_err(AppError::from)
}

#[tauri::command]
pub async fn desktop_restore(
    app: tauri::AppHandle,
    core: State<'_, Arc<Core>>,
) -> Result<Option<String>, AppError> {
    Ok(crate::desktop::restore_window_state(
        &app,
        crate::desktop::unlocked(&core).await,
    ))
}
#[tauri::command]
pub async fn desktop_suspend(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    core: State<'_, Arc<Core>>,
    ticket: u64,
    snapshot: String,
) -> Result<bool, AppError> {
    crate::desktop::suspend_main(
        &app,
        &window,
        ticket,
        snapshot,
        crate::desktop::unlocked(&core).await,
    )
    .map_err(AppError::from)
}
#[tauri::command]
pub fn desktop_flushed(app: tauri::AppHandle) {
    crate::desktop::flushed(&app);
}
#[tauri::command]
pub fn desktop_cancel_suspend(app: tauri::AppHandle, ticket: u64) {
    crate::desktop::cancel_suspend(&app, ticket);
}

#[tauri::command]
pub async fn agent_setup(agent: crate::services::Agent) -> crate::services::AgentSetup {
    tauri::async_runtime::spawn_blocking(move || crate::services::agent_setup(agent))
        .await
        .unwrap_or(crate::services::AgentSetup::NoCli)
}

/// Runs the agent's own `mcp add`; the error detail is the CLI's message, e.g. a name already taken in another scope.
#[tauri::command]
pub async fn agent_install(
    agent: crate::services::Agent,
) -> Result<crate::services::AgentSetup, AppError> {
    blocking(move || crate::services::agent_install(agent))
        .await?
        .map_err(|detail| AppError {
            detail: Some(detail),
            ..AppError::new("system.agent_install_failed")
        })
}

/// Whether Claude Code can run Code Mode and has it on.
#[tauri::command]
pub async fn code_mode_get() -> crate::code_mode::CodeMode {
    tauri::async_runtime::spawn_blocking(crate::code_mode::code_mode_state)
        .await
        .unwrap_or(crate::code_mode::CodeMode::NoCli)
}

/// Turns Code Mode on or off in ~/.claude/settings.json; turning it on also makes JSON the MCP default.
#[tauri::command]
pub async fn code_mode_set(
    on: bool,
    core: State<'_, Arc<Core>>,
) -> Result<crate::code_mode::CodeMode, AppError> {
    // JSON default first: if it fails, Code Mode is still off and the page shows the truth.
    if on {
        core.set_mcp_json(true).await.map_err(AppError::from)?;
    }
    blocking(move || crate::code_mode::code_mode_set(on))
        .await?
        .map_err(|detail| AppError {
            detail: Some(detail),
            ..AppError::new("system.code_mode_failed")
        })
}

#[tauri::command]
pub fn desktop_set_texts(app: tauri::AppHandle, texts: crate::desktop::DesktopTexts) {
    crate::desktop::set_texts(&app, texts);
}

#[tauri::command]
pub fn window_keep_above_supported() -> bool {
    crate::desktop::keep_above_supported()
}

/// Show the calling window and bring it to the front after the first paint of a new WebView.
#[tauri::command]
pub async fn window_present(window: tauri::WebviewWindow) {
    let _ = tauri::async_runtime::spawn_blocking(move || crate::desktop::present(&window)).await;
}

/// Keep the calling window above the others (or not).
#[tauri::command]
pub async fn window_keep_above(window: tauri::WebviewWindow, above: bool) -> Result<(), AppError> {
    blocking(move || crate::desktop::keep_above(&window, above))
        .await?
        .map_err(|detail| AppError {
            detail: Some(detail),
            ..AppError::new("system.operation_failed")
        })
}

#[tauri::command]
pub fn table_window_open(
    app: tauri::AppHandle,
    table: serde_json::Value,
    title: String,
) -> Result<(), AppError> {
    crate::desktop::open_table_window(&app, table, &title)
        .map_err(|_| AppError::new("system.operation_failed"))
}

/// The table opened in the calling window; `None` once taken or for any other window.
#[tauri::command]
pub fn table_window_take(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> Option<serde_json::Value> {
    crate::desktop::take_table(&app, window.label())
}

/// Agent requests waiting for the window (run a Terminal command, show a tab).
#[tauri::command]
pub fn agent_take(app: tauri::AppHandle) -> Vec<crate::desktop::AgentRequest> {
    crate::desktop::take_agent_requests(&app)
}

#[tauri::command]
pub fn agent_reply(
    app: tauri::AppHandle,
    id: u64,
    result: Option<serde_json::Value>,
    error: Option<String>,
) {
    crate::desktop::answer_agent(&app, id, result, error);
}

#[tauri::command]
pub fn desktop_take_approval(app: tauri::AppHandle) -> Option<String> {
    crate::desktop::take_open_approval(&app)
}

#[tauri::command]
pub fn desktop_take_page(app: tauri::AppHandle) -> Option<String> {
    crate::desktop::take_open_page(&app)
}

#[tauri::command]
pub fn desktop_ready(app: tauri::AppHandle) -> Option<u64> {
    crate::desktop::pending_suspend(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_web_urls_open_externally() {
        for ok in ["https://example.com/a?b=1", "HTTP://example.com"] {
            assert!(external_url_ok(ok), "{ok}");
        }
        let long = format!("https://example.com/{}", "a".repeat(2048));
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "odx-artifact://localhost/doc-1",
            "https://",
            " https://example.com",
            "https://example.com/a b",
            "https://example.com/\n",
            "https://example.com/\u{7}",
            "mailto:a@example.com",
            long.as_str(),
        ] {
            assert!(!external_url_ok(bad), "{bad}");
        }
    }

    fn call(confirmed: bool, client_id: Option<&str>) -> odx_core::ShellCall {
        serde_json::from_value(serde_json::json!({
            "environment_id": "e", "model": "res.partner", "method": "search_read",
            "confirmed": confirmed, "client_id": client_id,
        }))
        .unwrap()
    }

    #[test]
    fn only_the_main_window_may_confirm_or_act_for_a_client() {
        for (confirmed, client) in [(true, None), (false, Some("c")), (true, Some("c"))] {
            assert!(window_may_call("main", &call(confirmed, client)));
            assert!(!window_may_call("table-1", &call(confirmed, client)));
        }
        assert!(window_may_call("table-1", &call(false, None)));
    }
}
