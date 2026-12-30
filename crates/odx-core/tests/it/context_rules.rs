//! Integration tests for plugin context rules: precedence, denylist, disabled context keys,
//! environment/model/method scoping, cleanup on disable and Activity recording.
use crate::{flow, support};
use odx_core::{ActivityFilter, Plugin, PluginDraft, RuleDraft, WriteMode, context::ContextEntry};
use serde_json::{Value, json};

fn entry(name: &str, value: Value, enabled: bool) -> ContextEntry {
    ContextEntry {
        name: name.into(),
        value,
        enabled,
    }
}

async fn save_context_plugin(
    core: &std::sync::Arc<odx_core::Core>,
    name: &str,
    environments: &[&str],
    rules: Value,
) -> Plugin {
    let draft: PluginDraft = serde_json::from_value(json!({
        "name": name,
        "html": "<p>context rules</p>",
        "permissions": ["context_rules"],
        "environments": environments,
        "context_rules": rules
    }))
    .unwrap();
    core.save_plugin(draft).await.unwrap()
}

async fn search_context(
    core: &std::sync::Arc<odx_core::Core>,
    client: &odx_core::ClientIdentity,
    env: &str,
    model: &str,
    method: &str,
    context: Value,
) -> Value {
    let tool = if method == "search_read" {
        "search_read"
    } else {
        "search_count"
    };
    let mut args = json!({"env": env, "model": model, "context": context});
    if tool == "search_read" {
        args["limit"] = json!(1);
    }
    let out = core.run_tool(client, tool, args).await.unwrap();
    if tool == "search_read" {
        out.data[0]["context"].clone()
    } else {
        // search_count does not echo context; verify via the simulator's last recorded call.
        json!({})
    }
}

async fn last_call_context(sim: &support::Simulator) -> Value {
    let calls = sim.counts.calls();
    let last = calls.last().unwrap();
    last.get(6)
        .and_then(|kw| kw.get("context"))
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn context_rule_precedence_is_global_environment_plugin_call_and_respects_disabled_context() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let a = core
        .save_environment(support::draft("A", &sim.url))
        .await
        .unwrap();
    let b = core
        .save_environment(support::draft("B", &sim.url))
        .await
        .unwrap();
    core.set_context(
        None,
        vec![
            entry("lang", json!("global"), true),
            entry("keep", json!("global-keep"), true),
            entry("drop_global", json!("gone"), true),
            entry("call_removed", json!("gone"), true),
            entry("plugin_off", json!("global"), true),
        ],
    )
    .await
    .unwrap();
    core.set_context(
        Some(&a.id),
        vec![
            entry("lang", json!("environment"), true),
            entry("env_only", json!(1), true),
            entry("plugin_off", json!("environment"), true),
        ],
    )
    .await
    .unwrap();
    // B explicitly disables lang in its own context.
    core.set_context(
        Some(&b.id),
        vec![
            entry("lang", json!("disabled-in-b"), false),
            entry("b_only", json!(2), true),
        ],
    )
    .await
    .unwrap();

    let plugin = save_context_plugin(
        &core,
        "Context Defaults",
        &[],
        json!([{
            "id": "defaults",
            "set": {
                "lang": "plugin",
                "plugin_key": "from-plugin",
                "plugin_off": "plugin",
                "tz": "PluginZone"
            },
            "unset": ["env_only", "drop_global", "call_removed"]
        }]),
    )
    .await;
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    let client = flow::client(&core).await;

    // global -> environment -> plugin (no explicit call)
    let context =
        search_context(&core, &client, "A", "res.partner", "search_read", json!({})).await;
    assert_eq!(
        context,
        json!({
            "lang": "plugin",
            "keep": "global-keep",
            "plugin_key": "from-plugin",
            "plugin_off": "plugin",
            "tz": "PluginZone"
        })
    );

    // Explicit call always wins over plugin set and unset.
    let explicit = json!({
        "lang": "call",
        "tz": "CallTz",
        "env_only": "call-restored",
        "drop_global": "call-restored",
        "call_removed": "call-restored"
    });
    let context = search_context(
        &core,
        &client,
        "A",
        "res.partner",
        "search_read",
        explicit.clone(),
    )
    .await;
    assert_eq!(
        context,
        json!({
            "lang": "call",
            "keep": "global-keep",
            "plugin_key": "from-plugin",
            "plugin_off": "plugin",
            "tz": "CallTz",
            "env_only": "call-restored",
            "drop_global": "call-restored",
            "call_removed": "call-restored"
        })
    );

    // Environment B disabled lang: the plugin must not inject it, while the global value remains
    // (existing disabled-entry semantics) and an explicit call still overrides everything.
    let context =
        search_context(&core, &client, "B", "res.partner", "search_read", json!({})).await;
    assert_eq!(
        context,
        json!({
            "lang": "global",
            "keep": "global-keep",
            "plugin_key": "from-plugin",
            "plugin_off": "plugin",
            "tz": "PluginZone",
            "b_only": 2
        })
    );
    let context = search_context(
        &core,
        &client,
        "B",
        "res.partner",
        "search_read",
        json!({"lang": "call"}),
    )
    .await;
    assert_eq!(context["lang"], json!("call"));
}

#[tokio::test]
async fn context_rules_scope_environment_model_method_and_cleanup_on_disable() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let a = core
        .save_environment(support::draft("A", &sim.url))
        .await
        .unwrap();
    let _b = core
        .save_environment(support::draft("B", &sim.url))
        .await
        .unwrap();
    let client = flow::client(&core).await;

    // Rule environments must stay within the plugin's scope (resolved ids or names).
    let out_of_scope: PluginDraft = serde_json::from_value(json!({
        "name": "Out Of Scope",
        "html": "<p>rules</p>",
        "permissions": ["context_rules"],
        "environments": ["A"],
        "context_rules": [{
            "id": "other-env",
            "environments": ["B"],
            "set": {"lang": "es_ES"}
        }]
    }))
    .unwrap();
    assert!(core.save_plugin(out_of_scope).await.is_err());
    let in_scope: PluginDraft = serde_json::from_value(json!({
        "name": "In Scope By Id",
        "html": "<p>rules</p>",
        "permissions": ["context_rules"],
        "environments": ["A"],
        "context_rules": [{
            "id": "by-id",
            "environments": [a.id.clone()],
            "set": {"by_id_scope": "yes"}
        }]
    }))
    .unwrap();
    let in_scope = core.save_plugin(in_scope).await.unwrap();
    assert_eq!(in_scope.context_rules[0].environments, [a.id]);
    core.delete_plugin(&in_scope.id).await.unwrap();

    let scoped_plugin = save_context_plugin(
        &core,
        "Scoped Rules",
        &[],
        json!([
            {
                "id": "only-a-partner-search",
                "environments": ["A"],
                "model": "res.partner",
                "method": "search_read",
                "set": {"scoped": "yes"}
            },
            {
                "id": "only-b",
                "environments": ["B"],
                "set": {"b_rule": "yes"}
            }
        ]),
    )
    .await;
    core.set_plugin_enabled(&scoped_plugin.id, true)
        .await
        .unwrap();

    let a_partner =
        search_context(&core, &client, "A", "res.partner", "search_read", json!({})).await;
    assert_eq!(a_partner["scoped"], json!("yes"));
    assert!(a_partner.get("b_rule").is_none());

    // Method filter: search_count on res.partner in A has no scoped key.
    let _ = search_context(
        &core,
        &client,
        "A",
        "res.partner",
        "search_count",
        json!({}),
    )
    .await;
    let count_context = last_call_context(&sim).await;
    assert!(count_context.get("scoped").is_none());

    // Model filter: sale.order search_read in A has no scoped key.
    let sale = search_context(&core, &client, "A", "sale.order", "search_read", json!({})).await;
    assert!(sale.get("scoped").is_none());

    // Environment filter: B gets only its own rule.
    let b_partner =
        search_context(&core, &client, "B", "res.partner", "search_read", json!({})).await;
    assert_eq!(b_partner["b_rule"], json!("yes"));
    assert!(b_partner.get("scoped").is_none());

    // Plugin-level environment scope stays inside A even for a rule without environments.
    let env_plugin = save_context_plugin(
        &core,
        "A Only",
        &["A"],
        json!([{"id": "all-a", "set": {"a_only_plugin": "yes"}}]),
    )
    .await;
    core.set_plugin_enabled(&env_plugin.id, true).await.unwrap();
    let a_ctx = search_context(&core, &client, "A", "sale.order", "search_read", json!({})).await;
    assert_eq!(a_ctx["a_only_plugin"], json!("yes"));
    let b_ctx = search_context(&core, &client, "B", "sale.order", "search_read", json!({})).await;
    assert!(b_ctx.get("a_only_plugin").is_none());

    // Disabling the plugin stops its rules immediately.
    core.set_plugin_enabled(&env_plugin.id, false)
        .await
        .unwrap();
    let a_ctx = search_context(&core, &client, "A", "sale.order", "search_read", json!({})).await;
    assert!(a_ctx.get("a_only_plugin").is_none());

    // Changing context_rules or removing the permission turns the plugin off and clears code_updates.
    core.set_plugin_enabled(&env_plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&env_plugin.id, true)
        .await
        .unwrap();
    let changed = core
        .save_plugin(
            serde_json::from_value(json!({
                "id": env_plugin.id,
                "name": "A Only",
                "html": "<p>context rules</p>",
                "permissions": ["context_rules"],
                "environments": ["A"],
                "context_rules": [{"id": "all-a", "set": {"a_only_plugin": "changed"}}]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(!changed.enabled);
    assert!(!changed.code_updates);

    core.set_plugin_enabled(&env_plugin.id, true).await.unwrap();
    core.set_plugin_code_updates(&env_plugin.id, true)
        .await
        .unwrap();
    let removed_permission = core
        .save_plugin(
            serde_json::from_value(json!({
                "id": env_plugin.id,
                "name": "A Only",
                "html": "<p>context rules</p>"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(!removed_permission.enabled);
    assert!(!removed_permission.code_updates);
    assert!(removed_permission.context_rules.is_empty());

    // Deleting the plugin also removes its rules.
    let ctx = search_context(&core, &client, "B", "res.partner", "search_read", json!({})).await;
    assert_eq!(ctx["b_rule"], json!("yes"));
    core.delete_plugin(&scoped_plugin.id).await.unwrap();
    let ctx = search_context(&core, &client, "B", "res.partner", "search_read", json!({})).await;
    assert!(ctx.get("b_rule").is_none());
}

#[tokio::test]
async fn context_rules_reject_security_keys_at_manifest_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    for (kind, rules) in [
        ("set", json!([{"id": "r", "set": {"active_test": false}}])),
        ("set-case", json!([{"id": "r", "set": {"Sudo": true}}])),
        ("set-uid", json!([{"id": "r", "set": {"uid": 1}}])),
        (
            "set-company",
            json!([{"id": "r", "set": {"allowed_company_ids": [1]}}]),
        ),
        ("unset", json!([{"id": "r", "unset": ["active_test"]}])),
        ("unset-case", json!([{"id": "r", "unset": ["SUPERUSER"]}])),
        (
            "unset-force-company",
            json!([{"id": "r", "unset": ["force_company"]}]),
        ),
    ] {
        let draft: Result<PluginDraft, _> = serde_json::from_value(json!({
            "name": format!("Denied {kind}"),
            "html": "<p>rules</p>",
            "permissions": ["context_rules"],
            "context_rules": rules
        }));
        assert!(core.save_plugin(draft.unwrap()).await.is_err(), "{kind}");
    }
    // Permission and declared rules must match.
    let no_permission: PluginDraft = serde_json::from_value(json!({
        "name": "No permission",
        "html": "<p>rules</p>",
        "context_rules": [{"id": "r", "set": {"lang": "es_ES"}}]
    }))
    .unwrap();
    assert!(core.save_plugin(no_permission).await.is_err());
    let no_rules: PluginDraft = serde_json::from_value(json!({
        "name": "No rules",
        "html": "<p>rules</p>",
        "permissions": ["context_rules"]
    }))
    .unwrap();
    assert!(core.save_plugin(no_rules).await.is_err());
}

#[tokio::test]
async fn final_transformed_context_is_used_for_policy_writes_and_recorded_in_activity() {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft("A", &sim.url))
        .await
        .unwrap();
    core.set_context(None, vec![entry("removed", json!("global"), true)])
        .await
        .unwrap();
    let plugin = save_context_plugin(
        &core,
        "Audit Context",
        &[],
        json!([{
            "id": "audit",
            "set": {"plugin_flag": true, "lang": "es_ES"},
            "unset": ["removed"]
        }]),
    )
    .await;
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    let client = flow::client(&core).await;

    // Read: simulator and Activity both see the transformed context.
    let rows = core
        .run_tool(
            &client,
            "search_read",
            json!({"env": "A", "model": "res.partner", "limit": 1}),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.data[0]["context"],
        json!({"plugin_flag": true, "lang": "es_ES"})
    );
    let page = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let read_event = page
        .events
        .iter()
        .find(|e| e.operation == "search_read:res.partner" && e.outcome == "succeeded")
        .unwrap();
    let details = core
        .activity_details(read_event.request_id.clone().unwrap())
        .await
        .unwrap()
        .unwrap();
    let request: Value = serde_json::from_str(&details.request.unwrap().text).unwrap();
    assert_eq!(
        request["kwargs"]["context"],
        json!({"plugin_flag": true, "lang": "es_ES"})
    );

    // An auto-approval rule matching the transformed context is used by dry_run and write submission.
    let rule: RuleDraft = serde_json::from_value(json!({
        "action": "approve",
        "scope": {"kind": "environment"},
        "environment_id": env.id,
        "model": "res.partner",
        "method": "write",
        "kind": "method",
        "context": {"plugin_flag": true, "lang": "es_ES"},
        "max_records": 1
    }))
    .unwrap();
    core.save_rule(rule).await.unwrap();
    core.set_write_mode(&env.id, WriteMode::Approval, None)
        .await
        .unwrap();
    let dry = core
        .run_tool(
            &client,
            "write",
            json!({
                "env": "A",
                "model": "res.partner",
                "ids": [1],
                "values": {"name": "x"},
                "dry_run": true
            }),
        )
        .await
        .unwrap();
    assert_eq!(dry.data["authorization"], json!("rule"));

    let written = core
        .run_tool(
            &client,
            "write",
            json!({
                "env": "A",
                "model": "res.partner",
                "ids": [1],
                "values": {"name": "x"},
                "wait_approval": false
            }),
        )
        .await
        .unwrap();
    assert_eq!(written.data, json!(true));
    assert_eq!(sim.counts.writes(), 1);
    let calls = sim.counts.calls();
    let write_call = calls
        .iter()
        .rev()
        .find(|args| args.get(4) == Some(&json!("write")))
        .unwrap();
    assert_eq!(
        write_call[6]["context"],
        json!({"plugin_flag": true, "lang": "es_ES"})
    );

    let page = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let write_event = page
        .events
        .iter()
        .find(|e| e.operation == "write:res.partner" && e.outcome == "succeeded")
        .unwrap();
    let details = core
        .activity_details(write_event.request_id.clone().unwrap())
        .await
        .unwrap()
        .unwrap();
    let request: Value = serde_json::from_str(&details.request.unwrap().text).unwrap();
    assert_eq!(
        request["kwargs"]["context"],
        json!({"plugin_flag": true, "lang": "es_ES"})
    );
}

#[tokio::test]
async fn context_rules_and_effective_context_block_default_relational_deletes() {
    let sim = support::simulator().await;
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft("A", &sim.url))
        .await
        .unwrap();
    core.set_write_mode(&env.id, WriteMode::Permanent, None)
        .await
        .unwrap();
    let client = flow::client(&core).await;

    // Saving a plugin with default_* or relational delete commands in context_rules is rejected.
    let bad_default: PluginDraft = serde_json::from_value(json!({
        "name": "Bad Default",
        "permissions": ["context_rules"],
        "context_rules": [{
            "id": "wipe-lines",
            "set": { "default_line_ids": [[5, 0, 0]] }
        }]
    }))
    .unwrap();
    assert!(core.save_plugin(bad_default).await.is_err());

    // Even if relational delete commands enter effective_context (e.g. via environment context),
    // dry_run and create refuse to send them.
    core.set_context(
        Some(&env.id),
        vec![entry("default_line_ids", json!([[5, 0, 0]]), true)],
    )
    .await
    .unwrap();
    for args in [
        json!({"env": "A", "model": "res.partner", "values": {"name": "x"}, "dry_run": true}),
        json!({"env": "A", "model": "res.partner", "values": {"name": "x"}, "wait_approval": false}),
    ] {
        let err = core.run_tool(&client, "create", args).await.unwrap_err();
        assert!(
            err.message.contains("relational delete"),
            "unexpected error: {}",
            err.message
        );
    }
    assert_eq!(sim.counts.writes(), 0);
}
