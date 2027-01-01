use crate::support;
use odx_core::{ClientScope, PluginDraft, PluginPermission};
use serde_json::{Value, json};

fn facts_draft() -> PluginDraft {
    serde_json::from_value(json!({
        "name": "Ops Metadata",
        "html": "<p>Publishes metadata.</p>",
        "permissions": ["odoo:read"],
        "models": ["res.partner"],
        "placements": ["environment"],
        "environment_facts": [
            {"key": "version", "label": "Odoo version", "kind": "server_version"},
            {
                "key": "has-partners",
                "label": "Has partners",
                "kind": "exists",
                "model": "res.partner",
                "domain": []
            },
            {
                "key": "partner-count",
                "label": "Partners",
                "kind": "count",
                "model": "res.partner",
                "domain": [],
                "ttl_secs": 120
            },
            {
                "key": "first-partner",
                "label": "First partner",
                "kind": "field",
                "model": "res.partner",
                "domain": [],
                "field": "display_name",
                "order": "id asc"
            },
            {"key": "build", "label": "Build", "kind": "bridge"}
        ]
    }))
    .unwrap()
}

fn value_of<'a>(facts: &'a [odx_core::EnvironmentFactValue], key: &str) -> Option<&'a str> {
    facts
        .iter()
        .find(|fact| fact.key == key)
        .map(|fact| fact.value.as_str())
}

#[tokio::test]
async fn facts_compute_cache_expose_and_invalidate_on_reach_and_environment_changes() {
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

    // Validation limits through the public save path.
    let mut too_many = facts_draft();
    too_many.environment_facts = (0..=odx_core::MAX_PLUGIN_FACTS)
        .map(|i| odx_core::PluginEnvironmentFact {
            key: format!("fact-{i}"),
            label: "Fact".into(),
            ttl_secs: None,
            fact: odx_core::EnvironmentFactKind::ServerVersion,
        })
        .collect();
    assert!(core.save_plugin(too_many).await.is_err());
    let mut bad_ttl = facts_draft();
    bad_ttl.environment_facts[0].ttl_secs = Some(59);
    assert!(core.save_plugin(bad_ttl).await.is_err());
    let mut missing_permission = facts_draft();
    missing_permission.permissions = vec![PluginPermission::Storage];
    missing_permission.models.clear();
    assert!(core.save_plugin(missing_permission).await.is_err());

    let draft = facts_draft();
    let plugin = core.save_plugin(draft.clone()).await.unwrap();
    assert!(plugin.environment_facts.len() == 5);
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();

    // Declarative facts compute through the policed read pipeline; server_version needs no read permission.
    let facts = core.environment_facts(&env.id, false).await.unwrap();
    assert_eq!(value_of(&facts, "version"), Some("17.0"));
    assert_eq!(value_of(&facts, "has-partners"), Some("true"));
    assert_eq!(value_of(&facts, "partner-count"), Some("5"));
    assert_eq!(value_of(&facts, "first-partner"), Some("contact-base-a"));
    assert_eq!(
        value_of(&facts, "build"),
        None,
        "bridge facts need a report"
    );
    let queries = sim.counts.queries();
    assert_eq!(queries, 3, "exists + count + field reads");
    // Reads are audited as made for the plugin.
    let activity = core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap();
    let mut via_plugin = false;
    for event in &activity.events {
        if let Some(id) = event.request_id.clone()
            && let Some(details) = core.activity_details(id).await.unwrap()
            && let Some(request) = details.request
            && let Ok(value) = serde_json::from_str::<Value>(&request.text)
            && value["plugin"] == json!("Ops Metadata")
        {
            via_plugin = true;
        }
    }
    assert!(via_plugin, "fact reads name the plugin in Activity");

    // Cached: a second call within TTL does not touch Odoo again.
    let cached = core.environment_facts(&env.id, false).await.unwrap();
    assert_eq!(value_of(&cached, "partner-count"), Some("5"));
    assert_eq!(sim.counts.queries(), queries);

    // Bridge fact reported by the plugin joins the result and survives a refresh.
    let reported = core
        .report_plugin_fact(&plugin.id, &env.id, "build", "b-42")
        .await
        .unwrap();
    assert_eq!(reported.value, "b-42");
    assert_eq!(reported.plugin_name, "Ops Metadata");
    let reported_again = core
        .report_plugin_fact(&plugin.id, "Prod", "build", "b-43")
        .await
        .unwrap();
    assert_eq!(reported_again.value, "b-43");
    assert!(
        core.report_plugin_fact(&plugin.id, &env.id, "version", "nope")
            .await
            .is_err()
    );

    // Cached facts are grouped by environment id for the desktop list.
    let all = core.cached_environment_facts_all().await.unwrap();
    assert_eq!(all.get(&env.id).map(Vec::len), Some(5));

    // MCP `envs` and `whoami` expose cached facts under a stable `<slug>__<plugin_id>` namespace.
    let issued = core
        .create_client(
            "agent",
            ClientScope::All,
            vec![odx_core::Capability::OdooRead],
        )
        .await
        .unwrap();
    let client = core.authenticate_client(&issued.token).await.unwrap();
    let ns = format!("ops-metadata__{}", plugin.id);
    let envs = core.run_tool(&client, "envs", json!({})).await.unwrap();
    assert_eq!(envs.data[0]["facts"][&ns]["version"], json!("17.0"));
    assert_eq!(envs.data[0]["facts"][&ns]["build"], json!("b-43"));
    let who = core
        .run_tool(&client, "whoami", json!({"env": "Prod"}))
        .await
        .unwrap();
    assert_eq!(who.data["facts"][&ns]["partner-count"], json!("5"));
    assert_eq!(who.data["facts"][&ns]["build"], json!("b-43"));

    // Refresh recomputes declarative facts but keeps the bridge value.
    let before_refresh = sim.counts.queries();
    let refreshed = core.environment_facts(&env.id, true).await.unwrap();
    assert_eq!(value_of(&refreshed, "build"), Some("b-43"));
    assert_eq!(sim.counts.queries(), before_refresh + 3);

    // Changing the environment invalidates its cached facts.
    core.set_context(
        Some(&env.id),
        vec![odx_core::context::ContextEntry {
            name: "lang".into(),
            value: json!("en_US"),
            enabled: true,
        }],
    )
    .await
    .unwrap();
    assert!(
        !core
            .cached_environment_facts_all()
            .await
            .unwrap()
            .contains_key(&env.id)
    );
    let before_recompute = sim.counts.queries();
    let recomputed = core.environment_facts(&env.id, false).await.unwrap();
    assert_eq!(value_of(&recomputed, "partner-count"), Some("5"));
    assert_eq!(sim.counts.queries(), before_recompute + 3);

    // Changing environment_facts disables the plugin and resets code_updates.
    let mut changed = draft.clone();
    changed.id = Some(plugin.id.clone());
    changed.environment_facts.pop();
    let updated = core.save_plugin(changed).await.unwrap();
    assert!(!updated.enabled);
    assert!(!updated.code_updates);
    assert!(
        !core
            .cached_environment_facts_all()
            .await
            .unwrap()
            .contains_key(&env.id)
    );
    assert!(
        core.environment_facts(&env.id, false)
            .await
            .unwrap()
            .is_empty()
    );

    // Locking clears every cached fact.
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    let _ = core.environment_facts(&env.id, false).await.unwrap();
    core.lock().await;
    core.unlock("fictional master password").await.unwrap();
    assert!(
        core.cached_environment_facts_all()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn facts_enforce_policy_and_plugin_and_environment_scope() {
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
    let other = core
        .save_environment(support::draft_with_secret(
            "Other",
            &sim.url,
            "fixture-secret",
        ))
        .await
        .unwrap();

    let draft: PluginDraft = serde_json::from_value(json!({
        "name": "Scoped Facts",
        "html": "<p>Scoped facts.</p>",
        "permissions": ["odoo:read"],
        "models": ["res.partner"],
        "placements": ["environment"],
        "environments": ["Prod"],
        "environment_facts": [
            {"key": "version", "label": "Odoo version", "kind": "server_version"},
            {
                "key": "partner-count",
                "label": "Partners",
                "kind": "count",
                "model": "res.partner",
                "domain": []
            },
            {"key": "build", "label": "Build", "kind": "bridge"}
        ]
    }))
    .unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    // Out of the plugin's environment scope: no facts computed or reported.
    assert!(
        core.environment_facts(&other.id, false)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        core.report_plugin_fact(&plugin.id, &other.id, "build", "x")
            .await
            .is_err()
    );

    // Blocking reads of res.partner suppresses its declarative facts; server_version still works.
    let rule = core
        .save_rule(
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
    let facts = core.environment_facts(&env.id, true).await.unwrap();
    assert_eq!(value_of(&facts, "version"), Some("17.0"));
    assert_eq!(value_of(&facts, "partner-count"), None);
    assert_eq!(sim.counts.queries(), 0, "the blocked read is never sent");

    // Failed declarative facts are negatively cached: a second non-refresh call does not re-attempt
    // them (and does not emit additional denied Activity events).
    let events_before = core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap()
        .events
        .len();
    let cached_again = core.environment_facts(&env.id, false).await.unwrap();
    assert_eq!(value_of(&cached_again, "partner-count"), None);
    let events_after = core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap()
        .events
        .len();
    assert_eq!(events_after, events_before, "negative cache avoids retry");

    // Deleting the blocking rule clears the fact cache so the next non-refresh read succeeds.
    core.delete_rule(&rule.rule.id).await.unwrap();
    let unblocked = core.environment_facts(&env.id, false).await.unwrap();
    assert_eq!(value_of(&unblocked, "partner-count"), Some("5"));

    // Reporting a non-bridge fact or an unknown key is refused.
    assert!(
        core.report_plugin_fact(&plugin.id, &env.id, "version", "x")
            .await
            .is_err()
    );
    assert!(
        core.report_plugin_fact(&plugin.id, &env.id, "missing", "x")
            .await
            .is_err()
    );
    assert!(
        core.report_plugin_fact(&plugin.id, &env.id, "build", &"x".repeat(201))
            .await
            .is_err()
    );
}

/// Rules of one plugin reach the reads of every other one, so their facts cannot outlive a change of those rules.
#[tokio::test]
async fn changing_a_plugin_with_rules_forgets_the_facts_of_the_others() {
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
    let facts = core.save_plugin(facts_draft()).await.unwrap();
    core.set_plugin_enabled(&facts.id, true).await.unwrap();
    let partners = async || {
        let facts = core.environment_facts(&env.id, false).await.unwrap();
        value_of(&facts, "partner-count").map(str::to_owned)
    };
    assert_eq!(partners().await.as_deref(), Some("5"));

    // A plugin without rules changes nothing the others read.
    let queries = sim.counts.queries();
    let plain: PluginDraft =
        serde_json::from_value(json!({"name": "Plain", "html": "<p/>"})).unwrap();
    let plain = core.save_plugin(plain).await.unwrap();
    core.set_plugin_enabled(&plain.id, true).await.unwrap();
    core.delete_plugin(&plain.id).await.unwrap();
    partners().await;
    assert_eq!(sim.counts.queries(), queries, "still cached");

    // Turning a rule pack on is a change of rules already; the plugin going away is one too.
    let guard: PluginDraft = serde_json::from_value(json!({
        "name": "Guard", "permissions": ["rules"],
        "rule_packs": [{"id": "no-reads", "name": "No partner reads", "description": "Blocks reads.", "rules": [{
            "action": "block", "name": "No partner reads", "operations": ["read"], "method": "all", "kind": "method",
            "model_selector": {"kind": "exact", "value": "res.partner"}
        }]}]
    }))
    .unwrap();
    let guard = core.save_plugin(guard).await.unwrap();
    core.set_plugin_enabled(&guard.id, true).await.unwrap();
    core.set_rule_pack_enabled(&guard.id, "no-reads", None, true)
        .await
        .unwrap();
    assert_eq!(partners().await, None, "blocked");
    core.set_plugin_enabled(&guard.id, false).await.unwrap();
    assert_eq!(partners().await.as_deref(), Some("5"), "turned off");
    core.set_plugin_enabled(&guard.id, true).await.unwrap();
    assert_eq!(partners().await, None, "its pack is back on");
    core.delete_plugin(&guard.id).await.unwrap();
    assert_eq!(partners().await.as_deref(), Some("5"), "deleted");

    // Context rules: turning them on, and saving over them, which turns the plugin off.
    let context = |lang: &str| -> PluginDraft {
        serde_json::from_value(json!({
            "name": "Language", "permissions": ["context_rules"],
            "context_rules": [{"id": "lang", "set": {"lang": lang}}]
        }))
        .unwrap()
    };
    let language = core.save_plugin(context("es_ES")).await.unwrap();
    let mut queries = sim.counts.queries();
    let mut asked_again = async |why: &str| {
        partners().await;
        let now = sim.counts.queries();
        assert!(now > queries, "{why}");
        queries = now;
    };
    core.set_plugin_enabled(&language.id, true).await.unwrap();
    asked_again("turned on").await;
    let mut changed = context("fr_FR");
    changed.id = Some(language.id.clone());
    assert!(!core.save_plugin(changed).await.unwrap().enabled);
    asked_again("saved over").await;
}
