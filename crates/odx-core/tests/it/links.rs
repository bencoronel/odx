use crate::support;
use odx_core::{PluginDraft, Stage};
use serde_json::json;

fn metadata_draft() -> PluginDraft {
    serde_json::from_value(json!({
        "name": "Release Metadata",
        "environment_facts": [
            {"key": "version", "label": "Odoo version", "kind": "server_version"}
        ]
    }))
    .unwrap()
}

fn links_draft() -> PluginDraft {
    serde_json::from_value(json!({
        "name": "Ops Links",
        "environments": ["Prod"],
        "links": [
            {
                "id": "instance",
                "label": "Ops instance",
                "icon": "globe",
                "url": "https://ops.example.test/instances/{env.database}?v={fact:version}&name={env.name}&stage={env.stage}&tags={env.tags}"
            },
            {
                "id": "partner",
                "label": "Partner details",
                "icon": "user",
                "url": "https://ops.example.test/{model}/{id}?db={env.database}",
                "model": "res.partner"
            },
            {
                "id": "erp",
                "label": "Open ERP",
                "icon": "server",
                "url": "{env.url}/web?db={env.database}"
            }
        ]
    }))
    .unwrap()
}

#[tokio::test]
async fn links_resolve_per_environment_and_record_and_hide_when_off_or_out_of_scope() {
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
    let env = core
        .set_environment_tags(&env.id, &["beta".into(), "alpha".into()])
        .await
        .unwrap();
    assert_eq!(env.name, "Prod");
    core.set_environment_organization(&env.id, Some("Core"), Some(Stage::Pro))
        .await
        .unwrap();
    let other = core
        .save_environment(support::draft_with_secret(
            "Other",
            &sim.url,
            "fixture-secret",
        ))
        .await
        .unwrap();

    // Validation through the public save path.
    let mut bad_secret = links_draft();
    bad_secret.links[0].url = "https://ops.example.test/?s={{secret:TOKEN}}".into();
    assert!(core.save_plugin(bad_secret).await.is_err());
    let mut bad_model_placeholder = links_draft();
    bad_model_placeholder.links[0].url = "https://ops.example.test/{model}/{id}".into();
    assert!(core.save_plugin(bad_model_placeholder).await.is_err());

    // A links-only plugin (no page, no HTML) is declarative and valid.
    let links_plugin = core.save_plugin(links_draft()).await.unwrap();
    assert_eq!(links_plugin.links.len(), 3);
    assert!(links_plugin.placements.is_empty());
    assert_eq!(links_plugin.html, "");
    let metadata = core.save_plugin(metadata_draft()).await.unwrap();
    core.set_plugin_enabled(&metadata.id, true).await.unwrap();
    core.set_plugin_enabled(&links_plugin.id, true)
        .await
        .unwrap();

    // The {fact:version} fact comes from the other enabled plugin; before it is computed the env
    // link is hidden rather than shown with a broken placeholder.
    let before = core.resolve_plugin_links(&env.id, None).await.unwrap();
    // The static ERP link still resolves; the fact-dependent instance link waits for the fact.
    assert_eq!(
        before
            .iter()
            .map(|l| l.link_id.as_str())
            .collect::<Vec<_>>(),
        vec!["erp"]
    );
    assert_eq!(before[0].url, format!("{}/web?db=base-a", sim.url));

    let facts = core.environment_facts(&env.id, false).await.unwrap();
    assert_eq!(
        facts
            .iter()
            .find(|f| f.key == "version")
            .map(|f| f.value.as_str()),
        Some("17.0")
    );

    // Environment-level resolution (no record): model links stay out; env links render the fact.
    let resolved = core.resolve_plugin_links(&env.id, None).await.unwrap();
    assert_eq!(
        resolved
            .iter()
            .map(|l| l.link_id.as_str())
            .collect::<Vec<_>>(),
        vec!["instance", "erp"]
    );
    let instance = resolved.iter().find(|l| l.link_id == "instance").unwrap();
    assert_eq!(instance.plugin_id, links_plugin.id);
    assert_eq!(instance.plugin_name, "Ops Links");
    assert_eq!(instance.label, "Ops instance");
    assert_eq!(instance.icon, "globe");
    assert_eq!(instance.model, None);
    assert_eq!(
        instance.url,
        "https://ops.example.test/instances/base-a?v=17.0&name=Prod&stage=pro&tags=alpha%2Cbeta"
    );
    let erp = resolved.iter().find(|l| l.link_id == "erp").unwrap();
    assert_eq!(erp.url, format!("{}/web?db=base-a", sim.url));

    // Record resolution adds the model link rendered with {model} and {id}.
    let record = core
        .resolve_plugin_links(&env.id, Some(("res.partner", 42)))
        .await
        .unwrap();
    let partner = record.iter().find(|l| l.link_id == "partner").unwrap();
    assert_eq!(partner.model.as_deref(), Some("res.partner"));
    assert_eq!(
        partner.url,
        "https://ops.example.test/res.partner/42?db=base-a"
    );
    // A different model does not get the res.partner link.
    let sale = core
        .resolve_plugin_links(&env.id, Some(("sale.order", 7)))
        .await
        .unwrap();
    assert!(!sale.iter().any(|l| l.link_id == "partner"));
    assert_eq!(sale.len(), 2, "environment links still resolve");

    // Scope filtering: the plugin is scoped to Prod, so Other gets no links.
    assert!(
        core.resolve_plugin_links(&other.id, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        core.resolve_plugin_links(&other.id, Some(("res.partner", 1)))
            .await
            .unwrap()
            .is_empty()
    );

    // Ctrl+K listing: environment links of every environment, keyed by environment id.
    let all = core.resolve_all_plugin_links().await.unwrap();
    assert_eq!(
        all.get(&env.id)
            .map(|links| links.iter().map(|l| l.link_id.as_str()).collect::<Vec<_>>()),
        Some(vec!["instance", "erp"])
    );
    assert!(!all.contains_key(&other.id));

    // Turning the plugin off hides its links; changing links disables it and resets code_updates.
    core.set_plugin_enabled(&links_plugin.id, false)
        .await
        .unwrap();
    assert!(
        core.resolve_plugin_links(&env.id, None)
            .await
            .unwrap()
            .is_empty()
    );
    core.set_plugin_enabled(&links_plugin.id, true)
        .await
        .unwrap();
    core.set_plugin_code_updates(&links_plugin.id, true)
        .await
        .unwrap();
    let mut changed = links_draft();
    changed.id = Some(links_plugin.id.clone());
    changed.links.pop();
    let updated = core.save_plugin(changed).await.unwrap();
    assert!(!updated.enabled);
    assert!(!updated.code_updates);
    assert!(
        core.resolve_plugin_links(&env.id, None)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn one_unrenderable_link_does_not_hide_other_links_or_environments() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    // `{env.url}` may be plain http, but only to reach the environment's own host: extending the
    // host fails when rendered over http, while the other links and environments stay valid.
    let http_env = core
        .save_environment(support::draft("Legacy", "http://legacy.example.test"))
        .await
        .unwrap();
    let https_env = core
        .save_environment(support::draft("Healthy", "https://healthy.example.test"))
        .await
        .unwrap();

    let draft: PluginDraft = serde_json::from_value(json!({
        "name": "Mixed Links",
        "links": [
            { "id": "broken-on-http", "label": "Direct", "url": "{env.url}.proxy.example.test/web" },
            { "id": "direct", "label": "Open", "url": "{env.url}/web" },
            { "id": "always-https", "label": "Ops", "url": "https://ops.example.test/{env.database}" }
        ]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    // On the HTTP environment, the bad link is skipped without dropping the valid HTTPS link,
    // and the failure is recorded in the plugin's logs.
    let legacy_links = core.resolve_plugin_links(&http_env.id, None).await.unwrap();
    assert_eq!(legacy_links.len(), 2);
    assert_eq!(legacy_links[0].url, "http://legacy.example.test/web");
    assert_eq!(legacy_links[1].link_id, "always-https");
    let client = core
        .authenticate_client(
            &core
                .create_client(
                    "agent",
                    odx_core::ClientScope::All,
                    vec![odx_core::Capability::OdooRead],
                )
                .await
                .unwrap()
                .token,
        )
        .await
        .unwrap();
    let logs = core
        .run_tool(&client, "plugin_logs", json!({"id": plugin.id}))
        .await
        .unwrap();
    let logs_text = serde_json::to_string(&logs.data).unwrap();
    assert!(
        logs_text.contains("broken-on-http"),
        "expected link failure in plugin logs: {logs_text}"
    );

    // Across all environments, BOTH environments keep their valid links.
    let all = core.resolve_all_plugin_links().await.unwrap();
    assert_eq!(all[&http_env.id].len(), 2);
    assert_eq!(all[&https_env.id].len(), 3);
}
