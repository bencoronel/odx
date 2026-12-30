use crate::support;

#[tokio::test]
async fn health_check_reports_reachability_and_credentials_without_leaking_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let core = support::unlocked_core(&tmp).await;
    let ok = core
        .save_environment(support::draft_with_secret("Ok", &sim.url, "fixture-secret"))
        .await
        .unwrap();
    let bad = core
        .save_environment(support::draft_with_secret(
            "Bad",
            &sim.url,
            "wrong-fixture-secret",
        ))
        .await
        .unwrap();
    let down = core
        .save_environment(support::draft_with_secret(
            "Down",
            &closed_url,
            "fixture-secret",
        ))
        .await
        .unwrap();

    let report = core.check_environment(&ok.id).await.unwrap();
    assert_eq!(report.status, "ok");
    assert!(report.error.is_none());
    let logins = sim.counts.logins();
    assert_eq!(core.check_environment(&ok.id).await.unwrap().status, "ok");
    assert_eq!(sim.counts.logins(), logins, "reuse authentication");
    assert_eq!(sim.counts.queries(), 0, "do not read business data");
    assert_eq!(sim.counts.writes(), 0);

    let report = core.check_environment(&bad.id).await.unwrap();
    assert_eq!(report.status, "auth_failed");
    assert_eq!(report.error_code.as_deref(), Some("upstream.auth_rejected"));
    assert!(report.error.is_none());

    let down_report = core.check_environment(&down.id).await.unwrap();
    assert_eq!(down_report.status, "unreachable");
    assert_eq!(down_report.network_error.as_deref(), Some("refused"));
    assert_eq!(down_report.http_status, None);

    // Report HTTP 503 from an upstream proxy.
    let busy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let busy_url = format!("http://{}", busy.local_addr().unwrap());
    tokio::spawn(async move {
        let app = axum::Router::new().route(
            "/jsonrpc",
            axum::routing::post(|| async { axum::http::StatusCode::SERVICE_UNAVAILABLE }),
        );
        axum::serve(busy, app).await.unwrap();
    });
    let unavailable = core
        .save_environment(support::draft_with_secret(
            "Busy",
            &busy_url,
            "fixture-secret",
        ))
        .await
        .unwrap();
    let report = core.check_environment(&unavailable.id).await.unwrap();
    assert_eq!(report.status, "unreachable");
    assert_eq!(report.http_status, Some(503));
    assert_eq!(report.network_error, None);
    assert_eq!(
        core.check_environment(&ok.id).await.unwrap().http_status,
        None
    );

    core.lock().await;
    assert!(core.check_environment(&ok.id).await.is_err());
}

#[tokio::test]
async fn draft_check_and_database_list_persist_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;

    assert_eq!(
        core.list_databases(&format!("{}/", sim.url)).await.unwrap(),
        ["base-a", "base-b"]
    );
    assert!(core.list_databases("ftp://example.test").await.is_err());
    // Servers without /jsonrpc answer over XML-RPC.
    let xml_only = support::protocol_simulator_with_status(17, Some(404), None).await;
    assert_eq!(
        core.list_databases(&xml_only.url).await.unwrap(),
        ["base-a", "base-b"]
    );
    assert!(xml_only.requests.lock().unwrap()[0].contains("<methodName>list</methodName>"));
    let report = core
        .check_draft(support::draft_with_secret(
            "Draft",
            &sim.url,
            "fixture-secret",
        ))
        .await
        .unwrap();
    assert_eq!(report.status, "ok");
    let report = core
        .check_draft(support::draft_with_secret(
            "Draft",
            &sim.url,
            "wrong-fixture-secret",
        ))
        .await
        .unwrap();
    assert_eq!(report.status, "auth_failed");
    assert!(core.environments().await.unwrap().is_empty());
    assert_eq!(sim.counts.queries(), 0);
}

#[tokio::test]
async fn tags_are_normalized_and_persisted() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft_with_secret(
            "Tagged",
            &sim.url,
            "fixture-secret",
        ))
        .await
        .unwrap();
    let tags = [" Cliente A ", "prod", "cliente a", ""].map(String::from);
    let view = core.set_environment_tags(&env.id, &tags).await.unwrap();
    assert_eq!(view.tags, ["Cliente A", "prod"]);
    assert!(
        core.set_environment_tags(&env.id, &["x".repeat(33)])
            .await
            .is_err()
    );
    assert!(
        core.set_environment_tags(&env.id, &(0..21).map(|i| i.to_string()).collect::<Vec<_>>())
            .await
            .is_err()
    );
    assert_eq!(
        core.environments().await.unwrap()[0].tags,
        ["Cliente A", "prod"]
    );
    // Connection edits keep tags.
    let updated = core
        .update_environment(&env.id, support::draft_with_secret("Renamed", &sim.url, ""))
        .await
        .unwrap();
    assert_eq!(updated.tags, ["Cliente A", "prod"]);
    // Colors are per tag name, ignoring case.
    core.set_tag_color("cliente a", Some("danger"))
        .await
        .unwrap();
    core.set_tag_color("prod", Some("info")).await.unwrap();
    assert!(core.set_tag_color("prod", Some("pink")).await.is_err());
    core.set_tag_color("prod", None).await.unwrap();
    // Tags survive locking and reopening the vault, and so do their colors.
    core.lock().await;
    core.unlock("fictional master password").await.unwrap();
    assert_eq!(
        core.environments().await.unwrap()[0].tags,
        ["Cliente A", "prod"]
    );
    let colors = core.tag_colors().await.unwrap();
    assert_eq!(
        colors.into_iter().collect::<Vec<_>>(),
        [("cliente a".to_owned(), "danger".to_owned())]
    );
    // Colors of tags no environment uses are dropped on the next change.
    core.set_environment_tags(&env.id, &["prod".to_owned()])
        .await
        .unwrap();
    core.set_tag_color("prod", Some("ok")).await.unwrap();
    assert_eq!(
        core.tag_colors().await.unwrap().keys().collect::<Vec<_>>(),
        ["prod"]
    );
}

#[tokio::test]
async fn plugin_health_checks_enforce_policy_cache_interval_separate_level_and_expose_in_envs() {
    use serde_json::json;

    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft_with_secret(
            "Prod",
            &sim.url,
            "fixture-secret",
        ))
        .await
        .unwrap();

    // Plugin with declarative search_count + read_group + bridge health check.
    let draft: odx_core::PluginDraft = serde_json::from_value(json!({
        "name": "Ops Monitor",
        "html": "<p>Monitor</p>",
        "permissions": ["odoo:read"],
        "models": ["res.partner"],
        "placements": ["page", "status"],
        "health_checks": [
            {
                "id": "partner-count",
                "label": "Partner count",
                "kind": "search_count",
                "model": "res.partner",
                "domain": [],
                "warn_above": 1,
                "error_above": 100,
                "interval_secs": 120
            },
            {
                "id": "partner-group",
                "label": "Partner group",
                "kind": "read_group",
                "model": "res.partner",
                "domain": [],
                "warn_above": 50
            },
            {
                "id": "custom-bridge",
                "label": "Custom bridge check",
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

    // First check executes declarative checks through the policed read pipeline.
    let report = core.check_environment(&env.id).await.unwrap();
    // Even if a check warns, connectivity status stays "ok"!
    assert_eq!(report.status, "ok");
    assert_eq!(report.checks.len(), 2);
    let count_check = report
        .checks
        .iter()
        .find(|c| c.check_id == "partner-count")
        .unwrap();
    // Simulator returns 2 records for res.partner (> warn_above=1, <= error_above=100).
    assert_eq!(count_check.status, odx_core::HealthCheckStatus::Warn);
    let queries_after_first = sim.counts.queries();
    assert!(queries_after_first >= 2);

    // Second check within interval_secs uses cache without hitting Odoo again!
    let cached_report = core.check_environment(&env.id).await.unwrap();
    assert_eq!(cached_report.status, "ok");
    assert_eq!(cached_report.checks.len(), 2);
    assert_eq!(sim.counts.queries(), queries_after_first);

    // Bridge check reported by plugin code shows up alongside declarative checks.
    let bridge_res = core
        .report_plugin_health_check(
            &plugin.id,
            &env.id,
            "custom-bridge",
            odx_core::HealthCheckStatus::Error,
            Some("Queue stalled".into()),
            Some("3 pending items".into()),
        )
        .await
        .unwrap();
    assert_eq!(bridge_res.status, odx_core::HealthCheckStatus::Error);

    // MCP `envs` tool exposes cached plugin health checks to agents.
    let issued = core
        .create_client(
            "agent",
            odx_core::ClientScope::All,
            vec![odx_core::Capability::OdooRead],
        )
        .await
        .unwrap();
    let client = core.authenticate_client(&issued.token).await.unwrap();
    let envs_out = core.run_tool(&client, "envs", json!({})).await.unwrap();
    let env_checks = envs_out.data[0]["health_checks"].as_array().unwrap();
    assert_eq!(env_checks.len(), 3, "{env_checks:?}");

    // Policy block on reading res.partner turns the declarative check into Error WITHOUT marking env unreachable!
    core.save_rule(
        serde_json::from_value(json!({
            "action": "block",
            "scope": { "kind": "environment" },
            "environment_id": env.id,
            "operations": ["read"],
            "model": "res.partner",
            "model_selector": { "kind": "exact", "value": "res.partner" },
            "method": "all",
            "kind": "method",
            "context": {},
            "max_records": 0
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    // Disable & re-enable plugin to clear check cache and force re-evaluation under the new block rule.
    core.set_plugin_enabled(&plugin.id, false).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    let blocked_report = core.check_environment(&env.id).await.unwrap();
    assert_eq!(
        blocked_report.status, "ok",
        "a failing/blocked plugin check must never mark the environment unreachable"
    );
    assert!(
        blocked_report
            .checks
            .iter()
            .all(|c| c.status == odx_core::HealthCheckStatus::Error),
        "{:?}",
        blocked_report.checks
    );

    // Changing health_checks turns the plugin off and clears code_updates.
    let mut changed = draft;
    changed.id = Some(plugin.id.clone());
    changed.health_checks.pop();
    let updated = core.save_plugin(changed).await.unwrap();
    assert!(!updated.enabled);
    assert!(!updated.code_updates);
}

#[tokio::test]
async fn declarative_only_health_check_plugin_runs_without_page_or_html() {
    use serde_json::json;

    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft_with_secret(
            "Prod",
            &sim.url,
            "fixture-secret",
        ))
        .await
        .unwrap();
    let plugin = core
        .save_plugin(
            serde_json::from_value(json!({
                "name": "Declarative Monitor",
                "permissions": ["odoo:read"],
                "models": ["res.partner"],
                "health_checks": [{
                    "id": "partner-count",
                    "label": "Partner count",
                    "kind": "search_count",
                    "model": "res.partner",
                    "domain": []
                }]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(plugin.placements.is_empty());
    assert_eq!(plugin.html, "");
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    let report = core.check_environment(&env.id).await.unwrap();
    assert_eq!(report.status, "ok");
    assert_eq!(report.checks.len(), 1);
    assert_eq!(report.checks[0].check_id, "partner-count");
    assert_eq!(report.checks[0].plugin_id, plugin.id);
}
