//! Running one credential flow: its steps, what stops them, and storing the result.
use super::{template::*, *};
use tokio::sync::watch::Receiver;

/// A flow as it was when it started; its result is only stored if this still holds.
struct FlowRun {
    env: Environment,
    plugin: Plugin,
    flow: CredentialFlow,
    secrets: BTreeMap<String, String>,
    proxy: Option<ProxySettings>,
    session: u64,
}

fn cancelled() -> OdxError {
    OdxError::validation("app.credential_flow_cancelled", "sign-in was cancelled")
}

/// Waits until the user cancels or the vault leaves `session`.
async fn stopped(
    mut cancel: Receiver<bool>,
    mut sessions: Receiver<u64>,
    session: u64,
) -> OdxError {
    let cancel = async {
        // A dropped sender can no longer cancel.
        if cancel.wait_for(|cancel| *cancel).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = cancel => cancelled(),
        _ = sessions.wait_for(|current| *current != session) => OdxError::Locked,
    }
}

/// The webview's form of an environment proxy. It takes no credentials and only plain HTTP or SOCKS5
/// proxies, and must not connect some other way instead.
fn browser_proxy(proxy: &ProxySettings) -> Result<String> {
    let unsupported = || {
        OdxError::validation(
            "system.credential_browser_proxy_unsupported",
            "the sign-in window cannot use this environment's proxy: it needs an http:// or socks5h:// proxy without username and password",
        )
    };
    if !proxy.username.is_empty() || !proxy.password.is_empty() {
        return Err(unsupported());
    }
    match proxy.url.split_once("://") {
        Some(("http", _)) => Ok(proxy.url.clone()),
        // The webview's socks5 already lets the proxy resolve names, as socks5h does here.
        Some(("socks5h", address)) => Ok(format!("socks5://{address}")),
        _ => Err(unsupported()),
    }
}

/// Host to show for a step: as written in the manifest when a secret or a captured value is part of it.
fn shown_host(template: &str, url: &url::Url) -> String {
    match validate::authority(template) {
        Some(authority) if authority.contains("{{") => authority.to_owned(),
        _ => url.host_str().unwrap_or_default().to_owned(),
    }
}

async fn send(
    request: reqwest::RequestBuilder,
    step: usize,
    host: &str,
) -> Result<(HeaderMap, Zeroizing<Vec<u8>>)> {
    let failed = |e: reqwest::Error| OdxError::Upstream(e.without_url().to_string());
    let mut response = request.send().await.map_err(failed)?;
    let status = response.status();
    if !status.is_success() {
        return Err(OdxError::validation_with_params(
            "upstream.credential_http_status",
            serde_json::json!({ "status": status.as_u16(), "step": step, "host": host }),
            format!(
                "sign-in step {step}: {host} returned HTTP {}",
                status.as_u16()
            ),
        ));
    }
    let headers = response.headers().clone();
    let mut body = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if body.len() + chunk.len() > MAX_CREDENTIAL_HTTP_RESPONSE {
            return Err(OdxError::ResponseTooLarge { limit_mib: 1 });
        }
        body.extend_from_slice(&chunk);
    }
    Ok((headers, body))
}

impl Core {
    /// Execute the credential flow linked to `environment_id` and apply the captured value directly
    /// to the environment in the vault. Never returns or logs the captured value. `cancel` stops it at once.
    pub async fn run_credential_flow(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
        cancel: Receiver<bool>,
    ) -> Result<CredentialFlowOutcome> {
        self.sign_in_recorded(environment_id, driver, None, cancel)
            .await
    }

    /// Test helper: run a credential flow with a custom `reqwest::Client` (e.g. local TLS CA + DNS override)
    /// while still enforcing every URL, host, redirect, secret, vault and audit invariant.
    #[doc(hidden)]
    pub async fn run_credential_flow_with_client(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
        http_client: reqwest::Client,
    ) -> Result<CredentialFlowOutcome> {
        let (_, cancel) = tokio::sync::watch::channel(false);
        self.sign_in_recorded(environment_id, driver, Some(http_client), cancel)
            .await
    }

    async fn sign_in_recorded(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
        cancel: Receiver<bool>,
    ) -> Result<CredentialFlowOutcome> {
        let run = self.prepare_credential_flow(environment_id).await?;
        let (env, flow) = (&run.env, &run.flow);
        let operation = format!("credentials:{}", flow.id);
        let apply_label = match &flow.apply {
            CredentialApply::Secret => "secret".to_owned(),
            CredentialApply::Header { name, .. } => format!("header:{name}"),
        };
        let mut audit = self
            .log_as(
                None,
                &env.id,
                &operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "plugin": run.plugin.name,
                    "flow": flow.id,
                    "label": flow.label,
                    "apply": apply_label,
                })),
            )
            .await?;
        let outcome = self.sign_in(&run, driver, custom_client, cancel).await;
        let audit_outcome = match &outcome {
            Ok(done) => {
                audit.finish(
                    env,
                    Ok(&serde_json::json!({
                        "applied": apply_label,
                        "expires_at": done.expires_at,
                    })),
                );
                AuditOutcome::Succeeded
            }
            Err(err) => {
                audit.finish_odx_error(env, err);
                if err.code() == "app.credential_flow_cancelled" {
                    AuditOutcome::Cancelled
                } else {
                    AuditOutcome::Failed
                }
            }
        };
        let _ = self
            .log_outcome_as(audit, None, &env.id, &operation, audit_outcome)
            .await;
        outcome
    }

    /// One environment of a batch, which keeps a single record for all of them.
    pub(super) async fn sign_in_unrecorded(
        &self,
        environment_id: &str,
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
        cancel: Receiver<bool>,
    ) -> Result<CredentialFlowOutcome> {
        let run = self.prepare_credential_flow(environment_id).await?;
        self.sign_in(&run, driver, custom_client, cancel).await
    }

    async fn prepare_credential_flow(&self, environment_id: &str) -> Result<FlowRun> {
        use crate::proxy::EnvironmentProxy;
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let env = v.data().environment(environment_id)?.clone();
        let provider = env.credential_provider.as_ref().ok_or_else(|| {
            OdxError::validation(
                "validation.environment.credential_provider_missing",
                "environment does not use a plugin credential flow",
            )
        })?;
        let (plugin, flow) = Self::validate_credential_provider_in(v, provider, Some(&env.id))?;
        let secrets = get(v, SECRETS, &secrets_id(&plugin.id))?.unwrap_or_default();
        let proxy = match v.data().effective_proxy(&env) {
            EnvironmentProxy::Custom(proxy) => Some(proxy),
            EnvironmentProxy::Direct => None,
            // A proxy that no longer exists never means a direct connection.
            EnvironmentProxy::Inherit | EnvironmentProxy::Profile { .. } => {
                return Err(OdxError::validation(
                    "validation.proxy.configuration_invalid",
                    "unresolved environment proxy",
                ));
            }
        };
        Ok(FlowRun {
            env,
            plugin,
            flow,
            secrets,
            proxy,
            session: s.session,
        })
    }

    async fn sign_in(
        &self,
        run: &FlowRun,
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
        cancel: Receiver<bool>,
    ) -> Result<CredentialFlowOutcome> {
        let limit = run
            .flow
            .timeout_secs
            .unwrap_or(DEFAULT_CREDENTIAL_FLOW_TIMEOUT_SECS);
        let (value, expires_in) = tokio::select! {
            biased;
            error = stopped(cancel, self.session_watch.subscribe(), run.session) => return Err(error),
            done = self.run_credential_steps(run, driver, custom_client) => done?,
            () = tokio::time::sleep(Duration::from_secs(limit.into())) => {
                return Err(OdxError::validation(
                    "upstream.credential_flow_timeout",
                    "credential sign-in timed out",
                ));
            }
        };
        let expires_in = expires_in.or(run.flow.expires_in.map(u64::from));
        self.commit_credential_flow(run, &value, expires_in).await
    }

    async fn run_credential_steps(
        &self,
        run: &FlowRun,
        driver: Option<&dyn BrowserFlowDriver>,
        custom_client: Option<reqwest::Client>,
    ) -> Result<(Zeroizing<String>, Option<u64>)> {
        let (env, plugin, flow) = (&run.env, &run.plugin, &run.flow);
        let mut values = Values {
            env,
            secrets: &run.secrets,
            captures: BTreeMap::new(),
            last_capture: None,
        };
        let mut expires_in = None;
        let client = match custom_client {
            Some(client) => client,
            None => fetch::http_client(run.proxy.as_ref(), Duration::from_secs(10), None)?,
        };

        for (index, step) in flow.steps.iter().enumerate() {
            let (value, step_expires_in, save_as) = match step {
                CredentialStep::Browser {
                    url: template,
                    match_url,
                    capture,
                    finish_url,
                    cancel_navigation,
                    save_as,
                    expires_in_param,
                } => {
                    let driver = driver.ok_or_else(|| {
                        OdxError::validation(
                            "system.credential_browser_unavailable",
                            "browser sign-in requires the Odx desktop window",
                        )
                    })?;
                    let url = values.render(template, Encoding::Url)?;
                    let parsed = url::Url::parse(&url)
                        .map_err(|_| invalid("browser step rendered an invalid URL"))?;
                    if !browser_capture_url_allowed(&parsed, &env.url, &plugin.hosts) {
                        return Err(invalid(format!(
                            "browser step: {} is not the environment or one of the plugin's hosts over https://",
                            shown_host(template, &parsed)
                        )));
                    }
                    let pattern = |template: &str| {
                        let rendered = values.render(template, Encoding::Pattern)?;
                        Ok::<_, OdxError>(rendered.as_str().to_owned())
                    };
                    let outcome = driver
                        .run_browser_step(BrowserStepRequest {
                            title: format!("{} · {}", flow.label, env.name),
                            match_url: pattern(match_url)?,
                            finish_url: finish_url.as_deref().map(pattern).transpose()?,
                            url,
                            capture: capture.clone(),
                            cancel_navigation: *cancel_navigation,
                            expires_in_param: expires_in_param.clone(),
                            env_url: env.url.clone(),
                            allowed_hosts: plugin.hosts.clone(),
                            browser_profile: flow.browser_profile,
                            profile_dir: match flow.browser_profile {
                                BrowserProfile::Ephemeral => None,
                                BrowserProfile::Persistent => {
                                    Some(self.credential_profile_dir(&plugin.id, &flow.id)?)
                                }
                            },
                            proxy: run.proxy.as_ref().map(browser_proxy).transpose()?,
                        })
                        .await?;
                    let value = check_captured_value(outcome.value.as_str().to_owned())?;
                    (value, outcome.expires_in, save_as)
                }
                CredentialStep::Http {
                    url: template,
                    method,
                    headers,
                    body,
                    capture,
                    save_as,
                    expires_in_pointer,
                } => {
                    let url = reqwest::Url::parse(&values.render(template, Encoding::Url)?)
                        .map_err(|_| invalid("http step url must be an absolute https:// URL"))?;
                    if url.scheme() != "https"
                        || !url.username().is_empty()
                        || url.password().is_some()
                    {
                        return Err(invalid(
                            "http step url must be https:// without embedded credentials",
                        ));
                    }
                    let host = shown_host(template, &url);
                    let port = url.port_or_known_default().unwrap_or(443);
                    if !fetch::host_allowed(
                        &plugin.hosts,
                        &url.host_str().unwrap_or_default().to_ascii_lowercase(),
                        port,
                    ) {
                        return Err(invalid(format!(
                            "{host}:{port} is not among the plugin's hosts"
                        )));
                    }
                    let method =
                        reqwest::Method::from_bytes(method.as_deref().unwrap_or("GET").as_bytes())
                            .map_err(|_| invalid("http step method is not valid"))?;
                    let mut sent_headers = HeaderMap::new();
                    for (name, template) in headers {
                        let header = HeaderName::from_bytes(name.as_bytes())
                            .map_err(|_| invalid(format!("header {name} is not valid")))?;
                        let value = values.render(template, Encoding::Raw)?;
                        // HeaderValue lets tabs through.
                        if value.chars().any(char::is_control) {
                            return Err(invalid(format!(
                                "header {name} value has control characters"
                            )));
                        }
                        let mut value = HeaderValue::from_str(&value)
                            .map_err(|_| invalid(format!("header {name} value is not valid")))?;
                        value.set_sensitive(true);
                        sent_headers.insert(header, value);
                    }
                    let encoding = Encoding::of_body(
                        sent_headers
                            .get(CONTENT_TYPE)
                            .and_then(|value| value.to_str().ok()),
                    );
                    let mut request = client.request(method, url).headers(sent_headers);
                    if let Some(template) = body {
                        let body = values.render(template, encoding)?;
                        request = request.body(bytes::Bytes::from_owner(
                            crate::security::WipeBody(Zeroizing::new(body.as_bytes().to_vec())),
                        ));
                    }
                    let (headers, body) = send(request, index + 1, &host).await?;
                    let value = match capture {
                        HttpCapture::Json { pointer } => capture_from_json(&body, pointer)?,
                        HttpCapture::Header { name } => capture_from_header(&headers, name)?,
                    };
                    let step_expires_in = expires_in_pointer
                        .as_deref()
                        .and_then(|pointer| extract_expires_in_from_json(&body, pointer));
                    (value, step_expires_in, save_as)
                }
            };
            expires_in = step_expires_in.or(expires_in);
            if let Some(name) = save_as {
                values.captures.insert(name.clone(), value.clone());
            }
            values.last_capture = Some(value);
        }

        let value = values.last_capture.ok_or_else(|| {
            OdxError::validation(
                "upstream.credential_capture_failed",
                "credential flow produced no value",
            )
        })?;
        Ok((value, expires_in))
    }

    /// Persist the captured credential without bumping `env.revision` (so pending approvals stay valid).
    /// Increments `env.credential_revision` and drops what the old credential had cached.
    async fn commit_credential_flow(
        &self,
        run: &FlowRun,
        value: &Zeroizing<String>,
        expires_in_secs: Option<u64>,
    ) -> Result<CredentialFlowOutcome> {
        let id = run.env.id.as_str();
        let outcome = {
            let mut s = self.inner.lock().await;
            if s.session != run.session {
                return Err(OdxError::Locked);
            }
            let v = s.vault_mut()?;
            // Every edit of its URL, database, login or provider moves the revision.
            let current = v.data().environment(id)?;
            let unchanged = current.revision == run.env.revision
                && current
                    .credential_provider
                    .as_ref()
                    .is_some_and(|provider| {
                        Self::validate_credential_provider_in(v, provider, Some(id))
                            .is_ok_and(|(_, flow)| flow == run.flow)
                    });
            if !unchanged {
                return Err(OdxError::validation(
                    "app.credential_environment_changed",
                    "the environment or its sign-in plugin changed during the sign-in; sign in again",
                ));
            }
            let now = v.now();
            let expires_at = expires_in_secs
                .and_then(|secs| now.checked_add_signed(chrono::Duration::seconds(secs as i64)));
            let mut view = None;
            v.update(|data| {
                let env = data.environment_mut(id)?;
                apply_credential_value(env, &run.flow.apply, value)?;
                env.credential_revision = env.credential_revision.wrapping_add(1);
                env.needs_sign_in = false;
                env.credential_expires_at = expires_at;
                view = Some(EnvironmentView::new(env, now));
                Ok(())
            })?;
            CredentialFlowOutcome {
                environment: view.ok_or(OdxError::EnvironmentNotFound)?,
                expires_at,
            }
        };
        self.odoo.invalidate_auth(id).await;
        self.clear_environment_health_checks(id);
        self.clear_environment_facts(id);
        let _ = self.send_desktop(crate::DesktopRequest::EnvironmentsChanged);
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::Secret;

    #[test]
    fn a_proxy_the_window_cannot_use_is_refused_not_skipped() {
        let proxy = |url: &str, username: &str| ProxySettings {
            url: url.into(),
            username: Secret::new(username).unwrap(),
            password: Secret::new("").unwrap(),
        };
        assert_eq!(
            browser_proxy(&proxy("http://proxy.example.test:3128", "")).unwrap(),
            "http://proxy.example.test:3128"
        );
        assert_eq!(
            browser_proxy(&proxy("socks5h://proxy.example.test:1080", "")).unwrap(),
            "socks5://proxy.example.test:1080"
        );
        for refused in [
            proxy("https://proxy.example.test:443", ""),
            proxy("http://proxy.example.test:3128", "alice"),
        ] {
            assert_eq!(
                browser_proxy(&refused).unwrap_err().code(),
                "system.credential_browser_proxy_unsupported"
            );
        }
    }

    #[test]
    fn a_host_built_from_a_secret_is_shown_as_the_manifest_writes_it() {
        let url = url::Url::parse("https://s3cret.login.example.test/token").unwrap();
        assert_eq!(
            shown_host("https://{{secret:TENANT}}.login.example.test/token", &url),
            "{{secret:TENANT}}.login.example.test"
        );
        assert_eq!(
            shown_host(
                "https://s3cret.login.example.test/token?k={{secret:K}}",
                &url
            ),
            "s3cret.login.example.test"
        );
    }
}
