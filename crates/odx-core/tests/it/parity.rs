//! The authorization decision of an Odoo call must be the same through every path that makes it:
//! an MCP tool call, the write `dry_run`, the shell and the approval dispatch revalidation.
use crate::{flow, support};
use odx_core::{
    ActivityFilter, Authorization, ClientIdentity, Core, EnvironmentDraft, Protocol, RuleDraft,
    ShellCall, WriteMode,
};
use serde_json::{Map, Value, json};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Blocked,
    ReadOnly,
    Approval,
    Rule,
    Free,
    /// Sent, authorization not distinguishable (reads, shell).
    Ran,
}

const MODES: [WriteMode; 4] = [
    WriteMode::ReadOnly,
    WriteMode::Approval,
    WriteMode::Temporary,
    WriteMode::Permanent,
];
const RULES: [&str; 4] = ["none", "block_model", "block_field", "approve"];
const METHODS: [&str; 6] = [
    "read",
    "create",
    "write",
    "unlink",
    "arbitrary",
    "write_rel_delete",
];

fn rule_json(kind: &str, env: &str) -> Option<Value> {
    let base = json!({"environment_id": env, "model": "res.partner", "context": {"lang":"es_ES"},
        "max_records": 5, "method": "all", "kind": "method"});
    let patch = match kind {
        "none" => return None,
        "block_model" => json!({"action":"block","operations":["read","write","delete"],
            "model_selector":{"kind":"exact","value":"res.partner"}}),
        "block_field" => json!({"action":"block","kind":"fields","fields":["password"],
            "operations":["read","write","delete"],"model_selector":{"kind":"all"},
            "field_selectors":[{"kind":"exact","value":"password"}]}),
        _ => json!({"action":"approve"}),
    };
    let mut rule = base;
    for (k, v) in patch.as_object().unwrap() {
        rule[k] = v.clone();
    }
    Some(rule)
}

/// (tool, tool arguments, shell method, shell args)
fn call_for(method: &str) -> (&'static str, Value, &'static str, Value) {
    let values = json!({"name":"x","password":"s"});
    let rel = json!({"name":"x","password":"s","child_ids":[[2,3,0]]});
    match method {
        "read" => (
            "read",
            json!({"env":"A","model":"res.partner","ids":[1]}),
            "read",
            json!([[1]]),
        ),
        "create" => (
            "create",
            json!({"env":"A","model":"res.partner","values":values}),
            "create",
            json!([values]),
        ),
        "write" => (
            "write",
            json!({"env":"A","model":"res.partner","ids":[1],"values":values}),
            "write",
            json!([[1], values]),
        ),
        "unlink" => (
            "unlink",
            json!({"env":"A","model":"res.partner","ids":[1]}),
            "unlink",
            json!([[1]]),
        ),
        "arbitrary" => (
            "call",
            json!({"env":"A","model":"res.partner","method":"action_custom","args":[[3,5]]}),
            "action_custom",
            // [3, 5] reads as a relational-delete command to the args-only classification.
            json!([[3, 5]]),
        ),
        _ => (
            "write",
            json!({"env":"A","model":"res.partner","ids":[1],"values":rel}),
            "write",
            json!([[1], rel]),
        ),
    }
}

struct Fixture {
    core: Arc<Core>,
    env: String,
    client: ClientIdentity,
    _sim: support::Simulator,
    _tmp: tempfile::TempDir,
}

async fn fixture(mode: WriteMode, rule: &str) -> Fixture {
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
    if let Some(rule) = rule_json(rule, &env) {
        let draft: RuleDraft = serde_json::from_value(rule).unwrap();
        core.save_rule(draft).await.unwrap();
    }
    let client = flow::client(&core).await;
    Fixture {
        core,
        env,
        client,
        _sim: sim,
        _tmp: tmp,
    }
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

fn from_error(code: &str, message: &str) -> Outcome {
    match (code, message) {
        ("forbidden", m)
            if m.contains("read-only") || m.contains("denied by environment policy") =>
        {
            Outcome::ReadOnly
        }
        ("forbidden", _) => Outcome::Blocked,
        _ => Outcome::Ran,
    }
}

async fn mcp(f: &Fixture, tool: &str, mut args: Value) -> (Outcome, Option<String>) {
    if tool != "read" {
        args["wait_approval"] = json!(false);
    }
    match f.core.run_tool(&f.client, tool, args).await {
        Err(e) => (from_error(e.code.as_str(), &e.message), None),
        Ok(out) if out.data["status"] == "pending" => (
            Outcome::Approval,
            out.data["approval_id"].as_str().map(str::to_owned),
        ),
        Ok(_) if tool == "read" => (Outcome::Ran, None),
        Ok(_) => (
            match last_authorization(&f.core).await {
                Some(Authorization::Rule { .. }) => Outcome::Rule,
                Some(Authorization::Free) => Outcome::Free,
                _ => Outcome::Ran,
            },
            None,
        ),
    }
}

async fn dry_run(f: &Fixture, tool: &str, mut args: Value) -> Outcome {
    args["dry_run"] = json!(true);
    match f.core.run_tool(&f.client, tool, args).await {
        Err(e) => from_error(e.code.as_str(), &e.message),
        Ok(out) => match out.data["authorization"].as_str().unwrap() {
            "blocked" => Outcome::Blocked,
            "read_only" => Outcome::ReadOnly,
            "approval" => Outcome::Approval,
            "rule" => Outcome::Rule,
            "free" => Outcome::Free,
            other => panic!("unknown dry_run authorization {other}"),
        },
    }
}

async fn shell(f: &Fixture, method: &str, args: Value) -> Outcome {
    match f
        .core
        .shell_call(ShellCall {
            environment_id: f.env.clone(),
            model: "res.partner".into(),
            method: method.into(),
            args: args.as_array().cloned().unwrap_or_default(),
            kwargs: Map::new(),
            context: Map::new(),
            confirmed: true,
            client_id: None,
            client_revision: None,
        })
        .await
    {
        Err(e) => from_error(e.code.as_str(), &e.message),
        Ok(_) => Outcome::Ran,
    }
}

/// Shell confirmation stands in for approval and never distinguishes rule/free.
fn coarse(o: Outcome) -> Outcome {
    match o {
        Outcome::Approval | Outcome::Rule | Outcome::Free => Outcome::Ran,
        o => o,
    }
}

#[tokio::test]
async fn every_path_reaches_the_same_authorization_decision() {
    let mut report = Vec::new();
    for mode in MODES {
        for rule in RULES {
            for method in METHODS {
                let f = fixture(mode, rule).await;
                let (tool, args, shell_method, shell_args) = call_for(method);
                let (via_tool, pending) = mcp(&f, tool, args.clone()).await;
                let case = format!("mode={mode:?} rule={rule} method={method}");
                if method != "read" && method != "arbitrary" {
                    let via_dry = dry_run(&f, tool, args.clone()).await;
                    if via_dry != via_tool {
                        report.push(format!("{case}: tool={via_tool:?} dry_run={via_dry:?}"));
                    }
                }
                let via_shell = shell(&f, shell_method, shell_args).await;
                if via_shell != coarse(via_tool) {
                    report.push(format!("{case}: tool={via_tool:?} shell={via_shell:?}"));
                }
                // Dispatch revalidates the same decision: an untouched pending request still runs.
                if let Some(id) = pending {
                    let executed = f.core.decide(&id, true).await;
                    if executed.is_err() {
                        report.push(format!("{case}: approval dispatch refused {executed:?}"));
                    }
                }
            }
        }
    }
    // Disagreements known and kept on purpose: none. Reads are covered by tests/it/read_parity.rs.
    let known: Vec<String> = Vec::new();
    report.sort();
    assert_eq!(report, known, "paths disagree beyond the known cases");
}

/// A block rule limited to write operations does not block `unlink` at submit, so the human-approved
/// request must still be dispatched: revalidation uses the same delete-aware classification.
#[tokio::test]
async fn an_approved_unlink_is_dispatched_under_a_write_only_block_rule() {
    let f = fixture(WriteMode::Approval, "none").await;
    let mut rule = rule_json("block_model", &f.env).unwrap();
    rule["operations"] = json!(["write"]);
    f.core
        .save_rule(serde_json::from_value::<RuleDraft>(rule).unwrap())
        .await
        .unwrap();
    let (_, args, _, _) = call_for("unlink");
    let (outcome, pending) = mcp(&f, "unlink", args).await;
    assert_eq!(outcome, Outcome::Approval);
    f.core.decide(&pending.unwrap(), true).await.unwrap();
    assert!(matches!(
        last_authorization(&f.core).await,
        Some(Authorization::Individual)
    ));
}
