//! Integration tests for plugin environment sources: declarative HTTP mapping, bridge diffs,
//! idempotent sync, read-only enforcement, secret/sensitive-header rejection and reach checks.
use crate::{flow, support};
use odx_core::headers::HeaderEntry;
use odx_core::{
    ActivityFilter, EnvironmentDraft, EnvironmentSourceApply, EnvironmentSourceApplyReport,
    EnvironmentSourceDiff, EnvironmentView, PluginDraft, Stage, WriteMode,
};
use serde_json::{Value, json};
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
        "hosts": [host_port, "login.example.test"],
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
                "url": format!("https://catalog.example.test:{}/instances?key={{{{secret:CATALOG_TOKEN}}}}", catalog.port),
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

    // 5. Bridge rows with secrets or sensitive headers are skipped, never importable.
    let leaky = core
        .diff_bridge_environment_source(
            &plugin.id,
            "bridge-catalog",
            vec![
                json!({
                    "external_key": "b-1",
                    "name": "Leaky",
                    "url": "https://leaky.example.test",
                    "database": "db",
                    "login": "u@example.test",
                    "secret": "nope"
                }),
                json!({
                    "external_key": "b-2",
                    "name": "Sensitive Header",
                    "url": "https://hdr.example.test",
                    "database": "db",
                    "login": "u@example.test",
                    "headers": [{ "name": "Authorization", "value": "Bearer nope" }]
                }),
            ],
        )
        .await
        .unwrap();
    assert!(leaky.added.is_empty());
    assert!(leaky.skipped[0].reason.contains("secret"));
    assert!(leaky.skipped[1].reason.contains("Authorization"));
    assert!(!serde_json::to_string(&leaky).unwrap().contains("nope"));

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

    // A failed fetch is recorded too.
    catalog.set_body("not json".into());
    core.fetch_environment_source_with_client(&plugin.id, "http-catalog", catalog.client.clone())
        .await
        .unwrap_err();

    // Activity recorded source fetches without leaking CATALOG_TOKEN, which travels in the URL too.
    let page = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let src_events: Vec<_> = page
        .events
        .iter()
        .filter(|e| e.operation.starts_with("source:"))
        .collect();
    assert_eq!(src_events.len(), 4);
    assert!(
        !serde_json::to_string(&page)
            .unwrap()
            .contains("cat-secret-123")
    );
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

    // Calling diff_bridge_environment_source against an HTTP source must be rejected.
    let err = core
        .diff_bridge_environment_source(&plugin.id, "catalog", Vec::new())
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("not a bridge source"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn source_retarget_revokes_environment_auto_approvals_and_clone_detaches_source() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let draft: PluginDraft = serde_json::from_value(json!({
        "name": "Catalog + Rules",
        "html": "<p>catalog</p>",
        "permissions": ["environment_sources", "rules"],
        "environment_sources": [{
            "id": "bridge",
            "label": "Bridge",
            "kind": "bridge"
        }],
        "rule_packs": [{
            "id": "ops-pack",
            "name": "Ops Pack",
            "rules": [{
                "action": "approve",
                "kind": "method",
                "model": "res.partner",
                "method": "write",
                "max_records": 5
            }]
        }]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    // Import one environment from the source.
    let diff1 = core
        .diff_bridge_environment_source(
            &plugin.id,
            "bridge",
            vec![json!({
                "external_key": "ext-1",
                "name": "Target One",
                "url": "https://old.example.test",
                "database": "db_one",
                "login": "alice@example.test"
            })],
        )
        .await
        .unwrap();
    core.apply_environment_source(EnvironmentSourceApply {
        plugin_id: plugin.id.clone(),
        source_id: "bridge".into(),
        import: diff1.added,
        remove_ids: Vec::new(),
    })
    .await
    .unwrap();
    let imported = core
        .environments()
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.name == "Target One")
        .unwrap();
    assert!(imported.source.is_some());

    // Clone the imported environment: the clone must NOT keep source provenance.
    let cloned = core
        .clone_environment(&imported.id, "Target One Copy")
        .await
        .unwrap();
    assert!(cloned.source.is_none());

    // Add a per-environment auto-approval rule, a global rule, an env-scoped rule pack, and enable Full writes.
    core.set_write_mode(&imported.id, WriteMode::Permanent, None)
        .await
        .unwrap();
    let local_rule: odx_core::RuleDraft = serde_json::from_value(json!({
        "environment_id": imported.id,
        "model": "res.partner",
        "method": "write",
        "kind": "method",
        "context": {},
        "max_records": 5
    }))
    .unwrap();
    let local_saved = core.save_rule(local_rule).await.unwrap();
    let global_rule: odx_core::RuleDraft = serde_json::from_value(json!({
        "environment_id": imported.id,
        "model": "ir.cron",
        "method": "all",
        "kind": "method",
        "action": "block",
        "scope": {"kind": "global"},
        "operations": ["write"],
        "model_selector": {"kind": "exact", "value": "ir.cron"},
        "context": {},
        "max_records": 0
    }))
    .unwrap();
    let global_saved = core.save_rule(global_rule).await.unwrap();
    core.set_rule_pack_enabled(&plugin.id, "ops-pack", Some(imported.id.as_str()), true)
        .await
        .unwrap();
    // 1 local rule + 1 global rule + 1 rule from the env-scoped plugin pack.
    assert_eq!(core.rules(Some(&imported.id)).await.unwrap().len(), 3);

    // Upstream retargets ext-1 to a different server URL.
    let diff2 = core
        .diff_bridge_environment_source(
            &plugin.id,
            "bridge",
            vec![json!({
                "external_key": "ext-1",
                "name": "Target One",
                "url": "https://new-server.example.test",
                "database": "db_one",
                "login": "alice@example.test"
            })],
        )
        .await
        .unwrap();
    assert_eq!(diff2.changed.len(), 1);
    assert_eq!(diff2.changed[0].environment_id, imported.id);
    assert!(diff2.removed.is_empty());

    let applied = core
        .apply_environment_source(EnvironmentSourceApply {
            plugin_id: plugin.id.clone(),
            source_id: "bridge".into(),
            import: vec![diff2.changed[0].draft.clone()],
            remove_ids: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(applied.updated, 1);

    // Per-environment auto-approval rule, env rule pack and write mode are cleared; global rule stays;
    // the clone is untouched.
    let envs = core.environments().await.unwrap();
    let updated = envs.iter().find(|e| e.id == imported.id).unwrap();
    assert_eq!(updated.url, "https://new-server.example.test");
    assert_eq!(updated.write_mode, WriteMode::ReadOnly);
    let clone_after = envs.iter().find(|e| e.id == cloned.id).unwrap();
    assert_eq!(clone_after.url, "https://old.example.test");
    assert!(clone_after.source.is_none());

    let rules = core.rules(Some(&imported.id)).await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].rule.id, global_saved.rule.id);
    assert_ne!(rules[0].rule.id, local_saved.rule.id);
    let packs = core.rule_packs(None).await.unwrap();
    assert!(
        packs
            .iter()
            .find(|p| p.pack.id == "ops-pack")
            .unwrap()
            .enabled_environments
            .is_empty(),
        "env-scoped plugin rule pack must be revoked when source retargets URL"
    );
}

/// A plugin with a bridge source and a login flow; enabled.
async fn bridge_plugin(core: &odx_core::Core, name: &str) -> odx_core::Plugin {
    let draft: PluginDraft = serde_json::from_value(json!({
        "name": name,
        "html": "<p>catalog</p>",
        "permissions": ["environment_sources", "credentials"],
        "hosts": ["login.example.test"],
        "credential_flows": [{
            "id": "sign-in",
            "label": "Main sign-in",
            "steps": [{
                "kind": "browser",
                "url": "https://login.example.test/login",
                "match_url": "https://{env.host}/cb*",
                "capture": { "from": "query", "name": "token" }
            }],
            "apply": { "target": "secret" }
        }],
        "environment_sources": [{ "id": "bridge", "label": "Bridge", "kind": "bridge" }]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap()
}

fn row(key: &str, name: &str, extra: Value) -> Value {
    let mut row = json!({
        "external_key": key,
        "name": name,
        "url": format!("https://{key}.example.test"),
        "database": "base-a",
        "login": "fixture-user"
    });
    for (field, value) in extra.as_object().unwrap() {
        row[field] = value.clone();
    }
    row
}

async fn preview(core: &odx_core::Core, plugin: &str, rows: Vec<Value>) -> EnvironmentSourceDiff {
    core.diff_bridge_environment_source(plugin, "bridge", rows)
        .await
        .unwrap()
}

/// Import everything a diff proposes, plus the given removals.
async fn import(
    core: &odx_core::Core,
    diff: &EnvironmentSourceDiff,
    remove_ids: Vec<String>,
) -> odx_core::error::Result<EnvironmentSourceApplyReport> {
    core.apply_environment_source(EnvironmentSourceApply {
        plugin_id: diff.plugin_id.clone(),
        source_id: diff.source_id.clone(),
        import: diff
            .added
            .iter()
            .chain(diff.changed.iter().map(|c| &c.draft))
            .cloned()
            .collect(),
        remove_ids,
    })
    .await
}

async fn named(core: &odx_core::Core, name: &str) -> EnvironmentView {
    let envs = core.environments().await.unwrap();
    envs.into_iter().find(|e| e.name == name).unwrap()
}

async fn header_names(core: &odx_core::Core, id: &str) -> Vec<String> {
    let settings = core.header_settings(Some(id)).await.unwrap();
    settings.headers.iter().map(|h| h.name.clone()).collect()
}

fn header(name: &str, value: &str) -> HeaderEntry {
    HeaderEntry {
        name: name.into(),
        value: value.into(),
        enabled: true,
    }
}

/// Edit an environment's connection, keeping its target.
async fn give_key(core: &odx_core::Core, env: &EnvironmentView, secret: &str) {
    let draft = EnvironmentDraft {
        name: env.name.clone(),
        url: env.url.clone(),
        database: env.database.clone(),
        login: env.login.clone(),
        protocol: env.protocol,
        context: json!({}),
        secret: secret.into(),
        credential_provider: env.credential_provider.clone(),
    };
    core.update_environment(&env.id, draft).await.unwrap();
}

#[tokio::test]
async fn a_source_only_touches_the_fields_it_sends() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = bridge_plugin(&core, "Catalog").await;
    let other = bridge_plugin(&core, "Vendor sign-in").await;
    let first = preview(&core, &plugin.id, vec![row("a", "Alpha", json!({}))]).await;
    import(&core, &first, vec![]).await.unwrap();

    // Everything the user sets on their own survives a source that says nothing about it.
    let env = named(&core, "Alpha").await;
    core.set_environment_tags(&env.id, &["mine".into(), "eu".into()])
        .await
        .unwrap();
    core.set_environment_organization(&env.id, Some("Core"), Some(Stage::Pro))
        .await
        .unwrap();
    core.set_headers(
        Some(&env.id),
        vec![
            header("Accept-Language", "es"),
            header("X-Api-Token", "typed-by-user"),
        ],
    )
    .await
    .unwrap();
    let provider = |plugin: &odx_core::Plugin| odx_core::CredentialProvider {
        plugin_id: plugin.id.clone(),
        flow_id: "sign-in".into(),
    };
    give_key(
        &core,
        &EnvironmentView {
            credential_provider: Some(provider(&other)),
            ..env.clone()
        },
        "",
    )
    .await;

    let silent = preview(&core, &plugin.id, vec![row("a", "Alpha", json!({}))]).await;
    assert_eq!((silent.changed.len(), silent.unchanged), (0, 1));
    let renamed = preview(&core, &plugin.id, vec![row("a", "Alpha 2", json!({}))]).await;
    assert_eq!(renamed.changed[0].changes, ["name"]);
    assert_eq!(renamed.changed[0].before["name"], "Alpha");
    assert_eq!(renamed.changed[0].after["name"], "Alpha 2");
    assert!(!renamed.changed[0].retarget);
    import(&core, &renamed, vec![]).await.unwrap();
    let kept = named(&core, "Alpha 2").await;
    assert_eq!(kept.tags, ["mine", "eu"]);
    assert_eq!(kept.project.as_deref(), Some("Core"));
    assert_eq!(kept.stage, Some(Stage::Pro));
    assert_eq!(kept.credential_provider, Some(provider(&other)));
    assert_eq!(
        header_names(&core, &env.id).await,
        ["Accept-Language", "X-Api-Token"]
    );

    // Tags are a set. A flow of another plugin is never replaced nor unlinked.
    for flow in ["sign-in", ""] {
        let same = preview(
            &core,
            &plugin.id,
            vec![row(
                "a",
                "Alpha 2",
                json!({ "tags": ["eu", "mine"], "credential_flow_id": flow }),
            )],
        )
        .await;
        assert_eq!((same.changed.len(), same.unchanged), (0, 1), "{flow:?}");
    }

    // Sent but empty means managed: it clears, except what a source can never manage.
    let cleared = preview(
        &core,
        &plugin.id,
        vec![row(
            "a",
            "Alpha 2",
            json!({ "project": "", "stage": "", "tags": [], "headers": [] }),
        )],
    )
    .await;
    let change = &cleared.changed[0];
    assert_eq!(change.changes, ["project", "stage", "tags", "headers"]);
    assert_eq!(change.before["stage"], "pro");
    assert_eq!(change.before["headers"], "accept-language: es");
    assert!(change.after.values().all(String::is_empty));
    assert!(
        !serde_json::to_string(&cleared)
            .unwrap()
            .contains("typed-by-user")
    );
    import(&core, &cleared, vec![]).await.unwrap();
    let empty = named(&core, "Alpha 2").await;
    assert!(empty.tags.is_empty() && empty.project.is_none() && empty.stage.is_none());
    assert_eq!(header_names(&core, &env.id).await, ["X-Api-Token"]);
}

#[tokio::test]
async fn a_new_target_or_flow_drops_what_was_captured_for_the_old_one() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = bridge_plugin(&core, "Catalog").await;
    let first = preview(
        &core,
        &plugin.id,
        vec![
            row("a", "Alpha", json!({})),
            row("b", "Beta", json!({ "credential_flow_id": "sign-in" })),
        ],
    )
    .await;
    import(&core, &first, vec![]).await.unwrap();
    for name in ["Alpha", "Beta"] {
        let env = named(&core, name).await;
        give_key(&core, &env, "stored-key").await;
        core.set_headers(
            Some(&env.id),
            vec![
                header("Accept-Language", "es"),
                header("Authorization", "Bearer captured"),
            ],
        )
        .await
        .unwrap();
        core.set_write_mode(&env.id, WriteMode::Permanent, None)
            .await
            .unwrap();
        assert!(named(&core, name).await.has_secret);
    }

    let next = preview(
        &core,
        &plugin.id,
        vec![
            row("a", "Alpha", json!({ "url": "https://moved.example.test" })),
            row("b", "Beta", json!({ "credential_flow_id": "" })),
        ],
    )
    .await;
    assert_eq!(next.changed[0].changes, ["url"]);
    assert!(next.changed[0].retarget);
    assert_eq!(next.changed[0].before["url"], "https://a.example.test");
    assert_eq!(next.changed[0].after["url"], "https://moved.example.test");
    assert_eq!(next.changed[1].changes, ["credential_provider"]);
    assert!(!next.changed[1].retarget);
    assert_eq!(
        next.changed[1].before["credential_provider"],
        "Catalog · Main sign-in"
    );
    import(&core, &next, vec![]).await.unwrap();

    let moved = named(&core, "Alpha").await;
    assert_eq!(moved.url, "https://moved.example.test");
    assert!(!moved.has_secret, "the key never reaches the new server");
    assert_eq!(moved.write_mode, WriteMode::ReadOnly);
    assert_eq!(header_names(&core, &moved.id).await, ["Accept-Language"]);
    let unlinked = named(&core, "Beta").await;
    assert_eq!(unlinked.credential_provider, None);
    assert_eq!(unlinked.write_mode, WriteMode::Permanent);
    assert_eq!(header_names(&core, &unlinked.id).await, ["Accept-Language"]);
}

#[tokio::test]
async fn a_bad_row_keeps_the_rest_and_never_offers_its_environment_for_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = bridge_plugin(&core, "Catalog").await;
    let rows = ["a", "b", "c"].map(|key| row(key, key, json!({})));
    let first = preview(&core, &plugin.id, rows.to_vec()).await;
    import(&core, &first, vec![]).await.unwrap();

    let diff = preview(
        &core,
        &plugin.id,
        vec![
            row("a", "a", json!({ "url": "not a url" })),
            row("b", "Renamed", json!({})),
            row("d", "New", json!({})),
        ],
    )
    .await;
    assert_eq!(diff.skipped.len(), 1);
    assert_eq!(diff.skipped[0].external_key, "a");
    assert!(diff.skipped[0].reason.contains("url"));
    assert_eq!(diff.changed[0].draft.external_key, "b");
    assert_eq!(diff.added[0].external_key, "d");
    let removed: Vec<_> = diff.removed.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(removed, ["c"]);
}

#[tokio::test]
async fn names_are_checked_once_on_the_final_state() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = bridge_plugin(&core, "Catalog").await;
    core.save_environment(support::draft("Manual", "https://manual.example.test"))
        .await
        .unwrap();
    let rows = vec![
        row("1", "A", json!({})),
        row("2", "B", json!({})),
        row("3", "Old", json!({})),
    ];
    let first = preview(&core, &plugin.id, rows).await;
    import(&core, &first, vec![]).await.unwrap();
    let (one, two) = (named(&core, "A").await, named(&core, "B").await);

    // 1: A -> B, 2: B -> A, and 3 comes back with another key and the same name.
    let swap = preview(
        &core,
        &plugin.id,
        vec![
            row("1", "B", json!({})),
            row("2", "A", json!({})),
            row("3b", "Old", json!({})),
        ],
    )
    .await;
    assert!(swap.name_conflicts.is_empty(), "{:?}", swap.name_conflicts);
    let err = import(&core, &swap, vec![]).await.unwrap_err();
    assert_eq!(err.code(), "validation.environment.source_name_exists");
    assert_eq!(err.ui_params()["name"], "Old");
    assert_eq!(
        named(&core, "A").await.id,
        one.id,
        "a failed import changes nothing"
    );
    let old = swap.removed[0].environment_id.clone();
    let report = import(&core, &swap, vec![old.clone()]).await.unwrap();
    assert_eq!((report.created, report.updated, report.removed), (1, 2, 1));
    assert_eq!(named(&core, "B").await.id, one.id);
    assert_eq!(named(&core, "A").await.id, two.id);
    assert_ne!(named(&core, "Old").await.id, old);

    // Clashes with an environment outside the sync, and with one inside it, are told apart by key.
    let clash = preview(
        &core,
        &plugin.id,
        vec![
            row("new", "A", json!({})),
            row("1", "Manual", json!({})),
            row("2", "A", json!({})),
            row("3b", "Old", json!({})),
        ],
    )
    .await;
    assert_eq!(clash.name_conflicts, ["1", "new"]);
}

#[tokio::test]
async fn a_reinstalled_plugin_adopts_its_environments() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let old = bridge_plugin(&core, "Catalog").await;
    let rows = || {
        vec![
            row("a", "Alpha", json!({ "credential_flow_id": "sign-in" })),
            row("b", "Beta", json!({})),
        ]
    };
    let first = preview(&core, &old.id, rows()).await;
    import(&core, &first, vec![]).await.unwrap();
    let (alpha, beta) = (named(&core, "Alpha").await, named(&core, "Beta").await);
    give_key(&core, &alpha, "stored-key").await;

    // While the other plugin is installed its environments are its own, even turned off.
    core.set_plugin_enabled(&old.id, false).await.unwrap();
    let new = bridge_plugin(&core, "Catalog again").await;
    assert_eq!(preview(&core, &new.id, rows()).await.added.len(), 2);

    core.delete_plugin(&old.id).await.unwrap();
    let mut moved = rows();
    moved.push(row(
        "c",
        "Gamma",
        json!({ "url": "https://b.example.test" }),
    ));
    let diff = preview(&core, &new.id, moved).await;
    assert_eq!(diff.changed.len(), 2);
    assert_eq!(diff.changed[0].environment_id, alpha.id);
    assert_eq!(diff.changed[0].changes, ["credential_provider", "source"]);
    assert_eq!(diff.changed[1].environment_id, beta.id);
    assert_eq!(diff.changed[1].changes, ["source"]);
    assert_eq!(
        diff.changed[1].after["source"],
        "Catalog again · Bridge · b"
    );
    assert_eq!(diff.added.len(), 1, "an environment is adopted only once");
    import(&core, &diff, vec![]).await.unwrap();

    assert_eq!(core.environments().await.unwrap().len(), 3);
    let adopted = named(&core, "Alpha").await;
    assert_eq!(adopted.id, alpha.id);
    assert!(adopted.has_secret);
    assert_eq!(adopted.source.unwrap().plugin_id, new.id);
    let again = preview(&core, &new.id, rows()).await;
    assert_eq!((again.changed.len(), again.unchanged), (0, 2));
}

#[tokio::test]
async fn a_label_only_sync_keeps_pending_approvals_and_a_connection_change_revokes_them() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let plugin = bridge_plugin(&core, "Catalog").await;
    let at = |name: &str, extra: Value| {
        let mut row = row("a", name, extra);
        row["url"] = json!(sim.url);
        vec![row]
    };
    let first = preview(&core, &plugin.id, at("A", json!({}))).await;
    import(&core, &first, vec![]).await.unwrap();
    let env = named(&core, "A").await;
    give_key(&core, &env, "fixture-secret").await;
    core.set_write_mode(&env.id, WriteMode::Approval, None)
        .await
        .unwrap();
    let client = flow::client(&core).await;
    let write = |env: &str| json!({"env": env, "model": "res.partner", "ids": [1], "values": {"name": "x"}});

    let (call, approval) = flow::queue(&core, &client, "write", write("A")).await;
    let labels = json!({ "tags": ["eu"], "project": "Core", "stage": "test" });
    let diff = preview(&core, &plugin.id, at("A renamed", labels)).await;
    assert_eq!(
        diff.changed[0].changes,
        ["name", "project", "stage", "tags"]
    );
    import(&core, &diff, vec![]).await.unwrap();
    assert_eq!(named(&core, "A renamed").await.stage, Some(Stage::Test));
    core.decide(&approval.id, true).await.unwrap();
    call.await.unwrap().unwrap();
    assert_eq!(sim.counts.writes(), 1);

    let (call, approval) = flow::queue(&core, &client, "write", write("A renamed")).await;
    let headers = json!({ "headers": [{ "name": "Accept-Language", "value": "es" }] });
    let diff = preview(&core, &plugin.id, at("A renamed", headers)).await;
    assert_eq!(diff.changed[0].changes, ["headers"]);
    import(&core, &diff, vec![]).await.unwrap();
    assert!(core.decide(&approval.id, true).await.is_err());
    assert_eq!(flow::error_code(call).await, "approval_revoked");
    assert_eq!(sim.counts.writes(), 1);
}

#[tokio::test]
async fn an_imported_environment_without_a_key_can_be_edited_but_not_retargeted() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let plugin = bridge_plugin(&core, "Catalog").await;
    let first = preview(&core, &plugin.id, vec![row("a", "Alpha", json!({}))]).await;
    import(&core, &first, vec![]).await.unwrap();
    let env = named(&core, "Alpha").await;
    assert!(!env.has_secret && env.credential_provider.is_none());

    give_key(
        &core,
        &EnvironmentView {
            name: "Mine".into(),
            ..env.clone()
        },
        "",
    )
    .await;
    let renamed = named(&core, "Mine").await;
    assert_eq!(renamed.id, env.id);
    assert!(!renamed.has_secret);

    let mut draft = support::draft_with_secret("Mine", "https://other.example.test", "");
    draft.database = env.database.clone();
    draft.login = env.login.clone();
    let err = core.update_environment(&env.id, draft).await.unwrap_err();
    assert_eq!(err.code(), "validation.environment.secret_required");
    // A new environment still needs one.
    let draft = support::draft_with_secret("New", "https://new.example.test", "");
    assert!(core.save_environment(draft).await.is_err());
}

#[tokio::test]
async fn a_plugin_with_only_sources_keeps_its_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let draft: PluginDraft = serde_json::from_value(json!({
        "name": "Only sources",
        "permissions": ["environment_sources"],
        "hosts": ["catalog.example.test"],
        "environment_sources": [{
            "id": "catalog",
            "label": "Catalog",
            "kind": "http",
            "url": "https://catalog.example.test/instances",
            "headers": { "Authorization": "Bearer {{secret:API_TOKEN}}" },
            "mapping": {
                "external_key": "id", "name": "title", "url": "url",
                "database": "db", "login": "user"
            }
        }]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    let names = core
        .set_plugin_secrets(
            &plugin.id,
            BTreeMap::from([("API_TOKEN".into(), Some("fixture-token".into()))]),
        )
        .await
        .unwrap();
    assert_eq!(names, ["API_TOKEN"]);
}
