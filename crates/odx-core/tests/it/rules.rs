//! Automatic approval rules and write modes: pure validation/matching and run_tool integration against simulated Odoo.
use crate::{flow, support};
use chrono::{Duration, Utc};
use odx_core::{
    ActivityFilter, Authorization, ClientIdentity, Core, EnvironmentDraft, Protocol, Rule,
    RuleDraft, WriteMode, call_effect,
    policy::{Effect, EffectiveCall},
};
use serde_json::{Map, Value, json};
use std::sync::Arc;

// Validation and matching

fn merged(patch: Value) -> Value {
    let mut base = json!({
        "environment_id": "e", "model": "res.partner", "method": "write", "kind": "method",
        "context": {"lang": "es_ES"}, "max_records": 2
    });
    for (k, v) in patch.as_object().unwrap() {
        if v.is_null() {
            base.as_object_mut().unwrap().remove(k);
        } else {
            base[k] = v.clone();
        }
    }
    base
}
fn draft(patch: Value) -> Result<RuleDraft, serde_json::Error> {
    serde_json::from_value(merged(patch))
}
fn rule(patch: Value) -> Rule {
    draft(patch).unwrap().into_rule(Utc::now()).unwrap()
}
fn rejected(patch: Value) -> bool {
    draft(patch).map_or(true, |d| d.into_rule(Utc::now()).is_err())
}

#[tokio::test]
async fn global_rules_survive_environment_removal_and_apply_to_future_environments() {
    let tmp = tempfile::tempdir().unwrap();
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft("Temporary", "http://127.0.0.1:1"))
        .await
        .unwrap();
    let mut value = json!({
        "environment_id": env.id, "model":"", "method":"all", "kind":"method",
        "action":"block", "scope":{"kind":"global"}, "operations":["read"],
        "model_selector":{"kind":"all"}, "context":{}, "max_records":0
    });
    let draft: RuleDraft = serde_json::from_value(value.take()).unwrap();
    let saved = core.save_rule(draft).await.unwrap();
    assert_eq!(saved.rule.environment_id, "");
    core.delete_environment(&env.id, true).await.unwrap();
    let future = core.rules(Some("new-environment-id")).await.unwrap();
    assert_eq!(future.len(), 1);
    assert_eq!(future[0].rule.id, saved.rule.id);
}
/// Match the effective call with the effect assigned by real validation.
fn hits(rule: &Rule, method: &str, args: Value, mut kwargs: Value) -> bool {
    hits_in(
        rule,
        "e",
        "res.partner",
        method,
        args,
        &mut kwargs,
        json!({"lang":"es_ES"}),
    )
}
fn hits_in(
    rule: &Rule,
    env: &str,
    model: &str,
    method: &str,
    args: Value,
    kwargs: &mut Value,
    context: Value,
) -> bool {
    let named: Map<String, Value> = kwargs.as_object().unwrap().clone();
    let effect = call_effect(method, args.as_array().unwrap(), &named, &[], 0).unwrap();
    if !context.is_null() {
        kwargs["context"] = context;
    }
    rule.matches(
        &EffectiveCall {
            environment_id: env,
            model,
            method,
            args: args.as_array().unwrap(),
            kwargs: kwargs.as_object().unwrap(),
        },
        &effect,
        Utc::now(),
    )
}

#[test]
fn unrepresentable_rules_are_rejected_instead_of_broadened() {
    for patch in [
        // Rules never authorize deletes.
        json!({"method":"unlink"}),
        json!({"method":"write","kind":"values","values":{"tag_ids":[[3,8,0]]}}),
        json!({"method":"create","kind":"values","values":{"tag_ids":[[6,0,[1]]]}}),
        // Field/value rules apply only to create/write.
        json!({"method":"action_confirm","kind":"fields","fields":["state"]}),
        json!({"method":"action_confirm","kind":"values","values":{"state":"done"}}),
        // Empty or malformed sets.
        json!({"kind":"fields","fields":[]}),
        json!({"kind":"values","values":{}}),
        json!({"kind":"values","values":[{"name":"x"}]}),
        json!({"kind":"fields","fields":["name","name"]}),
        json!({"kind":"fields","fields":["bad field"]}),
        json!({"kind":"fields"}),
        json!({"kind":"values"}),
        // Reject ignored conditions: method rules with fields would broaden access.
        json!({"kind":"method","fields":["name"]}),
        json!({"kind":"method","values":{"name":"x"}}),
        json!({"kind":"fields","fields":["name"],"values":{"name":"x"}}),
        // Count, expiry, context and unknown fields.
        json!({"max_records":0}),
        json!({"max_records":1001}),
        json!({"max_records":-1}),
        json!({"expires_at": (Utc::now() - Duration::seconds(1)).to_rfc3339()}),
        json!({"context":null}),
        json!({"context":[]}),
        json!({"limit":5}),
        // Reads, private methods and credentials.
        json!({"method":"search_read"}),
        json!({"method":"_write"}),
        json!({"model":"res.users","method":"api_key_wizard"}),
        json!({"model":"res.users.apikeys.description","method":"make_key"}),
        json!({"model":"res..partner"}),
        json!({"action":"block","operations":["read"],"kind":"values","values":{"name":"x"}}),
    ] {
        assert!(rejected(patch.clone()), "{patch}");
    }
    let fields = rule(json!({"kind":"fields","fields":["name","email"]}));
    assert_eq!(
        serde_json::to_value(&fields.field_selectors).unwrap(),
        json!([{"kind":"exact","value":"email"},{"kind":"exact","value":"name"}])
    );
    assert_eq!(fields.revision, 1);
    assert!(fields.values.is_none());
}

#[test]
fn model_method_environment_and_count_must_match() {
    let r = rule(json!({}));
    assert!(hits(&r, "write", json!([[1,2],{"name":"x"}]), json!({})));
    assert!(!hits(&r, "write", json!([[1,2,3],{"name":"x"}]), json!({})));
    let mut kw = json!({});
    let ctx = json!({"lang":"es_ES"});
    assert!(!hits_in(
        &r,
        "other",
        "res.partner",
        "write",
        json!([[1],{"name":"x"}]),
        &mut kw,
        ctx.clone()
    ));
    let mut kw = json!({});
    assert!(!hits_in(
        &r,
        "e",
        "res.users",
        "write",
        json!([[1],{"name":"x"}]),
        &mut kw,
        ctx
    ));
    assert!(!hits(&r, "create", json!([{"name":"x"}]), json!({})));
    // create counts submitted records.
    let c = rule(json!({"method":"create"}));
    assert!(hits(
        &c,
        "create",
        json!([[{"name":"a"},{"name":"b"}]]),
        json!({})
    ));
    assert!(!hits(
        &c,
        "create",
        json!([[{"name":"a"},{"name":"b"},{"name":"c"}]]),
        json!({})
    ));
}

#[test]
fn fields_and_values_rules_compare_validated_payloads() {
    let f = rule(json!({"kind":"fields","fields":["name","email"]}));
    assert!(hits(&f, "write", json!([[1],{"name":"x"}]), json!({})));
    assert!(hits(
        &f,
        "write",
        json!([[1],{"name":"x","email":"e"}]),
        json!({})
    ));
    assert!(!hits(
        &f,
        "write",
        json!([[1],{"name":"x","phone":"1"}]),
        json!({})
    ));
    let fc = rule(json!({"method":"create","kind":"fields","fields":["name"]}));
    assert!(hits(
        &fc,
        "create",
        json!([[{"name":"a"},{"name":"b"}]]),
        json!({})
    ));
    assert!(!hits(
        &fc,
        "create",
        json!([[{"name":"a"},{"email":"b"}]]),
        json!({})
    ));

    let v = rule(json!({"kind":"values","values":{"active":false,"ref":1}}));
    assert!(hits(
        &v,
        "write",
        json!([[1],{"ref":1,"active":false}]),
        json!({})
    ));
    assert!(!hits(&v, "write", json!([[1],{"active":false}]), json!({})));
    assert!(!hits(
        &v,
        "write",
        json!([[1],{"active":true,"ref":1}]),
        json!({})
    ));
    // Exact JSON comparison distinguishes 1.0, 1 and "1".
    assert!(!hits(
        &v,
        "write",
        json!([[1],{"active":false,"ref":1.0}]),
        json!({})
    ));
    assert!(!hits(
        &v,
        "write",
        json!([[1],{"active":false,"ref":"1"}]),
        json!({})
    ));
    let vc = rule(json!({"method":"create","kind":"values","values":{"name":"a"}}));
    assert!(hits(
        &vc,
        "create",
        json!([[{"name":"a"},{"name":"a"}]]),
        json!({})
    ));
    assert!(!hits(
        &vc,
        "create",
        json!([[{"name":"a"},{"name":"b"}]]),
        json!({})
    ));
}

#[test]
fn kwargs_and_positional_arguments_are_the_same_effective_call() {
    let f = rule(json!({"kind":"fields","fields":["name"]}));
    assert!(hits(
        &f,
        "write",
        json!([]),
        json!({"ids":[1],"vals":{"name":"x"}})
    ));
    assert!(hits(
        &f,
        "write",
        json!([[1]]),
        json!({"vals":{"name":"x"}})
    ));
    assert!(!hits(
        &f,
        "write",
        json!([]),
        json!({"ids":[1],"vals":{"email":"x"}})
    ));
    let c = rule(json!({"method":"create","kind":"values","values":{"name":"x"}}));
    assert!(hits(
        &c,
        "create",
        json!([]),
        json!({"vals_list":[{"name":"x"}]})
    ));
    assert!(hits(&c, "create", json!([{"name":"x"}]), json!({})));
    // Unknown named arguments make effects indeterminate.
    assert!(!hits(
        &f,
        "write",
        json!([[1],{"name":"x"}]),
        json!({"extra":true})
    ));
    let m = rule(json!({}));
    assert!(hits(
        &m,
        "write",
        json!([]),
        json!({"ids":[1,2],"vals":{"name":"x"}})
    ));
    assert!(!hits(
        &m,
        "write",
        json!([]),
        json!({"ids":[1,2,3],"vals":{"name":"x"}})
    ));
}

#[test]
fn the_full_effective_context_must_match_exactly() {
    let r = rule(json!({}));
    let call = |context: Value| {
        let mut kw = json!({});
        hits_in(
            &r,
            "e",
            "res.partner",
            "write",
            json!([[1],{"name":"x"}]),
            &mut kw,
            context,
        )
    };
    assert!(call(json!({"lang":"es_ES"})));
    assert!(!call(json!({"lang":"es_ES","allowed_company_ids":[2]})));
    assert!(!call(json!({"lang":"en_US"})));
    assert!(!call(json!({})));
    assert!(!call(Value::Null));
    // Empty context matches only empty context.
    let empty = rule(json!({"context":{}}));
    let mut kw = json!({});
    assert!(hits_in(
        &empty,
        "e",
        "res.partner",
        "write",
        json!([[1],{"name":"x"}]),
        &mut kw,
        json!({})
    ));
    let mut kw = json!({});
    assert!(!hits_in(
        &empty,
        "e",
        "res.partner",
        "write",
        json!([[1],{"name":"x"}]),
        &mut kw,
        json!({"lang":"es_ES"})
    ));
}

#[test]
fn unknown_record_counts_and_expired_rules_never_match() {
    let m = rule(json!({"method":"action_confirm","max_records":2}));
    assert!(hits(&m, "action_confirm", json!([[3, 5]]), json!({})));
    assert!(hits(&m, "action_confirm", json!([]), json!({"ids":[3]})));
    assert!(!hits(&m, "action_confirm", json!([[3, 5, 7]]), json!({})));
    // Without explicit IDs, record count is unknown.
    assert!(!hits(&m, "action_confirm", json!([]), json!({})));
    assert!(!hits(&m, "action_confirm", json!(["x"]), json!({})));
    assert!(!hits(&m, "action_confirm", json!([[]]), json!({})));
    assert!(!hits(&m, "action_confirm", json!([[1, 1]]), json!({})));
    assert!(!hits(&m, "action_confirm", json!([[0]]), json!({})));
    assert!(!hits(
        &m,
        "action_confirm",
        json!([[1]]),
        json!({"ids":[2]})
    ));
    let mut expired = rule(json!({"method":"action_confirm"}));
    expired.expires_at = Some(Utc::now() - Duration::seconds(1));
    assert!(expired.is_expired(Utc::now()));
    assert!(!hits(&expired, "action_confirm", json!([[3]]), json!({})));
}

#[test]
fn deletions_are_never_authorized_by_a_rule() {
    let m = rule(json!({}));
    // Relational deletion commands produce Delete effects.
    for command in [
        json!([2, 8, 0]),
        json!([3, 8, 0]),
        json!([5, 0, 0]),
        json!([6, 0, [3]]),
    ] {
        assert!(!hits(
            &m,
            "write",
            json!([[1],{"tag_ids":[command]}]),
            json!({})
        ));
    }
    let custom = rule(json!({"method":"action_custom","max_records":5}));
    assert!(!hits(
        &custom,
        "action_custom",
        json!([[1],{"tags":[[2,8]]}]),
        json!({})
    ));
    // Tampered unlink rules cannot authorize calls.
    let mut forged = rule(json!({}));
    forged.method = "unlink".into();
    let call = EffectiveCall {
        environment_id: "e",
        model: "res.partner",
        method: "unlink",
        args: &[json!([1])],
        kwargs: &Map::from_iter([("context".into(), json!({"lang":"es_ES"}))]),
    };
    assert!(!forged.matches(&call, &Effect::Delete, Utc::now()));
    assert!(!forged.matches(&call, &Effect::Write, Utc::now()));
}

// Simulated Odoo integration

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
        .save_environment(EnvironmentDraft {
            name: "A".into(),
            url: sim.url.clone(),
            database: "base-a".into(),
            login: "fixture-user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({"lang":"es_ES"}),
            secret: "fixture-secret".into(),
            credential_provider: None,
        })
        .await
        .unwrap()
        .id;
    match mode {
        WriteMode::ReadOnly => {}
        WriteMode::Temporary => core
            .set_write_mode(&env, WriteMode::Temporary, Some(5))
            .await
            .unwrap(),
        mode => core.set_write_mode(&env, mode, None).await.unwrap(),
    }
    let client = flow::client(&core).await;
    Fixture {
        sim,
        core,
        env,
        client,
        _tmp: tmp,
    }
}
fn save(f: &Fixture, patch: Value) -> RuleDraft {
    let mut v = merged(patch);
    v["environment_id"] = json!(f.env);
    serde_json::from_value(v).unwrap()
}
fn write(values: Value) -> Value {
    json!({"env":"A","model":"res.partner","ids":[1],"values":values})
}
async fn last_authorization(core: &Core) -> Option<Authorization> {
    let event = core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap()
        .events
        .into_iter()
        .find(|e| e.outcome == "succeeded" && e.write)?;
    core.activity_details(event.request_id?)
        .await
        .unwrap()?
        .authorization
}

#[tokio::test]
async fn a_matching_rule_sends_without_human_and_variants_wait_for_one() {
    let f = fixture(WriteMode::Approval).await;
    let saved = f
        .core
        .save_rule(save(&f, json!({"kind":"fields","fields":["name"]})))
        .await
        .unwrap();
    let ok = f
        .core
        .run_tool(&f.client, "write", write(json!({"name":"x"})))
        .await
        .unwrap();
    assert_eq!(ok.data, json!(true));
    assert_eq!(f.sim.counts.writes(), 1);
    assert_eq!(
        last_authorization(&f.core).await,
        Some(Authorization::Rule {
            rule_id: saved.rule.id.clone(),
            rule_revision: 1
        })
    );
    // Named arguments through call match the same rule.
    f.core
        .run_tool(
            &f.client,
            "call",
            json!({"env":"A","model":"res.partner","method":"write","kwargs":{"ids":[1],"vals":{"name":"y"}}}),
        )
        .await
        .unwrap();
    assert_eq!(f.sim.counts.writes(), 2);
    // Different fields/context or excess records require a decision before dispatch.
    for arguments in [
        write(json!({"email":"x"})),
        {
            let mut a = write(json!({"name":"x"}));
            a["context"] = json!({"allowed_company_ids":[2]});
            a
        },
        json!({"env":"A","model":"res.partner","ids":[1,2,3],"values":{"name":"x"}}),
    ] {
        let (call, pending) = flow::queue(&f.core, &f.client, "write", arguments).await;
        assert_eq!(f.sim.counts.writes(), 2);
        f.core.decide(&pending.id, false).await.unwrap();
        assert_eq!(flow::error_code(call).await, "approval_rejected");
    }
    // Audit distinguishes individual approval.
    let (call, pending) =
        flow::queue(&f.core, &f.client, "write", write(json!({"email":"x"}))).await;
    f.core.decide(&pending.id, true).await.unwrap();
    call.await.unwrap().unwrap();
    assert_eq!(
        last_authorization(&f.core).await,
        Some(Authorization::Individual)
    );
}

#[tokio::test]
async fn global_block_overrides_free_and_human_approval_before_dispatch() {
    for mode in [
        WriteMode::Permanent,
        WriteMode::Temporary,
        WriteMode::Approval,
    ] {
        let f = fixture(mode).await;
        let queued = if mode == WriteMode::Approval {
            Some(flow::queue(&f.core, &f.client, "write", write(json!({"name":"x"}))).await)
        } else {
            None
        };
        let mut block = save(
            &f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":"method",
                "method":"write", "operations":["write"], "model_selector":{"kind":"all"},
                "context":{}, "max_records":0
            }),
        );
        block.environment_id = f.env.clone();
        let blocked = f.core.save_rule(block).await.unwrap();
        if let Some((call, pending)) = queued {
            assert!(f.core.decide(&pending.id, true).await.is_err());
            let error = call.await.unwrap().unwrap_err();
            assert!(
                matches!(error.code.as_str(), "forbidden" | "approval_revoked"),
                "unexpected outcome after policy change: {error:?}"
            );
        } else {
            let error = f
                .core
                .run_tool(&f.client, "write", write(json!({"name":"x"})))
                .await
                .unwrap_err();
            assert_eq!(error.code.as_str(), "forbidden");
        }
        assert_eq!(f.sim.counts.writes(), 0, "{mode:?}");
        if mode == WriteMode::Approval {
            let event = f
                .core
                .activity(None, ActivityFilter::default())
                .await
                .unwrap()
                .events
                .into_iter()
                .find(|event| event.operation == "write:res.partner" && event.outcome == "not_sent")
                .unwrap();
            let details = f
                .core
                .activity_details(event.request_id.unwrap())
                .await
                .unwrap()
                .unwrap();
            assert!(details.policy_rules.unwrap().iter().any(|rule| {
                rule.rule_id == blocked.rule.id && rule.rule_revision == blocked.rule.revision
            }));
        }
    }
}

#[tokio::test]
async fn block_rules_override_global_or_local_approvals_in_either_storage_order() {
    for (approval_scope, block_scope, block_first) in [
        ("environment", "global", false),
        ("global", "environment", true),
    ] {
        let f = fixture(WriteMode::Approval).await;
        let approval = save(
            &f,
            json!({
                "action":"approve", "scope":{"kind":approval_scope}, "kind":"method",
                "method":"write", "context":{"lang":"es_ES"}, "max_records":2
            }),
        );
        let block = save(
            &f,
            json!({
                "action":"block", "scope":{"kind":block_scope}, "kind":"method",
                "method":"write", "operations":["write"], "model_selector":{"kind":"all"},
                "context":{}, "max_records":0
            }),
        );
        if block_first {
            f.core.save_rule(block).await.unwrap();
            f.core.save_rule(approval).await.unwrap();
        } else {
            f.core.save_rule(approval).await.unwrap();
            f.core.save_rule(block).await.unwrap();
        }
        let error = f
            .core
            .run_tool(&f.client, "write", write(json!({"name":"x"})))
            .await
            .unwrap_err();
        assert_eq!(error.code.as_str(), "forbidden");
        assert_eq!(f.sim.counts.writes(), 0);
        assert!(f.core.approvals().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn field_blocks_reject_mixed_and_relational_writes_without_stripping_payloads() {
    let f = fixture(WriteMode::Permanent).await;
    let blocked_rule = f
        .core
        .save_rule(save(
            &f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":"fields",
                "method":"all", "operations":["write"], "model_selector":{"kind":"all"},
                "fields":["password"], "field_selectors":[{"kind":"exact","value":"password"}],
                "context":{}, "max_records":0
            }),
        ))
        .await
        .unwrap();

    // A value equal to the field name is not itself a field reference.
    f.core
        .run_tool(&f.client, "write", write(json!({"name":"password"})))
        .await
        .unwrap();
    assert_eq!(f.sim.counts.writes(), 1);

    for payload in [
        json!({"name":"x", "password":"secret"}),
        json!({"password":"secret", "tag_ids":[[3,8,0]]}),
        json!({"line_ids":[[1, 5, {"password":"secret"}]]}),
    ] {
        let error = f
            .core
            .run_tool(&f.client, "write", write(payload))
            .await
            .unwrap_err();
        assert_eq!(error.code.as_str(), "forbidden");
        assert_eq!(error.outcome, odx_core::Outcome::NotSent);
    }
    let denied = f
        .core
        .activity(None, ActivityFilter::default())
        .await
        .unwrap()
        .events
        .into_iter()
        .find(|event| event.operation == "write:res.partner" && event.outcome == "denied")
        .unwrap();
    let details = f
        .core
        .activity_details(denied.request_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        details
            .policy_rules
            .unwrap()
            .into_iter()
            .map(|trace| (trace.rule_id, trace.rule_revision))
            .collect::<Vec<_>>(),
        vec![(blocked_rule.rule.id, 1)]
    );
    assert!(
        details.request.is_none(),
        "denied payload values are not audited"
    );
    let error = f
        .core
        .run_tool(
            &f.client,
            "create",
            json!({"env":"A", "model":"res.partner", "values":[{"name":"ok"},{"password":"secret"}]}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "forbidden");
    assert_eq!(error.outcome, odx_core::Outcome::NotSent);
    assert_eq!(f.sim.counts.writes(), 1, "blocked writes must not be sent");
}

#[tokio::test]
async fn related_model_blocks_fail_closed_before_simulator() {
    let f = fixture(WriteMode::Permanent).await;
    f.core
        .save_rule(save(
            &f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":"fields",
                "method":"all", "operations":["read","write","delete"],
                "model":"res.users", "model_selector":{"kind":"exact","value":"res.users"},
                "fields":["password"], "context":{}, "max_records":0
            }),
        ))
        .await
        .unwrap();
    let before = f
        .sim
        .counts
        .calls()
        .iter()
        .filter(|call| call[4] == "search_read" || call[4] == "write")
        .count();
    let error = f
        .core
        .run_tool(
            &f.client,
            "search_read",
            json!({
                "env":"A", "model":"res.partner", "fields":["id"],
                "domain":[["user_id.password", "=", "secret"]]
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(error.outcome, odx_core::Outcome::NotSent);
    let error = f
        .core
        .run_tool(
            &f.client,
            "write",
            write(json!({"user_ids":[[1,8,{"password":"secret"}]]})),
        )
        .await
        .unwrap_err();
    assert_eq!(error.outcome, odx_core::Outcome::NotSent);
    assert_eq!(
        f.sim
            .counts
            .calls()
            .iter()
            .filter(|call| call[4] == "search_read" || call[4] == "write")
            .count(),
        before
    );
}

async fn block(f: &Fixture, kind: &str, model: &str, operations: Value, selectors: Value) {
    f.core
        .save_rule(save(
            f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":kind, "method":"all",
                "operations":operations, "model":model,
                "model_selector":{"kind":"exact","value":model},
                "field_selectors":selectors, "context":{}, "max_records":0
            }),
        ))
        .await
        .unwrap();
}
async fn not_sent(f: &Fixture, tool: &str, arguments: Value) {
    let odoo_method = arguments["method"].as_str().unwrap_or(tool).to_owned();
    let sent = || {
        f.sim
            .counts
            .calls()
            .iter()
            .filter(|call| call[4] == odoo_method)
            .count()
    };
    let before = sent();
    let error = f
        .core
        .run_tool(&f.client, tool, arguments.clone())
        .await
        .expect_err(&arguments.to_string());
    assert_eq!(error.code.as_str(), "forbidden", "{arguments}");
    assert_eq!(error.outcome, odx_core::Outcome::NotSent, "{arguments}");
    assert_eq!(error.ui_code, Some("app.rule_denied"), "{arguments}");
    assert_eq!(sent(), before, "{arguments}");
}

#[tokio::test]
async fn read_blocks_follow_any_domains_and_ignore_dots_in_values() {
    let f = fixture(WriteMode::ReadOnly).await;
    let password = json!([{"kind":"exact","value":"password"}]);
    block(&f, "fields", "res.users", json!(["read"]), password).await;
    let count = |domain: Value| json!({"env":"A","model":"res.partner","domain":domain});
    for domain in [
        json!([["user_id.password", "=like", "a%"]]),
        json!([["user_id", "any", [["password", "=like", "a%"]]]]),
        json!([[
            "user_id",
            "NOT ANY",
            ["|", ["name", "=", "x"], ["password", "=like", "a%"]]
        ]]),
        json!([["parent_id", "any", [["user_id.password", "=like", "a%"]]]]),
        json!([[
            "parent_id",
            "any",
            [["user_id", "any!", [["password", "=", "a"]]]]
        ]]),
    ] {
        not_sent(&f, "search_count", count(domain)).await;
    }
    // A nested domain Odx cannot read is refused too.
    let text = json!([["user_id", "any", "[('password', '=', 'a')]"]]);
    let error = f
        .core
        .run_tool(&f.client, "search_count", count(text))
        .await
        .unwrap_err();
    assert_eq!(error.outcome, odx_core::Outcome::NotSent);
    for domain in [
        json!([["email", "=", "ana@example.com"]]),
        json!([["email", "in", ["a@b.com", "c@d.com", "e@f.com"]]]),
        json!([["user_id", "any", [["name", "=", "ana@example.com"]]]]),
    ] {
        f.core
            .run_tool(&f.client, "search_count", count(domain.clone()))
            .await
            .unwrap_or_else(|error| panic!("{domain}: {}", error.message));
    }
}

#[tokio::test]
async fn read_blocks_cover_methods_outside_the_read_catalog() {
    let f = fixture(WriteMode::Permanent).await;
    block(&f, "method", "hr.payslip", json!(["read"]), json!([])).await;
    let call = |model: &str, method: &str, args: Value| json!({"env":"A","model":model,"method":method,"args":args});
    for blocked in [
        call("hr.payslip", "web_search_read", json!([])),
        call("hr.payslip", "action_print", json!([[1]])),
        // Relational readers reach the blocked model from any other.
        call("res.partner", "export_data", json!([[1], ["slip_ids/net"]])),
        call(
            "res.partner",
            "web_save",
            json!([[1], {"name":"x"}, {"slip_ids":{"fields":{"net":{}}}}]),
        ),
    ] {
        not_sent(&f, "call", blocked).await;
    }
    for allowed in [
        call("account.move", "action_post", json!([[1]])),
        call(
            "res.partner",
            "web_save",
            json!([[1], {"name":"x"}, {"name":{}}]),
        ),
    ] {
        f.core.run_tool(&f.client, "call", allowed).await.unwrap();
    }
}

#[tokio::test]
async fn write_field_blocks_cover_context_defaults() {
    let f = fixture(WriteMode::Permanent).await;
    let limit = json!([{"kind":"exact","value":"credit_limit"}]);
    block(&f, "fields", "res.partner", json!(["write"]), limit).await;
    let create = |context: Value| json!({"env":"A","model":"res.partner","values":{"name":"x"},"context":context});
    not_sent(&f, "create", create(json!({"default_credit_limit":9}))).await;
    f.core
        .run_tool(&f.client, "create", create(json!({"default_phone":"1"})))
        .await
        .unwrap();
}

#[tokio::test]
async fn human_approval_cannot_bypass_new_password_block_for_relational_delete() {
    let f = fixture(WriteMode::Approval).await;
    let (call, pending) = flow::queue(
        &f.core,
        &f.client,
        "write",
        write(json!({"password":"secret", "tag_ids":[[3,8,0]]})),
    )
    .await;
    f.core
        .save_rule(save(
            &f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":"fields",
                "method":"all", "operations":["write"], "model_selector":{"kind":"all"},
                "fields":["password"], "context":{}, "max_records":0
            }),
        ))
        .await
        .unwrap();
    assert!(f.core.decide(&pending.id, true).await.is_err());
    assert!(call.await.unwrap().is_err());
    assert_eq!(f.sim.counts.writes(), 0);
}

#[tokio::test]
async fn new_related_model_block_revokes_queued_relational_write() {
    let f = fixture(WriteMode::Approval).await;
    let (call, pending) = flow::queue(
        &f.core,
        &f.client,
        "write",
        write(json!({"user_ids":[[1,8,{"password":"secret"}]]})),
    )
    .await;
    f.core
        .save_rule(save(
            &f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":"method",
                "method":"all", "operations":["write"],
                "model":"res.users", "model_selector":{"kind":"exact","value":"res.users"},
                "context":{}, "max_records":0
            }),
        ))
        .await
        .unwrap();
    assert!(f.core.decide(&pending.id, true).await.is_err());
    assert!(call.await.unwrap().is_err());
    assert_eq!(f.sim.counts.writes(), 0);
}

#[tokio::test]
async fn delete_blocks_cover_unlink_and_relational_delete_commands() {
    let f = fixture(WriteMode::Permanent).await;
    f.core
        .save_rule(save(
            &f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":"method",
                "method":"all", "operations":["delete"], "model_selector":{"kind":"all"},
                "context":{}, "max_records":0
            }),
        ))
        .await
        .unwrap();
    for (tool, args) in [
        (
            "unlink",
            json!({"env":"A", "model":"res.partner", "ids":[1]}),
        ),
        ("write", write(json!({"tag_ids":[[2, 7, 0]]}))),
    ] {
        let error = f.core.run_tool(&f.client, tool, args).await.unwrap_err();
        assert_eq!(error.code.as_str(), "forbidden", "{tool}");
        assert_eq!(error.outcome, odx_core::Outcome::NotSent, "{tool}");
    }
    assert_eq!(f.sim.counts.writes(), 0);
}

#[tokio::test]
async fn relational_command_detection_avoids_plain_lists_and_catches_short_commands() {
    let f = fixture(WriteMode::Permanent).await;
    let saved = f
        .core
        .save_rule(save(
            &f,
            json!({
                "action":"block", "scope":{"kind":"global"}, "kind":"method",
                "method":"all", "operations":["write"],
                "model":"res.users", "model_selector":{"kind":"exact","value":"res.users"},
                "context":{}, "max_records":0
            }),
        ))
        .await
        .unwrap();
    // Plain integer list on an unrelated model is not a relational command.
    assert!(
        f.core
            .run_tool(&f.client, "write", write(json!({"scores":[1, 2, 3]})))
            .await
            .is_ok()
    );
    // Short x2many commands (`[4, 9]`, `[5]`) must still fail closed.
    let short_cmd = f
        .core
        .run_tool(&f.client, "write", write(json!({"user_ids":[[4, 9]]})))
        .await
        .unwrap_err();
    assert_eq!(short_cmd.code, "forbidden");

    // Editing a rule cannot change its action.
    let err = f
        .core
        .save_rule(save(
            &f,
            json!({
                "id": saved.rule.id,
                "action":"approve", "scope":{"kind":"global"}, "kind":"method",
                "method":"write", "operations":["write"],
                "model":"res.users", "model_selector":{"kind":"exact","value":"res.users"},
                "context":{}, "max_records":1
            }),
        ))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "validation.rule.action_immutable");
}

#[tokio::test]
async fn custom_methods_need_an_explicit_rule_and_a_known_count() {
    let f = fixture(WriteMode::Approval).await;
    f.core
        .save_rule(save(&f, json!({"model":"sale.order","method":"action_confirm","context":{"lang":"es_ES"},"max_records":2})))
        .await
        .unwrap();
    f.core
        .run_tool(
            &f.client,
            "call",
            json!({"env":"A","model":"sale.order","method":"action_confirm","args":[[3,5]]}),
        )
        .await
        .unwrap();
    assert_eq!(f.sim.counts.writes(), 1);
    for arguments in [
        // Unknown/excess record counts require individual approval.
        json!({"env":"A","model":"sale.order","method":"action_confirm","args":[]}),
        json!({"env":"A","model":"sale.order","method":"action_confirm","args":[[3,5,7]]}),
        // Other custom methods are not covered.
        json!({"env":"A","model":"sale.order","method":"action_cancel","args":[[3]]}),
    ] {
        let (call, pending) = flow::queue(&f.core, &f.client, "call", arguments).await;
        f.core.decide(&pending.id, false).await.unwrap();
        assert_eq!(flow::error_code(call).await, "approval_rejected");
    }
    assert_eq!(f.sim.counts.writes(), 1);
}

#[tokio::test]
async fn unlink_and_relational_deletes_stay_individual_in_every_writable_mode() {
    for mode in [
        WriteMode::Approval,
        WriteMode::Temporary,
        WriteMode::Permanent,
    ] {
        let f = fixture(mode).await;
        assert!(
            f.core
                .save_rule(save(&f, json!({"method":"unlink"})))
                .await
                .is_err()
        );
        f.core
            .save_rule(save(&f, json!({"max_records":5})))
            .await
            .unwrap();
        for (tool, arguments) in [
            ("unlink", json!({"env":"A","model":"res.partner","ids":[1]})),
            (
                "call",
                json!({"env":"A","model":"res.partner","method":"unlink","args":[[1]]}),
            ),
            ("write", write(json!({"tag_ids":[[3,8,0]]}))),
        ] {
            let (call, pending) = flow::queue(&f.core, &f.client, tool, arguments).await;
            assert_eq!(f.sim.counts.writes(), 0, "{mode:?} {tool}");
            f.core.decide(&pending.id, false).await.unwrap();
            assert_eq!(flow::error_code(call).await, "approval_rejected");
        }
    }
}

#[tokio::test]
async fn rules_do_not_open_read_only_and_free_mode_is_audited_as_free() {
    let f = fixture(WriteMode::ReadOnly).await;
    f.core.save_rule(save(&f, json!({}))).await.unwrap();
    let denied = f
        .core
        .run_tool(&f.client, "write", write(json!({"name":"x"})))
        .await
        .unwrap_err();
    assert_eq!(denied.code, "forbidden");
    f.core
        .set_write_mode(&f.env, WriteMode::Permanent, None)
        .await
        .unwrap();
    f.core
        .run_tool(&f.client, "write", write(json!({"name":"x"})))
        .await
        .unwrap();
    assert_eq!(last_authorization(&f.core).await, Some(Authorization::Free));
}

#[tokio::test]
async fn deleting_or_editing_a_rule_stops_requests_not_yet_sent() {
    let f = fixture(WriteMode::Approval).await;
    let rule = f.core.save_rule(save(&f, json!({}))).await.unwrap().rule;
    // Hold rule-authorized execution during login, before dispatch.
    f.sim.counts.pause_next_login();
    let call = {
        let (core, client) = (f.core.clone(), f.client.clone());
        tokio::spawn(async move {
            core.run_tool(&client, "write", write(json!({"name":"x"})))
                .await
        })
    };
    f.sim.counts.wait_for_login().await;
    f.core.delete_rule(&rule.id).await.unwrap();
    f.sim.counts.release_login();
    assert!(call.await.unwrap().is_err());
    assert_eq!(f.sim.counts.writes(), 0);
    assert!(f.core.rules(Some(&f.env)).await.unwrap().is_empty());

    // Edits increment revision and block older authorizations.
    let rule = f.core.save_rule(save(&f, json!({}))).await.unwrap().rule;
    f.core.lock().await;
    f.core.unlock("fictional master password").await.unwrap();
    let client = flow::client(&f.core).await;
    f.sim.counts.pause_next_login();
    let call = {
        let core = f.core.clone();
        tokio::spawn(async move {
            core.run_tool(&client, "write", write(json!({"name":"x"})))
                .await
        })
    };
    f.sim.counts.wait_for_login().await;
    let mut edit = save(&f, json!({"max_records":1}));
    edit.id = Some(rule.id.clone());
    let edited = f.core.save_rule(edit).await.unwrap().rule;
    assert_eq!(edited.revision, 2);
    assert_eq!(edited.id, rule.id);
    f.sim.counts.release_login();
    assert!(call.await.unwrap().is_err());
    assert_eq!(f.sim.counts.writes(), 0);
}

#[tokio::test]
async fn an_environment_change_revokes_rule_authorized_work_and_deletion_removes_rules() {
    let f = fixture(WriteMode::Approval).await;
    f.core.save_rule(save(&f, json!({}))).await.unwrap();
    f.sim.counts.pause_next_login();
    let call = {
        let (core, client) = (f.core.clone(), f.client.clone());
        tokio::spawn(async move {
            core.run_tool(&client, "write", write(json!({"name":"x"})))
                .await
        })
    };
    f.sim.counts.wait_for_login().await;
    flow::rename(&f.core, &f.env, "A2").await;
    f.sim.counts.release_login();
    assert!(call.await.unwrap().is_err());
    assert_eq!(f.sim.counts.writes(), 0);
    // Renaming preserves rules; deleting the environment removes them.
    assert_eq!(f.core.rules(None).await.unwrap().len(), 1);
    f.core.delete_environment(&f.env, true).await.unwrap();
    assert!(f.core.rules(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn changing_the_connection_target_requires_a_key_and_drops_its_rules_but_a_new_key_does_not()
{
    let f = fixture(WriteMode::Approval).await;
    f.core.save_rule(save(&f, json!({}))).await.unwrap();
    let draft = |database: &str, secret: &str| EnvironmentDraft {
        name: "A".into(),
        url: f.sim.url.clone(),
        database: database.into(),
        login: "fixture-user".into(),
        protocol: Protocol::LegacyJsonrpc,
        context: json!({}),
        secret: secret.into(),
        credential_provider: None,
    };
    f.core
        .update_environment(&f.env, draft("base-a", "fixture-secret"))
        .await
        .unwrap();
    assert_eq!(f.core.rules(None).await.unwrap().len(), 1);
    // The kept key belongs to the old target; a new target requires its own.
    let err = f
        .core
        .update_environment(&f.env, draft("base-b", ""))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "validation.environment.secret_required");
    assert_eq!(f.core.rules(None).await.unwrap().len(), 1);
    f.core
        .update_environment(&f.env, draft("base-b", "fixture-secret"))
        .await
        .unwrap();
    assert!(f.core.rules(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn rules_persist_encrypted_and_are_validated_by_the_backend() {
    let f = fixture(WriteMode::Approval).await;
    let saved = f
        .core
        .save_rule(save(
            &f,
            json!({"method":"create","kind":"values","values":{"name":"x"},
                   "expires_at": (Utc::now() + Duration::hours(1)).to_rfc3339()}),
        ))
        .await
        .unwrap();
    assert!(!saved.expired);
    // Missing environment/rule and environment changes during editing.
    let mut other = save(&f, json!({}));
    other.environment_id = "missing".into();
    assert!(f.core.save_rule(other).await.is_err());
    let mut ghost = save(&f, json!({}));
    ghost.id = Some("missing".into());
    assert!(f.core.save_rule(ghost).await.is_err());
    assert!(f.core.delete_rule("missing").await.is_err());
    f.core.lock().await;
    assert!(f.core.rules(None).await.is_err());
    f.core.unlock("fictional master password").await.unwrap();
    let listed = f.core.rules(Some(&f.env)).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].rule, saved.rule);
    let created = f
        .core
        .run_tool(
            &flow::client(&f.core).await,
            "create",
            json!({"env":"A","model":"res.partner","values":{"name":"x"}}),
        )
        .await
        .unwrap();
    assert_eq!(created.data, json!([7]));
}

#[tokio::test]
async fn temporary_mode_writes_freely_but_unlink_stays_individual() {
    let f = fixture(WriteMode::Temporary).await;
    assert_eq!(
        f.core.environments().await.unwrap()[0].write_mode,
        WriteMode::Temporary
    );
    f.core
        .run_tool(&f.client, "write", write(json!({"name":"x"})))
        .await
        .unwrap();
    assert!(
        f.core
            .set_write_mode(&f.env, WriteMode::Temporary, Some(0))
            .await
            .is_err()
    );
    assert!(
        f.core
            .set_write_mode(&f.env, WriteMode::Temporary, None)
            .await
            .is_err()
    );
    let unlink = flow::queue(
        &f.core,
        &f.client,
        "unlink",
        json!({"env":"A","model":"res.partner","ids":[1]}),
    )
    .await;
    f.core.decide(&unlink.1.id, false).await.unwrap();
    assert_eq!(flow::error_code(unlink.0).await, "approval_rejected");
    assert_eq!(f.sim.counts.writes(), 1);
}

#[tokio::test]
async fn plugin_rule_packs_precedence_scoping_and_disable_cleanup() {
    let f = fixture(WriteMode::Approval).await;
    // Add a second environment B in Approval mode to verify per-env scoping.
    let env_b = f
        .core
        .save_environment(odx_core::EnvironmentDraft {
            name: "B".into(),
            url: f.sim.url.clone(),
            database: "base-b".into(),
            login: "fixture-user".into(),
            protocol: odx_core::Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: "fixture-secret".into(),
            credential_provider: None,
        })
        .await
        .unwrap()
        .id;
    f.core
        .set_write_mode(&env_b, WriteMode::Approval, None)
        .await
        .unwrap();
    let client = flow::client(&f.core).await;

    // Declarative-only plugin (no page, no HTML) declaring an auto-approval pack and a blocking pack.
    let draft: odx_core::PluginDraft = serde_json::from_value(json!({
        "name": "Safety Guard",
        "permissions": ["rules"],
        "rule_packs": [
            {
                "id": "partner-auto",
                "name": "Partner name auto-approve",
                "description": "Approves small res.partner name updates.",
                "rules": [{
                    "action": "approve",
                    "name": "Approve partner name",
                    "model": "res.partner",
                    "method": "write",
                    "kind": "fields",
                    "fields": ["name"],
                    "context": { "lang": "es_ES" },
                    "max_records": 5
                }]
            },
            {
                "id": "block-deletes",
                "name": "Block partner deletes",
                "description": "Denies deleting partners.",
                "rules": [{
                    "action": "block",
                    "name": "No partner delete",
                    "model_selector": { "kind": "exact", "value": "res.partner" },
                    "operations": ["delete"],
                    "method": "all",
                    "kind": "method"
                }]
            }
        ]
    }))
    .unwrap();
    let plugin = f.core.save_plugin(draft.clone()).await.unwrap();
    assert!(plugin.placements.is_empty());
    assert_eq!(plugin.html, "");
    // Disabled plugin exposes no rule packs and cannot be activated.
    assert!(f.core.rule_packs(None).await.unwrap().is_empty());
    assert!(
        f.core
            .set_rule_pack_enabled(&plugin.id, "partner-auto", Some(&f.env), true)
            .await
            .is_err()
    );

    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    f.core
        .set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();
    assert_eq!(f.core.rule_packs(None).await.unwrap().len(), 2);

    // Enable `partner-auto` ONLY on environment A.
    f.core
        .set_rule_pack_enabled(&plugin.id, "partner-auto", Some(&f.env), true)
        .await
        .unwrap();
    let rules_a = f.core.rules(Some(&f.env)).await.unwrap();
    assert_eq!(rules_a.len(), 1);
    assert_eq!(rules_a[0].plugin_name.as_deref(), Some("Safety Guard"));
    assert_eq!(rules_a[0].pack_id.as_deref(), Some("partner-auto"));
    assert!(f.core.rules(Some(&env_b)).await.unwrap().is_empty());

    // Environment A auto-approves partner name write via the active plugin pack.
    f.core
        .run_tool(&client, "write", write(json!({"name": "updated"})))
        .await
        .unwrap();
    assert_eq!(f.sim.counts.writes(), 1);

    // Environment B is NOT covered, so the same write queues for human approval.
    let pending_b = flow::queue(
        &f.core,
        &client,
        "write",
        json!({"env":"B","model":"res.partner","ids":[1],"values":{"name":"updated"}}),
    )
    .await;
    f.core.decide(&pending_b.1.id, false).await.unwrap();
    assert_eq!(flow::error_code(pending_b.0).await, "approval_rejected");

    // PRECEDENCE: a user Block rule MUST beat the plugin's Approve rule!
    let user_block = f
        .core
        .save_rule(save(
            &f,
            json!({
                "action": "block",
                "scope": { "kind": "environment" },
                "operations": ["write"],
                "model_selector": { "kind": "exact", "value": "res.partner" },
                "method": "all",
                "kind": "method",
                "max_records": 0
            }),
        ))
        .await
        .unwrap();
    let blocked_err = f
        .core
        .run_tool(&client, "write", write(json!({"name": "blocked"})))
        .await
        .unwrap_err();
    assert_eq!(blocked_err.code, "forbidden");
    assert_eq!(f.sim.counts.writes(), 1, "user block beat plugin approve");
    f.core.delete_rule(&user_block.rule.id).await.unwrap();

    // Global activation of `block-deletes` blocks unlink on both A and B.
    f.core
        .set_rule_pack_enabled(&plugin.id, "block-deletes", None, true)
        .await
        .unwrap();
    let del_err = f
        .core
        .run_tool(
            &client,
            "unlink",
            json!({"env":"B","model":"res.partner","ids":[1]}),
        )
        .await
        .unwrap_err();
    assert_eq!(del_err.code, "forbidden");

    // Disabling the plugin immediately removes its rules from UI and policy evaluation!
    f.core.set_plugin_enabled(&plugin.id, false).await.unwrap();
    assert!(f.core.rules(Some(&f.env)).await.unwrap().is_empty());
    assert!(f.core.rule_packs(None).await.unwrap().is_empty());
    // Write on A now requires human approval again.
    let pending_a = flow::queue(&f.core, &client, "write", write(json!({"name": "x"}))).await;
    f.core.decide(&pending_a.1.id, false).await.unwrap();
    assert_eq!(flow::error_code(pending_a.0).await, "approval_rejected");

    // Changing rule_packs turns the plugin off and clears code_updates.
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    f.core
        .set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();
    let mut changed = draft;
    changed.id = Some(plugin.id.clone());
    changed.rule_packs.pop();
    let updated = f.core.save_plugin(changed).await.unwrap();
    assert!(!updated.enabled);
    assert!(!updated.code_updates);

    // Deleting the plugin cleans up stored activations.
    f.core.delete_plugin(&plugin.id).await.unwrap();
    assert!(f.core.rules(None).await.unwrap().is_empty());
}
