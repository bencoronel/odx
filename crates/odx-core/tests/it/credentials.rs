//! Integration tests for plugin credential flows, renewal, isolation from plugin pages and audit.
use crate::support;
use odx_core::{
    ActivityFilter, BrowserFlowDriver, BrowserStepOutcome, BrowserStepRequest, Capability,
    ClientScope, CredentialProvider, EnvironmentDraft, PluginDraft, Protocol, WriteMode,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls::{
    ServerConfig,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
};
use zeroize::Zeroizing;

/// Local HTTPS provider stub bound to `127.0.0.1:0` with a self-signed cert for `login.example.test`.
struct FakeServer {
    port: u16,
    client: reqwest::Client,
    requests: Arc<Mutex<Vec<String>>>,
}

impl FakeServer {
    async fn start(handler: impl Fn(&str, &str, &str) -> String + Send + Sync + 'static) -> Self {
        let cert = rcgen::generate_simple_self_signed(vec!["login.example.test".into()]).unwrap();
        let cert_der = cert.cert.der().as_ref().to_vec();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));
        let config = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key)
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let port = addr.port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_bg = requests.clone();
        let handler = Arc::new(handler);

        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let reqs = reqs_bg.clone();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = vec![0u8; 16 * 1024];
                    let n = tls.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                    reqs.lock().unwrap().push(raw.clone());
                    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                    let first = head.lines().next().unwrap_or("");
                    let path = first.split_whitespace().nth(1).unwrap_or("/");
                    let resp = handler(path, head, body);
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });

        let root = reqwest::Certificate::from_der(&cert_der).unwrap();
        let client = reqwest::Client::builder()
            .add_root_certificate(root)
            .resolve("login.example.test", addr)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        Self {
            port,
            client,
            requests,
        }
    }
}

struct StubBrowserDriver {
    value: String,
    expires_in: Option<u64>,
    seen_urls: Arc<Mutex<Vec<String>>>,
}

impl BrowserFlowDriver for StubBrowserDriver {
    fn run_browser_step(
        &self,
        request: BrowserStepRequest,
    ) -> Pin<Box<dyn Future<Output = odx_core::error::Result<BrowserStepOutcome>> + Send + '_>>
    {
        self.seen_urls
            .lock()
            .unwrap()
            .push(request.url.as_str().to_owned());
        let value = Zeroizing::new(self.value.clone());
        let expires_in = self.expires_in;
        Box::pin(async move { Ok(BrowserStepOutcome { value, expires_in }) })
    }
}

/// A sign-in window nobody completes until `finish`; `closed` is set when the core drops its step.
#[derive(Default)]
struct OpenWindowDriver {
    opened: tokio::sync::Notify,
    finish: tokio::sync::Notify,
    closed: std::sync::atomic::AtomicBool,
}

impl OpenWindowDriver {
    fn closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }
}

struct Window<'a>(&'a OpenWindowDriver);
impl Drop for Window<'_> {
    fn drop(&mut self) {
        self.0
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl BrowserFlowDriver for OpenWindowDriver {
    fn run_browser_step(
        &self,
        _request: BrowserStepRequest,
    ) -> Pin<Box<dyn Future<Output = odx_core::error::Result<BrowserStepOutcome>> + Send + '_>>
    {
        Box::pin(async move {
            let _window = Window(self);
            self.opened.notify_one();
            self.finish.notified().await;
            Ok(BrowserStepOutcome {
                value: Zeroizing::new("late-credential".into()),
                expires_in: None,
            })
        })
    }
}

fn not_cancelled() -> tokio::sync::watch::Receiver<bool> {
    tokio::sync::watch::channel(false).1
}

/// A turned-on plugin with one flow, `sign-in`, made of `steps`.
async fn flow_plugin(
    core: &odx_core::Core,
    hosts: serde_json::Value,
    steps: serde_json::Value,
    extra: serde_json::Value,
) -> odx_core::Plugin {
    let mut flow = json!({
        "id": "sign-in",
        "label": "Sign-in",
        "steps": steps,
        "apply": { "target": "secret" }
    });
    let mut draft = json!({
        "name": "Sign-in",
        "permissions": ["credentials"],
        "hosts": hosts,
    });
    for (key, value) in extra.as_object().unwrap() {
        let target = if matches!(key.as_str(), "apply" | "timeout_secs") {
            &mut flow
        } else {
            &mut draft
        };
        target[key] = value.clone();
    }
    draft["credential_flows"] = json!([flow]);
    let plugin = core
        .save_plugin(serde_json::from_value(draft).unwrap())
        .await
        .unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap()
}

fn browser_step(url: &str) -> serde_json::Value {
    json!({
        "kind": "browser",
        "url": url,
        "match_url": "{env.url}/cb*",
        "capture": { "from": "query", "name": "t" }
    })
}

/// A draft without a credential of its own, linked to the plugin's `sign-in` flow.
fn linked(name: &str, url: &str, plugin: &odx_core::Plugin) -> EnvironmentDraft {
    let mut draft = support::draft_with_secret(name, url, "");
    draft.credential_provider = Some(CredentialProvider {
        plugin_id: plugin.id.clone(),
        flow_id: "sign-in".into(),
    });
    draft
}

async fn sign_in_with(core: &odx_core::Core, env_id: &str, value: &str) {
    let driver = StubBrowserDriver {
        value: value.into(),
        expires_in: None,
        seen_urls: Default::default(),
    };
    core.run_credential_flow(env_id, Some(&driver), not_cancelled())
        .await
        .unwrap();
}

#[tokio::test]
async fn http_credential_flow_against_fake_https_server_applies_secret_and_header() {
    let sim = support::simulator().await;
    let server = FakeServer::start(|path, head, body| {
        if path == "/token" {
            // Verify plugin secret was injected in Authorization header.
            assert!(
                head.to_ascii_lowercase()
                    .contains("authorization: basic c2vjcmv0x2nsawvuda=="),
                "missing secret header: {head}"
            );
            assert!(body.contains("grant_type=client_credentials"), "{body}");
            let payload = r#"{"session_token":"fixture-secret","expires_in":1800}"#;
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            )
        } else if path == "/session" {
            "HTTP/1.1 200 OK\r\nX-Session-Token: sess-hdr-987654\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into()
        } else if path == "/redirect" {
            "HTTP/1.1 302 Found\r\nLocation: https://login.example.test/token\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
        } else {
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
        }
    })
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let host_port = format!("login.example.test:{}", server.port);
    let draft: PluginDraft = serde_json::from_value(json!({
        "name": "Example Provider",
        "html": "<p>Provider plugin</p>",
        "permissions": ["credentials"],
        "hosts": [host_port],
        "credential_flows": [
            {
                "id": "client-creds",
                "label": "Client Credentials",
                "steps": [{
                    "kind": "http",
                    "url": format!("https://login.example.test:{}/token", server.port),
                    "method": "POST",
                    "headers": {
                        "Authorization": "Basic {{secret:CLIENT_BASIC}}",
                        "Content-Type": "application/x-www-form-urlencoded"
                    },
                    "body": "grant_type=client_credentials&db={env.database}",
                    "capture": { "from": "json", "pointer": "/session_token" },
                    "expires_in_pointer": "/expires_in"
                }],
                "apply": { "target": "secret" },
                "timeout_secs": 30
            },
            {
                "id": "header-session",
                "label": "Header Session",
                "steps": [{
                    "kind": "http",
                    "url": format!("https://login.example.test:{}/session", server.port),
                    "method": "POST",
                    "capture": { "from": "header", "name": "X-Session-Token" }
                }],
                "apply": { "target": "header", "name": "Cookie", "template": "sid={{value}}" },
                "expires_in": 600,
                "timeout_secs": 30
            },
            {
                "id": "redirect-flow",
                "label": "Redirect Flow",
                "steps": [{
                    "kind": "http",
                    "url": format!("https://login.example.test:{}/redirect", server.port),
                    "capture": { "from": "json", "pointer": "/session_token" }
                }],
                "apply": { "target": "secret" },
                "timeout_secs": 30
            }
        ]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_secrets(
        &plugin.id,
        BTreeMap::from([("CLIENT_BASIC".into(), Some("c2VjcmV0X2NsaWVudA==".into()))]),
    )
    .await
    .unwrap();

    // Create environment linked to `client-creds` WITHOUT a password/secret.
    let env = core
        .save_environment(EnvironmentDraft {
            name: "Provider Env".into(),
            url: sim.url.clone(),
            database: "base-a".into(),
            login: "fixture-user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: String::new(),
            credential_provider: Some(CredentialProvider {
                plugin_id: plugin.id.clone(),
                flow_id: "client-creds".into(),
            }),
        })
        .await
        .unwrap();
    assert!(!env.has_secret);
    assert!(env.needs_sign_in);

    // Run the HTTP flow: applies `fixture-secret` to env.secret.
    let outcome = core
        .run_credential_flow_with_client(&env.id, None, server.client.clone())
        .await
        .unwrap();
    assert!(outcome.environment.has_secret);
    assert!(!outcome.environment.needs_sign_in);
    assert!(outcome.expires_at.is_some());

    // Now the environment authenticates cleanly against the Odoo simulator!
    let report = core.check_environment(&env.id).await.unwrap();
    assert_eq!(report.status, "ok", "{report:?}");

    // Switch to `header-session` flow and run it: applies Cookie header.
    core.update_environment(
        &env.id,
        EnvironmentDraft {
            name: "Provider Env".into(),
            url: sim.url.clone(),
            database: "base-a".into(),
            login: "fixture-user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: "fixture-secret".into(),
            credential_provider: Some(CredentialProvider {
                plugin_id: plugin.id.clone(),
                flow_id: "header-session".into(),
            }),
        },
    )
    .await
    .unwrap();
    let hdr_outcome = core
        .run_credential_flow_with_client(&env.id, None, server.client.clone())
        .await
        .unwrap();
    assert!(hdr_outcome.expires_at.is_some());
    // Header settings expose only the masked value.
    let hdrs = core.header_settings(Some(&env.id)).await.unwrap();
    let cookie_hdr = hdrs
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("Cookie"))
        .expect("Cookie header applied");
    assert_eq!(cookie_hdr.value, odx_core::headers::MASK);
    assert!(cookie_hdr.enabled);

    // Redirects on HTTP steps are NOT followed (302 fails).
    core.update_environment(
        &env.id,
        EnvironmentDraft {
            name: "Provider Env".into(),
            url: sim.url.clone(),
            database: "base-a".into(),
            login: "fixture-user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: String::new(),
            credential_provider: Some(CredentialProvider {
                plugin_id: plugin.id.clone(),
                flow_id: "redirect-flow".into(),
            }),
        },
    )
    .await
    .unwrap();
    let err = core
        .run_credential_flow_with_client(&env.id, None, server.client.clone())
        .await
        .unwrap_err();
    // The failure names the provider and the step, not Odoo.
    assert_eq!(err.code(), "upstream.credential_http_status", "{err:?}");
    assert_eq!(
        err.ui_params(),
        json!({ "status": 302, "step": 1, "host": "login.example.test" })
    );

    // Verify Activity recorded the flows without leaking any secret or captured value.
    let page = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let cred_events: Vec<_> = page
        .events
        .iter()
        .filter(|e| e.operation.starts_with("credentials:"))
        .collect();
    assert_eq!(cred_events.len(), 3, "{cred_events:?}");
    for event in &cred_events {
        let details = core
            .activity_details(event.request_id.clone().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert!(details.duration_ms.is_some());
        let dumped = serde_json::to_string(&details).unwrap();
        assert!(!dumped.contains("fixture-secret"), "{dumped}");
        assert!(!dumped.contains("sess-hdr-987654"), "{dumped}");
        assert!(!dumped.contains("c2VjcmV0X2NsaWVudA=="), "{dumped}");
    }
    assert!(server.requests.lock().unwrap().len() >= 3);
}

fn url_pairs(form: &str) -> Vec<(String, String)> {
    reqwest::Url::parse(&format!("https://x.test/?{form}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

#[tokio::test]
async fn browser_to_http_chained_flow_never_exposes_captured_value_to_plugin_or_views() {
    let sim = support::simulator().await;
    const BROWSER_CODE: &str = "one-time+browser&code=xyz";
    const FINAL_TOKEN: &str = "super-secret-bearer-999";

    let server = FakeServer::start(|path, _head, body| {
        assert_eq!(path, "/exchange");
        let form: Vec<_> = url_pairs(body);
        assert_eq!(form, [("code".to_owned(), BROWSER_CODE.to_owned())], "{body}");
        let payload = format!(r#"{{"token":"{FINAL_TOKEN}","expires_in":900}}"#);
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        )
    })
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let host_port = format!("login.example.test:{}", server.port);
    let plugin = core
        .save_plugin(
            serde_json::from_value(json!({
                "name": "Chained Auth",
                "html": "<script>/* plugin page has zero access to captured credentials */</script>",
                "permissions": ["credentials", "storage"],
                "hosts": [host_port, "login.example.test"],
                "credential_flows": [{
                    "id": "code-flow",
                    "label": "Browser + Exchange",
                    "steps": [
                        {
                            "kind": "browser",
                            "url": "https://login.example.test/authorize?db={env.database}&login={env.login}",
                            "match_url": "{env.url}/auth/cb*",
                            "capture": { "from": "query", "name": "code" },
                            "save_as": "auth_code"
                        },
                        {
                            "kind": "http",
                            "url": format!("https://login.example.test:{}/exchange", server.port),
                            "method": "POST",
                            "headers": { "Content-Type": "application/x-www-form-urlencoded" },
                            "body": "code={{capture:auth_code}}",
                            "capture": { "from": "json", "pointer": "/token" },
                            "expires_in_pointer": "/expires_in"
                        }
                    ],
                    "apply": { "target": "secret" }
                }]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    let env = core
        .save_environment(EnvironmentDraft {
            name: "Chained Env".into(),
            url: sim.url.clone(),
            database: "base-a".into(),
            login: "alice@example.test".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: String::new(),
            credential_provider: Some(CredentialProvider {
                plugin_id: plugin.id.clone(),
                flow_id: "code-flow".into(),
            }),
        })
        .await
        .unwrap();

    let seen_urls = Arc::new(Mutex::new(Vec::new()));
    let driver = StubBrowserDriver {
        value: BROWSER_CODE.into(),
        expires_in: None,
        seen_urls: seen_urls.clone(),
    };
    let outcome = core
        .run_credential_flow_with_client(&env.id, Some(&driver), server.client.clone())
        .await
        .unwrap();

    // Verify the browser URL rendered env placeholders cleanly.
    assert_eq!(
        seen_urls.lock().unwrap()[0],
        "https://login.example.test/authorize?db=base-a&login=alice%40example.test"
    );

    // Prove NONE of the surfaces reachable by a plugin page, UI or Activity ever contain either secret.
    let outcome_json = serde_json::to_string(&outcome).unwrap();
    let envs_json = serde_json::to_string(&core.environments().await.unwrap()).unwrap();
    let plugins_json = serde_json::to_string(&core.plugins().await.unwrap()).unwrap();
    let storage_json =
        serde_json::to_string(&core.plugin_storage(&plugin.id).await.unwrap()).unwrap();
    let secret_names_json =
        serde_json::to_string(&core.plugin_secret_names(&plugin.id).await.unwrap()).unwrap();
    let headers_json =
        serde_json::to_string(&core.header_settings(Some(&env.id)).await.unwrap()).unwrap();
    let activity = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let activity_json = serde_json::to_string(&activity).unwrap();

    for (label, blob) in [
        ("outcome", &outcome_json),
        ("environments", &envs_json),
        ("plugins", &plugins_json),
        ("plugin_storage", &storage_json),
        ("plugin_secret_names", &secret_names_json),
        ("headers", &headers_json),
        ("activity", &activity_json),
    ] {
        assert!(
            !blob.contains(FINAL_TOKEN),
            "{label} leaked final token: {blob}"
        );
        assert!(
            !blob.contains(BROWSER_CODE),
            "{label} leaked browser code: {blob}"
        );
    }
    for event in &activity.events {
        if let Some(req_id) = &event.request_id
            && let Some(details) = core.activity_details(req_id.clone()).await.unwrap()
        {
            let text = serde_json::to_string(&details).unwrap();
            assert!(
                !text.contains(FINAL_TOKEN),
                "audit details leaked final token"
            );
            assert!(
                !text.contains(BROWSER_CODE),
                "audit details leaked browser code"
            );
        }
    }
}

#[tokio::test]
async fn auth_rejection_marks_needs_sign_in_and_renewal_preserves_pending_approvals() {
    let sim = support::simulator().await;
    let token_to_issue = Arc::new(Mutex::new("wrong-expired-secret".to_owned()));
    let token_bg = token_to_issue.clone();
    let server = FakeServer::start(move |_path, _head, _body| {
        let tok = token_bg.lock().unwrap().clone();
        let payload = format!(r#"{{"session_token":"{tok}"}}"#);
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        )
    })
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = core
        .save_plugin(
            serde_json::from_value(json!({
                "name": "Renew Provider",
                "html": "<p>Renew</p>",
                "permissions": ["credentials"],
                "hosts": [format!("login.example.test:{}", server.port)],
                "credential_flows": [{
                    "id": "renew",
                    "label": "Renew Token",
                    "steps": [{
                        "kind": "http",
                        "url": format!("https://login.example.test:{}/token", server.port),
                        "capture": { "from": "json", "pointer": "/session_token" }
                    }],
                    "apply": { "target": "secret" }
                }]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    let env = core
        .save_environment(EnvironmentDraft {
            name: "Linked".into(),
            url: sim.url.clone(),
            database: "base-a".into(),
            login: "fixture-user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: String::new(),
            credential_provider: Some(CredentialProvider {
                plugin_id: plugin.id.clone(),
                flow_id: "renew".into(),
            }),
        })
        .await
        .unwrap();
    core.set_write_mode(&env.id, WriteMode::Approval, None)
        .await
        .unwrap();

    // First sign-in yields a credential that Odoo rejects ("wrong-expired-secret").
    core.run_credential_flow_with_client(&env.id, None, server.client.clone())
        .await
        .unwrap();
    assert!(!core.environments().await.unwrap()[0].needs_sign_in);

    // Register a pending write approval BEFORE renewal.
    let issued = core
        .create_client(
            "agent",
            ClientScope::All,
            vec![Capability::OdooRead, Capability::OdooWriteRequest],
        )
        .await
        .unwrap();
    let client = core.authenticate_client(&issued.token).await.unwrap();
    let write_core = core.clone();
    let write_client = client.clone();
    let write_task = tokio::spawn(async move {
        write_core
            .run_tool(
                &write_client,
                "write",
                json!({"env": "Linked", "model": "res.partner", "ids": [1], "values": {"name": "After Renewal"}}),
            )
            .await
    });
    let approval_id = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let Some(p) = core.approvals().await.unwrap().into_iter().next() {
                return p.id;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // Now an MCP read hits Odoo with the rejected credential -> marks `needs_sign_in` and returns the required message.
    let err = core
        .run_tool(
            &client,
            "search_count",
            json!({"env": "Linked", "model": "res.partner"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "upstream_auth");
    assert!(
        err.message.contains("the user must sign in again in Odx"),
        "unexpected MCP error message: {}",
        err.message
    );
    assert!(core.environments().await.unwrap()[0].needs_sign_in);

    // `envs` tool surfaces `needs_sign_in: true`.
    let listed = core.run_tool(&client, "envs", json!({})).await.unwrap();
    assert_eq!(listed.data[0]["needs_sign_in"], json!(true));

    // Pending approval is STILL pending (neither auth rejection nor renewal revokes it).
    assert_eq!(core.approvals().await.unwrap().len(), 1);

    // Renew with the valid Odoo secret (`fixture-secret`).
    *token_to_issue.lock().unwrap() = "fixture-secret".into();
    let renewed = core
        .run_credential_flow_with_client(&env.id, None, server.client.clone())
        .await
        .unwrap();
    assert!(!renewed.environment.needs_sign_in);

    // Pending approval survived credential renewal! Approve it and verify it succeeds with the new credential.
    let pending = core.approvals().await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, approval_id);

    core.decide(&approval_id, true).await.unwrap();
    let write_res = write_task.await.unwrap().unwrap();
    assert_eq!(write_res.data, json!(true));

    // Subsequent reads also succeed (uid cache invalidated and re-authenticated with new secret).
    let count = core
        .run_tool(
            &client,
            "search_count",
            json!({"env": "Linked", "model": "res.partner"}),
        )
        .await
        .unwrap();
    assert!(count.data.as_i64().is_some());
}

#[tokio::test]
async fn changing_credential_flows_disables_plugin_and_resets_code_updates() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let make_draft = |html: &str, flow_url: &str| -> PluginDraft {
        serde_json::from_value(json!({
            "name": "Auth Plugin",
            "html": html,
            "permissions": ["credentials"],
            "hosts": ["login.example.test"],
            "credential_flows": [{
                "id": "login",
                "label": "Sign in",
                "steps": [{
                    "kind": "browser",
                    "url": flow_url,
                    "match_url": "https://{env.host}/cb*",
                    "capture": { "from": "query", "name": "token" }
                }],
                "apply": { "target": "secret" }
            }]
        }))
        .unwrap()
    };

    let plugin = core
        .save_plugin(make_draft("<p>v1</p>", "https://login.example.test/v1"))
        .await
        .unwrap();
    assert!(!plugin.enabled);
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();

    // Changing only HTML with `code_updates` enabled keeps it enabled.
    let mut html_only = make_draft("<p>v2</p>", "https://login.example.test/v1");
    html_only.id = Some(plugin.id.clone());
    let updated = core.save_plugin(html_only).await.unwrap();
    assert!(updated.enabled);
    assert!(updated.code_updates);

    // Changing the declared credential flow turns it off and clears `code_updates`!
    let mut flow_changed = make_draft("<p>v2</p>", "https://login.example.test/v2");
    flow_changed.id = Some(plugin.id.clone());
    let disabled = core.save_plugin(flow_changed).await.unwrap();
    assert!(!disabled.enabled);
    assert!(!disabled.code_updates);
}

#[tokio::test]
async fn declarative_only_plugin_saves_without_html_and_page_transitions_turn_it_off() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let flow = |placements: serde_json::Value, html: Option<&str>| {
        let mut value = json!({
            "name": "Sign-in Only",
            "permissions": ["credentials"],
            "hosts": ["login.example.test"],
            "placements": placements,
            "credential_flows": [{
                "id": "sign-in",
                "label": "Sign-in",
                "steps": [{
                    "kind": "browser",
                    "url": "https://login.example.test/login",
                    "match_url": "https://{env.host}/cb*",
                    "capture": { "from": "query", "name": "t" }
                }],
                "apply": { "target": "secret" }
            }]
        });
        if let Some(html) = html {
            value["html"] = json!(html);
        }
        serde_json::from_value(value).unwrap()
    };

    // Declarative-only: no html and no placements, and it round-trips through the vault unchanged.
    let plugin = core.save_plugin(flow(json!([]), None)).await.unwrap();
    assert!(plugin.placements.is_empty());
    assert_eq!(plugin.html, "");
    let stored = core
        .plugins()
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.id == plugin.id)
        .unwrap();
    assert!(stored.placements.is_empty());
    assert_eq!(stored.html, "");
    assert_eq!(stored.credential_flows.len(), 1);

    // With a page, the plugin still works and html is required.
    let mut with_page = flow(json!(["page"]), Some("<p>page</p>"));
    with_page.id = Some(plugin.id.clone());
    let paged = core.save_plugin(with_page).await.unwrap();
    assert_eq!(paged.placements, [odx_core::PluginPlacement::Page]);
    let mut missing_html = flow(json!(["page"]), Some(""));
    missing_html.id = Some(plugin.id.clone());
    assert!(core.save_plugin(missing_html).await.is_err());

    // Switching between page and declarative-only changes its reach: off and no code updates.
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();
    let mut back_to_declarative = flow(json!([]), None);
    back_to_declarative.id = Some(plugin.id.clone());
    let disabled = core.save_plugin(back_to_declarative).await.unwrap();
    assert!(disabled.placements.is_empty());
    assert_eq!(disabled.html, "");
    assert!(!disabled.enabled);
    assert!(!disabled.code_updates);

    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();
    let mut back_to_page = flow(json!(["page"]), Some("<p>again</p>"));
    back_to_page.id = Some(plugin.id.clone());
    let paged_again = core.save_plugin(back_to_page).await.unwrap();
    assert_eq!(paged_again.placements, [odx_core::PluginPlacement::Page]);
    assert!(!paged_again.enabled);
    assert!(!paged_again.code_updates);

    // MCP plugin_save accepts a declarative-only plugin without html or placements.
    let client = crate::flow::client(&core).await;
    let saved = core
        .run_tool(
            &client,
            "plugin_save",
            json!({
                "name": "MCP Sign-in",
                "permissions": ["credentials"],
                "hosts": ["login.example.test"],
                "credential_flows": [{
                    "id": "sign-in",
                    "label": "Sign-in",
                    "steps": [{
                        "kind": "browser",
                        "url": "https://login.example.test/login",
                        "match_url": "https://{env.host}/cb*",
                        "capture": { "from": "query", "name": "t" }
                    }],
                    "apply": { "target": "secret" }
                }]
            }),
        )
        .await
        .unwrap();
    let id = saved.data["id"].as_str().unwrap().to_owned();
    let listed = core
        .run_tool(&client, "plugins", json!({"id": id}))
        .await
        .unwrap();
    assert_eq!(listed.data["placements"], json!([]));
    assert_eq!(listed.data["html"], "");
    let list = core.run_tool(&client, "plugins", json!({})).await.unwrap();
    let entry = list
        .data
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id.as_str())
        .unwrap();
    assert_eq!(entry["html_bytes"], 0);
    assert_eq!(entry["placements"], json!([]));

    // A plugin with a page still requires html through MCP too.
    let err = core
        .run_tool(
            &client,
            "plugin_save",
            json!({"name": "Page only", "placements": ["page"]}),
        )
        .await
        .unwrap_err();
    assert!(err.message.contains("html"), "{}", err.message);
}

#[tokio::test]
async fn vault_lock_cancels_in_flight_browser_flow() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = core
        .save_plugin(
            serde_json::from_value(json!({
                "name": "Lock Test Provider",
                "html": "<p>x</p>",
                "permissions": ["credentials"],
                "hosts": ["login.example.test"],
                "credential_flows": [{
                    "id": "sign-in",
                    "label": "Sign-in",
                    "steps": [{
                        "kind": "browser",
                        "url": "https://login.example.test/login",
                        "match_url": "https://{env.host}/cb*",
                        "capture": { "from": "query", "name": "t" }
                    }],
                    "apply": { "target": "secret" }
                }]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    let env = core
        .save_environment(EnvironmentDraft {
            name: "LockEnv".into(),
            url: "https://odoo.example.test".into(),
            database: "db".into(),
            login: "user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: String::new(),
            credential_provider: Some(CredentialProvider {
                plugin_id: plugin.id.clone(),
                flow_id: "sign-in".into(),
            }),
        })
        .await
        .unwrap();

    let driver = Arc::new(OpenWindowDriver::default());
    let (core_bg, window, env_id) = (core.clone(), driver.clone(), env.id.clone());
    let task = tokio::spawn(async move {
        core_bg
            .run_credential_flow(&env_id, Some(&*window), not_cancelled())
            .await
    });

    driver.opened.notified().await;
    core.lock().await;

    let res = tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(res, Err(odx_core::error::OdxError::Locked)),
        "expected Locked on vault lock during flow, got {res:?}"
    );
    assert!(driver.closed());
}

#[tokio::test]
async fn persistent_browser_profile_reach_and_lifecycle_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let make_draft = |profile: &str| -> PluginDraft {
        serde_json::from_value(json!({
            "name": "Persistent Provider",
            "html": "<p>Provider</p>",
            "permissions": ["credentials"],
            "hosts": ["login.example.test"],
            "credential_flows": [{
                "id": "sign-in",
                "label": "Sign-in",
                "browser_profile": profile,
                "steps": [{
                    "kind": "browser",
                    "url": "https://login.example.test/login",
                    "match_url": "https://{env.host}/cb*",
                    "capture": { "from": "query", "name": "token" }
                }],
                "apply": { "target": "secret" }
            }]
        }))
        .unwrap()
    };

    let plugin = core.save_plugin(make_draft("ephemeral")).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();

    // Switching browser_profile from ephemeral -> persistent counts as a reach change!
    let mut persistent = make_draft("persistent");
    persistent.id = Some(plugin.id.clone());
    let updated = core.save_plugin(persistent).await.unwrap();
    assert!(!updated.enabled);
    assert!(!updated.code_updates);
    assert_eq!(
        updated.credential_flows[0].browser_profile,
        odx_core::BrowserProfile::Persistent
    );
    core.set_plugin_enabled(&updated.id, true).await.unwrap();

    // Verify persistent profile directory is isolated per plugin + flow and rejects traversal.
    assert!(core.credential_profile_dir("../evil", "sign-in").is_err());
    assert!(
        core.credential_profile_dir(&updated.id, "../sign-in")
            .is_err()
    );
    let dir = core.credential_profile_dir(&updated.id, "sign-in").unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cookies"), "session").unwrap();
    assert!(dir.exists());

    // Clearing one flow's profile deletes that directory.
    assert!(
        core.clear_credential_profile(&updated.id, Some("sign-in"))
            .unwrap()
    );
    assert!(!dir.exists());
    assert!(
        !core
            .clear_credential_profile(&updated.id, Some("sign-in"))
            .unwrap()
    );

    // WebKit keeps the cleared session by directory until Odx quits: the next profile gets another one.
    let next = core.credential_profile_dir(&updated.id, "sign-in").unwrap();
    assert_ne!(next, dir);
    assert_eq!(
        core.credential_profile_dir(&updated.id, "sign-in").unwrap(),
        next
    );

    // Deleting the plugin cleans up its profile directory.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("cookies"), "session").unwrap();
    core.delete_plugin(&updated.id).await.unwrap();
    assert!(!dir.exists());

    // Vault reset wipes all persistent profile directories.
    let plugin2 = core.save_plugin(make_draft("persistent")).await.unwrap();
    let dir2 = core.credential_profile_dir(&plugin2.id, "sign-in").unwrap();
    std::fs::create_dir_all(&dir2).unwrap();
    std::fs::write(dir2.join("cookies"), "session").unwrap();
    core.lock().await;
    core.reset().await.unwrap();
    assert!(!dir2.exists());
}

#[tokio::test]
async fn batch_sign_in_chains_flows_skips_failures_cancels_and_writes_one_activity_record() {
    let sim = support::simulator().await;
    let server = FakeServer::start(|path, _head, _body| {
        if path == "/token?db=base-a" {
            let payload = r#"{"session_token":"fixture-secret","expires_in":900}"#;
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            )
        } else if path == "/token?db=base-fail" {
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .into()
        } else if path == "/token?db=base-c" {
            let payload = r#"{"session_token":"secret-env-c-999","expires_in":600}"#;
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            )
        } else {
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
        }
    })
    .await;

    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let host_port = format!("login.example.test:{}", server.port);
    let plugin = core
        .save_plugin(
            serde_json::from_value(json!({
                "name": "Batch Provider",
                "html": "<p>Batch</p>",
                "permissions": ["credentials"],
                "hosts": [host_port, "login.example.test"],
                "credential_flows": [
                    {
                        "id": "http-flow",
                        "label": "HTTP Flow",
                        "steps": [{
                            "kind": "http",
                            "url": format!("https://login.example.test:{}/token?db={{env.database}}", server.port),
                            "capture": { "from": "json", "pointer": "/session_token" },
                            "expires_in_pointer": "/expires_in"
                        }],
                        "apply": { "target": "secret" }
                    },
                    {
                        "id": "browser-flow",
                        "label": "Browser Flow",
                        "steps": [{
                            "kind": "browser",
                            "url": "https://login.example.test/login?db={env.database}",
                            "match_url": "{env.url}/cb*",
                            "capture": { "from": "query", "name": "token" }
                        }],
                        "apply": { "target": "secret" }
                    }
                ]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    let make_env = |name: &str, db: &str, flow: Option<&str>| EnvironmentDraft {
        name: name.into(),
        url: sim.url.clone(),
        database: db.into(),
        login: "fixture-user".into(),
        protocol: Protocol::LegacyJsonrpc,
        context: json!({}),
        secret: if flow.is_some() {
            String::new()
        } else {
            "fixture-secret".into()
        },
        credential_provider: flow.map(|f| CredentialProvider {
            plugin_id: plugin.id.clone(),
            flow_id: f.into(),
        }),
    };

    let env_ok1 = core
        .save_environment(make_env("Env One", "base-a", Some("http-flow")))
        .await
        .unwrap();
    let env_fail = core
        .save_environment(make_env("Env Fail", "base-fail", Some("http-flow")))
        .await
        .unwrap();
    let env_plain = core
        .save_environment(make_env("Env Plain", "base-plain", None))
        .await
        .unwrap();
    let env_ok2 = core
        .save_environment(make_env("Env Three", "base-c", Some("http-flow")))
        .await
        .unwrap();

    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let progress_log = Arc::new(Mutex::new(Vec::new()));
    let progress_cb = progress_log.clone();
    let report = core
        .run_credential_batch_with_client(
            &[
                env_ok1.id.clone(),
                env_fail.id.clone(),
                env_plain.id.clone(),
                env_ok2.id.clone(),
            ],
            None,
            server.client.clone(),
            cancel_rx,
            move |p| {
                progress_cb
                    .lock()
                    .unwrap()
                    .push((p.index, p.total, p.environment_id));
            },
        )
        .await
        .unwrap();

    assert_eq!(report.succeeded, 2);
    assert_eq!(report.failed, 1);
    assert_eq!(report.skipped, 1);
    assert!(!report.cancelled);
    assert_eq!(report.items.len(), 4);
    assert_eq!(
        report.items[0].status,
        odx_core::BatchSignInStatus::Succeeded
    );
    assert_eq!(report.items[1].status, odx_core::BatchSignInStatus::Failed);
    assert_eq!(
        report.items[1].error_code.as_deref(),
        Some("upstream.credential_http_status")
    );
    assert_eq!(report.items[2].status, odx_core::BatchSignInStatus::Skipped);
    assert_eq!(
        report.items[3].status,
        odx_core::BatchSignInStatus::Succeeded
    );
    assert_eq!(progress_log.lock().unwrap().len(), 4);

    // Exactly ONE Activity record was written for the whole batch, with per-env outcome and zero secrets.
    let page = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let batch_events: Vec<_> = page
        .events
        .iter()
        .filter(|e| e.operation.starts_with("credentials:"))
        .collect();
    assert_eq!(
        batch_events.len(),
        1,
        "expected 1 batch activity event: {batch_events:?}"
    );
    assert_eq!(batch_events[0].operation, "credentials:batch");
    assert_eq!(batch_events[0].outcome, "failed");
    let details = core
        .activity_details(batch_events[0].request_id.clone().unwrap())
        .await
        .unwrap()
        .unwrap();
    let dumped = serde_json::to_string(&details).unwrap();
    assert!(dumped.contains("Env One"), "{dumped}");
    assert!(dumped.contains("Env Fail"), "{dumped}");
    assert!(dumped.contains("Env Three"), "{dumped}");
    assert!(
        !dumped.contains("fixture-secret"),
        "secret leaked: {dumped}"
    );
    assert!(
        !dumped.contains("secret-env-c-999"),
        "secret leaked: {dumped}"
    );

    // Mid-batch cancellation stops the active browser step and marks remaining envs Cancelled.
    let env_b1 = core
        .save_environment(make_env("Browser One", "base-b1", Some("browser-flow")))
        .await
        .unwrap();
    let env_b2 = core
        .save_environment(make_env("Browser Two", "base-b2", Some("browser-flow")))
        .await
        .unwrap();
    let driver = Arc::new(OpenWindowDriver::default());
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let core_bg = core.clone();
    let window = driver.clone();
    let ids = vec![env_b1.id.clone(), env_b2.id.clone()];
    let task = tokio::spawn(async move {
        core_bg
            .run_credential_batch(&ids, Some(&*window), cancel_rx, |_| {})
            .await
    });
    driver.opened.notified().await;
    let _ = cancel_tx.send(true);
    let cancel_report = tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(cancel_report.cancelled);
    assert_eq!(cancel_report.succeeded, 0);
    assert_eq!(cancel_report.items.len(), 2);
    assert_eq!(
        cancel_report.items[0].status,
        odx_core::BatchSignInStatus::Cancelled
    );
    assert_eq!(
        cancel_report.items[1].status,
        odx_core::BatchSignInStatus::Cancelled
    );
}

#[tokio::test]
async fn a_browser_step_never_opens_a_host_that_is_not_the_environment_or_declared() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    // The host comes from a secret, so saving the plugin cannot check it.
    let plugin = flow_plugin(
        &core,
        json!(["login.example.test"]),
        json!([browser_step("https://{{secret:TENANT}}.example.test/login")]),
        json!({}),
    )
    .await;
    let env = core
        .save_environment(linked("Hosts", "https://odoo.example.test", &plugin))
        .await
        .unwrap();
    let driver = StubBrowserDriver {
        value: "token".into(),
        expires_in: None,
        seen_urls: Default::default(),
    };
    for (tenant, allowed) in [("evil-tenant", false), ("login", true)] {
        core.set_plugin_secrets(
            &plugin.id,
            BTreeMap::from([("TENANT".into(), Some(tenant.into()))]),
        )
        .await
        .unwrap();
        let result = core
            .run_credential_flow(&env.id, Some(&driver), not_cancelled())
            .await;
        assert_eq!(result.is_ok(), allowed, "{tenant}: {result:?}");
        if let Err(error) = result {
            assert_eq!(error.code(), "validation.extension.invalid");
            assert!(!error.to_string().contains(tenant), "{error}");
        }
    }
    assert_eq!(
        *driver.seen_urls.lock().unwrap(),
        ["https://login.example.test/login"]
    );
}

#[tokio::test]
async fn cancelling_or_running_out_of_time_closes_the_sign_in_window() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = flow_plugin(
        &core,
        json!([]),
        json!([browser_step("{env.url}/login")]),
        json!({ "timeout_secs": 5 }),
    )
    .await;
    let env = core
        .save_environment(linked("Window", "https://odoo.example.test", &plugin))
        .await
        .unwrap();
    for (cancels, code) in [
        (true, "app.credential_flow_cancelled"),
        (false, "upstream.credential_flow_timeout"),
    ] {
        let driver = Arc::new(OpenWindowDriver::default());
        let (cancel, cancelled) = tokio::sync::watch::channel(false);
        let (core_bg, window, id) = (core.clone(), driver.clone(), env.id.clone());
        let task = tokio::spawn(async move {
            core_bg
                .run_credential_flow(&id, Some(&*window), cancelled)
                .await
        });
        driver.opened.notified().await;
        assert!(!driver.closed());
        if cancels {
            cancel.send(true).unwrap();
        } else {
            tokio::time::pause();
            tokio::time::advance(std::time::Duration::from_secs(6)).await;
            tokio::time::resume();
        }
        assert_eq!(task.await.unwrap().unwrap_err().code(), code);
        assert!(driver.closed(), "{code}");
    }
}

#[tokio::test]
async fn an_http_only_flow_stops_at_once_when_cancelled_or_locked() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = flow_plugin(
        &core,
        json!(["login.example.test"]),
        json!([{
            "kind": "http",
            "url": "https://login.example.test/token",
            "capture": { "from": "json", "pointer": "/t" }
        }]),
        json!({}),
    )
    .await;
    let env = core
        .save_environment(linked("Http", "https://odoo.example.test", &plugin))
        .await
        .unwrap();
    // A proxy that takes the connection and never answers holds the request.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = core
        .save_proxy(
            None,
            odx_core::proxy::ProxyInput {
                name: "Silent".into(),
                url: format!("http://{}", listener.local_addr().unwrap()),
                username: String::new(),
                password: String::new(),
            },
        )
        .await
        .unwrap();
    core.set_environment_proxy(
        &env.id,
        odx_core::proxy::EnvironmentProxyInput::Profile { id: proxy },
    )
    .await
    .unwrap();
    for (locks, code) in [
        (false, "app.credential_flow_cancelled"),
        (true, "app.locked"),
    ] {
        let (cancel, cancelled) = tokio::sync::watch::channel(false);
        let (core_bg, id) = (core.clone(), env.id.clone());
        let task =
            tokio::spawn(async move { core_bg.run_credential_flow(&id, None, cancelled).await });
        let _held = listener.accept().await.unwrap();
        if locks {
            core.lock().await;
        } else {
            cancel.send(true).unwrap();
        }
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .expect("stops without waiting for the server");
        assert_eq!(result.unwrap().unwrap_err().code(), code);
    }
}

#[tokio::test]
async fn a_proxy_the_window_cannot_use_stops_the_sign_in_before_it_opens() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = flow_plugin(
        &core,
        json!([]),
        json!([browser_step("{env.url}/login")]),
        json!({}),
    )
    .await;
    let env = core
        .save_environment(linked("Proxied", "https://odoo.example.test", &plugin))
        .await
        .unwrap();
    let proxy = core
        .save_proxy(
            None,
            odx_core::proxy::ProxyInput {
                name: "Office".into(),
                url: "http://proxy.example.test:3128".into(),
                username: "alice".into(),
                password: "proxy-password".into(),
            },
        )
        .await
        .unwrap();
    core.set_environment_proxy(
        &env.id,
        odx_core::proxy::EnvironmentProxyInput::Profile { id: proxy },
    )
    .await
    .unwrap();
    let driver = StubBrowserDriver {
        value: "token".into(),
        expires_in: None,
        seen_urls: Default::default(),
    };
    let error = core
        .run_credential_flow(&env.id, Some(&driver), not_cancelled())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "system.credential_browser_proxy_unsupported");
    assert!(driver.seen_urls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_credential_is_not_stored_when_its_environment_or_plugin_changed_meanwhile() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = flow_plugin(
        &core,
        json!([]),
        json!([browser_step("{env.url}/login")]),
        json!({}),
    )
    .await;
    let env = core
        .save_environment(linked("Moving", "https://odoo.example.test", &plugin))
        .await
        .unwrap();
    for change in ["target", "disabled", "unlinked"] {
        let driver = Arc::new(OpenWindowDriver::default());
        let (core_bg, window, id) = (core.clone(), driver.clone(), env.id.clone());
        let task = tokio::spawn(async move {
            core_bg
                .run_credential_flow(&id, Some(&*window), not_cancelled())
                .await
        });
        driver.opened.notified().await;
        match change {
            "target" => {
                core.update_environment(
                    &env.id,
                    linked("Moving", "https://other.example.test", &plugin),
                )
                .await
                .unwrap();
            }
            "disabled" => {
                core.set_plugin_enabled(&plugin.id, false).await.unwrap();
            }
            _ => {
                let mut manual = linked("Moving", "https://other.example.test", &plugin);
                manual.credential_provider = None;
                manual.secret = "manual-secret".into();
                core.update_environment(&env.id, manual).await.unwrap();
            }
        }
        driver.finish.notify_one();
        let error = task.await.unwrap().unwrap_err();
        assert_eq!(
            error.code(),
            "app.credential_environment_changed",
            "{change}"
        );
        let stored = &core.environments().await.unwrap()[0];
        assert_eq!(stored.has_secret, change == "unlinked", "{change}");
        core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    }
}

#[tokio::test]
async fn a_sign_in_wins_over_calls_that_started_with_the_old_credential() {
    let sim = support::simulator().await;
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = flow_plugin(
        &core,
        json!([]),
        json!([browser_step("{env.url}/login")]),
        json!({}),
    )
    .await;
    let env = core
        .save_environment(linked("Renewed", &sim.url, &plugin))
        .await
        .unwrap();
    let client = crate::flow::client(&core).await;
    let read = |method: &'static str| {
        let (core, client) = (core.clone(), client.clone());
        tokio::spawn(async move {
            core.run_tool(
                &client,
                method,
                json!({"env": "Renewed", "model": "res.partner"}),
            )
            .await
        })
    };

    // Odoo rejects the old credential after the new one was stored.
    sign_in_with(&core, &env.id, "expired-secret").await;
    sim.counts.pause_next_login();
    let late = read("search_count");
    sim.counts.wait_for_login().await;
    sign_in_with(&core, &env.id, "fixture-secret").await;
    sim.counts.release_login();
    assert!(late.await.unwrap().is_err());
    assert!(!core.environments().await.unwrap()[0].needs_sign_in);
    let logins = sim.counts.logins();
    read("search_count").await.unwrap().unwrap();
    assert_eq!(sim.counts.logins(), logins + 1);

    // A call waiting for a slot meanwhile sends the new credential.
    core.save_settings(odx_core::Settings {
        environment_concurrency: 1,
        ..Default::default()
    })
    .await
    .unwrap();
    sim.counts.pause_next_search();
    let holder = read("search_read");
    sim.counts.wait_for_search().await;
    sign_in_with(&core, &env.id, "expired-secret").await;
    let waiting = read("search_count");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    sign_in_with(&core, &env.id, "fixture-secret").await;
    sim.counts.release_search();
    holder.await.unwrap().unwrap();
    waiting.await.unwrap().unwrap();
    assert!(!core.environments().await.unwrap()[0].needs_sign_in);
}

#[tokio::test]
async fn a_captured_header_does_not_follow_the_environment_to_another_server_or_flow() {
    let (old, new) = (support::simulator().await, support::simulator().await);
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = flow_plugin(
        &core,
        json!([]),
        json!([browser_step("{env.url}/login")]),
        json!({ "apply": { "target": "header", "name": "Cookie", "template": "sid={{value}}" } }),
    )
    .await;
    for unlink in [false, true] {
        let name = if unlink { "Unlinked" } else { "Moved" };
        let mut draft = linked(name, &old.url, &plugin);
        let env = core.save_environment(draft.clone()).await.unwrap();
        core.set_headers(
            Some(&env.id),
            vec![odx_core::headers::HeaderEntry {
                name: "Accept-Language".into(),
                value: "es".into(),
                enabled: true,
            }],
        )
        .await
        .unwrap();
        sign_in_with(&core, &env.id, "captured-session").await;
        let names = async || {
            let settings = core.header_settings(Some(&env.id)).await.unwrap();
            settings
                .headers
                .iter()
                .map(|h| h.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names().await, ["Accept-Language", "Cookie"]);

        // Renaming keeps it.
        draft.name = format!("{name} again");
        core.update_environment(&env.id, draft.clone())
            .await
            .unwrap();
        assert_eq!(names().await, ["Accept-Language", "Cookie"]);

        draft.secret = "fixture-secret".into();
        if unlink {
            draft.credential_provider = None;
        } else {
            draft.url = new.url.clone();
        }
        core.update_environment(&env.id, draft).await.unwrap();
        assert_eq!(names().await, ["Accept-Language"], "{name}");
        core.check_environment(&env.id).await.unwrap();
    }
    let sent = new.counts.headers();
    assert!(!sent.is_empty());
    assert!(sent.iter().all(|headers| !headers.contains_key("cookie")));
}

#[tokio::test]
async fn only_a_plugin_for_every_environment_can_sign_in_a_new_one() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let base = core
        .save_environment(support::draft("Base", "https://odoo.example.test"))
        .await
        .unwrap();
    let steps = json!([browser_step("{env.url}/login")]);
    let everywhere = flow_plugin(&core, json!([]), steps.clone(), json!({})).await;
    let scoped = flow_plugin(&core, json!([]), steps, json!({ "environments": ["Base"] })).await;

    let url = "https://odoo.example.test";
    let error = core
        .save_environment(linked("New", url, &scoped))
        .await
        .unwrap_err();
    assert_eq!(
        error.code(),
        "validation.environment.credential_provider_invalid"
    );
    for (plugin, kept) in [(&scoped, false), (&everywhere, true)] {
        core.update_environment(&base.id, linked("Base", url, plugin))
            .await
            .unwrap();
        let clone = core
            .clone_environment(&base.id, &format!("Copy {kept}"))
            .await
            .unwrap();
        assert_eq!(clone.credential_provider.is_some(), kept);
        assert_eq!(clone.needs_sign_in, kept);
    }
}

#[tokio::test]
async fn a_stored_browser_profile_goes_away_with_the_flow_that_kept_it() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let draft = |id: Option<&str>, flows: &[(&str, &str)]| -> PluginDraft {
        serde_json::from_value(json!({
            "id": id,
            "name": "Profiles",
            "permissions": ["credentials"],
            "credential_flows": flows.iter().map(|(flow, profile)| json!({
                "id": flow,
                "label": flow,
                "browser_profile": profile,
                "steps": [browser_step("{env.url}/login")],
                "apply": { "target": "secret" }
            })).collect::<Vec<_>>()
        }))
        .unwrap()
    };
    let plugin = core
        .save_plugin(draft(
            None,
            &[
                ("kept", "persistent"),
                ("ephemeral", "persistent"),
                ("removed", "persistent"),
            ],
        ))
        .await
        .unwrap();
    let dirs = ["kept", "ephemeral", "removed"].map(|flow| {
        let dir = core.credential_profile_dir(&plugin.id, flow).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cookies"), "session").unwrap();
        dir
    });
    core.save_plugin(draft(
        Some(&plugin.id),
        &[("kept", "persistent"), ("ephemeral", "ephemeral")],
    ))
    .await
    .unwrap();
    assert_eq!(dirs.map(|dir| dir.exists()), [true, false, false]);
}

#[tokio::test]
async fn signing_in_drops_cached_facts_and_health_checks() {
    let sim = support::simulator().await;
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = flow_plugin(
        &core,
        json!([]),
        json!([browser_step("{env.url}/login")]),
        json!({
            "permissions": ["credentials", "odoo:read"],
            "models": ["res.partner"],
            "health_checks": [{
                "id": "partners",
                "label": "Partners",
                "kind": "search_count",
                "model": "res.partner",
                "domain": [],
                "warn_above": 1000
            }],
            "environment_facts": [{
                "key": "partners",
                "label": "Partners",
                "kind": "count",
                "model": "res.partner",
                "domain": []
            }]
        }),
    )
    .await;
    let env = core
        .save_environment(linked("Cached", &sim.url, &plugin))
        .await
        .unwrap();
    sign_in_with(&core, &env.id, "fixture-secret").await;
    let load = async || {
        let before = sim.counts.queries();
        core.environment_facts(&env.id, false).await.unwrap();
        core.run_plugin_health_checks(&env.id).await.unwrap();
        sim.counts.queries() - before
    };
    assert_eq!(load().await, 2);
    assert_eq!(load().await, 0, "cached");
    sign_in_with(&core, &env.id, "fixture-secret").await;
    assert_eq!(load().await, 2);
}
