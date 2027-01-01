use crate::audit::AuditOutcome;
use crate::{
    approval::{Approval, ApprovalEnd, ApprovalNotice, revoke_all},
    audit::{AuditLog, AuditRequest},
    clients::Usage,
    config::{Bound, Environment, Settings},
    error::{OdxError, Result},
    limits::Limits,
    odoo::jsonrpc::OdooClient,
    output::{ErrorCode, Outcome, ToolError},
    vault::Vault,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use tokio::sync::{Mutex, oneshot};

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct SettingsView {
    pub settings: Settings,
    pub defaults: Settings,
    pub bounds: std::collections::BTreeMap<&'static str, Bound>,
}
impl SettingsView {
    fn new(settings: Settings) -> Self {
        Self {
            settings,
            defaults: Settings::default(),
            bounds: Settings::bounds(),
        }
    }
}
pub(crate) struct Inner {
    pub(crate) vault: Option<Vault>,
    pub(crate) pending: HashMap<String, Approval>,
    /// Clients awaiting approval decisions.
    pub(crate) waiters: HashMap<String, oneshot::Sender<ApprovalEnd>>,
    /// Requests whose client did not wait (wait_approval=false), and their outcome once known.
    pub(crate) detached: HashMap<String, crate::approval::Detached>,
    pub(crate) audit: Option<Arc<AuditLog>>,
    pub(crate) audit_failed: bool,
    pub(crate) session: u64,
}
/// Odoo calls and received bytes, including login performed by this call, plus the start of `upstream_ms`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Upstream {
    pub(crate) calls: usize,
    pub(crate) bytes: usize,
    pub(crate) started: Instant,
    /// Time spent waiting for a concurrency slot before reaching Odoo, over all its Odoo calls.
    pub(crate) queued: std::time::Duration,
    /// Most calls in flight on the environment, this one included, when one of its calls got a slot.
    pub(crate) concurrent: usize,
    /// Time inside Odoo requests (login included), without Odx's queue, audit or checks.
    pub(crate) odoo: std::time::Duration,
}
impl Upstream {
    pub(crate) fn start() -> Self {
        Self {
            calls: 0,
            bytes: 0,
            started: Instant::now(),
            queued: std::time::Duration::ZERO,
            concurrent: 0,
            odoo: std::time::Duration::ZERO,
        }
    }
    /// Add a sub-operation's calls, bytes and queueing to this one.
    pub(crate) fn absorb(&mut self, other: &Upstream) {
        self.calls += other.calls;
        self.bytes += other.bytes;
        self.queued += other.queued;
        self.odoo += other.odoo;
        self.concurrent = self.concurrent.max(other.concurrent);
    }
    /// Current `upstream_calls`, `upstream_bytes` and `upstream_ms` metadata.
    pub(crate) fn write_meta(&self, meta: &mut serde_json::Map<String, Value>) {
        meta.insert("upstream_calls".into(), json!(self.calls));
        meta.insert("upstream_bytes".into(), json!(self.bytes));
        meta.insert(
            "upstream_ms".into(),
            json!(self.started.elapsed().as_millis() as u64),
        );
        // upstream_ms is the whole call; queue_ms and odoo_ms split out the wait for a slot and Odoo itself.
        if self.concurrent > 0 {
            meta.insert("queue_ms".into(), json!(self.queued.as_millis() as u64));
            meta.insert("odoo_ms".into(), json!(self.odoo.as_millis() as u64));
            meta.insert("concurrent".into(), json!(self.concurrent));
        }
    }
}
/// Environment resolved within the client's current grant.
pub(crate) struct Target {
    pub(crate) env: Environment,
    pub(crate) global: Value,
    pub(crate) session: u64,
}

/// What the core asks of the desktop window. The app answers on `reply`; dropping it reports the window as gone.
#[derive(Debug)]
pub enum DesktopRequest {
    /// Type `command` in `terminal` (or a session of `env_id`) as `client_label`, run it, and reply with its output.
    /// `allow_writes`: the client may request writes; the user still confirms each one in the Terminal.
    Run {
        terminal: Option<String>,
        env_id: String,
        command: String,
        client_id: String,
        /// Token revision the command was requested under; shell_call checks it is still current.
        client_revision: u64,
        client_label: String,
        allow_writes: bool,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// Bring the window forward on `terminal`.
    Show {
        terminal: String,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// Open a native interactive table window with arbitrary/computed columns and rows,
    /// or print it directly into `terminal` when specified.
    ShowTable {
        terminal: Option<String>,
        title: String,
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
        model: Option<String>,
        footer: Option<String>,
        client_label: String,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// Open a validated Odoo URL in the user's default web browser.
    OpenUrl {
        url: String,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// Write a UTF-8 CSV/JSON export to the user's Downloads folder without overwriting.
    ExportFile {
        name: String,
        content: String,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// Notify the desktop UI that saved views changed (e.g. after `view_save`).
    ViewsChanged,
    /// Themes or plugins changed (e.g. after `theme_save`).
    ExtensionsChanged,
    /// Environments changed (e.g. credential sign-in completed or auth rejection marked needs_sign_in).
    EnvironmentsChanged,
    /// Switch the window to theme `id` (a builtin or a saved one).
    ApplyTheme { id: String },
    /// Run tool `tool` of turned-on plugin `plugin` in a hidden frame and reply with what its `odx.onTool` returns.
    PluginTool {
        plugin: String,
        tool: String,
        input: Value,
        reply: oneshot::Sender<Result<Value, String>>,
    },
}

/// Which cached Odoo reads `Core::forget_odoo_reads` drops. `field_cache` is not among them: its keys carry the session
/// and the environment's revision, so only `lock` empties it.
#[derive(Clone, Copy)]
pub(crate) enum OdooReads<'a> {
    /// A write was sent, or the vault is another one.
    All,
    /// A dashboard changed.
    Dashboards,
    /// What plugins read, everywhere: a global rule changed. Dashboard reads are keyed by the vault's generation.
    Plugins,
    /// What plugins read in this environment: it, its credential or one of its rules changed.
    Environment(&'a str),
    /// What this plugin read, and every dashboard read: the plugin changed.
    Plugin(&'a str),
}
impl Inner {
    /// Make `vault` the unlocked one (new audit log, new session, no pending requests); return its settings.
    fn install(&mut self, vault: Vault) -> Settings {
        self.audit = Some(Arc::new(AuditLog::new(vault.database.clone())));
        self.audit_failed = false;
        self.session = self.session.wrapping_add(1);
        self.pending.clear();
        let settings = vault.data().settings;
        self.vault = Some(vault);
        settings
    }
    /// The unlocked vault; `Locked` otherwise.
    pub(crate) fn vault(&self) -> Result<&Vault> {
        self.vault.as_ref().ok_or(OdxError::Locked)
    }
    pub(crate) fn vault_mut(&mut self) -> Result<&mut Vault> {
        self.vault.as_mut().ok_or(OdxError::Locked)
    }
}
/// Locking or another unlock during the KDF invalidates this vault installation.
fn superseded(s: &Inner, session: u64) -> Result<()> {
    if s.session != session || s.vault.is_some() {
        return Err(OdxError::Locked);
    }
    Ok(())
}

pub struct Core {
    pub(crate) path: PathBuf,
    pub(crate) usage: std::sync::Mutex<Usage>,
    pub(crate) notices: tokio::sync::broadcast::Sender<ApprovalNotice>,
    /// Client whose capabilities were saved, for `list_changed` notices.
    pub(crate) grant_changes: tokio::sync::broadcast::Sender<String>,
    pub(crate) inner: Mutex<Inner>,
    pub(crate) odoo: OdooClient,
    pub(crate) limits: Limits,
    /// The desktop window, for tools that show or run things in it; unset without the app.
    pub(crate) desktop:
        std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedSender<DesktopRequest>>>,
    pub(crate) field_cache: crate::nested::FieldCache,
    pub(crate) dashboard_rpc_cache: crate::dashboards::DashboardRpcCache,
    pub(crate) plugin_logs: crate::extensions::PluginLogs,
    /// Wakes the agents waiting in approval_status and batch_write.
    pub(crate) detached_changed: tokio::sync::Notify,
    /// Wakes the agents waiting in plugin_events.
    pub(crate) plugin_events_changed: tokio::sync::Notify,
    pub(crate) event_programs: Arc<tokio::sync::Semaphore>,
    pub(crate) health_check_cache: crate::extensions::HealthCheckCache,
    pub(crate) fact_cache: crate::extensions::FactCache,
    /// Broadcasts vault session changes (e.g. lock) so active credential browser flows cancel immediately.
    pub(crate) session_watch: tokio::sync::watch::Sender<u64>,
    /// Added to the name of browser profiles created after one was cleared; see `credential_profile_dir`.
    pub(crate) profile_suffix: std::sync::Mutex<String>,
    pub(crate) backup_failure: crate::backup::BackupFailure,
}
impl Core {
    pub fn new(path: impl AsRef<Path>) -> Result<Arc<Self>> {
        let (session_watch, _) = tokio::sync::watch::channel(0);
        Ok(Arc::new(Self {
            path: path.as_ref().to_owned(),
            notices: tokio::sync::broadcast::channel(32).0,
            grant_changes: tokio::sync::broadcast::channel(32).0,
            usage: std::sync::Mutex::new(Usage::default()),
            inner: Mutex::new(Inner {
                vault: None,
                pending: HashMap::new(),
                waiters: HashMap::new(),
                detached: HashMap::new(),
                audit: None,
                audit_failed: false,
                session: 0,
            }),
            odoo: OdooClient::new()?,
            limits: Limits::default(),
            desktop: std::sync::Mutex::new(None),
            field_cache: Default::default(),
            dashboard_rpc_cache: Default::default(),
            plugin_logs: Default::default(),
            detached_changed: Default::default(),
            plugin_events_changed: Default::default(),
            event_programs: Arc::new(tokio::sync::Semaphore::new(
                crate::extensions::MAX_EVENT_PROGRAMS,
            )),
            health_check_cache: Default::default(),
            fact_cache: Default::default(),
            session_watch,
            profile_suffix: Default::default(),
            backup_failure: Default::default(),
        }))
    }

    /// Connect the desktop window; without it, `terminal_run` and `show` report the app as unavailable.
    pub fn set_desktop(&self, requests: tokio::sync::mpsc::UnboundedSender<DesktopRequest>) {
        *self
            .desktop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(requests);
    }

    pub(crate) fn send_desktop(&self, request: DesktopRequest) -> Result<(), ToolError> {
        self.desktop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|tx| tx.send(request).is_ok())
            .filter(|sent| *sent)
            .map(drop)
            .ok_or_else(|| {
                ToolError::new(
                    ErrorCode::Unavailable,
                    "the Odx desktop app is not running",
                    Outcome::NotSent,
                )
            })
    }

    /// The one place that drops cached Odoo reads.
    pub(crate) fn forget_odoo_reads(&self, scope: OdooReads<'_>) {
        if matches!(
            scope,
            OdooReads::All | OdooReads::Dashboards | OdooReads::Plugin(_)
        ) {
            self.dashboard_rpc_cache.clear();
        }
        // Forgetting also discards the plugin reads in flight, which a dashboard does not touch.
        if matches!(scope, OdooReads::Dashboards) {
            return;
        }
        let dropped = |env: &str, plugin: &str| match scope {
            OdooReads::All | OdooReads::Plugins => true,
            OdooReads::Dashboards => false,
            OdooReads::Environment(id) => env == id,
            OdooReads::Plugin(id) => plugin == id,
        };
        self.health_check_cache.forget(dropped);
        self.fact_cache.forget(dropped);
    }

    /// Managed `download`/`to_file` directory beside the vault.
    pub(crate) fn outputs_dir(&self) -> PathBuf {
        self.path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("outputs")
    }
    /// Slow notice receivers lose old notices without blocking producers.
    pub fn approval_notices(&self) -> tokio::sync::broadcast::Receiver<ApprovalNotice> {
        self.notices.subscribe()
    }
    pub async fn status(&self) -> &'static str {
        if Vault::exists(&self.path) {
            if self.inner.lock().await.vault.is_some() {
                "unlocked"
            } else {
                "locked"
            }
        } else {
            "absent"
        }
    }
    pub async fn create(&self, password: &str) -> Result<()> {
        self.odoo.reset_all().await;
        self.forget_odoo_reads(OdooReads::All);
        let session = {
            let s = self.inner.lock().await;
            if s.vault.is_some() {
                return Err(OdxError::validation(
                    "validation.vault.already_unlocked",
                    "vault already unlocked",
                ));
            }
            s.session
        };
        // Run KDF and fsync off worker threads without holding shared state.
        let (path, password) = (
            self.path.clone(),
            zeroize::Zeroizing::new(password.to_owned()),
        );
        let vault = tokio::task::spawn_blocking(move || Vault::create(&path, &password))
            .await
            .map_err(|_| OdxError::Persistence)??;
        let mut s = self.inner.lock().await;
        superseded(&s, session)?;
        let settings = s.install(vault);
        // send_replace: send() drops the value while no flow is subscribed.
        self.session_watch.send_replace(s.session);
        self.apply_settings(settings, s.audit.as_deref());
        Ok(())
    }
    /// Set a locked vault aside (see `Vault::reset`) so the user can start over after forgetting the password.
    pub async fn reset(&self) -> Result<()> {
        self.forget_odoo_reads(OdooReads::All);
        let mut s = self.inner.lock().await;
        if s.vault.is_some() {
            return Err(OdxError::validation(
                "validation.vault.already_unlocked",
                "vault already unlocked",
            ));
        }
        // Supersede an unlock still running its KDF on the old files.
        s.session = s.session.wrapping_add(1);
        // send_replace: send() drops the value while no flow is subscribed.
        self.session_watch.send_replace(s.session);
        let path = self.path.clone();
        self.clear_all_credential_profiles();
        tokio::task::spawn_blocking(move || Vault::reset(&path))
            .await
            .map_err(|_| OdxError::Persistence)?
    }
    pub async fn unlock(&self, password: &str) -> Result<()> {
        self.odoo.reset_all().await;
        self.forget_odoo_reads(OdooReads::All);
        let session = self.inner.lock().await.session;
        // Run KDF, migration and pruning off worker threads without holding shared state.
        let (path, password) = (
            self.path.clone(),
            zeroize::Zeroizing::new(password.to_owned()),
        );
        let vault = tokio::task::spawn_blocking(move || Vault::unlock(&path, &password))
            .await
            .map_err(|_| OdxError::Persistence)??;
        let mut s = self.inner.lock().await;
        superseded(&s, session)?;
        let settings = s.install(vault);
        // send_replace: send() drops the value while no flow is subscribed.
        self.session_watch.send_replace(s.session);
        self.apply_settings(settings, s.audit.as_deref());
        // Vault::unlock pruned with the 30-day ceiling; apply the user's own retention too.
        if let Some(audit) = s.audit.clone() {
            tokio::task::spawn_blocking(move || audit.prune_now());
        }
        drop(s);
        self.sweep_outputs_in_background(settings);
        Ok(())
    }
    /// Whether MCP calls without a format get JSON.
    pub async fn mcp_json(&self) -> Result<bool> {
        Ok(self.inner.lock().await.vault()?.data().mcp_json)
    }
    pub async fn set_mcp_json(&self, on: bool) -> Result<()> {
        self.inner.lock().await.vault_mut()?.update(|data| {
            data.mcp_json = on;
            Ok(())
        })
    }
    /// Settings with defaults and allowed ranges.
    pub async fn settings(&self) -> Result<SettingsView> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        Ok(SettingsView::new(v.data().settings))
    }
    /// Validate, encrypt and apply without restart. Preserve pending approval deadlines; reduce concurrency as calls finish and prune excess history/output immediately.
    pub async fn save_settings(&self, settings: Settings) -> Result<SettingsView> {
        settings.validate()?;
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        v.update(|data| {
            data.settings = settings;
            Ok(())
        })?;
        let audit = s.audit.clone();
        self.apply_settings(settings, audit.as_deref());
        drop(s);
        if let Some(audit) = audit {
            tokio::task::spawn_blocking(move || audit.prune_now())
                .await
                .map_err(|_| OdxError::Persistence)??;
        }
        self.sweep_outputs_in_background(settings);
        Ok(SettingsView::new(settings))
    }
    fn apply_settings(&self, settings: Settings, audit: Option<&AuditLog>) {
        self.odoo.set_timeout(settings.upstream_timeout_secs);
        if let Some(audit) = audit {
            audit.set_retention(settings.activity_days, settings.activity_mib);
        }
        tokio::spawn(self.limits.set_concurrency(
            settings.global_concurrency as usize,
            settings.environment_concurrency as usize,
        ));
    }
    pub async fn lock(&self) {
        self.odoo.reset_all().await;
        self.field_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.forget_odoo_reads(OdooReads::All);
        let mut s = self.inner.lock().await;
        let ids = revoke_all(&mut s.pending);
        let ended = s.end(ids, AuditOutcome::Revoked);
        s.audit = None;
        s.vault = None;
        // Results of detached writes are Odoo data.
        s.detached.clear();
        s.session = s.session.wrapping_add(1);
        // send_replace: send() drops the value while no flow is subscribed.
        self.session_watch.send_replace(s.session);
        drop(s);
        self.record(ended).await;
    }
    /// Drain admitted operations, including sent calls, up to `within` without cancelling them. Return false on timeout.
    /// Shorten how long a call waits for a slot (10 s), so tests of the deadline do not wait in real time.
    pub fn set_queue_wait(&self, wait: std::time::Duration) {
        self.limits.set_queue_wait(wait);
    }
    pub async fn drain(&self, within: std::time::Duration) -> bool {
        self.limits.wait_idle(within).await
    }
    pub async fn change_password(&self, current: &str, new: &str) -> Result<()> {
        let database = {
            let s = self.inner.lock().await;
            s.vault()?.database.clone()
        };
        // Rekey rewrites the database; the connection mutex serializes access.
        let (current, new) = (
            zeroize::Zeroizing::new(current.to_owned()),
            zeroize::Zeroizing::new(new.to_owned()),
        );
        tokio::task::spawn_blocking(move || database.rekey(&current, &new))
            .await
            .map_err(|_| OdxError::Persistence)?
    }
}

/// One audited Odoo call, as reads, approved writes and the Terminal make it.
pub(crate) struct AuditedCall<'a, A> {
    pub(crate) actor: Option<&'a str>,
    pub(crate) env: &'a Environment,
    /// The environment revision and vault session the call was prepared for.
    pub(crate) revision: u64,
    pub(crate) session: u64,
    pub(crate) operation: &'a str,
    pub(crate) model: &'a str,
    pub(crate) method: &'a str,
    /// Positional arguments for the logged-in uid.
    pub(crate) args: A,
    pub(crate) kwargs: Value,
    /// Errors after sending may mean the write applied ("uncertain"), and its real outcome is kept even if
    /// logging it then fails. A read fails when its outcome cannot be logged.
    pub(crate) write: bool,
    /// An earlier event opened this request (an approval): failures before sending close it as "not_sent".
    pub(crate) recorded: bool,
    pub(crate) max_response: usize,
    pub(crate) initial_policy: Option<(Vec<crate::policy::Rule>, chrono::DateTime<chrono::Utc>)>,
    pub(crate) read_relations: Option<crate::policy::ReadRelations>,
}

/// The record of a read in progress. Dropped with it, because its caller stopped waiting (a deadline, a cancelled
/// request), it closes the record as failed: nothing else would, and Activity would show it in progress for good.
struct OpenRead(Option<(crate::audit::AuditRequest, Option<String>, String, String)>);
impl Drop for OpenRead {
    fn drop(&mut self) {
        if let Some((mut audit, client_id, environment_id, operation)) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            audit.details.duration_ms = Some(audit.started.elapsed().as_millis() as u64);
            let event = crate::audit::AuditEvent {
                request_id: Some(audit.id),
                details: Some(audit.details),
                at: chrono::Utc::now(),
                client_id,
                environment_id,
                operation,
                outcome: AuditOutcome::Failed.as_str().into(),
            };
            let log = audit.log;
            runtime.spawn_blocking(move || log.append_closing(&event));
        }
    }
}

impl Core {
    /// `env` with the credential the vault holds now.
    async fn with_stored_credential(&self, env: &Environment) -> Result<Environment> {
        let s = self.inner.lock().await;
        let stored = s.vault()?.data().connection_environment(&env.id)?;
        Ok(Environment {
            secret: stored.secret,
            headers: stored.headers,
            credential_revision: stored.credential_revision,
            needs_sign_in: stored.needs_sign_in,
            ..env.clone()
        })
    }
    /// Take a slot, record "attempted", check the environment is unchanged (else "not_sent"), log in (counted
    /// in `up`), run `before_send` (else "not_sent"; it returns the environment to send with), execute, and close
    /// the record with the outcome. The slot is released after the outcome is logged, so drain() waits for it.
    pub(crate) fn audited_call<'a, A, F, Fut>(
        &'a self,
        audit: AuditRequest,
        call: AuditedCall<'a, A>,
        up: &'a mut Upstream,
        before_send: F,
    ) -> std::pin::Pin<Box<impl Future<Output = Result<(Value, usize)>>>>
    where
        A: FnOnce(i64) -> Value,
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Environment>>,
    {
        // On the heap: the callers nest deep enough to overflow a 2 MiB thread stack in debug builds.
        Box::pin(async move {
            let mut open = OpenRead(None);
            let result = self
                .audited_call_steps(audit, call, up, before_send, &mut open)
                .await;
            open.0 = None;
            result
        })
    }
    async fn audited_call_steps<A, F, Fut>(
        &self,
        mut audit: AuditRequest,
        call: AuditedCall<'_, A>,
        up: &mut Upstream,
        before_send: F,
        open: &mut OpenRead,
    ) -> Result<(Value, usize)>
    where
        A: FnOnce(i64) -> Value,
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Environment>>,
    {
        let (env, operation, actor) = (call.env, call.operation, call.actor);
        let not_sent = |mut audit: AuditRequest, error: OdxError| async move {
            audit.finish_odx_error(env, &error);
            let _ = self
                .log_outcome_as(audit, actor, &env.id, operation, AuditOutcome::NotSent)
                .await;
            Err(error)
        };
        let waiting = Instant::now();
        let permits = match self.limits.acquire(&env.id).await {
            Ok(permits) => {
                up.queued += waiting.elapsed();
                up.concurrent = up.concurrent.max(self.limits.active(&env.id));
                permits
            }
            Err(error) if call.recorded => return not_sent(audit, error).await,
            Err(error) => return Err(error),
        };
        if !call.write {
            open.0 = Some((
                audit.clone(),
                actor.map(str::to_owned),
                env.id.clone(),
                operation.to_owned(),
            ));
        }
        if let Err(error) = self
            .log_open(
                audit.clone(),
                actor,
                &env.id,
                operation,
                AuditOutcome::Attempted,
            )
            .await
        {
            return if call.recorded {
                not_sent(audit, error).await
            } else {
                Err(error)
            };
        }
        // The wait for a slot may outlast a lock or an edit; never log in with a stale secret.
        if let Err(error) = self
            .assert_environment_current(&env.id, call.revision, call.session)
            .await
        {
            return not_sent(audit, error).await;
        }
        // A sign-in during that wait keeps the revision: use its credential, not the one read before.
        let env = &match self.with_stored_credential(env).await {
            Ok(env) => env,
            Err(error) => return not_sent(audit, error).await,
        };
        if env.credential_provider.is_some() && env.needs_sign_in {
            let error = OdxError::SignInRequired;
            audit.finish_odx_error(env, &error);
            self.log_outcome_as(audit, actor, &env.id, operation, AuditOutcome::Failed)
                .await?;
            return Err(error);
        }
        let login_started = Instant::now();
        let login = self.odoo.authenticate_measured(env).await;
        up.odoo += login_started.elapsed();
        let uid = match login {
            Ok((uid, login)) => {
                // Only the call that logged in counts login in its metrics.
                if let Some(bytes) = login {
                    up.calls += 1;
                    up.bytes += bytes;
                }
                uid
            }
            Err(error) => {
                let error = self.handle_auth_rejection(env, error).await;
                audit.finish_odx_error(env, &error);
                self.log_outcome_as(audit, actor, &env.id, operation, AuditOutcome::Failed)
                    .await?;
                return Err(error);
            }
        };
        let sent_args = (call.args)(uid);
        let previous = if call.write {
            self.previous_values(
                env,
                uid,
                crate::undo::SentCall {
                    model: call.model,
                    method: call.method,
                    args: &sent_args,
                    kwargs: &call.kwargs,
                },
                up,
            )
            .await
        } else {
            None
        };
        let send_with = match before_send().await {
            // Built before the wait, it may hold the old credential; never replace a newer one.
            Ok(prepared) if prepared.credential_revision < env.credential_revision => env.clone(),
            Ok(prepared) => prepared,
            Err(error) => return not_sent(audit, error).await,
        };
        let policy_args = sent_args.clone();
        let policy_kwargs = call.kwargs.clone();
        let initial_policy = call.initial_policy;
        let sent = Instant::now();
        let result = self
            .odoo
            .execute_kw_limited(
                &send_with,
                uid,
                call.model,
                call.method,
                sent_args,
                call.kwargs,
                call.max_response,
            )
            .await;
        up.odoo += sent.elapsed();
        let result = match result {
            Ok(ok) => Ok(ok),
            Err(error) => Err(self.handle_auth_rejection(&send_with, error).await),
        };
        if call.write {
            // Every Odoo write (approved, free or Terminal) passes here: cached dashboard reads may be stale.
            self.forget_odoo_reads(OdooReads::All);
        }
        let result = if call.write {
            result.map_err(crate::odoo::jsonrpc::sent_error)
        } else {
            result
        };
        let result = if !call.write {
            match result {
                Ok((mut value, bytes)) => {
                    let current = {
                        let s = self.inner.lock().await;
                        s.vault()
                            .and_then(|v| Ok((crate::extensions::effective_rules(v)?, v.now())))
                            .ok()
                    };
                    match (current, initial_policy) {
                        (Some(current), Some(initial)) => crate::policy::apply_read_policy(
                            current,
                            initial,
                            &crate::policy::ReadCheck {
                                environment_id: &env.id,
                                model: call.model,
                                method: call.method,
                                args: &policy_args,
                                kwargs: &policy_kwargs,
                                relations: call.read_relations.as_ref(),
                            },
                            &mut value,
                            &mut audit.details,
                        )
                        .map(|()| (value, bytes)),
                        _ => Err(OdxError::Persistence),
                    }
                }
                Err(error) => Err(error),
            }
        } else {
            result
        };
        up.calls += 1;
        match &result {
            Ok((value, _)) => audit.finish(env, Ok(value)),
            Err(error) => audit.finish_odx_error(env, error),
        }
        let outcome = match &result {
            Ok(_) => AuditOutcome::Succeeded,
            Err(OdxError::Uncertain(_)) => AuditOutcome::Uncertain,
            Err(_) => AuditOutcome::Failed,
        };
        open.0 = None;
        // Odoo may have applied it: keep what it replaced before saying how it ended.
        if let Some(previous) = previous
            && matches!(outcome, AuditOutcome::Succeeded | AuditOutcome::Uncertain)
        {
            let (log, id) = (audit.log.clone(), audit.id.clone());
            let kept = tokio::task::spawn_blocking(move || log.keep_previous(&id, &previous)).await;
            audit.details.undoable = matches!(kept, Ok(Ok(())));
        }
        let logged = self
            .log_outcome_as(audit, actor, &env.id, operation, outcome)
            .await;
        // A sent write keeps its real outcome; append() set audit_failed, which blocks new operations.
        if !call.write {
            logged?;
        }
        drop(permits);
        let (value, bytes) = result?;
        up.bytes += bytes;
        Ok((value, bytes))
    }
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod mode_test_support;

#[cfg(test)]
mod mode_tests {
    use super::*;
    use crate::Protocol;
    use crate::{
        clients::Capability,
        config::{EnvironmentDraft, WriteMode},
    };
    use chrono::Utc;

    #[tokio::test]
    async fn temporary_expiry_blocks_a_write_waiting_for_capacity() {
        let tmp = tempfile::tempdir().unwrap();
        let sim = super::mode_test_support::simulator().await;
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fictional master password").await.unwrap();
        let env = core
            .save_environment(EnvironmentDraft {
                name: "fixture".into(),
                url: sim.url,
                database: "base-a".into(),
                login: "fixture-user".into(),
                protocol: Protocol::LegacyJsonrpc,
                context: json!({}),
                secret: "fixture-secret".into(),
                credential_provider: None,
            })
            .await
            .unwrap();
        let issued = core
            .create_client(
                "fixture-client",
                crate::ClientScope::All,
                vec![Capability::OdooWriteRequest],
            )
            .await
            .unwrap();
        let client = core.authenticate_client(&issued.token).await.unwrap();
        core.set_write_mode(&env.id, WriteMode::Temporary, Some(1))
            .await
            .unwrap();
        let mut permits = Vec::new();
        for _ in 0..4 {
            permits.push(core.limits.acquire(&env.id).await.unwrap());
        }
        let writing = core.clone();
        let task = tokio::spawn(async move {
            writing
                .run_tool(
                    &client,
                    "write",
                    json!({"env":"fixture","model":"res.partner","ids":[1],"values":{"name":"must not be sent"}}),
                )
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if core.limits.queue_depth(&env.id).unwrap().environment == 1 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        {
            let mut state = core.inner.lock().await;
            state.vault.as_mut().unwrap().data_mut().environments[0].write_until =
                Some(Utc::now() - chrono::Duration::seconds(1));
        }
        drop(permits);
        assert!(task.await.unwrap().is_err());
        assert_eq!(sim.counts.writes(), 0);
        assert_eq!(
            core.environments().await.unwrap()[0].write_mode,
            WriteMode::ReadOnly
        );
    }
}

#[cfg(test)]
mod client_revocation_tests {
    use super::*;
    use crate::approval::revoke_client;
    use crate::{approval::State, config::Environment};
    use chrono::Utc;

    #[test]
    fn revoking_a_client_only_revokes_its_own_pending_requests() {
        let env = Environment::default();
        let mut pending = HashMap::new();
        for owner in [Some("c1"), Some("c2"), None] {
            let mut approval = Approval::new(
                &env,
                "res.partner".into(),
                "write".into(),
                json!([]),
                json!({}),
                crate::policy::Effect::Write,
                Utc::now(),
            );
            approval.client_id = owner.map(Into::into);
            pending.insert(approval.id.clone(), approval);
        }
        revoke_client(&mut pending, "c1");
        let states: Vec<_> = pending
            .values()
            .map(|a| (a.client_id.clone(), a.state))
            .collect();
        for (owner, state) in states {
            let expected = if owner.as_deref() == Some("c1") {
                State::Revoked
            } else {
                State::Pending
            };
            assert_eq!(state, expected);
        }
    }
}

#[cfg(test)]
#[path = "execution/tests/approval_end.rs"]
mod approval_end_tests;

#[cfg(test)]
mod reset_tests {
    use super::*;

    #[tokio::test]
    async fn reset_sets_a_locked_vault_aside_and_allows_a_new_one() {
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fixture password").await.unwrap();
        assert!(
            core.reset().await.is_err(),
            "an unlocked vault must not be reset"
        );
        core.lock().await;
        core.reset().await.unwrap();
        assert_eq!(core.status().await, "absent");
        let aside: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("reset-")
            })
            .collect();
        assert_eq!(aside.len(), 1);
        assert!(aside[0].join("vault.sqlite3").exists());
        core.create("another password").await.unwrap();
        assert_eq!(core.status().await, "unlocked");
    }

    #[tokio::test]
    async fn organization_persists_across_vault_reopen_and_clone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("vault.sqlite3");
        let core = Core::new(path.clone()).unwrap();
        core.create("fixture password").await.unwrap();
        let env = core
            .save_environment(crate::EnvironmentDraft {
                name: "Acme Pro".into(),
                url: "https://erp.acme.test".into(),
                database: "acme_prod".into(),
                login: "admin".into(),
                protocol: crate::Protocol::Auto,
                context: serde_json::json!({}),
                secret: "fixture-secret".into(),
                credential_provider: None,
            })
            .await
            .unwrap();
        let updated = core
            .set_environment_organization(&env.id, Some("  Acme Corp  "), Some(crate::Stage::Pro))
            .await
            .unwrap();
        assert_eq!(updated.project.as_deref(), Some("Acme Corp"));
        assert_eq!(updated.stage, Some(crate::Stage::Pro));
        let cloned = core.clone_environment(&env.id, "Acme Copy").await.unwrap();
        assert_eq!(cloned.project.as_deref(), Some("Acme Corp"));
        assert_eq!(cloned.stage, Some(crate::Stage::Pro));
        core.lock().await;
        drop(core);

        let reopened = Core::new(path).unwrap();
        reopened.unlock("fixture password").await.unwrap();
        let envs = reopened.environments().await.unwrap();
        assert_eq!(envs.len(), 2);
        for item in envs {
            assert_eq!(item.project.as_deref(), Some("Acme Corp"));
            assert_eq!(item.stage, Some(crate::Stage::Pro));
        }
    }
}
