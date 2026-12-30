//! Integration tests for plugin environment sources: declarative HTTP mapping, bridge diffs,
//! idempotent sync, read-only enforcement, secret/sensitive-header rejection and reach checks.
use crate::support;
use odx_core::{ActivityFilter, EnvironmentSourceApply, PluginDraft, Stage, WriteMode};
use serde_json::json;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls::{
    ServerConfig,
    pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
};

struct FakeCatalog {
    port: u16,
    client: reqwest::Client,
    body: Arc<Mutex<String>>,
}

impl FakeCatalog {
    async fn start(initial_body: String) -> Self {
        let cert = rcgen::generate_simple_self_signed(vec!["catalog.example.test".into()]).unwrap();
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
        let body = Arc::new(Mutex::new(initial_body));
        let body_bg = body.clone();

        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let body_ref = body_bg.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = vec![0u8; 16 * 1024];
                    let n = tls.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let raw = String::from_utf8_lossy(&buf[..n]);
                    assert!(
                        raw.to_ascii_lowercase()
                            .contains("authorization: bearer cat-secret-123"),
                        "missing secret header: {raw}"
                    );
                    let payload = body_ref.lock().unwrap().clone();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.shutdown().await;
                });
            }
        });

        let root = reqwest::Certificate::from_der(&cert_der).unwrap();
        let client = reqwest::Client::builder()
            .add_root_certificate(root)
            .resolve("catalog.example.test", addr)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        Self { port, client, body }
    }

    fn set_body(&self, next: String) {
        *self.body.lock().unwrap() = next;
    }
}

#[tokio::test]
async fn declarative_and_bridge_environment_sources_diff_idempotently_and_reject_secrets() {
    let initial = json!({
        "instances": [
            {
                "id": "env-alpha",
                "title": "Alpha Prod",
                "conn": { "url": "https://alpha.example.test", "db": "alpha_prod" },
                "user": "alice@example.test",
                "group": "Alpha",
                "tier": "production",
                "tags": ["eu", "core"],
                "headers": { "Accept-Language": "en-US" }
            },
            {
                "id": "env-beta",
                "title": "Beta Staging",
                "conn": { "url": "https://beta.example.test", "db": "beta_pre" },
                "user": "bob@example.test",
                "tier": "staging"
            }
        ]
    })
    .to_string();
    let catalog = FakeCatalog::start(initial).await;

    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let host_port = format!("catalog.example.test:{}", catalog.port);

    // Keep an unrelated manual environment to prove source removal never touches it.
    let manual = core
        .save_environment(support::draft_with_secret(
            "Manual Env",
            "https://manual.example.test",
            "fixture-secret",
        ))
        .await
        .unwrap();

    let draft: PluginDraft = serde_json::from_value(json!({
        "name": "Example Catalog",
        "html": "<p>Catalog</p>",
        "permissions": ["environment_sources", "credentials"],
        "hosts": [host_port],
        "credential_flows": [{
            "id": "sign-in",
            "label": "Catalog sign-in",
            "steps": [{
                "kind": "browser",
                "url": "https://login.example.test/login?db={env.database}",
                "match_url": "https://{env.host}/cb*",
                "capture": { "from": "query", "name": "token" }
            }],
            "apply": { "target": "secret" }
        }],
        "environment_sources": [
            {
                "id": "http-catalog",
                "label": "HTTP Catalog",
                "kind": "http",
                "url": format!("https://catalog.example.test:{}/instances", catalog.port),
                "headers": { "Authorization": "Bearer {{secret:CATALOG_TOKEN}}" },
                "list_pointer": "/instances",
                "credential_flow_id": "sign-in",
                "mapping": {
                    "external_key": "id",
                    "name": "title",
                    "url": "/conn/url",
                    "database": "/conn/db",
                    "login": "user",
                    "project": "group",
                    "stage": "tier",
                    "tags": "tags",
                    "headers": "headers"
                }
            },
            {
                "id": "bridge-catalog",
                "label": "Bridge Catalog",
                "kind": "bridge"
            }
        ]
    }))
    .unwrap();

    let plugin = core.save_plugin(draft.clone()).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();
    core.set_plugin_secrets(
        &plugin.id,
        BTreeMap::from([("CATALOG_TOKEN".into(), Some("cat-secret-123".into()))]),
    )
    .await
    .unwrap();

    // 1. Fetch declarative HTTP source: Odx computes diff without mutating the vault.
    let diff1 = core
        .fetch_environment_source_with_client(&plugin.id, "http-catalog", catalog.client.clone())
        .await
        .unwrap();
    assert_eq!(diff1.added.len(), 2);
    assert!(diff1.changed.is_empty());
    assert!(diff1.removed.is_empty());
    assert_eq!(diff1.unchanged, 0);
    assert_eq!(core.environments().await.unwrap().len(), 1); // Only Manual Env so far!

    // 2. Apply user-selected imports: environments enter ReadOnly with source provenance and no secret.
    let applied = core
        .apply_environment_source(EnvironmentSourceApply {
            plugin_id: plugin.id.clone(),
            source_id: "http-catalog".into(),
            import: diff1.added.clone(),
            remove_ids: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(applied.created, 2);
    assert_eq!(applied.updated, 0);
    assert_eq!(applied.removed, 0);

    let envs = core.environments().await.unwrap();
    assert_eq!(envs.len(), 3);
    let alpha = envs.iter().find(|e| e.name == "Alpha Prod").unwrap();
    assert_eq!(alpha.write_mode, WriteMode::ReadOnly);
    assert!(!alpha.has_secret);
    assert!(alpha.needs_sign_in);
    assert_eq!(alpha.stage, Some(Stage::Pro));
    assert_eq!(alpha.tags, vec!["eu", "core"]);
    assert_eq!(
        alpha
            .credential_provider
            .as_ref()
            .map(|p| (&p.plugin_id, &p.flow_id)),
        Some((&plugin.id, &"sign-in".to_owned()))
    );
    assert_eq!(
        alpha.source.as_ref().map(|s| s.external_key.as_str()),
        Some("env-alpha")
    );

    // 3. Idempotency: fetching the same payload again yields 0 added, 0 changed, 0 removed, 2 unchanged.
    let diff2 = core
        .fetch_environment_source_with_client(&plugin.id, "http-catalog", catalog.client.clone())
        .await
        .unwrap();
    assert!(diff2.added.is_empty());
    assert!(diff2.changed.is_empty());
    assert!(diff2.removed.is_empty());
    assert_eq!(diff2.unchanged, 2);

    // 4. Upstream updates Alpha and removes Beta: diff detects 1 changed, 1 removed, 0 added.
    catalog.set_body(
        json!({
            "instances": [{
                "id": "env-alpha",
                "title": "Alpha Production",
                "conn": { "url": "https://alpha.example.test", "db": "alpha_prod" },
                "user": "alice@example.test",
                "group": "Alpha",
                "tier": "production",
                "tags": ["eu", "core", "tier1"],
                "headers": { "Accept-Language": "en-US" }
            }]
        })
        .to_string(),
    );
    let diff3 = core
        .fetch_environment_source_with_client(&plugin.id, "http-catalog", catalog.client.clone())
        .await
        .unwrap();
    assert!(diff3.added.is_empty());
    assert_eq!(diff3.changed.len(), 1);
    assert!(diff3.changed[0].changes.contains(&"name".to_owned()));
    assert!(diff3.changed[0].changes.contains(&"tags".to_owned()));
    assert_eq!(diff3.removed.len(), 1);
    assert_eq!(diff3.removed[0].external_key, "env-beta");

    // Trying to remove `manual.id` through apply is ignored because it does not belong to this source!
    let applied2 = core
        .apply_environment_source(EnvironmentSourceApply {
            plugin_id: plugin.id.clone(),
            source_id: "http-catalog".into(),
            import: vec![diff3.changed[0].draft.clone()],
            remove_ids: vec![diff3.removed[0].environment_id.clone(), manual.id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(applied2.updated, 1);
    assert_eq!(applied2.removed, 1);
    let envs_after = core.environments().await.unwrap();
    assert_eq!(envs_after.len(), 2);
    assert!(envs_after.iter().any(|e| e.id == manual.id));
    assert!(envs_after.iter().any(|e| e.name == "Alpha Production"));

    // 5. Bridge source rejects secrets and sensitive headers in drafts!
    assert!(
        core.diff_bridge_environment_source(
            &plugin.id,
            "bridge-catalog",
            vec![json!({
                "external_key": "b-1",
                "name": "Leaky",
                "url": "https://leaky.example.test",
                "database": "db",
                "login": "u@example.test",
                "secret": "nope"
            })]
        )
        .await
        .is_err()
    );
    assert!(
        core.diff_bridge_environment_source(
            &plugin.id,
            "bridge-catalog",
            vec![json!({
                "external_key": "b-2",
                "name": "Sensitive Header",
                "url": "https://hdr.example.test",
                "database": "db",
                "login": "u@example.test",
                "headers": [{ "name": "Authorization", "value": "Bearer nope" }]
            })]
        )
        .await
        .is_err()
    );

    // Valid bridge draft produces diff cleanly.
    let bridge_diff = core
        .diff_bridge_environment_source(
            &plugin.id,
            "bridge-catalog",
            vec![json!({
                "external_key": "b-ok",
                "name": "Bridge Env",
                "url": "https://bridge.example.test",
                "database": "bridge_db",
                "login": "u@example.test",
                "stage": "dev",
                "tags": ["bridge"],
                "headers": [{ "name": "Accept-Language", "value": "es-ES" }]
            })],
        )
        .await
        .unwrap();
    assert_eq!(bridge_diff.added.len(), 1);

    // Activity recorded source fetches without leaking CATALOG_TOKEN.
    let page = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let src_events: Vec<_> = page
        .events
        .iter()
        .filter(|e| e.operation.starts_with("source:"))
        .collect();
    assert_eq!(src_events.len(), 3);
    for ev in src_events {
        let details = core
            .activity_details(ev.request_id.clone().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert!(
            !serde_json::to_string(&details)
                .unwrap()
                .contains("cat-secret-123")
        );
    }

    // 6. Changing environment_sources disables the plugin and resets code_updates.
    let mut changed = draft;
    changed.id = Some(plugin.id.clone());
    changed.environment_sources.pop();
    let updated = core.save_plugin(changed).await.unwrap();
    assert!(!updated.enabled);
    assert!(!updated.code_updates);
}

#[tokio::test]
async fn declarative_only_http_source_works_without_page_or_html() {
    let catalog = FakeCatalog::start(
        json!([{
            "id": "env-alpha",
            "title": "Alpha Prod",
            "url": "https://alpha.example.test",
            "db": "alpha_db",
            "user": "alice@example.test"
        }])
        .to_string(),
    )
    .await;
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let host_port = format!("catalog.example.test:{}", catalog.port);
    let draft: PluginDraft = serde_json::from_value(json!({
        "name": "Catalog Only",
        "permissions": ["environment_sources", "net"],
        "hosts": [host_port],
        "environment_sources": [{
            "id": "catalog",
            "label": "Catalog",
            "kind": "http",
            "url": format!("https://catalog.example.test:{}/instances", catalog.port),
            "headers": { "Authorization": "Bearer {{secret:CATALOG_TOKEN}}" },
            "mapping": {
                "external_key": "id",
                "name": "title",
                "url": "url",
                "database": "db",
                "login": "user"
            }
        }]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    assert!(plugin.placements.is_empty());
    assert_eq!(plugin.html, "");
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_secrets(
        &plugin.id,
        BTreeMap::from([("CATALOG_TOKEN".into(), Some("cat-secret-123".into()))]),
    )
    .await
    .unwrap();

    let diff = core
        .fetch_environment_source_with_client(&plugin.id, "catalog", catalog.client.clone())
        .await
        .unwrap();
    assert_eq!(diff.added.len(), 1);
    assert!(core.environments().await.unwrap().is_empty());
}
