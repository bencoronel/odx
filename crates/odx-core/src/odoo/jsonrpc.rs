use super::{json2, xmlrpc};
use crate::config::Settings;
use crate::proxy::{EnvironmentProxy, ProxySettings};
use crate::{
    config::{Environment, Protocol},
    error::{OdxError, Result},
    output::{ErrorCode, Outcome, ToolError},
};
use reqwest::{Client, redirect::Policy};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::{Mutex, OnceCell};
use zeroize::Zeroizing;

/// Ordinary response limit; `download` has a separate limit.
pub(crate) const MAX_RESPONSE: usize = 16 * 1024 * 1024;
/// Maximum decoded download size.
pub(crate) const MAX_DOWNLOAD_DECODED: usize = 32 * 1024 * 1024;
/// Maximum base64 text before decoding.
pub(crate) const MAX_DOWNLOAD_ENCODED: usize = 48 * 1024 * 1024;

#[derive(Serialize)]
struct RpcParams<'a, A> {
    service: &'a str,
    method: &'a str,
    args: A,
}
#[derive(Serialize)]
struct RpcRequest<'a, A> {
    jsonrpc: &'static str,
    method: &'static str,
    params: RpcParams<'a, A>,
    id: u32,
}

/// Cache uid by environment, config revision, credential revision and protocol. Share concurrent logins; leave failures uncached for the next attempt.
type AuthCache = HashMap<(String, u64, u64, Protocol), Arc<OnceCell<i64>>>;
type ProtocolCache = HashMap<(String, u64), Arc<OnceCell<Protocol>>>;

/// One pooled HTTP client per effective proxy; `None` is direct. A Digest proxy's client goes through its own relay.
type ClientPool = Vec<(Option<ProxySettings>, Client, Option<super::digest::Relay>)>;

#[derive(Clone)]
pub struct OdooClient {
    clients: Arc<std::sync::Mutex<ClientPool>>,
    auth: Arc<Mutex<AuthCache>>,
    detected: Arc<Mutex<ProtocolCache>>,
    /// Request timeout in seconds; the HTTP client caps it at 60 s.
    timeout_secs: Arc<std::sync::atomic::AtomicU64>,
}
impl OdooClient {
    pub fn new() -> Result<Self> {
        Ok(Self {
            clients: Arc::new(std::sync::Mutex::new(Vec::new())),
            auth: Arc::new(Mutex::new(HashMap::new())),
            detected: Arc::new(Mutex::new(HashMap::new())),
            timeout_secs: Arc::new(std::sync::atomic::AtomicU64::new(u64::from(
                Settings::default().upstream_timeout_secs,
            ))),
        })
    }
    /// Use the environment's resolved proxy, ignoring system HTTP_PROXY/HTTPS_PROXY/ALL_PROXY/NO_PROXY. Never default unresolved proxies to direct access.
    pub(super) fn http(&self, env: &Environment) -> Result<Client> {
        let proxy = match &env.proxy {
            EnvironmentProxy::Custom(p) => Some(p),
            EnvironmentProxy::Direct => None,
            EnvironmentProxy::Inherit | EnvironmentProxy::Profile { .. } => {
                return Err(OdxError::validation(
                    "validation.proxy.configuration_invalid",
                    "unresolved environment proxy",
                ));
            }
        };
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, client, _)) = clients.iter().find(|(p, _, _)| p.as_ref() == proxy) {
            return Ok(client.clone());
        }
        let config = match proxy {
            None => None,
            Some(p) => {
                // Keep credentials outside URLs to exclude them from errors.
                let mut config = reqwest::Proxy::all(p.url.as_str()).map_err(|_| {
                    OdxError::validation("validation.proxy.url_invalid", "invalid proxy URL")
                })?;
                if !p.username.is_empty() {
                    config = config.basic_auth(p.username.as_str(), p.password.as_str());
                }
                Some(config)
            }
        };
        let client = build_client(config)?;
        clients.push((proxy.cloned(), client.clone(), None));
        Ok(client)
    }
    /// Send through the environment's proxy. When the proxy rejects Basic and offers only Digest, its pooled client switches to the Digest relay and the request is retried once; a rejected request never reached Odoo.
    pub(super) async fn send(
        &self,
        env: &Environment,
        request: impl Fn(Client) -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response> {
        let attempt = async || {
            request(self.http(env)?)
                .send()
                .await
                .map_err(|e| network_error(&e, env))
                .and_then(|r| proxy_rejected(r, env))
        };
        let result = match attempt().await {
            Err(e) if auth_rejected(&e) && self.switch_to_digest(env).await => attempt().await,
            result => result,
        };
        match result {
            // The relay reports failures as SOCKS errors; name the proxy the user configured.
            Err(OdxError::Network { kind: "proxy", .. }) if self.relayed(env) => {
                Err(OdxError::Network {
                    kind: "proxy",
                    message: "proxy rejected the Digest login or the tunnel".into(),
                })
            }
            result => result,
        }
    }
    fn relayed(&self, env: &Environment) -> bool {
        let EnvironmentProxy::Custom(p) = &env.proxy else {
            return false;
        };
        relayed(&self.clients.lock().unwrap_or_else(|e| e.into_inner()), p)
    }
    async fn switch_to_digest(&self, env: &Environment) -> bool {
        let EnvironmentProxy::Custom(p) = &env.proxy else {
            return false;
        };
        // Another request switched after this one used the Basic client.
        if self.relayed(env) {
            return true;
        }
        let Some(authority) = url::Url::parse(&env.url)
            .ok()
            .and_then(|u| Some(format!("{}:{}", u.host_str()?, u.port_or_known_default()?)))
        else {
            return false;
        };
        if !super::digest::offered(p, &authority).await {
            return false;
        }
        let Ok(relay) = super::digest::Relay::start(p.clone()).await else {
            return false;
        };
        let Ok(config) = reqwest::Proxy::all(relay.url.as_str()) else {
            return false;
        };
        let Ok(client) = build_client(Some(
            config.basic_auth(super::digest::RELAY_USER, &relay.token),
        )) else {
            return false;
        };
        let mut clients = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        // A concurrent request may have switched first; keep its relay so in-flight retries still reach it.
        if !relayed(&clients, p) {
            clients.retain(|(q, _, _)| q.as_ref() != Some(p));
            clients.push((Some(p.clone()), client, Some(relay)));
        }
        true
    }
    /// Drop unused proxy clients; retain the direct client.
    pub(crate) fn retain_clients(&self, active: &[Option<ProxySettings>]) {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(p, _, _)| p.is_none() || active.contains(p));
    }
    pub(crate) fn clear_clients(&self) {
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
    pub(crate) fn set_timeout(&self, secs: u32) {
        self.timeout_secs
            .store(u64::from(secs), std::sync::atomic::Ordering::Release);
    }
    pub(crate) fn request_timeout(&self) -> Duration {
        Duration::from_secs(
            self.timeout_secs
                .load(std::sync::atomic::Ordering::Acquire)
                .min(u64::from(Settings::default().upstream_timeout_secs)),
        )
    }
    async fn rpc<A: Serialize>(
        &self,
        env: &Environment,
        service: &str,
        method: &str,
        args: A,
    ) -> Result<Value> {
        self.rpc_measured(env, service, method, args, MAX_RESPONSE)
            .await
            .map(|(value, _)| value)
    }
    /// JSON-RPC with a bounded response; return value and received bytes.
    async fn rpc_measured<A: Serialize>(
        &self,
        env: &Environment,
        service: &str,
        method: &str,
        args: A,
        max_response: usize,
    ) -> Result<(Value, usize)> {
        let request = RpcRequest {
            jsonrpc: "2.0",
            method: "call",
            params: RpcParams {
                service,
                method,
                args,
            },
            id: 1,
        };
        let body = bytes::Bytes::from_owner(crate::security::WipeBody(Zeroizing::new(
            serde_json::to_vec(&request)?,
        )));
        let headers = crate::headers::request_headers(&env.headers)?;
        let response = self
            .send(env, |http| {
                http.post(format!("{}/jsonrpc", env.url))
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body.clone())
                    .headers(headers.clone())
                    .timeout(self.request_timeout())
            })
            .await?;
        if !response.status().is_success() {
            return Err(http_status_error(response, env).await);
        }
        let bytes = read_limited(response, env, max_response).await?;
        let size = bytes.len();
        let mut value = parse_json(bytes)
            .await
            .ok_or_else(|| OdxError::Upstream("invalid JSON-RPC response".into()))?;
        if let Some(err) = value.get("error") {
            let message = err
                .pointer("/data/message")
                .and_then(Value::as_str)
                .or_else(|| err.get("message").and_then(Value::as_str))
                .unwrap_or("remote error");
            return Err(OdxError::Remote(scrub(
                &with_exception(err.pointer("/data/name").and_then(Value::as_str), message),
                env,
            )));
        }
        match value.get_mut("result").map(Value::take) {
            Some(result) => Ok((result, size)),
            // Odoo leaves `result` out when a method returns None.
            None if value.get("jsonrpc").is_some_and(|v| v == "2.0") => Ok((Value::Null, size)),
            None => Err(OdxError::Upstream("incomplete JSON-RPC response".into())),
        }
    }
    pub(crate) async fn favicon_page(
        &self,
        env: &Environment,
    ) -> Result<crate::favicon::FaviconPage> {
        let mut url =
            url::Url::parse(&format!("{}/", env.url.trim_end_matches('/'))).map_err(|_| {
                OdxError::validation("validation.environment.url_invalid", "invalid URL")
            })?;
        url.query_pairs_mut().append_pair("db", &env.database);
        let (url, _, bytes) = self.favicon_resource(env, url, "text/html").await?;
        Ok(crate::favicon::FaviconPage {
            url: url.to_string(),
            html: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }

    pub(crate) async fn favicon_image(
        &self,
        env: &Environment,
        url: &str,
    ) -> Result<crate::favicon::FaviconImage> {
        let url = url::Url::parse(url).map_err(|_| {
            OdxError::validation("validation.environment.url_invalid", "invalid URL")
        })?;
        let (_, content_type, data) = self.favicon_resource(env, url, "image/*").await?;
        if !content_type.starts_with("image/") {
            return Err(OdxError::Upstream("favicon is not an image".into()));
        }
        Ok(crate::favicon::FaviconImage { content_type, data })
    }

    async fn favicon_resource(
        &self,
        env: &Environment,
        mut url: url::Url,
        accept: &str,
    ) -> Result<(url::Url, String, Vec<u8>)> {
        const MAX_RESOURCE: usize = 256 * 1024;
        // Enforce the environment origin (scheme, host and port), including redirects.
        let origin = url::Url::parse(&env.url)
            .map_err(|_| OdxError::validation("validation.environment.url_invalid", "invalid URL"))?
            .origin();
        let allowed = |u: &url::Url| {
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none()
                && u.origin() == origin
        };
        if !allowed(&url) {
            return Err(OdxError::validation(
                "validation.environment.favicon_url_not_allowed",
                "favicon URL not allowed",
            ));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        for _ in 0..=3 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let headers = crate::headers::request_headers(&env.headers)?;
            let response = self
                .send(env, |http| {
                    http.get(url.clone())
                        .header(reqwest::header::ACCEPT, accept)
                        .headers(headers.clone())
                        .timeout(remaining)
                })
                .await?;
            if response.status().is_redirection() {
                let target = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| url.join(v).ok())
                    .filter(allowed)
                    .ok_or_else(|| OdxError::Upstream("invalid favicon redirect".into()))?;
                url = target;
                continue;
            }
            if !response.status().is_success() {
                return Err(OdxError::HttpStatus {
                    status: response.status().as_u16(),
                    detail: None,
                });
            }
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let mut bytes =
                read_limited(response, env, MAX_RESOURCE)
                    .await
                    .map_err(|e| match e {
                        OdxError::ResponseTooLarge { .. } => {
                            OdxError::Upstream("favicon resource too large".into())
                        }
                        e => e,
                    })?;
            return Ok((url, content_type, std::mem::take(&mut *bytes)));
        }
        Err(OdxError::Upstream("could not fetch favicon page".into()))
    }
    pub async fn authenticate(&self, env: &Environment) -> Result<i64> {
        self.authenticate_measured(env).await.map(|(uid, _)| uid)
    }
    /// Environment uid and login response bytes, if this call logged in.
    pub async fn authenticate_measured(&self, env: &Environment) -> Result<(i64, Option<usize>)> {
        self.authenticate_inner(env, false).await
    }
    async fn authenticate_inner(
        &self,
        env: &Environment,
        probe: bool,
    ) -> Result<(i64, Option<usize>)> {
        let cell = {
            let mut cache = self.auth.lock().await;
            let key = (
                env.id.clone(),
                env.revision,
                env.credential_revision,
                env.protocol,
            );
            if !cache.contains_key(&key) {
                cache.retain(|(id, revision, cred_rev, _), _| {
                    id != &env.id
                        || (*revision == env.revision && *cred_rev == env.credential_revision)
                });
            }
            cache.entry(key).or_default().clone()
        };
        let mut bytes = None;
        let uid = *cell
            .get_or_try_init(|| async {
                // JSON-2 sends the key on every call and resolves uid through res.users/context_get, per Odoo 19 documentation.
                let (uid, size) = match env.protocol {
                    Protocol::Auto => return Err(unresolved_protocol()),
                    Protocol::LegacyJsonrpc => {
                        self.rpc_measured(
                            env,
                            "common",
                            "login",
                            (&env.database, &env.login, env.secret.as_str()),
                            MAX_RESPONSE,
                        )
                        .await?
                    }
                    Protocol::Xmlrpc => {
                        xmlrpc::call(
                            self,
                            env,
                            "common",
                            "login",
                            &[
                                xmlrpc::Param::Str(&env.database),
                                xmlrpc::Param::Str(&env.login),
                                xmlrpc::Param::Str(env.secret.as_str()),
                            ],
                            MAX_RESPONSE,
                        )
                        .await?
                    }
                    Protocol::Json2 if probe => json2::probe_user_id(self, env).await?,
                    Protocol::Json2 => json2::user_id(self, env).await?,
                };
                bytes = Some(size);
                uid.as_i64()
                    .filter(|v| *v > 0)
                    .ok_or(OdxError::AuthenticationRejected)
            })
            .await?;
        Ok((uid, bytes))
    }
    /// Unauthenticated common.version verifies the URL serves Odoo.
    pub async fn version(&self, env: &Environment) -> Result<Option<String>> {
        let value = match env.protocol {
            Protocol::Auto => return Err(unresolved_protocol()),
            Protocol::LegacyJsonrpc => self.rpc(env, "common", "version", json!([])).await?,
            Protocol::Xmlrpc => {
                xmlrpc::call(self, env, "common", "version", &[], MAX_RESPONSE)
                    .await?
                    .0
            }
            Protocol::Json2 => return json2::version(self, env).await,
        };
        Ok(value
            .get("server_version")
            .and_then(Value::as_str)
            .map(|v| v.chars().take(64).collect()))
    }
    /// `db.list` over JSON-RPC, falling back to XML-RPC where `/jsonrpc` is missing.
    pub async fn list_databases(&self, env: &Environment) -> Result<Vec<String>> {
        let value = match self.rpc(env, "db", "list", json!([])).await {
            Err(OdxError::HttpStatus {
                status: 404 | 405, ..
            }) => {
                xmlrpc::call(self, env, "db", "list", &[], MAX_RESPONSE)
                    .await?
                    .0
            }
            other => other?,
        };
        let names = value
            .as_array()
            .ok_or_else(|| OdxError::Upstream("invalid database list".into()))?;
        Ok(names
            .iter()
            .filter_map(Value::as_str)
            .take(500)
            .map(str::to_owned)
            .collect())
    }
    /// Discover using version/authentication probes only. Only 404/405, or a redirect from the credential-less `/web/version` probe (Odoo ≤18), allow another endpoint; JSON-2 401 requires successful RPC authentication with the same credential before accepting legacy RPC.
    /// The protocol already detected for this environment revision, without asking Odoo.
    pub(crate) async fn detected_protocol(&self, env: &Environment) -> Option<Protocol> {
        let cache = self.detected.lock().await;
        cache
            .get(&(env.id.clone(), env.revision))
            .and_then(|cell| cell.get().copied())
    }
    pub(crate) async fn detect_protocol<F, Fut>(
        &self,
        env: &Environment,
        check: F,
    ) -> Result<Protocol>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let cell = {
            let mut cache = self.detected.lock().await;
            cache.retain(|(id, revision), _| id != &env.id || *revision == env.revision);
            cache
                .entry((env.id.clone(), env.revision))
                .or_default()
                .clone()
        };
        let detected = cell
            .get_or_try_init(|| async {
                let mut candidate = env.clone();
                candidate.protocol = Protocol::Json2;
                let mut key_rejected = false;
                check().await?;
                match json2::probe_version(self, &candidate).await {
                    Ok(Some(version)) => {
                        let major = version
                            .split('.')
                            .next()
                            .and_then(|v| v.parse::<u32>().ok());
                        if major.is_some_and(|v| v >= 19) {
                            check().await?;
                            match self.authenticate_inner(&candidate, true).await {
                                Ok(_) => return Ok(Protocol::Json2),
                                Err(OdxError::HttpStatus {
                                    status: 404 | 405, ..
                                }) => {}
                                Err(OdxError::AuthenticationRejected) => key_rejected = true,
                                Err(error) => return Err(error),
                            }
                        }
                    }
                    // Redirects are not followed; some Odoo 16 servers redirect this unknown route.
                    Err(OdxError::HttpStatus {
                        status: 300..=399 | 404 | 405,
                        ..
                    }) => {}
                    Ok(None) => {
                        return Err(OdxError::Upstream(
                            "incomplete Odoo version response".into(),
                        ));
                    }
                    Err(error) => return Err(error),
                }
                for protocol in [Protocol::LegacyJsonrpc, Protocol::Xmlrpc] {
                    candidate.protocol = protocol;
                    check().await?;
                    match self.version(&candidate).await {
                        Ok(Some(_)) => {
                            check().await?;
                            self.authenticate_inner(&candidate, true).await?;
                            return Ok(protocol);
                        }
                        Err(OdxError::HttpStatus {
                            status: 404 | 405, ..
                        }) => {}
                        Ok(None) => {
                            return Err(OdxError::Upstream(
                                "incomplete Odoo version response".into(),
                            ));
                        }
                        Err(error) => return Err(error),
                    }
                }
                if key_rejected {
                    Err(OdxError::AuthenticationRejected)
                } else {
                    Err(OdxError::Upstream(
                        "no compatible Odoo API found; check the URL or select a protocol manually"
                            .into(),
                    ))
                }
            })
            .await?;
        Ok(*detected)
    }

    pub async fn invalidate_auth(&self, id: &str) {
        self.auth
            .lock()
            .await
            .retain(|(env_id, _, _, _), _| env_id != id);
    }

    pub async fn invalidate_environment(&self, id: &str) {
        self.invalidate_auth(id).await;
        self.detected
            .lock()
            .await
            .retain(|(env_id, _), _| env_id != id);
    }
    /// Forget every credential-derived cache and pooled client (lock, create, unlock).
    pub(crate) async fn reset_all(&self) {
        self.clear_auth().await;
        self.clear_clients();
    }
    pub async fn clear_auth(&self) {
        self.auth.lock().await.clear();
        self.detected.lock().await.clear();
    }
    /// Bound response bytes across all three protocols; overflow returns ResponseTooLarge without partial data.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn execute_kw_limited(
        &self,
        env: &Environment,
        uid: i64,
        model: &str,
        method: &str,
        args: Value,
        kwargs: Value,
        max_response: usize,
    ) -> Result<(Value, usize)> {
        match env.protocol {
            Protocol::Auto => return Err(unresolved_protocol()),
            Protocol::LegacyJsonrpc => {}
            Protocol::Xmlrpc => {
                return xmlrpc::call(
                    self,
                    env,
                    "object",
                    "execute_kw",
                    &[
                        xmlrpc::Param::Str(&env.database),
                        xmlrpc::Param::Int(uid),
                        xmlrpc::Param::Str(env.secret.as_str()),
                        xmlrpc::Param::Str(model),
                        xmlrpc::Param::Str(method),
                        xmlrpc::Param::Json(&args),
                        xmlrpc::Param::Json(&kwargs),
                    ],
                    max_response,
                )
                .await;
            }
            Protocol::Json2 => {
                return json2::execute(self, env, model, method, args, kwargs, max_response).await;
            }
        }
        self.rpc_measured(
            env,
            "object",
            "execute_kw",
            (
                &env.database,
                uid,
                env.secret.as_str(),
                model,
                method,
                args,
                kwargs,
            ),
            max_response,
        )
        .await
    }
}
fn unresolved_protocol() -> OdxError {
    OdxError::Upstream("automatic protocol selection has not been checked".into())
}
/// Classify sent writes: redacted Odoo errors are known failures; preserve pre-send errors. Other network, HTTP or unreadable responses are uncertain because Odoo may have applied the write.
pub(crate) fn sent_error(error: OdxError) -> OdxError {
    match error {
        // XML-RPC: Odoo commits before marshalling the result, so these faults come after the write ran.
        OdxError::Remote(m)
            if m.contains("cannot marshal") || m.contains("exceeds XML-RPC limits") =>
        {
            OdxError::Uncertain(Some(m))
        }
        OdxError::Remote(_)
        | OdxError::Invalid(_)
        | OdxError::Validation { .. }
        | OdxError::Json(_) => error,
        // JSON-2 rejects invalid keys with HTTP 401 before execution.
        OdxError::AuthenticationRejected | OdxError::SignInRequired => error,
        // Proxy connection failure or HTTP 407 means the request never reached Odoo; so do
        // failures that happen before a connection exists.
        OdxError::Network {
            kind: "proxy" | "dns" | "refused" | "unreachable" | "tls",
            ..
        } => error,
        OdxError::HttpStatus { status, detail } => OdxError::Uncertain(Some(
            detail.unwrap_or_else(|| format!("Odoo returned HTTP {status}")),
        )),
        OdxError::Network { kind, message } => {
            OdxError::Uncertain(Some(format!("network failure ({kind}): {message}")))
        }
        OdxError::Upstream(message) => OdxError::Uncertain(Some(message)),
        OdxError::ResponseTooLarge { limit_mib } => {
            OdxError::Uncertain(Some(format!("Odoo response exceeds {limit_mib} MiB")))
        }
        _ => OdxError::Uncertain(None),
    }
}
/// Read a small bounded excerpt of a non-2xx HTTP response (plus `Server` header) for diagnostics.
pub(super) async fn http_status_error(
    mut response: reqwest::Response,
    env: &Environment,
) -> OdxError {
    const MAX_EXCERPT_BYTES: usize = 4096;
    let status = response.status().as_u16();
    let server = response
        .headers()
        .get(reqwest::header::SERVER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut bytes = Vec::new();
    while bytes.len() < MAX_EXCERPT_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let take = (MAX_EXCERPT_BYTES - bytes.len()).min(chunk.len());
                bytes.extend_from_slice(&chunk[..take]);
            }
            _ => break,
        }
    }
    http_status_from_bytes(status, server.as_deref(), &bytes, env)
}

pub(super) fn http_status_from_bytes(
    status: u16,
    server: Option<&str>,
    bytes: &[u8],
    env: &Environment,
) -> OdxError {
    let server = server
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect::<String>());
    let excerpt = extract_http_excerpt(bytes);
    let detail = match (server, excerpt) {
        (Some(s), Some(e)) => Some(scrub(&format!("HTTP {status} ({s}): {e}"), env)),
        (Some(s), None) => Some(scrub(&format!("HTTP {status} ({s})"), env)),
        (None, Some(e)) => Some(scrub(&format!("HTTP {status}: {e}"), env)),
        (None, None) => None,
    };
    OdxError::HttpStatus { status, detail }
}

/// Strip HTML tags/scripts/styles and collapse whitespace into a compact diagnostic snippet.
fn extract_http_excerpt(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let raw = String::from_utf8_lossy(bytes);
    let mut text = String::with_capacity(raw.len().min(320));
    let mut in_tag = false;
    let mut tag_buf = String::new();
    let mut skip_block = false;
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
            continue;
        }
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let tag = tag_buf.trim().to_ascii_lowercase();
                if tag.starts_with("style") || tag.starts_with("script") {
                    skip_block = true;
                } else if tag.starts_with("/style") || tag.starts_with("/script") {
                    skip_block = false;
                } else if !prev_space && !text.is_empty() {
                    text.push(' ');
                    prev_space = true;
                }
            } else if tag_buf.len() < 16 {
                tag_buf.push(ch);
            }
            continue;
        }
        if skip_block {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !text.is_empty() {
                text.push(' ');
                prev_space = true;
            }
        } else {
            text.push(ch);
            prev_space = false;
            if text.len() >= 280 {
                break;
            }
        }
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Bound response bytes using both Content-Length and received data.
pub(super) async fn read_limited(
    mut response: reqwest::Response,
    env: &Environment,
    max: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    let too_big = || OdxError::ResponseTooLarge {
        limit_mib: max.div_ceil(1024 * 1024),
    };
    if response
        .content_length()
        .is_some_and(|len| len > max as u64)
    {
        return Err(too_big());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|e| network_error(&e, env))? {
        if bytes.len() + chunk.len() > max {
            return Err(too_big());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}
/// Bodies over this decode on the blocking pool so tokio workers keep serving.
const DECODE_INLINE_MAX: usize = 1024 * 1024;
/// Run `decode` inline for small bodies, on the blocking pool for large ones; `None` if that task fails.
pub(super) async fn decode_off_thread<T: Send + 'static>(
    bytes: Zeroizing<Vec<u8>>,
    decode: impl FnOnce(&[u8]) -> T + Send + 'static,
) -> Option<T> {
    if bytes.len() <= DECODE_INLINE_MAX {
        return Some(decode(&bytes));
    }
    tokio::task::spawn_blocking(move || decode(&bytes))
        .await
        .ok()
}
pub(super) async fn parse_json(bytes: Zeroizing<Vec<u8>>) -> Option<Value> {
    decode_off_thread(bytes, |b| serde_json::from_slice(b).ok())
        .await
        .flatten()
}
fn relayed(clients: &ClientPool, proxy: &ProxySettings) -> bool {
    clients
        .iter()
        .any(|(p, _, relay)| p.as_ref() == Some(proxy) && relay.is_some())
}
fn build_client(proxy: Option<reqwest::Proxy>) -> Result<Client> {
    let builder = Client::builder()
        .user_agent(concat!("Odx/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(u64::from(
            Settings::default().upstream_timeout_secs,
        )));
    match proxy {
        None => builder.no_proxy(),
        Some(config) => builder.proxy(config),
    }
    .build()
    .map_err(|_| OdxError::Upstream("could not create HTTP client".into()))
}
/// HTTP 407 from forwarding or from the CONNECT tunnel.
fn auth_rejected(error: &OdxError) -> bool {
    matches!(error, OdxError::Network { kind: "proxy", message }
        if message.contains("HTTP 407") || message.contains("proxy authorization required"))
}
/// HTTP 407 while forwarding http:// is a proxy authentication failure, not an Odoo status.
fn proxy_rejected(response: reqwest::Response, env: &Environment) -> Result<reqwest::Response> {
    if env.proxied() && response.status() == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(OdxError::Network {
            kind: "proxy",
            message: "proxy authentication required (HTTP 407)".into(),
        });
    }
    Ok(response)
}
/// Network kind: proxy, timeout, dns, tls, refused, unreachable, reset or network. With a proxy, connection failures are proxy errors except Odoo TLS failures inside the tunnel.
fn network_error(e: &reqwest::Error, env: &Environment) -> OdxError {
    // Include the cause chain, such as DNS or certificate errors.
    let mut detail = e.to_string();
    // Classify by the causes alone: the first line has the URL, and a host such as x.duckdns.org
    // would pass for a DNS failure.
    let mut lower = String::new();
    let mut source = std::error::Error::source(e);
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        detail.push_str(": ");
        detail.push_str(&cause_text);
        lower.push_str(&cause_text.to_lowercase());
        lower.push(' ');
        source = cause.source();
    }
    // Only a failed connection never reached Odoo; later failures may follow a write it applied.
    let connect = e.is_connect();
    let in_proxy = lower.contains("tunnel error") || lower.contains("socks error");
    // "peer closed connection without sending TLS close_notify" arrives after the request was sent.
    let tls = connect
        && (lower.contains("certificate") || lower.contains("tls") || lower.contains("handshake"));
    let kind = if env.proxied() && connect && (in_proxy || !tls) {
        "proxy"
    } else if e.is_timeout() || lower.contains("timed out") {
        "timeout"
    } else if connect
        && (lower.contains("dns")
            || lower.contains("failed to lookup")
            || lower.contains("name or service"))
    {
        "dns"
    } else if tls {
        "tls"
    } else if connect && lower.contains("refused") {
        "refused"
    } else if connect && (lower.contains("unreachable") || lower.contains("no route")) {
        "unreachable"
    } else if lower.contains("reset") || lower.contains("closed") || lower.contains("broken pipe") {
        "reset"
    } else {
        "network"
    };
    OdxError::Network {
        kind,
        message: scrub(&detail, env),
    }
}
pub(super) fn scrub(s: &str, env: &Environment) -> String {
    crate::security::redact_text(s, env)
        .chars()
        .take(2000)
        .collect()
}

/// `exception: message`, the form `output::exception_of` splits back into details for clients.
pub(super) fn with_exception(name: Option<&str>, message: &str) -> String {
    match name.filter(|name| crate::output::is_exception_name(name)) {
        Some(name) if !message.starts_with(name) => format!("{name}: {message}"),
        _ => message.to_owned(),
    }
}

/// Decode Odoo base64 with encoded and decoded size limits.
pub(crate) fn decode_binary(encoded: &str) -> Result<Vec<u8>, ToolError> {
    if encoded.len() > MAX_DOWNLOAD_ENCODED {
        return Err(ToolError::new(
            ErrorCode::OutputTooLarge,
            format!(
                "encoded binary uses {} bytes, exceeding {MAX_DOWNLOAD_ENCODED}",
                encoded.len()
            ),
            Outcome::Failed,
        ));
    }
    libsodium_rs::ensure_init().map_err(|_| {
        ToolError::new(
            ErrorCode::ServiceUnavailable,
            "libsodium unavailable",
            Outcome::Failed,
        )
    })?;
    let decoded =
        libsodium_rs::utils::base642bin(encoded, libsodium_rs::utils::BASE64_VARIANT_ORIGINAL)
            .map_err(|_| {
                ToolError::new(
                    ErrorCode::UpstreamError,
                    "Odoo returned invalid base64",
                    Outcome::Failed,
                )
            })?;
    if decoded.len() > MAX_DOWNLOAD_DECODED {
        return Err(ToolError::new(
            ErrorCode::OutputTooLarge,
            format!(
                "binary uses {} bytes, exceeding {MAX_DOWNLOAD_DECODED}",
                decoded.len()
            ),
            Outcome::Failed,
        ));
    }
    Ok(decoded)
}

#[cfg(test)]
mod sent_error_tests {
    use super::*;
    #[test]
    fn only_errors_after_sending_are_uncertain() {
        let network = |kind| OdxError::Network {
            kind,
            message: String::new(),
        };
        for kind in ["proxy", "dns", "refused", "unreachable", "tls"] {
            assert!(
                matches!(sent_error(network(kind)), OdxError::Network { .. }),
                "{kind}"
            );
        }
        for kind in ["timeout", "reset", "network"] {
            assert!(
                matches!(sent_error(network(kind)), OdxError::Uncertain(Some(_))),
                "{kind}"
            );
        }
        assert!(matches!(
            sent_error(OdxError::Remote(
                "TypeError: cannot marshal None unless allow_none is enabled".into()
            )),
            OdxError::Uncertain(Some(ref m)) if m.contains("cannot marshal None")
        ));
        assert!(matches!(
            sent_error(OdxError::HttpStatus {
                status: 502,
                detail: None,
            }),
            OdxError::Uncertain(Some(ref m)) if m == "Odoo returned HTTP 502"
        ));
        assert!(matches!(
            sent_error(OdxError::HttpStatus {
                status: 502,
                detail: Some("HTTP 502 (nginx): 502 Bad Gateway".into()),
            }),
            OdxError::Uncertain(Some(ref m)) if m == "HTTP 502 (nginx): 502 Bad Gateway"
        ));
        assert_eq!(
            extract_http_excerpt(b"<html><head><title>502 Bad Gateway</title><style>body{color:red}</style></head><body><h1>502 Bad Gateway</h1><hr><center>nginx/1.24.0</center></body></html>").as_deref(),
            Some("502 Bad Gateway 502 Bad Gateway nginx/1.24.0")
        );
        assert!(matches!(
            sent_error(OdxError::Remote("ValidationError".into())),
            OdxError::Remote(_)
        ));
    }
}

#[cfg(test)]
mod network_error_tests {
    use super::*;
    #[tokio::test]
    async fn a_dropped_reply_is_uncertain_whatever_the_url_says() {
        let env = Environment::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        // The words network_error looks for, as a host such as x.duckdns.org has them.
        let url = format!(
            "http://{}/dns-refused-unreachable-certificate",
            listener.local_addr().unwrap()
        );
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            // Odoo got the request, then the connection drops without an answer.
            tokio::io::AsyncReadExt::read(&mut stream, &mut request)
                .await
                .unwrap()
        });
        let http = build_client(None).unwrap();
        let dropped = http.post(&url).send().await.unwrap_err();
        assert!(server.await.unwrap() > 0);
        assert!(matches!(
            sent_error(network_error(&dropped, &env)),
            OdxError::Uncertain(_)
        ));
        // Nothing listens there any more: the write was never sent.
        let refused = http.post(&url).send().await.unwrap_err();
        assert!(matches!(
            sent_error(network_error(&refused, &env)),
            OdxError::Network {
                kind: "refused",
                ..
            }
        ));
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;
    #[test]
    fn errors_redact_header_credentials_and_odoo_secret() {
        let env = Environment {
            secret: crate::security::Secret::new("fixture-odoo-secret").unwrap(),
            headers: vec![
                crate::headers::HeaderEntry {
                    name: "Authorization".into(),
                    value: "Bearer fixture-header-secret".into(),
                    enabled: true,
                },
                crate::headers::HeaderEntry {
                    name: "X-Debug".into(),
                    value: "fixture-debug".into(),
                    enabled: true,
                },
                crate::headers::HeaderEntry {
                    name: "Cache-Control".into(),
                    value: "1".into(),
                    enabled: true,
                },
            ],
            ..Default::default()
        };
        let message = scrub(
            "rejected Bearer fixture-header-secret, fixture-debug and fixture-odoo-secret",
            &env,
        );
        assert_eq!(message, "rejected [redacted], [redacted] and [redacted]");
        // Visible header values remain visible in errors.
        assert_eq!(
            scrub("Record 12 does not exist", &env),
            "Record 12 does not exist"
        );
    }

    #[test]
    fn download_limits_apply_before_and_after_decoding() {
        assert_eq!(
            decode_binary(&"A".repeat(MAX_DOWNLOAD_ENCODED + 4))
                .unwrap_err()
                .code,
            "output_too_large"
        );
        // 33 MiB decoded fits 48 MiB encoded but exceeds the 32 MiB decoded limit.
        let big = vec![0u8; MAX_DOWNLOAD_DECODED + 1];
        let encoded =
            libsodium_rs::utils::bin2base64(&big, libsodium_rs::utils::BASE64_VARIANT_ORIGINAL);
        assert!(encoded.len() <= MAX_DOWNLOAD_ENCODED);
        assert_eq!(
            decode_binary(&encoded).unwrap_err().code,
            "output_too_large"
        );
        assert_eq!(
            decode_binary("no*base64").unwrap_err().code,
            "upstream_error"
        );
        assert_eq!(decode_binary("aGk=").unwrap(), b"hi");
    }
}
