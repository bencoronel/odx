//! Rules stored by alpha.7 and by the early selector-less builds are migrated to the selector form
//! when the vault loads. A migrated rule must decide exactly like the stored one did: the behaviour
//! table below was recorded against the code that still had the legacy branches.
use chrono::{DateTime, Utc};
use odx_core::{
    Core, Environment, WriteMode,
    policy::{self, Decision, Effect, EffectiveCall},
};
use serde_json::{Value, json};
use std::fmt::Write as _;

const PASSWORD: &str = "fictional master password";
const FIXTURE: &str = include_str!("fixtures/vault_alpha7_rules.json");
const TABLE: &str = include_str!("fixtures/rule_behaviour_table.txt");

fn open(path: &std::path::Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    db.pragma_update(None, "key", PASSWORD).unwrap();
    db
}
fn stored(path: &std::path::Path) -> Value {
    let data: Vec<u8> = open(path)
        .query_row("SELECT data FROM config WHERE id=1", [], |r| r.get(0))
        .unwrap();
    serde_json::from_slice(&data).unwrap()
}
/// Put `json` in a fresh vault, unlock it (this is the load path), then force one save.
async fn load(json: &str) -> (tempfile::TempDir, std::path::PathBuf, std::sync::Arc<Core>) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("vault.sqlite3");
    Core::new(path.clone())
        .unwrap()
        .create(PASSWORD)
        .await
        .unwrap();
    open(&path)
        .execute("UPDATE config SET data=?1 WHERE id=1", [json.as_bytes()])
        .unwrap();
    let core = Core::new(path.clone()).unwrap();
    core.unlock(PASSWORD).await.unwrap();
    (tmp, path, core)
}
async fn rules(core: &Core) -> Vec<policy::RuleView> {
    core.rules(None).await.unwrap()
}

fn now() -> DateTime<Utc> {
    "2026-06-01T00:00:00Z".parse().unwrap()
}
fn env(id: &str) -> Environment {
    let mut env = Environment::default();
    env.id = id.into();
    env.write_mode = WriteMode::Approval;
    env
}

struct Probe {
    name: &'static str,
    env: &'static str,
    model: &'static str,
    method: &'static str,
    args: Value,
    kwargs: Value,
    effect: Effect,
}
#[allow(clippy::too_many_arguments)]
fn probe(
    name: &'static str,
    env: &'static str,
    model: &'static str,
    method: &'static str,
    args: Value,
    ctx: bool,
    extra: Value,
    effect: Effect,
) -> Probe {
    let mut kwargs = extra.as_object().cloned().unwrap_or_default();
    if ctx {
        kwargs.insert("context".into(), json!({"lang": "es_ES"}));
    }
    Probe {
        name,
        env,
        model,
        method,
        args,
        kwargs: Value::Object(kwargs),
        effect,
    }
}

fn probes() -> Vec<Probe> {
    use Effect::{Delete, Read, Write};
    let n = json!({});
    let p = probe;
    vec![
        p(
            "write_name",
            "env-a",
            "res.partner",
            "write",
            json!([[1], {"name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_email_name",
            "env-a",
            "res.partner",
            "write",
            json!([[1], {"email": "a", "name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_phone",
            "env-a",
            "res.partner",
            "write",
            json!([[1], {"name": "x", "phone": "1"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_command",
            "env-a",
            "res.partner",
            "write",
            json!([[1], {"name": "x", "child_ids": [[0, 0, {"name": "c"}]]}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_6_ids",
            "env-a",
            "res.partner",
            "write",
            json!([[1, 2, 3, 4, 5, 6], {"name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_no_context",
            "env-a",
            "res.partner",
            "write",
            json!([[1], {"name": "x"}]),
            false,
            n.clone(),
            Write,
        ),
        p(
            "write_other_context",
            "env-a",
            "res.partner",
            "write",
            json!([[1], {"name": "x"}]),
            false,
            json!({"context": {"lang": "fr_FR"}}),
            Write,
        ),
        p(
            "write_relational_delete",
            "env-a",
            "res.partner",
            "write",
            json!([[1], {"child_ids": [[2, 3, 0]]}]),
            true,
            n.clone(),
            Delete,
        ),
        p(
            "create_name",
            "env-a",
            "res.partner",
            "create",
            json!([[{"name": "x"}]]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "create_other",
            "env-a",
            "res.partner",
            "create",
            json!([[{"name": "y"}]]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "create_dict",
            "env-a",
            "res.partner",
            "create",
            json!([{"name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "unlink_partner",
            "env-a",
            "res.partner",
            "unlink",
            json!([[1]]),
            true,
            n.clone(),
            Delete,
        ),
        p(
            "unlink_category",
            "env-a",
            "res.partner.category",
            "unlink",
            json!([[1]]),
            true,
            n.clone(),
            Delete,
        ),
        p(
            "write_category",
            "env-a",
            "res.partner.category",
            "write",
            json!([[1], {"name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_country",
            "env-a",
            "res.country",
            "write",
            json!([[1], {"name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "create_country",
            "env-a",
            "res.country",
            "create",
            json!([[{"name": "x"}]]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "action_confirm",
            "env-a",
            "sale.order",
            "action_confirm",
            json!([[1]]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_order_password",
            "env-a",
            "sale.order",
            "write",
            json!([[1], {"password": "p"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_order_name",
            "env-a",
            "sale.order",
            "write",
            json!([[1], {"name": "p"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_list_price_a",
            "env-a",
            "product.product",
            "write",
            json!([[1], {"list_price": 3}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_list_price_b",
            "env-b",
            "product.product",
            "write",
            json!([[1], {"list_price": 3}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_product_name_b",
            "env-b",
            "product.product",
            "write",
            json!([[1], {"name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "write_name_env_b",
            "env-b",
            "res.partner",
            "write",
            json!([[1], {"name": "x"}]),
            true,
            n.clone(),
            Write,
        ),
        p(
            "read_partner_name",
            "env-a",
            "res.partner",
            "read",
            json!([[1]]),
            false,
            json!({"fields": ["name"]}),
            Read,
        ),
        p(
            "read_partner_password",
            "env-a",
            "res.partner",
            "read",
            json!([[1]]),
            false,
            json!({"fields": ["password"]}),
            Read,
        ),
        p(
            "search_read_partner",
            "env-a",
            "res.partner",
            "search_read",
            json!([[["name", "=", "x"]]]),
            false,
            n.clone(),
            Read,
        ),
        p(
            "read_users_name",
            "env-a",
            "res.users",
            "read",
            json!([[1]]),
            false,
            json!({"fields": ["name"]}),
            Read,
        ),
        p(
            "search_users",
            "env-a",
            "res.users",
            "search",
            json!([[["name", "=", "x"]]]),
            false,
            n.clone(),
            Read,
        ),
        p(
            "search_read_order_domain",
            "env-a",
            "sale.order",
            "search_read",
            json!([[["password", "=", "x"]]]),
            false,
            json!({"fields": ["name"]}),
            Read,
        ),
        p(
            "search_read_order_name",
            "env-a",
            "sale.order",
            "search_read",
            json!([[]]),
            false,
            json!({"fields": ["name"]}),
            Read,
        ),
        p(
            "search_read_order_token",
            "env-a",
            "sale.order",
            "search_read",
            json!([[]]),
            false,
            json!({"fields": ["token"]}),
            Read,
        ),
        p(
            "search_read_order_all",
            "env-a",
            "sale.order",
            "search_read",
            json!([[]]),
            false,
            n.clone(),
            Read,
        ),
        p(
            "search_read_order_sort",
            "env-a",
            "sale.order",
            "search_read",
            json!([[]]),
            false,
            json!({"fields": ["name"], "order": "password desc"}),
            Read,
        ),
        p(
            "search_read_company",
            "env-a",
            "res.company",
            "search_read",
            json!([[]]),
            false,
            json!({"fields": ["name"]}),
            Read,
        ),
        p(
            "search_read_bank",
            "env-a",
            "res.bank",
            "search_read",
            json!([[]]),
            false,
            json!({"fields": ["name"]}),
            Read,
        ),
        p(
            "fields_get_bank",
            "env-a",
            "res.bank",
            "fields_get",
            json!([]),
            false,
            n.clone(),
            Read,
        ),
        p(
            "read_order_relational",
            "env-a",
            "sale.order",
            "read",
            json!([[1]]),
            false,
            json!({"fields": ["partner_id.password"]}),
            Read,
        ),
        p(
            "read_product_b",
            "env-b",
            "product.product",
            "read",
            json!([[1]]),
            false,
            json!({"fields": ["list_price"]}),
            Read,
        ),
        p(
            "search_read_product_b",
            "env-b",
            "product.product",
            "search_read",
            json!([[]]),
            false,
            json!({"fields": ["name"]}),
            Read,
        ),
    ]
}

fn describe(d: &Decision<'_>) -> String {
    match d {
        Decision::Blocked(b) => format!("blocked:{}", b.first().map_or("?", |r| r.id.as_str())),
        Decision::ReadOnly => "read_only".into(),
        Decision::Free => "free".into(),
        Decision::Rule { id, revision } => format!("rule:{id}@{revision}"),
        Decision::Individual => "individual".into(),
    }
}

/// Every decision the rule logic gives for each rule alone and for all rules together.
fn table(rules: &[policy::Rule]) -> String {
    let mut out = String::new();
    let probes = probes();
    let now = now();
    for rule in rules {
        let one = std::slice::from_ref(rule);
        for pr in &probes {
            let args = pr.args.as_array().unwrap();
            let kwargs = pr.kwargs.as_object().unwrap();
            let call = EffectiveCall {
                environment_id: pr.env,
                model: pr.model,
                method: pr.method,
                args,
                kwargs,
            };
            let decision = policy::decide(one, &env(pr.env), &call, &pr.effect, now);
            let matches = rule.matches(&call, &pr.effect, now);
            let inference = policy::read_inference_blocked(one, &call, now);
            let model_block =
                policy::first_read_model_block(one, pr.env, pr.model, pr.method, now).is_some();
            let any_field = policy::has_any_field_block(one, pr.env, pr.model, now);
            let _ = writeln!(
                out,
                "{} | {} | {} matches={matches} inference={inference} read_model={model_block} any_field={any_field}",
                rule.id,
                pr.name,
                describe(&decision)
            );
        }
        for model in [
            "res.partner",
            "sale.order",
            "res.company",
            "res.bank",
            "res.users",
            "product.product",
        ] {
            for env_id in ["env-a", "env-b"] {
                let bits: String = [
                    "name",
                    "password",
                    "token",
                    "email",
                    "secret",
                    "list_price",
                    "Password_x",
                    "partner_id.password",
                ]
                .iter()
                .map(|f| {
                    if policy::field_is_blocked(one, env_id, model, "read", f, now) {
                        '1'
                    } else {
                        '0'
                    }
                })
                .collect();
                let _ = writeln!(out, "{} | fields {env_id} {model} | {bits}", rule.id);
            }
        }
    }
    for pr in &probes {
        let args = pr.args.as_array().unwrap();
        let kwargs = pr.kwargs.as_object().unwrap();
        let call = EffectiveCall {
            environment_id: pr.env,
            model: pr.model,
            method: pr.method,
            args,
            kwargs,
        };
        let decision = policy::decide(rules, &env(pr.env), &call, &pr.effect, now);
        let _ = writeln!(out, "ALL | {} | {}", pr.name, describe(&decision));
    }
    out
}

#[tokio::test]
async fn migrated_rules_decide_like_the_stored_ones() {
    let (_tmp, _path, core) = load(FIXTURE).await;
    let loaded: Vec<_> = rules(&core).await.into_iter().map(|v| v.rule).collect();
    assert_eq!(loaded.len(), 18);
    let actual = table(&loaded);
    for (i, (a, e)) in actual.lines().zip(TABLE.lines()).enumerate() {
        assert_eq!(a, e, "behaviour table line {}", i + 1);
    }
    assert_eq!(actual.lines().count(), TABLE.lines().count());
}

#[tokio::test]
async fn alpha7_rules_round_trip_through_save_without_legacy_fields() {
    let (_tmp, path, core) = load(FIXTURE).await;
    let first: Vec<_> = rules(&core).await.into_iter().map(|v| v.rule).collect();
    let original: Value = serde_json::from_str(FIXTURE).unwrap();

    core.set_mcp_json(true).await.unwrap();
    let saved = stored(&path);
    assert_eq!(saved["mcp_json"], true, "the save must have happened");
    let saved_rules = saved["rules"].as_array().unwrap();
    assert_eq!(saved_rules.len(), first.len());
    for (before, after) in original["rules"]
        .as_array()
        .unwrap()
        .iter()
        .zip(saved_rules)
    {
        let id = &before["id"];
        assert_eq!(after["id"], *id);
        assert_eq!(
            after["revision"], before["revision"],
            "{id} keeps its revision"
        );
        assert!(after.get("fields").is_none(), "{id} still stores fields");
        assert!(after["model_selector"].is_object(), "{id}");
        assert!(!after["operations"].as_array().unwrap().is_empty(), "{id}");
        // What an alpha.8 reader requires of a rule.
        for key in [
            "model",
            "method",
            "kind",
            "context",
            "max_records",
            "expires_at",
            "created_at",
        ] {
            assert_eq!(after[key], before[key], "{id}.{key}");
        }
    }

    // Loading what was saved changes nothing, and decides the same.
    drop(core);
    let core = Core::new(path.clone()).unwrap();
    core.unlock(PASSWORD).await.unwrap();
    let second: Vec<_> = rules(&core).await.into_iter().map(|v| v.rule).collect();
    assert_eq!(first, second);
    assert_eq!(table(&second), TABLE);
    core.set_mcp_json(false).await.unwrap();
    assert_eq!(stored(&path)["rules"], saved["rules"]);
}
