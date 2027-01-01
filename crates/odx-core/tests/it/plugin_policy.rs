//! What plugins add to the policy: who may change an active rule pack, which rule and context an answer,
//! a confirmation and Activity name, and what happens when a plugin changes while its work is running.
use crate::{flow, support};
use odx_core::{
    ActivityFilter, AuditDetails, Capability, ClientIdentity, ClientScope, Core, Plugin,
    PluginDraft, ShellCall, WriteMode, context::ContextEntry,
};
use serde_json::{Map, Value, json};
use std::{sync::Arc, time::Duration};

struct Fixture {
    sim: support::Simulator,
    core: Arc<Core>,
    env: String,
    client: ClientIdentity,
    _tmp: tempfile::TempDir,
}

async fn fixture(mode: WriteMode) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft_with_secret("A", &sim.url, "fixture-secret"))
        .await
        .unwrap()
        .id;
    core.set_write_mode(&env, mode, None).await.unwrap();
    let client = flow::client(&core).await;
    Fixture {
        sim,
        core,
        env,
        client,
        _tmp: tmp,
    }
}

fn guard() -> Value {
    json!({
        "name": "Guard",
        "permissions": ["rules"],
        "rule_packs": [
            {"id": "no-delete", "name": "No deletes", "rules": [{
                "action": "block", "name": "Keep partners", "operations": ["delete"],
                "model_selector": {"kind": "exact", "value": "res.partner"}
            }]},
            {"id": "names", "name": "Names", "rules": [{
                "action": "approve", "name": "Partner names", "model": "res.partner",
                "method": "write", "kind": "fields", "fields": ["name"], "max_records": 5
            }]}
        ]
    })
}

/// Saved by the user and turned on, with `packs` active everywhere.
async fn install(core: &Core, draft: Value, packs: &[&str]) -> Plugin {
    let draft: PluginDraft = serde_json::from_value(draft).unwrap();
    let plugin = core.save_plugin(draft).await.unwrap();
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    for pack in packs {
        core.set_rule_pack_enabled(&plugin.id, pack, None, true)
            .await
            .unwrap();
    }
    plugin
}

async fn context_plugin(core: &Core) -> Plugin {
    install(
        core,
        json!({"name": "Language", "permissions": ["context_rules"],
               "context_rules": [{"id": "spanish", "set": {"lang": "es_ES"}}]}),
        &[],
    )
    .await
}

fn with(mut value: Value, key: &str, part: Value) -> Value {
    value[key] = part;
    value
}

fn shell_write(env: &str, method: &str, args: Value, confirmed: bool) -> ShellCall {
    ShellCall {
        environment_id: env.into(),
        model: "res.partner".into(),
        method: method.into(),
        args: args.as_array().cloned().unwrap(),
        kwargs: Map::new(),
        context: Map::new(),
        confirmed,
        client_id: None,
        client_revision: None,
    }
}

/// The details of the latest event of `operation` that ended as `outcome`.
async fn recorded(core: &Core, operation: &str, outcome: &str) -> AuditDetails {
    let event = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap()
        .events
        .into_iter()
        .find(|e| e.operation == operation && e.outcome == outcome)
        .unwrap();
    core.activity_details(event.request_id.unwrap())
        .await
        .unwrap()
        .unwrap()
}

async fn wait_in_flight(sim: &support::Simulator, calls: usize) {
    for _ in 0..500 {
        if sim.counts.in_flight("base-a") == calls {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{} calls in flight", sim.counts.in_flight("base-a"));
}

const DELETE: &str = r#"rule "Keep partners" (pack "No deletes" of plugin "Guard")"#;

#[tokio::test]
async fn a_client_cannot_touch_a_plugin_whose_pack_is_on() {
    let f = fixture(WriteMode::Permanent).await;
    // The window's author name gives a client nothing.
    let issued = f
        .core
        .create_client(
            "user",
            ClientScope::All,
            vec![Capability::OdooRead, Capability::OdooWriteRequest],
        )
        .await
        .unwrap();
    let impostor = f.core.authenticate_client(&issued.token).await.unwrap();
    let first = install(&f.core, guard(), &[]).await;
    let packs = guard()["rule_packs"].clone();
    // An earlier version without the block, to restore later.
    let weak = with(guard(), "rule_packs", json!([packs[1]]));
    f.core
        .save_plugin(serde_json::from_value(with(weak.clone(), "id", json!(first.id))).unwrap())
        .await
        .unwrap();
    let plugin = f
        .core
        .save_plugin(serde_json::from_value(with(guard(), "id", json!(first.id))).unwrap())
        .await
        .unwrap();
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    f.core
        .set_rule_pack_enabled(&plugin.id, "no-delete", Some(&f.env), true)
        .await
        .unwrap();
    let old = f.core.plugin_revisions(&plugin.id).await.unwrap()[0].updated_at;

    let same = with(guard(), "id", json!(plugin.id));
    for client in [&f.client, &impostor] {
        for (tool, args) in [
            ("plugin_save", with(weak.clone(), "id", json!(plugin.id))),
            // Dropping the permission, narrowing it to no environment here or changing its code.
            (
                "plugin_save",
                json!({"id": plugin.id, "name": "Guard", "html": "<p>x</p>"}),
            ),
            ("plugin_save", with(same.clone(), "html", json!("<p>x</p>"))),
            ("plugin_restore", json!({"id": plugin.id, "revision": old})),
            ("plugin_delete", json!({"id": plugin.id})),
        ] {
            let error = f.core.run_tool(client, tool, args).await.unwrap_err();
            assert!(
                error.message.contains("ask the user to edit it in Odx"),
                "{tool}: {}",
                error.message
            );
        }
    }
    // A new name changes nothing it enforces.
    f.core
        .run_tool(
            &f.client,
            "plugin_save",
            with(same.clone(), "name", json!("Guard 2")),
        )
        .await
        .unwrap();
    let delete = json!({"env": "A", "model": "res.partner", "ids": [1]});
    let error = f
        .core
        .run_tool(&f.client, "unlink", delete.clone())
        .await
        .unwrap_err();
    assert!(
        error.message.contains(r#"of plugin "Guard 2""#),
        "{}",
        error.message
    );
    assert_eq!(f.sim.counts.writes(), 0);

    // The window may, and so may the client once the user turned the pack off.
    f.core
        .set_rule_pack_enabled(&plugin.id, "no-delete", Some(&f.env), false)
        .await
        .unwrap();
    f.core
        .run_tool(&f.client, "plugin_delete", json!({"id": plugin.id}))
        .await
        .unwrap();
    let again = install(&f.core, guard(), &["no-delete"]).await;
    f.core
        .restore_plugin_revision(&again.id, "none", None)
        .await
        .unwrap_err();
    f.core.delete_plugin(&again.id).await.unwrap();
}

#[tokio::test]
async fn turning_a_changed_plugin_on_again_does_not_bring_its_changed_packs_back() {
    let f = fixture(WriteMode::Approval).await;
    let plugin = install(&f.core, guard(), &["no-delete", "names"]).await;
    f.core.set_plugin_enabled(&plugin.id, false).await.unwrap();

    // Off, an agent may edit it: it widens the approval and leaves the block alone.
    let mut packs = guard()["rule_packs"].clone();
    packs[1]["rules"][0]["fields"] = json!(["name", "email"]);
    let args = with(
        with(guard(), "id", json!(plugin.id)),
        "rule_packs",
        packs.clone(),
    );
    f.core
        .run_tool(&f.client, "plugin_save", args)
        .await
        .unwrap();
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();

    let active: Vec<_> = f
        .core
        .rule_packs(None)
        .await
        .unwrap()
        .into_iter()
        .map(|view| (view.pack.id, view.enabled_global))
        .collect();
    assert_eq!(
        active,
        [("no-delete".to_owned(), true), ("names".to_owned(), false)]
    );
    let write = json!({"env": "A", "model": "res.partner", "ids": [1], "values": {"email": "x"}});
    let (call, pending) = flow::queue(&f.core, &f.client, "write", write).await;
    f.core.decide(&pending.id, false).await.unwrap();
    assert_eq!(flow::error_code(call).await, "approval_rejected");

    // A pack that went away does not come back with its old id either.
    let mut without = with(guard(), "id", json!(plugin.id));
    without["rule_packs"].as_array_mut().unwrap().remove(0);
    f.core
        .save_plugin(serde_json::from_value(without).unwrap())
        .await
        .unwrap();
    f.core
        .save_plugin(serde_json::from_value(with(guard(), "id", json!(plugin.id))).unwrap())
        .await
        .unwrap();
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    assert!(f.core.rules(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_pending_approval_is_not_sent_under_other_rules() {
    let f = fixture(WriteMode::Approval).await;
    let plugin = install(&f.core, guard(), &[]).await;
    let write = json!({"env": "A", "model": "res.partner", "ids": [1], "values": {"name": "x"}});

    // Approved by a pack, then the plugin goes away while the login is still running.
    f.core
        .set_rule_pack_enabled(&plugin.id, "names", None, true)
        .await
        .unwrap();
    f.sim.counts.pause_next_login();
    let call = {
        let (core, client, write) = (f.core.clone(), f.client.clone(), write.clone());
        tokio::spawn(async move { core.run_tool(&client, "write", write).await })
    };
    f.sim.counts.wait_for_login().await;
    f.core.set_plugin_enabled(&plugin.id, false).await.unwrap();
    f.sim.counts.release_login();
    assert!(call.await.unwrap().is_err());
    assert_eq!(f.sim.counts.writes(), 0);

    // Waiting for the user while a block is turned on: approving it must not send it.
    let delete = json!({"env": "A", "model": "res.partner", "ids": [1]});
    let (call, pending) = flow::queue(&f.core, &f.client, "unlink", delete).await;
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    f.core
        .set_rule_pack_enabled(&plugin.id, "no-delete", None, true)
        .await
        .unwrap();
    let _ = f.core.decide(&pending.id, true).await;
    assert!(call.await.unwrap().is_err());
    assert_eq!(f.sim.counts.writes(), 0);
}

#[tokio::test]
async fn packs_and_context_rules_reach_every_way_to_write() {
    let f = fixture(WriteMode::Permanent).await;
    install(&f.core, guard(), &["no-delete"]).await;
    context_plugin(&f.core).await;
    let page = install(
        &f.core,
        json!({"name": "Page", "html": "<p>x</p>", "placements": ["page"],
               "permissions": ["odoo:read", "odoo:write"], "models": ["res.partner"]}),
        &[],
    )
    .await;
    let sent_context = || {
        let calls = f.sim.counts.calls();
        calls.last().unwrap()[6]["context"].clone()
    };

    // batch_write
    let batch = f
        .core
        .run_tool(
            &f.client,
            "batch_write",
            json!({"env": "A", "wait_approval": true, "operations": [
                {"op": "write", "model": "res.partner", "ids": [1], "values": {"name": "x"}},
                {"op": "unlink", "model": "res.partner", "ids": [1]}
            ]}),
        )
        .await
        .unwrap();
    assert_eq!(
        batch.data["summary"],
        json!({"executed": 1, "pending": 0, "failed": 1})
    );
    assert!(batch.data.to_string().contains("Keep partners"));
    assert_eq!(sent_context(), json!({"lang": "es_ES"}));
    let details = recorded(&f.core, "write:res.partner", "succeeded").await;
    assert_eq!(details.context_rules, ["Language/spanish"]);
    let details = recorded(&f.core, "unlink:res.partner", "denied").await;
    let trace = &details.policy_rules.unwrap()[0];
    assert_eq!(trace.name.as_deref(), Some("Keep partners"));
    assert_eq!(trace.pack.as_deref(), Some("No deletes"));
    assert_eq!(trace.plugin.as_deref(), Some("Guard"));

    // The Terminal, then a plugin's page: both show what will be sent before asking.
    for via_page in [false, true] {
        let run = async |method: &str, args: Value, confirmed: bool| {
            let call = shell_write(&f.env, method, args, confirmed);
            if via_page {
                f.core.plugin_write(&page.id, call).await
            } else {
                f.core.shell_call(call).await
            }
        };
        let before = f.sim.counts.writes();
        let asked = run("write", json!([[1], {"name": "y"}]), false)
            .await
            .unwrap_err();
        assert_eq!(asked.code, "confirmation_required");
        assert_eq!(asked.ui_code, Some("confirmation_required"));
        assert_eq!(
            asked.ui_params,
            json!({"context": r#"{"lang":"es_ES"}"#, "context_rules": "Language/spanish"})
        );
        assert_eq!(f.sim.counts.writes(), before);
        run("write", json!([[1], {"name": "y"}]), true)
            .await
            .unwrap();
        assert_eq!(f.sim.counts.writes(), before + 1);
        assert_eq!(sent_context(), json!({"lang": "es_ES"}));
        let details = recorded(&f.core, "write:res.partner", "succeeded").await;
        assert_eq!(details.context_rules, ["Language/spanish"]);

        let blocked = run("unlink", json!([[1]]), true).await.unwrap_err();
        assert_eq!(blocked.message, format!("operation blocked: {DELETE}"));
        assert_eq!(blocked.ui_code, Some("app.rule_denied"));
        assert_eq!(
            blocked.ui_params["rule"],
            "Keep partners · No deletes · Guard"
        );
        assert_eq!(f.sim.counts.writes(), before + 1);
    }

    // Asking what a confirmation would show runs nothing, a read included.
    let queries = f.sim.counts.queries();
    let read = shell_write(&f.env, "search_count", json!([[]]), false);
    let error = f.core.plugin_write(&page.id, read).await.unwrap_err();
    assert_eq!(error.code, "invalid_arguments");
    assert_eq!(f.sim.counts.queries(), queries);
}

#[tokio::test]
async fn dry_run_says_which_rule_blocks_or_would_approve_with_another_context() {
    let f = fixture(WriteMode::Approval).await;
    install(&f.core, guard(), &["no-delete", "names"]).await;
    let dry = async |tool: &str, args: Value| {
        f.core
            .run_tool(&f.client, tool, with(args, "dry_run", json!(true)))
            .await
            .unwrap()
            .data
    };
    let write = json!({"env": "A", "model": "res.partner", "ids": [1], "values": {"name": "x"}});
    let delete = json!({"env": "A", "model": "res.partner", "ids": [1]});
    let blocked = dry("unlink", delete).await;
    assert_eq!(blocked["authorization"], "blocked");
    assert_eq!(blocked["reason"], format!("blocked by {DELETE}"));
    let ruled = dry("write", write.clone()).await;
    assert_eq!(ruled["authorization"], "rule");
    assert!(ruled.get("reason").is_none());

    let language = context_plugin(&f.core).await;
    let other = dry("write", write.clone()).await;
    assert_eq!(other["authorization"], "approval");
    assert_eq!(
        other["reason"],
        r#"rule "Partner names" (pack "Names" of plugin "Guard") would approve this, but it needs the context {} and the call has {"lang":"es_ES"}"#
    );
    // What no rule covers in any context gives no such hint.
    let email = with(write.clone(), "values", json!({"email": "x"}));
    assert!(dry("write", email).await.get("reason").is_none());

    // A key the user turned off for every connection is not brought back by a plugin.
    f.core
        .set_context(
            None,
            vec![ContextEntry {
                name: "lang".into(),
                value: json!("en_US"),
                enabled: false,
            }],
        )
        .await
        .unwrap();
    assert_eq!(dry("write", write.clone()).await["authorization"], "rule");
    f.core.run_tool(&f.client, "write", write).await.unwrap();
    let details = recorded(&f.core, "write:res.partner", "succeeded").await;
    assert!(details.context_rules.is_empty(), "nothing of it applied");
    f.core.delete_plugin(&language.id).await.unwrap();
}

#[tokio::test]
async fn the_plugins_tool_never_returns_texts_it_should_not_or_cannot_fit() {
    let f = fixture(WriteMode::ReadOnly).await;
    let secret = "BODY-OF-THE-GUIDE";
    let small = f
        .core
        .save_plugin(
            serde_json::from_value(json!({
                "name": "Docs", "permissions": ["mcp_context"],
                "resources": [{"slug": "guide", "name": "Guide", "description": "DESCRIPTION-X", "content": secret}],
                "prompts": [{"name": "ask", "description": "DESCRIPTION-X", "template": secret}]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let plugins = async |args: Value| {
        f.core
            .run_tool(&f.client, "plugins", args)
            .await
            .unwrap()
            .data
    };
    let hidden = |data: &Value| {
        let text = data.to_string();
        !text.contains(secret) && !text.contains("DESCRIPTION-X")
    };
    let list = plugins(json!({})).await;
    assert!(hidden(&list), "{list}");
    assert_eq!(list[0]["resources"][0]["slug"], "guide");
    assert_eq!(list[0]["resources"][0]["bytes"], secret.len());
    assert_eq!(list[0]["prompts"][0]["name"], "ask");
    let off = plugins(json!({"id": small.id})).await;
    assert!(hidden(&off), "{off}");
    f.core.set_plugin_enabled(&small.id, true).await.unwrap();
    assert!(hidden(&plugins(json!({})).await), "the list never does");
    let on = plugins(json!({"id": small.id})).await;
    assert_eq!(on["resources"][0]["content"], secret);
    f.core.delete_plugin(&small.id).await.unwrap();

    // As large as a plugin gets: 1.5 MB of page, 256 KiB of texts, 64 KiB of rules and of context rules.
    // Quotes take the most room once escaped.
    let text = "\"".repeat(65_000);
    let pattern = "a".repeat(250);
    let rules = vec![
        json!({"action": "block", "operations": ["read"], "kind": "fields",
               "model_selector": {"kind": "all"},
               "field_selectors": [{"kind": "regex", "pattern": pattern}]});
        50
    ];
    let resources: Vec<Value> = (0..4)
        .map(|i| json!({"slug": format!("r{i}"), "name": "R", "content": text}))
        .collect();
    let packs: Vec<Value> = (0..2)
        .map(|i| json!({"id": format!("p{i}"), "name": "P", "rules": rules}))
        .collect();
    let huge = install(
        &f.core,
        json!({
            "name": "Huge", "html": "\"".repeat(1_500_000), "placements": ["page"],
            "permissions": ["mcp_context", "rules", "context_rules"],
            "resources": resources, "rule_packs": packs,
            "context_rules": [{"id": "big", "set": {"note": "\"".repeat(20_000)}}]
        }),
        &[],
    )
    .await;
    let detail = plugins(json!({"id": huge.id})).await;
    assert!(detail["omitted"]["html"].as_u64().unwrap() >= 1_500_000);
    assert!(detail.get("html").is_none());
    assert_eq!(detail["resources"][3]["bytes"], 65_000);
    assert!(detail["note"].is_string());
    let list = plugins(json!({})).await;
    assert_eq!(list[0]["html_bytes"], 1_500_000);
}

fn watcher(checks: usize) -> Value {
    let checks: Vec<Value> = (0..checks)
        .map(|i| {
            json!({"id": format!("c{i}"), "label": "C", "kind": "search_count",
                   "model": "res.partner", "warn_above": 100})
        })
        .collect();
    json!({
        "name": "Watcher", "permissions": ["odoo:read"], "models": ["res.partner"],
        "health_checks": checks,
        "environment_facts": [
            {"key": "one", "label": "One", "kind": "count", "model": "res.partner"},
            {"key": "two", "label": "Two", "kind": "count", "model": "res.partner"}
        ]
    })
}

#[tokio::test]
async fn work_of_a_plugin_that_changed_meanwhile_is_dropped() {
    let f = fixture(WriteMode::ReadOnly).await;
    let plugin = install(&f.core, watcher(10), &[]).await;
    let results = async || {
        let envs = f
            .core
            .run_tool(&f.client, "envs", json!({}))
            .await
            .unwrap()
            .data;
        (
            envs[0].get("health_checks").cloned(),
            envs[0].get("facts").cloned(),
        )
    };
    for change in ["off", "save", "environment", "lock"] {
        let sent = f.sim.counts.queries();
        f.sim.counts.hold_database("base-a");
        let checks = {
            let (core, env) = (f.core.clone(), f.env.clone());
            tokio::spawn(async move { core.run_plugin_health_checks(&env).await })
        };
        wait_in_flight(&f.sim, 4).await;
        let facts = {
            let (core, env) = (f.core.clone(), f.env.clone());
            tokio::spawn(async move { core.environment_facts(&env, false).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        match change {
            "off" => {
                f.core.set_plugin_enabled(&plugin.id, false).await.unwrap();
            }
            "save" => {
                let draft = with(
                    with(watcher(10), "id", json!(plugin.id)),
                    "name",
                    json!("Watcher 2"),
                );
                f.core
                    .save_plugin(serde_json::from_value(draft).unwrap())
                    .await
                    .unwrap();
            }
            "environment" => flow::rename(&f.core, &f.env, "A2").await,
            _ => f.core.lock().await,
        }
        f.sim.counts.release_databases();
        // What was in flight when it changed counts for nothing, and nothing more is sent.
        let checks = checks.await.unwrap().unwrap_or_default();
        let facts = facts.await.unwrap().unwrap_or_default();
        assert!(checks.is_empty(), "{change}: {checks:?}");
        assert!(facts.is_empty(), "{change}: {facts:?}");
        assert!(f.sim.counts.queries() - sent <= 5, "{change}");
        if change == "lock" {
            f.core.unlock("fictional master password").await.unwrap();
        }
        assert_eq!(results().await, (None, None), "{change}");
        f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    }
    assert!(f.sim.counts.max_in_flight("base-a") <= 5);

    // Left alone, all of it is there, and saving the plugin forgets it.
    assert_eq!(
        f.core.run_plugin_health_checks(&f.env).await.unwrap().len(),
        10
    );
    assert_eq!(
        f.core.environment_facts(&f.env, false).await.unwrap().len(),
        2
    );
    let (checks, facts) = results().await;
    assert!(checks.is_some() && facts.is_some());
    let renamed = with(
        with(watcher(10), "id", json!(plugin.id)),
        "name",
        json!("Watcher 3"),
    );
    assert!(
        f.core
            .save_plugin(serde_json::from_value(renamed).unwrap())
            .await
            .unwrap()
            .enabled
    );
    assert_eq!(results().await, (None, None));
}

#[tokio::test]
async fn slow_checks_do_not_hold_the_report_and_recover() {
    let f = fixture(WriteMode::ReadOnly).await;
    let plugin = install(&f.core, watcher(6), &[]).await;
    f.sim.counts.hold_database("base-a");
    let running = {
        let (core, env) = (f.core.clone(), f.env.clone());
        tokio::spawn(async move { core.run_plugin_health_checks(&env).await.unwrap() })
    };
    wait_in_flight(&f.sim, 4).await;
    // With every call held, a paused clock jumps to the next timer: the deadline of the checks.
    tokio::time::pause();
    let before = tokio::time::Instant::now();
    let late = running.await.unwrap();
    let waited = before.elapsed();
    tokio::time::resume();
    assert!(waited <= Duration::from_secs(16), "{waited:?}");
    assert_eq!(late.len(), 6);
    for check in &late {
        assert_eq!(check.status, odx_core::HealthCheckStatus::Error);
        assert_eq!(check.detail.as_deref(), Some("no answer in time"));
    }
    // The four that were cut short are closed in Activity, not left in progress.
    let mut outcomes = Vec::new();
    for _ in 0..500 {
        let page = f.core.activity(None, ActivityFilter::default()).await;
        let events = page.unwrap().events.into_iter();
        outcomes = events
            .filter(|e| e.operation == "search_count:res.partner")
            .map(|e| e.outcome)
            .collect();
        if !outcomes.iter().any(|outcome| outcome == "attempted") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(outcomes, ["failed"; 4]);
    f.sim.counts.release_databases();
    // The two that never got their turn are asked at once; the failed ones wait out their minute.
    let statuses = |checks: Vec<odx_core::HealthCheckResult>| {
        checks
            .iter()
            .filter(|c| c.status == odx_core::HealthCheckStatus::Ok)
            .count()
    };
    assert_eq!(
        statuses(f.core.run_plugin_health_checks(&f.env).await.unwrap()),
        2
    );
    // Turning it off and on again asks them all anew.
    f.core.set_plugin_enabled(&plugin.id, false).await.unwrap();
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    assert_eq!(
        statuses(f.core.run_plugin_health_checks(&f.env).await.unwrap()),
        6
    );
}

#[tokio::test]
async fn a_hung_server_is_not_asked_for_every_fact() {
    let f = fixture(WriteMode::ReadOnly).await;
    install(&f.core, watcher(0), &[]).await;
    f.sim.counts.hold_database("base-a");
    let running = {
        let (core, env) = (f.core.clone(), f.env.clone());
        tokio::spawn(async move { core.environment_facts(&env, false).await.unwrap() })
    };
    wait_in_flight(&f.sim, 1).await;
    // With the call held, a paused clock jumps to its timeout, well past the budget of all facts.
    tokio::time::pause();
    assert!(running.await.unwrap().is_empty());
    tokio::time::resume();
    let asked = f.core.activity(None, ActivityFilter::default()).await;
    let asked = asked.unwrap().events.into_iter();
    let asked = asked.filter(|e| e.operation == "search_count:res.partner");
    assert_eq!(asked.count(), 1);
    f.sim.counts.release_databases();
    // The one never asked for is not remembered as failed.
    let facts = f.core.environment_facts(&f.env, false).await.unwrap();
    let keys: Vec<_> = facts.iter().map(|fact| fact.key.as_str()).collect();
    assert_eq!(keys, ["two"]);
}

#[tokio::test]
async fn a_read_in_flight_when_rules_change_is_not_remembered() {
    let f = fixture(WriteMode::ReadOnly).await;
    install(&f.core, watcher(1), &[]).await;
    let asked = || {
        let calls = f.sim.counts.calls();
        calls
            .iter()
            .filter(|call| call[4] == "search_count")
            .count()
    };
    f.sim.counts.hold_database("base-a");
    let (facts, checks) = {
        let (core, env) = (f.core.clone(), f.env.clone());
        let facts = tokio::spawn(async move { core.environment_facts(&env, false).await });
        let (core, env) = (f.core.clone(), f.env.clone());
        let checks = tokio::spawn(async move { core.run_plugin_health_checks(&env).await });
        (facts, checks)
    };
    wait_in_flight(&f.sim, 2).await;
    // Its rules reach those reads, which were sent without them.
    context_plugin(&f.core).await;
    f.sim.counts.release_databases();
    assert_eq!(facts.await.unwrap().unwrap().len(), 2);
    assert_eq!(checks.await.unwrap().unwrap().len(), 1);

    let before = asked();
    f.core.environment_facts(&f.env, false).await.unwrap();
    assert_eq!(asked() - before, 1, "only the fact read before the change");
    f.core.run_plugin_health_checks(&f.env).await.unwrap();
    assert_eq!(asked() - before, 2, "and the check");
    f.core.environment_facts(&f.env, false).await.unwrap();
    f.core.run_plugin_health_checks(&f.env).await.unwrap();
    assert_eq!(asked() - before, 2, "now remembered");
}

#[tokio::test]
async fn whoami_shows_facts_without_computing_them() {
    let f = fixture(WriteMode::ReadOnly).await;
    install(&f.core, watcher(1), &[]).await;
    let who = async || {
        f.core
            .run_tool(&f.client, "whoami", json!({"env": "A"}))
            .await
            .unwrap()
            .data
    };
    let counts = || {
        f.sim
            .counts
            .calls()
            .iter()
            .filter(|call| call[4] == "search_count")
            .count()
    };
    assert!(
        who()
            .await
            .get("facts")
            .is_none_or(|facts| facts == &json!({}))
    );
    assert_eq!(counts(), 0);
    f.core.environment_facts(&f.env, false).await.unwrap();
    assert_eq!(who().await["facts"].as_object().unwrap().len(), 1);
    assert_eq!(counts(), 2);
}

#[tokio::test]
async fn unknown_keys_are_refused_on_save_but_stored_plugins_keep_working() {
    let f = fixture(WriteMode::ReadOnly).await;
    let mut draft = guard();
    draft["rule_packs"][0]["rules"][0]["operation"] = json!(["write"]);
    let error = f
        .core
        .run_tool(&f.client, "plugin_save", draft.clone())
        .await
        .unwrap_err();
    assert!(error.message.contains("operation"), "{}", error.message);
    assert!(serde_json::from_value::<PluginDraft>(draft.clone()).is_err());
    // The stored type still reads what an earlier version accepted.
    let stored = with(
        with(draft, "id", json!("p1")),
        "updated_at",
        json!("2026-01-01T00:00:00Z"),
    );
    let stored = with(with(stored, "author", json!("user")), "html", json!(""));
    assert!(serde_json::from_value::<Plugin>(stored).is_ok());
}

#[tokio::test]
async fn every_example_in_the_plugin_reference_can_be_saved() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    for name in ["Production", "Staging"] {
        core.save_environment(support::draft(name, "https://odoo.example.test"))
            .await
            .unwrap();
    }
    let docs = include_str!("../../../../docs/plugins.md");
    let mut saved = 0;
    for block in docs.split("```json\n").skip(1) {
        let example: serde_json::Value =
            serde_json::from_str(block.split("```").next().unwrap()).unwrap();
        // The other block is what a table view receives, not a manifest.
        if example.get("name").is_none() {
            continue;
        }
        let name = example["name"].clone();
        let draft =
            serde_json::from_value(example).unwrap_or_else(|error| panic!("{name}: {error}"));
        if let Err(error) = core.save_plugin(draft).await {
            panic!("{name}: {error}");
        }
        saved += 1;
    }
    assert_eq!(saved, 10);
}
