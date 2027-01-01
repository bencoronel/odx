//! Environments on the core: views, create/update/clone/delete, write modes, tags, health checks and protocol
//! detection.
use crate::{
    approval::revoke_environment,
    config::{Environment, EnvironmentDraft, Stage, WriteMode},
    error::{OdxError, Result},
    execution::{Core, Inner, OdooReads},
    odoo::vocabulary::valid_model,
    vault::VaultData,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Shared limits key for unsaved drafts; per-call random ids would grow the slot map forever.
pub(crate) const DRAFT_SLOTS: &str = "\0draft";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct EnvironmentView {
    pub id: String,
    pub name: String,
    pub url: String,
    pub database: String,
    pub login: String,
    pub protocol: crate::config::Protocol,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub detected_protocol: Option<crate::config::Protocol>,
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    pub context: Value,
    pub write_mode: WriteMode,
    pub write_until: Option<chrono::DateTime<Utc>>,
    pub has_secret: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub credential_provider: Option<crate::config::CredentialProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub credential_expires_at: Option<chrono::DateTime<Utc>>,
    #[serde(default)]
    pub needs_sign_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub source: Option<crate::config::EnvironmentSourceRef>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub stage: Option<Stage>,
    #[serde(default)]
    pub notes: String,
}

impl EnvironmentView {
    /// View with the effective mode at the vault expiry clock's `now`.
    pub(crate) fn new(e: &Environment, now: chrono::DateTime<Utc>) -> Self {
        Self {
            id: e.id.clone(),
            name: e.name.clone(),
            url: e.url.clone(),
            database: e.database.clone(),
            login: e.login.clone(),
            protocol: e.protocol,
            detected_protocol: e.detected_protocol,
            context: e.context.clone(),
            write_mode: e.effective_write_mode(now),
            write_until: e.write_until,
            has_secret: !e.secret.is_empty(),
            credential_provider: e.credential_provider.clone(),
            credential_expires_at: e.credential_expires_at,
            needs_sign_in: e.needs_sign_in,
            source: e.source.clone(),
            tags: e.tags.clone(),
            project: e.project.clone(),
            stage: e.stage,
            notes: e.notes.clone(),
        }
    }
}

/// Environment connectivity without business data or secrets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct HealthReport {
    pub environment_id: String,
    /// `ok`, `unreachable` or `auth_failed`.
    #[cfg_attr(test, ts(type = "\"ok\" | \"unreachable\" | \"auth_failed\""))]
    pub status: String,
    pub server_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub protocol: Option<crate::config::Protocol>,
    #[cfg_attr(test, ts(as = "u32"))]
    pub latency_ms: u64,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(type = "Record<string, string | number>"))]
    #[cfg_attr(test, ts(optional))]
    pub error_params: Option<Value>,
    /// HTTP error status, if Odoo responded.
    pub http_status: Option<u16>,
    /// Network failure kind: timeout, dns, tls, refused, unreachable, reset or network.
    pub network_error: Option<String>,
    /// Per-environment health checks reported by enabled plugins (distinct from connectivity).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        test,
        ts(as = "Option<Vec<crate::extensions::HealthCheckResult>>", optional)
    )]
    pub checks: Vec<crate::extensions::HealthCheckResult>,
}

/// Remove all per-environment policy rules and per-environment plugin rule pack activations for `env_id`,
/// keeping global rules and other environments' rules intact. Used whenever an environment is retargeted
/// to a different server/database/login or removed.
pub(crate) fn clear_environment_rules(data: &mut crate::vault::VaultData, env_id: &str) {
    data.rules
        .retain(|r| r.scope == crate::policy::RuleScope::Global || r.environment_id != env_id);
    data.enabled_rule_packs
        .retain(|p| p.environment_id.as_deref() != Some(env_id));
}

/// Remove an environment with its rules and grants: recreating its name inherits neither.
pub(crate) fn remove_environment(data: &mut VaultData, id: &str) -> Result<()> {
    let before = data.environments.len();
    data.environments.retain(|e| e.id != id);
    if before == data.environments.len() {
        return Err(OdxError::EnvironmentNotFound);
    }
    clear_environment_rules(data, id);
    for grant in &mut data.clients {
        // Keep the token revision unchanged to preserve other connections.
        grant.environment_ids.retain(|e| e != id);
    }
    Ok(())
}

impl Core {
    pub async fn environments(&self) -> Result<Vec<EnvironmentView>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let now = v.now();
        Ok(v.data()
            .environments
            .iter()
            .map(|e| EnvironmentView::new(e, now))
            .collect())
    }
    /// Web client URL of an environment, or of one of its records. The legacy `/web#` form URL works in Odoo 16 to
    /// 19 (newer versions redirect it).
    pub async fn web_url(&self, id: &str, record: Option<(&str, u64)>) -> Result<String> {
        let base = self
            .inner
            .lock()
            .await
            .vault()?
            .data()
            .environment(id)?
            .url
            .clone();
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(OdxError::Invalid(
                "the environment URL is not http(s)".into(),
            ));
        }
        match record {
            None => Ok(base),
            Some((model, id)) if valid_model(model) && id > 0 => Ok(format!(
                "{}/web#id={id}&model={model}&view_type=form",
                base.trim_end_matches('/')
            )),
            Some(_) => Err(OdxError::Invalid("invalid record".into())),
        }
    }
    pub async fn save_environment(&self, draft: EnvironmentDraft) -> Result<EnvironmentView> {
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        draft.validate()?;
        if let Some(provider) = &draft.credential_provider {
            Self::validate_credential_provider_in(v, provider, None)?;
        }
        v.data().check_environment_name(&draft.name, None)?;
        let env = draft.into_environment()?;
        let view = EnvironmentView::new(&env, v.now());
        v.update(|data| {
            data.environments.push(env);
            Ok(())
        })?;
        Ok(view)
    }
    pub async fn update_environment(
        &self,
        id: &str,
        mut draft: EnvironmentDraft,
    ) -> Result<EnvironmentView> {
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let old = v.data().environment(id)?.clone();
        let next_provider =
            draft
                .credential_provider
                .as_ref()
                .map(|p| crate::config::CredentialProvider {
                    plugin_id: p.plugin_id.trim().to_owned(),
                    flow_id: p.flow_id.trim().to_owned(),
                });
        let provider_changed = next_provider != old.credential_provider;
        if let Some(provider) = &next_provider
            && provider_changed
        {
            Self::validate_credential_provider_in(v, provider, Some(id))?;
        }
        let retarget = (&old.url, &old.database, &old.login)
            != (
                &draft.url.trim_end_matches('/').to_owned(),
                &draft.database,
                &draft.login,
            );
        let keep_secret = draft.secret.is_empty();
        // An imported environment without a key yet can be edited while its target stays the same.
        let keyless = keep_secret && old.secret.is_empty() && !retarget && !provider_changed;
        // Never send the old key to a different server, database or user.
        if next_provider.is_none() && keep_secret && !keyless {
            if retarget || old.secret.is_empty() {
                return Err(OdxError::validation(
                    "validation.environment.secret_required",
                    "a new connection target requires its API key",
                ));
            }
            draft.secret = old.secret.as_str().to_owned();
        } else if next_provider.is_some() && keep_secret && !retarget && !provider_changed {
            draft.secret = old.secret.as_str().to_owned();
        }
        draft.validate_keyless(keyless)?;
        v.data().check_environment_name(&draft.name, Some(id))?;
        let fresh = draft.build()?;
        // Context, headers, proxy, tags, organization and write mode have their own editors; a connection update keeps them.
        let mut updated = old.clone();
        updated.name = fresh.name;
        updated.url = fresh.url;
        updated.database = fresh.database;
        updated.login = fresh.login;
        updated.protocol = fresh.protocol;
        updated.secret = fresh.secret;
        updated.detected_protocol = fresh.detected_protocol;
        updated.credential_provider = fresh.credential_provider;
        // A flow may have put its credential in a header: it never goes to another server or outlives the flow.
        if old.credential_provider.is_some() && (retarget || provider_changed) {
            updated
                .headers
                .retain(|h| !crate::headers::is_sensitive(&h.name));
        }
        if updated.credential_provider.is_none() {
            updated.needs_sign_in = false;
            updated.credential_expires_at = None;
        } else if retarget || provider_changed {
            updated.needs_sign_in = updated.secret.is_empty();
            updated.credential_expires_at = None;
        }
        updated.revision = old.revision + 1;
        let view = EnvironmentView::new(&updated, v.now());
        v.update(|data| {
            let env = data.environment_mut(id)?;
            *env = updated;
            if retarget {
                clear_environment_rules(data, id);
            }
            Ok(())
        })?;
        self.environment_changed(s, &[id.to_owned()]).await;
        Ok(view)
    }
    /// Tags only organize the list; they keep the revision and pending approvals.
    pub async fn set_environment_tags(&self, id: &str, tags: &[String]) -> Result<EnvironmentView> {
        let tags = crate::config::normalize_tags(tags)?;
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let now = v.now();
        let mut view = None;
        v.update(|data| {
            let env = data.environment_mut(id)?;
            env.tags = tags;
            view = Some(EnvironmentView::new(env, now));
            Ok(())
        })?;
        view.ok_or(OdxError::EnvironmentNotFound)
    }
    /// Notes only inform agents; they keep the revision and pending approvals.
    pub async fn set_environment_notes(&self, id: &str, notes: &str) -> Result<EnvironmentView> {
        let notes = crate::config::normalize_notes(notes)?;
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let now = v.now();
        let mut view = None;
        v.update(|data| {
            let env = data.environment_mut(id)?;
            env.notes = notes;
            view = Some(EnvironmentView::new(env, now));
            Ok(())
        })?;
        view.ok_or(OdxError::EnvironmentNotFound)
    }
    /// Project and stage only organize and label environments; they keep the revision and pending approvals.
    pub async fn set_environment_organization(
        &self,
        id: &str,
        project: Option<&str>,
        stage: Option<Stage>,
    ) -> Result<EnvironmentView> {
        let project = crate::config::normalize_project(project)?;
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let now = v.now();
        let mut view = None;
        v.update(|data| {
            let env = data.environment_mut(id)?;
            env.project = project;
            env.stage = stage;
            view = Some(EnvironmentView::new(env, now));
            Ok(())
        })?;
        view.ok_or(OdxError::EnvironmentNotFound)
    }
    pub async fn tag_colors(&self) -> Result<std::collections::BTreeMap<String, String>> {
        let s = self.inner.lock().await;
        Ok(s.vault()?.data().tag_colors.clone())
    }
    /// Color a tag for every environment that has it; `None` restores the default look. Colors of tags no environment uses are dropped.
    pub async fn set_tag_color(&self, tag: &str, color: Option<&str>) -> Result<()> {
        let tag = crate::config::normalize_tags(&[tag.to_owned()])?
            .pop()
            .ok_or_else(|| {
                OdxError::validation("validation.environment.tag_required", "tag required")
            })?
            .to_lowercase();
        let normalized_color = color.map(|c| c.trim().to_ascii_lowercase());
        if normalized_color
            .as_deref()
            .is_some_and(|c| !crate::config::is_valid_tag_color(c))
        {
            return Err(OdxError::validation(
                "validation.environment.tag_color_invalid",
                "unknown tag color",
            ));
        }
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        v.update(|data| {
            let used: std::collections::HashSet<String> = data
                .environments
                .iter()
                .flat_map(|e| e.tags.iter().map(|t| t.to_lowercase()))
                .collect();
            data.tag_colors.retain(|t, _| used.contains(t));
            match normalized_color {
                Some(color) => data.tag_colors.insert(tag, color),
                None => data.tag_colors.remove(&tag),
            };
            Ok(())
        })
    }
    pub async fn clone_environment(&self, id: &str, new_name: &str) -> Result<EnvironmentView> {
        if new_name.trim().is_empty() {
            return Err(OdxError::validation(
                "validation.environment.name_required",
                "nonempty name required",
            ));
        }
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        v.data().check_environment_name(new_name, None)?;
        let mut clone = v.data().environment(id)?.clone();
        clone.id = Uuid::new_v4().to_string();
        clone.name = new_name.into();
        clone.write_mode = WriteMode::ReadOnly;
        clone.write_until = None;
        clone.revision = 1;
        // A clone is a local user copy, not linked to the original environment's external source key.
        clone.source = None;
        // Its flow may belong to a plugin limited to other environments; the copied credential still works.
        if let Some(provider) = &clone.credential_provider
            && Self::validate_credential_provider_in(v, provider, None).is_err()
        {
            clone.credential_provider = None;
            clone.credential_expires_at = None;
            clone.needs_sign_in = false;
        }
        let view = EnvironmentView::new(&clone, v.now());
        v.update(|data| {
            data.environments.push(clone);
            Ok(())
        })?;
        Ok(view)
    }
    pub async fn delete_environment(&self, id: &str, confirmed: bool) -> Result<()> {
        if !confirmed {
            return Err(OdxError::validation(
                "validation.environment.delete_confirmation",
                "confirm environment deletion",
            ));
        }
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        v.update(|data| remove_environment(data, id))?;
        self.environment_changed(s, &[id.to_owned()]).await;
        Ok(())
    }
    /// Set an environment's write mode. `Temporary` needs `minutes` > 0, measured with the nondecreasing expiry clock; other modes ignore it.
    pub async fn set_write_mode(
        &self,
        id: &str,
        mode: WriteMode,
        minutes: Option<u32>,
    ) -> Result<()> {
        let minutes = match (mode, minutes) {
            (WriteMode::Temporary, None) => {
                return Err(OdxError::validation(
                    "validation.environment.temporary_deadline_required",
                    "temporary writes require a future deadline",
                ));
            }
            (WriteMode::Temporary, Some(0)) => {
                return Err(OdxError::validation(
                    "validation.environment.duration_positive",
                    "duration must be positive",
                ));
            }
            (WriteMode::Temporary, minutes) => minutes,
            _ => None,
        };
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let until = match minutes {
            Some(minutes) => Some(
                v.now()
                    .checked_add_signed(chrono::Duration::minutes(i64::from(minutes)))
                    .ok_or_else(|| {
                        OdxError::validation(
                            "validation.environment.duration_out_of_range",
                            "duration out of range",
                        )
                    })?,
            ),
            None => None,
        };
        self.update_environments(s, |data| {
            let env = data.environment_mut(id)?;
            env.write_mode = mode;
            env.write_until = until;
            data.touch(&[id.to_owned()], false);
            Ok(vec![id.to_owned()])
        })
        .await
    }
    /// Apply an environment change to the vault, then revoke and invalidate for the environment IDs it returns.
    pub(crate) async fn update_environments(
        &self,
        mut s: tokio::sync::MutexGuard<'_, Inner>,
        apply: impl FnOnce(&mut VaultData) -> Result<Vec<String>>,
    ) -> Result<()> {
        let ids = s.vault_mut()?.update(apply)?;
        self.environment_changed(s, &ids).await;
        Ok(())
    }
    /// Close every temporary or permanent write mode back to read-only; return how many were open.
    pub async fn close_open_writes(&self) -> Result<usize> {
        let open: Vec<String> = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let now = v.now();
            v.data()
                .environments
                .iter()
                .filter(|e| e.effective_write_mode(now).allows_writes())
                .map(|e| e.id.clone())
                .collect()
        };
        for id in &open {
            self.set_write_mode(id, WriteMode::ReadOnly, None).await?;
        }
        Ok(open.len())
    }
    /// After environment changes, revoke and record unsent requests and invalidate cached authentication.
    pub(crate) async fn environment_changed(
        &self,
        mut s: tokio::sync::MutexGuard<'_, Inner>,
        ids: &[String],
    ) {
        let revoked = ids
            .iter()
            .flat_map(|id| revoke_environment(&mut s.pending, id))
            .collect();
        let ended = s.end(revoked, crate::audit::AuditOutcome::Revoked);
        drop(s);
        self.record(ended).await;
        for id in ids {
            self.odoo.invalidate_environment(id).await;
            self.forget_odoo_reads(OdooReads::Environment(id));
        }
    }
    /// Check reachability (`common.version`) and credentials (revision-cached login), without accessing business data.
    pub async fn check_environment(&self, id: &str) -> Result<HealthReport> {
        let (env, session) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let env = v.data().connection_environment(id)?;
            (env, s.session)
        };
        let started = std::time::Instant::now();
        let resolved = self.resolve_protocol(env.clone(), session).await;
        let permits = self.limits.acquire(&env.id).await?;
        self.assert_environment_current(&env.id, env.revision, session)
            .await?;
        let mut report = self.health(&env, resolved, started).await;
        drop(permits);
        if report.status == "ok" {
            report.checks = self
                .run_plugin_health_checks(&env.id)
                .await
                .unwrap_or_default();
        }
        Ok(report)
    }
    /// Ask the server for its version: reachability only, without login, policy rules or business data.
    pub(crate) async fn server_version(&self, id: &str) -> Result<Option<String>> {
        let (env, session) = {
            let s = self.inner.lock().await;
            (s.vault()?.data().connection_environment(id)?, s.session)
        };
        let env = self.resolve_protocol(env, session).await?;
        let _permits = self.limits.acquire(&env.id).await?;
        self.assert_environment_current(&env.id, env.revision, session)
            .await?;
        self.odoo.version(&env).await
    }
    /// Check an unsaved draft like a new environment (global headers and proxy) without persisting anything.
    pub async fn check_draft(&self, draft: EnvironmentDraft) -> Result<HealthReport> {
        self.check_draft_with_proxy(draft, crate::proxy::EnvironmentProxyInput::Inherit)
            .await
    }
    /// Check a draft through the proxy the new environment will use.
    pub async fn check_draft_with_proxy(
        &self,
        draft: EnvironmentDraft,
        proxy: crate::proxy::EnvironmentProxyInput,
    ) -> Result<HealthReport> {
        let mut env = draft.into_environment()?;
        {
            let s = self.inner.lock().await;
            env.proxy = s.vault()?.data().chosen_proxy(proxy)?;
        }
        let env = self.draft_connection(env).await?;
        let started = std::time::Instant::now();
        let permits = self.limits.acquire(DRAFT_SLOTS).await?;
        let resolved = match env.protocol {
            crate::config::Protocol::Auto => self
                .odoo
                .detect_protocol(&env, || async { Ok(()) })
                .await
                .map(|protocol| Environment {
                    protocol,
                    ..env.clone()
                }),
            _ => Ok(env.clone()),
        };
        let report = self.health(&env, resolved, started).await;
        drop(permits);
        self.odoo.invalidate_environment(&env.id).await;
        Ok(report)
    }
    /// Databases listed by an Odoo server, unauthenticated; servers with `list_db = False` refuse.
    pub async fn list_databases(&self, url: &str) -> Result<Vec<String>> {
        crate::config::validate_url(url)?;
        let env = self
            .draft_connection(Environment {
                id: Uuid::new_v4().to_string(),
                url: url.trim_end_matches('/').into(),
                ..Default::default()
            })
            .await?;
        let _permits = self.limits.acquire(DRAFT_SLOTS).await?;
        self.odoo.list_databases(&env).await
    }
    /// Apply global headers and the inherited proxy to an environment that is not in the vault.
    async fn draft_connection(&self, mut env: Environment) -> Result<Environment> {
        let s = self.inner.lock().await;
        let data = s.vault()?.data();
        env.headers = crate::headers::merge(&data.global_headers, &[]);
        env.proxy = data.effective_proxy(&env);
        Ok(env)
    }
    async fn health(
        &self,
        env: &Environment,
        resolved: Result<Environment>,
        started: std::time::Instant,
    ) -> HealthReport {
        let (version, auth) = match &resolved {
            Ok(env) => tokio::join!(self.odoo.version(env), self.odoo.authenticate(env)),
            Err(_) => (Ok(None), Ok(0)),
        };
        let latency_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let protocol = resolved.as_ref().ok().map(|e| e.protocol);
        let report = |status: &str, server_version, error: Option<OdxError>| HealthReport {
            environment_id: env.id.clone(),
            status: status.into(),
            server_version,
            protocol,
            latency_ms,
            http_status: match &error {
                Some(OdxError::HttpStatus { status, .. }) => Some(*status),
                _ => None,
            },
            network_error: match &error {
                Some(OdxError::Network { kind, .. }) => Some((*kind).into()),
                _ => None,
            },
            checks: Vec::new(),
            error: error
                .as_ref()
                .and_then(OdxError::safe_detail)
                .map(str::to_owned),
            error_code: error.as_ref().map(|e| e.code().to_owned()),
            error_params: error.as_ref().map(OdxError::ui_params),
        };
        match resolved {
            Err(error @ (OdxError::AuthenticationRejected | OdxError::SignInRequired)) => {
                let error = self.handle_auth_rejection(env, error).await;
                report("auth_failed", None, Some(error))
            }
            Err(error) => report("unreachable", None, Some(error)),
            Ok(_) => match version {
                Err(error) => report("unreachable", None, Some(error)),
                Ok(server_version) => match auth {
                    Ok(_) => {
                        if env.needs_sign_in {
                            let mut s = self.inner.lock().await;
                            if let Ok(v) = s.vault_mut() {
                                let _ = v.update(|data| {
                                    if let Ok(stored) = data.environment_mut(&env.id)
                                        && stored.same_credential(env)
                                    {
                                        stored.needs_sign_in = false;
                                    }
                                    Ok(())
                                });
                            }
                            drop(s);
                            let _ = self.send_desktop(crate::DesktopRequest::EnvironmentsChanged);
                        }
                        report("ok", server_version, None)
                    }
                    Err(error) => {
                        let error = self.handle_auth_rejection(env, error).await;
                        report("auth_failed", server_version, Some(error))
                    }
                },
            },
        }
    }
    /// Resolve transport before argument validation. Persist configuration only, without changing revision or permissions.
    pub(crate) async fn resolve_protocol(
        &self,
        mut env: Environment,
        session: u64,
    ) -> Result<Environment> {
        if env.protocol != crate::config::Protocol::Auto {
            return Ok(env);
        }
        let protocol = match self.odoo.detected_protocol(&env).await {
            Some(protocol) => protocol,
            None => {
                let _permit = self.limits.acquire(&env.id).await?;
                match self
                    .odoo
                    .detect_protocol(&env, || {
                        self.assert_environment_current(&env.id, env.revision, session)
                    })
                    .await
                {
                    Ok(protocol) => protocol,
                    Err(error) => return Err(self.handle_auth_rejection(&env, error).await),
                }
            }
        };
        self.assert_environment_current(&env.id, env.revision, session)
            .await?;
        let mut state = self.inner.lock().await;
        if state.session != session {
            return Err(OdxError::ApprovalUnavailable);
        }
        let vault = state.vault_mut()?;
        let current = vault.data().environment(&env.id)?;
        if current.revision != env.revision {
            return Err(OdxError::ApprovalUnavailable);
        }
        if current.detected_protocol != Some(protocol) {
            vault.update(|data| {
                let stored = data.environment_mut(&env.id)?;
                stored.detected_protocol = Some(protocol);
                Ok(())
            })?;
        }
        env.protocol = protocol;
        env.detected_protocol = Some(protocol);
        Ok(env)
    }
}
