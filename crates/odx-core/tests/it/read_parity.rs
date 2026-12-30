//! A read gets the same verdict through every path: MCP tools, the desktop Terminal (and saved views /
//! monitors, which use the same `shell_call`) and an agent's `terminal_run`, which the app runs as a
//! `ShellCall` carrying the client's id. No path is exempt from block rules or field protection.
use crate::{flow, support};
use odx_core::{ClientIdentity, Core, EnvironmentDraft, Protocol, RuleDraft, ShellCall};
use serde_json::{Map, Value, json};
use std::sync::Arc;

const SECRET: &str = "fixture-secret-password";

#[derive(Clone, Copy, Debug)]
enum Rule {
    None,
    /// Read-block of `name` on the related model `nest.partner`.
    RelatedField,
    /// Read-block of `password` on every model.
    Field,
    /// Read-block of the whole model `res.partner`.
    Model,
}

fn rule(kind: Rule) -> Option<RuleDraft> {
    let (model, fields, selector) = match kind {
        Rule::None => return None,
        Rule::RelatedField => (
            "nest.partner",
            Some(json!(["name"])),
            json!({"kind":"exact","value":"nest.partner"}),
        ),
        Rule::Field => ("", Some(json!(["password"])), json!({"kind":"all"})),
        Rule::Model => (
            "res.partner",
            None,
            json!({"kind":"exact","value":"res.partner"}),
        ),
    };
    Some(
        serde_json::from_value(json!({"environment_id":"", "model":model, "method":"all",
            "kind": if fields.is_some() { "fields" } else { "method" }, "action":"block",
            "scope":{"kind":"global"}, "operations":["read"], "model_selector":selector,
            "fields":fields, "context":{}, "max_records":0}))
        .unwrap(),
    )
}

struct Case {
    name: &'static str,
    rule: Rule,
    tool: &'static str,
    model: &'static str,
    /// MCP arguments besides env/model.
    arguments: Value,
    /// Shell: method, positional args, kwargs.
    method: &'static str,
    args: Value,
    kwargs: Value,
}

fn cases() -> Vec<Case> {
    let domain = json!([["partner_id.name", "=", "Acme"]]);
    vec![
        Case {
            name: "relational read-block in the domain, search_read",
            rule: Rule::RelatedField,
            tool: "search_read",
            model: "nest.order",
            arguments: json!({"fields":["id"],"domain":domain}),
            method: "search_read",
            args: json!([domain]),
            kwargs: json!({"fields":["id"]}),
        },
        Case {
            name: "relational read-block in the domain, search_count",
            rule: Rule::RelatedField,
            tool: "search_count",
            model: "nest.order",
            arguments: json!({"domain":domain}),
            method: "search_count",
            args: json!([domain]),
            kwargs: json!({}),
        },
        Case {
            name: "relational path on an unblocked field, search_read",
            rule: Rule::RelatedField,
            tool: "search_read",
            model: "nest.order",
            arguments: json!({"fields":["id"],"domain":[["partner_id.country_id","!=",false]]}),
            method: "search_read",
            args: json!([[["partner_id.country_id", "!=", false]]]),
            kwargs: json!({"fields":["id"]}),
        },
        Case {
            name: "field block, explicit fields",
            rule: Rule::Field,
            tool: "search_read",
            model: "res.partner",
            arguments: json!({"fields":["id","name","password"]}),
            method: "search_read",
            args: json!([[]]),
            kwargs: json!({"fields":["id","name","password"]}),
        },
        Case {
            name: "model block, search_read",
            rule: Rule::Model,
            tool: "search_read",
            model: "res.partner",
            arguments: json!({"fields":["id"]}),
            method: "search_read",
            args: json!([[]]),
            kwargs: json!({"fields":["id"]}),
        },
        Case {
            name: "model block, read",
            rule: Rule::Model,
            tool: "read",
            model: "res.partner",
            arguments: json!({"ids":[1],"fields":["id"]}),
            method: "read",
            args: json!([[1]]),
            kwargs: json!({"fields":["id"]}),
        },
        Case {
            name: "control: plain allowed read",
            rule: Rule::None,
            tool: "search_read",
            model: "res.partner",
            arguments: json!({"fields":["id","display_name"]}),
            method: "search_read",
            args: json!([[]]),
            kwargs: json!({"fields":["id","display_name"]}),
        },
    ]
}

/// What a client may observe: refused, or the rows (never the protected value).
#[derive(Debug, PartialEq)]
enum Verdict {
    /// `sent`: the query reached Odoo before being refused.
    Refused {
        sent: bool,
    },
    Rows {
        leaked: bool,
        redacted: bool,
    },
}

#[allow(clippy::print_stdout, reason = "test diagnostics")]
fn verdict(result: Result<Value, String>, sent: bool) -> Verdict {
    match result {
        Err(message) => {
            println!("   refused: {message}");
            Verdict::Refused { sent }
        }
        Ok(data) => Verdict::Rows {
            leaked: data.to_string().contains(SECRET),
            redacted: data.to_string().contains("[REDACTED]"),
        },
    }
}

async fn fixture(
    rule: Rule,
) -> (
    Arc<Core>,
    String,
    ClientIdentity,
    support::Simulator,
    tempfile::TempDir,
) {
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
    if let Some(draft) = self::rule(rule) {
        core.save_rule(draft).await.unwrap();
    }
    let client = flow::client(&core).await;
    (core, env, client, sim, tmp)
}

#[allow(clippy::print_stdout, reason = "test diagnostics")]
#[tokio::test]
async fn reads_get_the_same_verdict_on_every_path() {
    let mut report = Vec::new();
    for case in cases() {
        let (core, env, client, _sim, _tmp) = fixture(case.rule).await;
        let mut arguments = case.arguments.clone();
        arguments["env"] = json!("A");
        arguments["model"] = json!(case.model);
        arguments["format"] = json!("json");
        let sent = |sim: &support::Simulator| {
            sim.counts
                .calls()
                .iter()
                .any(|a| a.get(4) == Some(&json!(case.method)))
        };
        let mcp = verdict(
            core.run_tool(&client, case.tool, arguments)
                .await
                .map(|out| out.data)
                .map_err(|e| e.message),
            sent(&_sim),
        );
        let shell = |client_id: Option<&ClientIdentity>| {
            let (core, _sim) = (core.clone(), &_sim);
            let call = ShellCall {
                environment_id: env.clone(),
                model: case.model.into(),
                method: case.method.into(),
                args: case.args.as_array().cloned().unwrap_or_default(),
                kwargs: case.kwargs.as_object().cloned().unwrap_or_else(Map::new),
                context: Map::new(),
                confirmed: true,
                client_id: client_id.map(|c| c.client_id.clone()),
                client_revision: client_id.map(|c| c.revision),
            };
            async move {
                let result = core
                    .shell_call(call)
                    .await
                    .map(|r| r.data)
                    .map_err(|e| format!("{}: {}", e.code, e.message));
                verdict(result, sent(_sim))
            }
        };
        let human = shell(None).await;
        let agent = shell(Some(&client)).await;
        println!(
            "{}: mcp={mcp:?} terminal={human:?} terminal_run={agent:?}",
            case.name
        );
        if let Verdict::Rows { leaked: true, .. } = mcp {
            report.push(format!("{}: mcp leaks the protected value", case.name));
        }
        for (path, got) in [("terminal", &human), ("terminal_run", &agent)] {
            if *got != mcp {
                report.push(format!("{}: mcp={mcp:?} {path}={got:?}", case.name));
            }
        }
    }
    assert!(report.is_empty(), "paths disagree:\n{}", report.join("\n"));
}

/// Without named fields Odoo would answer with every field. No path may ask it for a protected one:
/// the field names are looked up first and the request lists only the unprotected ones.
#[tokio::test]
async fn reads_without_fields_never_request_a_protected_field() {
    for (method, args) in [("search_read", json!([[]])), ("read", json!([[1]]))] {
        for as_agent in [false, true] {
            let (core, env, client, sim, _tmp) = fixture(Rule::Field).await;
            let result = core
                .shell_call(ShellCall {
                    environment_id: env,
                    model: "res.partner".into(),
                    method: method.into(),
                    args: args.as_array().cloned().unwrap(),
                    kwargs: Map::new(),
                    context: Map::new(),
                    confirmed: true,
                    client_id: as_agent.then(|| client.client_id.clone()),
                    client_revision: as_agent.then_some(client.revision),
                })
                .await;
            let result = result.unwrap();
            let sent = sim
                .counts
                .calls()
                .into_iter()
                .find(|a| a.get(4) == Some(&json!(method)))
                .unwrap();
            let requested = sent[6]["fields"]
                .as_array()
                .or_else(|| sent[5][1].as_array())
                .expect("explicit fields");
            assert!(!requested.is_empty());
            assert!(
                !requested.contains(&json!("password")),
                "{method} agent={as_agent}"
            );
            let row = &result.data[0];
            assert_eq!(row["password"], "[REDACTED]", "{method} agent={as_agent}");
            assert_eq!(row["__odx_redacted_fields"], json!(["password"]));
            assert!(!result.data.to_string().contains(SECRET));
        }
    }
}
