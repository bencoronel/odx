//! The write tools: create, write, unlink, call and batch_write, plus dry_run, read_back and approval_status.
use crate::ErrorCode;
use crate::policed::{CallSpec, kw};
use crate::{
    approval::Handling,
    clients::{Capability, ClientIdentity},
    execution::{Core, Target, Upstream},
    odoo::vocabulary::{differs, has_relational_delete, is_read_method, valid_method},
    output::{Outcome, ToolError, ToolOutput},
    policy,
    tools::{
        args::{Args, common, ids, model, with_id},
        files::OutputKind,
        mutations,
    },
};
use serde_json::{Map, Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};

impl Core {
    pub(super) async fn tool_mutation(
        self: &Arc<Self>,
        client: &ClientIdentity,
        name: &str,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool(name, arguments)?;
        let (format, trunc) = common(&mut args)?;
        let to_file = args.bool("to_file")?;
        let dry_run = args.bool("dry_run")?;
        let read_back = args.bool("read_back")?;
        // Absent means wait, as before.
        let wait_approval = !args.has("wait_approval") || args.bool("wait_approval")?;
        let env_name = args.str("env")?;
        let call_context = args.object("context")?;
        let model = model(&mut args)?;
        let call = parse_mutation(name, &mut args, model, call_context)?;
        if is_read_method(&call.method) {
            let Mutation {
                model,
                method,
                positional,
                kwargs,
                call_context,
            } = call;
            // Known reads share the read tools' execution path and permissions.
            let target = self.target(client, &env_name, Capability::OdooRead).await?;
            crate::odoo::json2::reject_positional(&target.env, &positional)?;
            let request = super::query::prepare_read(
                &method,
                positional,
                kwargs,
                target.env.protocol == crate::config::Protocol::Json2,
            )?;
            let mut up = Upstream::start();
            let data = self
                .read_call(
                    CallSpec::read(
                        client,
                        &target,
                        &model,
                        &method,
                        request.args,
                        request.kwargs,
                        &Value::Object(call_context),
                    ),
                    &mut up,
                )
                .await?;
            let mut meta = Map::new();
            up.write_meta(&mut meta);
            let mut out = ToolOutput {
                data,
                meta,
                format,
                trunc,
            };
            if let Some((limit, offset)) = request.page {
                out.page(limit, offset);
            }
            if let Some(limit) = request.name_limit
                && let Some(rows) = out.data.as_array_mut()
            {
                let more = rows.len() > limit;
                rows.truncate(limit);
                if more {
                    out.warn(
                        "refine_query",
                        "more matches exist; refine name or domain (name_search has no offset)",
                    );
                }
            }
            if to_file {
                return self.output_to_file(out, OutputKind::Json, &method).await;
            }
            return Ok(out);
        }
        check_mutation(&call)?;
        let target = self
            .target(client, &env_name, Capability::OdooWriteRequest)
            .await?;
        if name == "call" {
            crate::odoo::json2::reject_positional(&target.env, &call.positional)?;
        }
        // Odoo turns x2many false/null and flat id lists into clear/set; classify them by field type.
        let mut checked = Upstream::start();
        let effect = self
            .classify_mutation_effect(client, &target, &call, &mut checked)
            .await?;
        if dry_run {
            // Match rules against the call the real run sends: its kwargs carry the effective context.
            let mut effective_kwargs = call.kwargs.clone();
            let (context, _) = self
                .effective_context(
                    &target.env,
                    &target.global,
                    &Value::Object(call.call_context.clone()),
                    &call.model,
                    &call.method,
                )
                .await?;
            if has_relational_delete(&context) {
                return Err(ToolError::invalid(
                    "context cannot contain relational delete commands; send them in values",
                ));
            }
            effective_kwargs.insert("context".into(), context);
            let effective = policy::EffectiveCall {
                environment_id: &target.env.id,
                model: &call.model,
                method: &call.method,
                args: &call.positional,
                kwargs: &effective_kwargs,
            };
            let (data, meta) = self
                .dry_run(
                    client,
                    &env_name,
                    &target,
                    effective,
                    &effect,
                    &Value::Object(call.call_context),
                )
                .await?;
            return Ok(ToolOutput {
                data,
                meta,
                format,
                trunc,
            });
        }
        let read_context = Value::Object(call.call_context.clone());
        // JSON-2 calls name their ids in kwargs; read_back then has none to read.
        let written_ids = (call.method == "write").then(|| {
            call.positional
                .first()
                .or_else(|| call.kwargs.get("ids"))
                .cloned()
                .unwrap_or(json!([]))
        });
        let written_fields = mutations::value_fields(&call.method, &call.positional);
        let (model, method) = (call.model.clone(), call.method.clone());
        let submitted = self
            .submit_mutation(
                client,
                &target,
                call,
                effect,
                Handling {
                    detach: !wait_approval,
                    ..Handling::default()
                },
            )
            .await?;
        let (data, up, approval_wait, corrected) = match submitted {
            crate::approval::Submitted::Done(data, up, wait, corrected) => {
                (data, up, wait, corrected)
            }
            crate::approval::Submitted::Pending { id, expires_at } => {
                let mut meta = Map::new();
                checked.write_meta(&mut meta);
                return Ok(ToolOutput {
                    data: json!({"approval_id": id, "status": "pending", "expires_at": expires_at}),
                    meta,
                    format,
                    trunc,
                });
            }
        };
        let mut up = up;
        up.absorb(&checked);
        let mut meta = Map::new();
        up.write_meta(&mut meta);
        meta.insert(
            "approval_wait_ms".into(),
            json!(approval_wait.as_millis() as u64),
        );
        if let Some(values) = corrected {
            meta.insert(crate::approval::CORRECTED.into(), values);
        }
        let data = normalize_mutation_result(name, data);
        let mut out = ToolOutput {
            data,
            meta,
            format,
            trunc,
        };
        if read_back && matches!(method.as_str(), "create" | "write") {
            // The write already succeeded: a failed read-back is a warning, never an error.
            let ids = written_ids.unwrap_or_else(|| out.data.clone());
            match self
                .read_back(
                    client,
                    &env_name,
                    &model,
                    ids,
                    &written_fields,
                    &read_context,
                )
                .await
            {
                Ok(rows) => {
                    out.meta.insert("result".into(), out.data.clone());
                    out.data = rows;
                }
                Err(error) => out.warn(
                    "read_back_failed",
                    format!("write succeeded; reading it back failed: {}", error.message),
                ),
            }
        }
        if to_file {
            // The write succeeded; file failure adds a warning with inline or omitted output instead of reporting write failure.
            match self
                .output_to_file(out.clone(), OutputKind::Json, &method)
                .await
            {
                Ok(saved) => return Ok(saved),
                Err(error) => out.warn(
                    "output_storage_error",
                    format!(
                        "write succeeded but the output file could not be saved: {}",
                        error.message
                    ),
                ),
            }
        }
        if crate::output::fit(out.clone()).is_err() {
            // Oversized results cannot turn a successful write into a reported failure.
            out.warn(
                "output_omitted",
                "write succeeded but its result exceeds the output limit",
            );
            out.data = json!({"omitted": true});
        }
        Ok(out)
    }
    pub(super) async fn tool_approval_status(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("approval_status", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let ids: Vec<String> = args
            .array("ids")?
            .ok_or_else(|| ToolError::invalid("missing ids"))?
            .iter()
            .map(|id| {
                id.as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .map(String::from)
            })
            .collect::<Option<_>>()
            .filter(|ids: &Vec<String>| !ids.is_empty() && ids.len() <= 200)
            .ok_or_else(|| ToolError::invalid("ids must be 1–200 approval_id strings"))?;
        let wait = Duration::from_secs(args.int("wait_seconds", 0, 0, 300)? as u64);
        if !client.capabilities.contains(&Capability::OdooWriteRequest) {
            return Err(ToolError::new(
                ErrorCode::Forbidden,
                "client lacks odoo:write-request capability",
                Outcome::NotSent,
            ));
        }
        let data = self
            .wait_detached_approvals(&client.client_id, &ids, wait)
            .await;
        Ok(ToolOutput {
            data: Value::Array(data),
            meta: Map::new(),
            format,
            trunc,
        })
    }

    pub(super) async fn tool_batch_write(
        self: &Arc<Self>,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("batch_write", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let wait_approval = args.bool("wait_approval")?;
        let wait_seconds = args.int("wait_seconds", 0, 0, 300)? as u64;
        let env_name = args.str("env")?;
        let operations = args
            .array("operations")?
            .ok_or_else(|| ToolError::invalid("missing operations"))?;
        if operations.is_empty() || operations.len() > 50 {
            return Err(ToolError::invalid("operations must contain 1–50 items"));
        }
        let target = self
            .target(client, &env_name, Capability::OdooWriteRequest)
            .await?;

        let mut batch_up = Upstream::start();
        let mut results: Vec<Value> = Vec::with_capacity(operations.len());
        let mut pending_ids: Vec<String> = Vec::new();

        for (index, raw_op) in operations.into_iter().enumerate() {
            let op_label = raw_op
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let model_label = raw_op
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            match self
                .run_batch_op(client, &target, raw_op, &mut batch_up)
                .await
            {
                Ok((op, model, BatchOpOutcome::Executed(result))) => {
                    results.push(json!({
                        "index": index,
                        "op": op,
                        "model": model,
                        "status": "executed",
                        "result": result,
                    }));
                }
                Ok((op, model, BatchOpOutcome::Pending { id, expires_at })) => {
                    pending_ids.push(id.clone());
                    results.push(json!({
                        "index": index,
                        "op": op,
                        "model": model,
                        "status": "pending",
                        "approval_id": id,
                        "expires_at": expires_at,
                    }));
                }
                Err(err) => {
                    results.push(json!({
                        "index": index,
                        "op": op_label,
                        "model": model_label,
                        "status": "error",
                        "error": {
                            "code": err.code,
                            "message": err.message,
                            "outcome": err.outcome,
                        },
                    }));
                }
            }
        }

        if wait_approval && !pending_ids.is_empty() {
            let statuses = self
                .wait_detached_approvals(
                    &client.client_id,
                    &pending_ids,
                    Duration::from_secs(wait_seconds),
                )
                .await;
            let by_id: std::collections::HashMap<String, Value> = statuses
                .into_iter()
                .filter_map(|s| {
                    let id = s["approval_id"].as_str()?.to_owned();
                    Some((id, s))
                })
                .collect();
            pending_ids.clear();
            for entry in &mut results {
                let Some(id) = entry
                    .get("approval_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                else {
                    continue;
                };
                let Some(s) = by_id.get(&id) else {
                    continue;
                };
                let status = s["status"].as_str().unwrap_or("unknown");
                match status {
                    "executed" => {
                        let op_name = entry["op"].as_str().unwrap_or("");
                        let result = normalize_mutation_result(op_name, s["result"].clone());
                        entry["status"] = json!("executed");
                        entry["result"] = result;
                        if let Some(obj) = entry.as_object_mut() {
                            obj.remove("expires_at");
                        }
                    }
                    "pending" | "running" => {
                        entry["status"] = json!(status);
                        pending_ids.push(id);
                    }
                    other => {
                        entry["status"] = json!(other);
                        if let Some(err) = s.get("error") {
                            entry["error"] = err.clone();
                        }
                        if let Some(obj) = entry.as_object_mut() {
                            obj.remove("expires_at");
                        }
                    }
                }
            }
        }

        let (mut executed, mut pending, mut failed) = (0usize, 0usize, 0usize);
        for entry in &results {
            match entry["status"].as_str() {
                Some("executed") => executed += 1,
                Some("pending" | "running") => pending += 1,
                _ => failed += 1,
            }
        }

        let mut data = json!({
            "results": results,
            "pending_ids": pending_ids,
            "summary": {
                "executed": executed,
                "pending": pending,
                "failed": failed,
            },
        });
        if !pending_ids.is_empty() {
            data["hint"] = json!(
                "Pending approvals are queued. Call approval_status(ids=pending_ids, wait_seconds=300) to wait for all human decisions in one call."
            );
        }
        let mut meta = Map::new();
        batch_up.write_meta(&mut meta);
        let mut out = ToolOutput {
            data,
            meta,
            format,
            trunc,
        };
        if crate::output::fit(out.clone()).is_err() {
            out.warn(
                "output_omitted",
                "batch_write succeeded but operation results exceed the output limit",
            );
            if let Some(items) = out.data.get_mut("results").and_then(Value::as_array_mut) {
                for item in items {
                    if item.get("result").is_some() {
                        item["result"] = json!({"omitted": true});
                    }
                }
            }
        }
        Ok(out)
    }

    async fn wait_detached_approvals(
        &self,
        client_id: &str,
        ids: &[String],
        wait: Duration,
    ) -> Vec<Value> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            // Created before reading the statuses, so an outcome stored in between still wakes it.
            let changed = self.detached_changed.notified();
            let statuses = self.detached_status(client_id, ids).await;
            let open = statuses
                .iter()
                .any(|s| matches!(s["status"].as_str(), Some("pending" | "running")));
            if !open || std::time::Instant::now() >= deadline {
                break statuses;
            }
            // The timeout covers what is not an outcome: the deadline, and a lock that empties the list.
            let _ = tokio::time::timeout(Duration::from_secs(1), changed).await;
        }
    }

    async fn classify_mutation_effect(
        &self,
        client: &ClientIdentity,
        target: &Target,
        call: &Mutation,
        checked: &mut Upstream,
    ) -> Result<policy::Effect, ToolError> {
        let Mutation {
            model,
            method,
            positional,
            kwargs,
            call_context,
        } = call;
        let shorthand = mutations::shorthand_keys(method, positional, kwargs);
        let nested = mutations::nested_shorthand_keys(method, positional, kwargs);
        if shorthand.is_empty() && nested.is_empty() {
            return mutations::call_effect(method, positional, kwargs, &[], 0)
                .map_err(ToolError::from);
        }
        let is_x2many = |types: &Value, k: &str| {
            matches!(types[k]["type"].as_str(), Some("one2many" | "many2many"))
        };
        let asked: Vec<&str> = shorthand
            .iter()
            .map(String::as_str)
            .chain(nested.iter().map(|(field, _)| field.as_str()))
            .collect();
        let types = self
            .read_call(
                CallSpec::read(
                    client,
                    target,
                    model,
                    "fields_get",
                    json!([]),
                    Map::from_iter([
                        ("allfields".into(), json!(asked)),
                        ("attributes".into(), json!(["type", "relation"])),
                    ]),
                    &Value::Object(call_context.clone()),
                ),
                checked,
            )
            .await?;
        let x2many: Vec<String> = shorthand
            .into_iter()
            .filter(|k| is_x2many(&types, k))
            .collect();
        // Shorthand inside create/update commands targets comodel fields: one fields_get per comodel.
        let mut nested_deletes = 0;
        let mut comodels: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
        for (field, key) in &nested {
            if let Some(comodel) = types[field.as_str()]["relation"].as_str() {
                comodels.entry(comodel).or_default().push(key);
            }
        }
        for (comodel, keys) in comodels {
            let comodel_types = self
                .read_call(
                    CallSpec::read(
                        client,
                        target,
                        comodel,
                        "fields_get",
                        json!([]),
                        Map::from_iter([
                            ("allfields".into(), json!(keys)),
                            ("attributes".into(), json!(["type"])),
                        ]),
                        &Value::Object(call_context.clone()),
                    ),
                    checked,
                )
                .await?;
            nested_deletes += keys.iter().filter(|k| is_x2many(&comodel_types, k)).count();
        }
        mutations::call_effect(method, positional, kwargs, &x2many, nested_deletes)
            .map_err(ToolError::from)
    }

    pub(super) async fn submit_mutation(
        self: &Arc<Self>,
        client: &ClientIdentity,
        target: &Target,
        call: Mutation,
        effect: policy::Effect,
        handling: Handling,
    ) -> Result<crate::approval::Submitted, ToolError> {
        let Mutation {
            model,
            method,
            positional,
            mut kwargs,
            call_context,
        } = call;
        let (context, context_rules) = self
            .effective_context(
                &target.env,
                &target.global,
                &Value::Object(call_context.clone()),
                &model,
                &method,
            )
            .await?;
        if has_relational_delete(&context) {
            return Err(ToolError::invalid(
                "context cannot contain relational delete commands; send them in values",
            ));
        }
        kwargs.insert("context".into(), context);
        self.submit(
            client,
            target,
            &model,
            &method,
            Value::Array(positional),
            Value::Object(kwargs),
            effect,
            context_rules,
            handling,
        )
        .await
    }

    async fn run_batch_op(
        self: &Arc<Self>,
        client: &ClientIdentity,
        target: &Target,
        raw_op: Value,
        batch_up: &mut Upstream,
    ) -> Result<(String, String, BatchOpOutcome), ToolError> {
        let prepared = prepare_batch_op(target, raw_op)?;
        let mut checked = Upstream::start();
        let effect = self
            .classify_mutation_effect(client, target, &prepared.call, &mut checked)
            .await;
        batch_up.absorb(&checked);
        let effect = effect?;
        let model = prepared.call.model.clone();
        let submitted = self
            .submit_mutation(
                client,
                target,
                prepared.call,
                effect,
                Handling {
                    detach: true,
                    ..Handling::default()
                },
            )
            .await?;
        let outcome = match submitted {
            crate::approval::Submitted::Done(data, up, _, _) => {
                batch_up.absorb(&up);
                BatchOpOutcome::Executed(normalize_mutation_result(&prepared.op, data))
            }
            crate::approval::Submitted::Pending { id, expires_at } => {
                BatchOpOutcome::Pending { id, expires_at }
            }
        };
        Ok((prepared.op, model, outcome))
    }

    /// Records after create/write, with the written fields and display_name, as Odoo now stores them.
    pub(super) async fn read_back(
        &self,
        client: &ClientIdentity,
        env_name: &str,
        model: &str,
        ids: Value,
        fields: &[String],
        call_context: &Value,
    ) -> Result<Value, ToolError> {
        let target = self.target(client, env_name, Capability::OdooRead).await?;
        let mut fields: Vec<String> = fields.to_vec();
        fields.insert(0, "display_name".into());
        let ids = match ids {
            Value::Number(id) => json!([id]),
            other => other,
        };
        self.read_call(
            CallSpec::read(
                client,
                &target,
                model,
                "read",
                json!([ids]),
                kw(&[("fields", json!(with_id(fields)))]),
                call_context,
            ),
            &mut Upstream::start(),
        )
        .await
    }

    /// What create, write or unlink would do, without sending it: how it would be authorized and, for write and
    /// unlink, the records it touches with their current values. Reads need odoo:read like any read.
    pub(super) async fn dry_run(
        &self,
        client: &ClientIdentity,
        env_name: &str,
        target: &Target,
        call: policy::EffectiveCall<'_>,
        effect: &policy::Effect,
        call_context: &Value,
    ) -> Result<(Value, Map<String, Value>), ToolError> {
        let policy::EffectiveCall {
            model,
            method,
            args: positional,
            ..
        } = call;
        if !matches!(method, "create" | "write" | "unlink") {
            return Err(ToolError::invalid(
                "dry_run supports create, write and unlink; call methods run code Odx cannot preview",
            ));
        }
        let (authorization, reason) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let now = v.now();
            let rules = crate::extensions::effective_rules(v)?;
            match policy::decide(&rules, &target.env, &call, effect, now) {
                policy::Decision::Blocked(blocks) => (
                    "blocked",
                    blocks
                        .first()
                        .map(|rule| format!("blocked by {}", policy::trace_rule(rule).describe())),
                ),
                policy::Decision::ReadOnly => ("read_only", None),
                policy::Decision::Free => ("free", None),
                policy::Decision::Rule { .. } => ("rule", None),
                policy::Decision::Individual => (
                    "approval",
                    policy::rule_missing_context(&rules, &call, effect, now).map(|rule| {
                        format!(
                            "{} would approve this, but it needs the context {} and the call has {}",
                            policy::trace_rule(rule).describe(),
                            Value::Object(rule.context.clone()),
                            call.kwargs.get("context").unwrap_or(&json!({})),
                        )
                    }),
                ),
            }
        };
        let mut data = json!({
            "dry_run": true,
            "method": method,
            "authorization": authorization,
            "effect": if *effect == policy::Effect::Delete { "delete" } else { "write" },
        });
        if let Some(reason) = reason {
            data["reason"] = json!(reason);
        }
        let mut meta = Map::new();
        let mut up = Upstream::start();
        if method == "create" {
            data["values"] = positional[0].clone();
        } else {
            let reader = self.target(client, env_name, Capability::OdooRead).await?;
            let ids: Vec<i64> = positional[0]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect();
            let values = positional.get(1).and_then(Value::as_object);
            let fields = mutations::value_fields(method, positional);
            let current = self
                .read_call(
                    CallSpec::read(
                        client,
                        &reader,
                        model,
                        "read",
                        json!([ids]),
                        kw(&[(
                            "fields",
                            json!(with_id(
                                [vec!["display_name".to_owned()], fields.clone()].concat()
                            )),
                        )]),
                        call_context,
                    ),
                    &mut up,
                )
                .await?;
            let rows = current.as_array().cloned().unwrap_or_default();
            let found: HashSet<i64> = rows.iter().filter_map(|r| r["id"].as_i64()).collect();
            let missing: Vec<i64> = ids
                .iter()
                .copied()
                .filter(|id| !found.contains(id))
                .collect();
            let records: Vec<Value> = rows
                .iter()
                .map(|row| {
                    let mut record = json!({"id": row["id"], "display_name": row["display_name"]});
                    if let Some(values) = values {
                        let changes: Map<String, Value> = fields
                            .iter()
                            .filter(|field| differs(&row[field.as_str()], &values[field.as_str()]))
                            .map(|field| {
                                (field.clone(), json!({"old": row[field.as_str()], "new": values[field.as_str()]}))
                            })
                            .collect();
                        record["changes"] = Value::Object(changes);
                    }
                    record
                })
                .collect();
            data["records"] = json!(records);
            if !missing.is_empty() {
                data["missing_ids"] = json!(missing);
            }
        }
        up.write_meta(&mut meta);
        Ok((data, meta))
    }
}

enum BatchOpOutcome {
    Executed(Value),
    Pending {
        id: String,
        expires_at: Option<chrono::DateTime<chrono::Utc>>,
    },
}

/// A mutation call: its model, method and arguments, and the context its caller gave apart.
pub(super) struct Mutation {
    pub(super) model: String,
    pub(super) method: String,
    pub(super) positional: Vec<Value>,
    pub(super) kwargs: Map<String, Value>,
    pub(super) call_context: Map<String, Value>,
}

struct PreparedBatchOp {
    op: String,
    call: Mutation,
}

fn normalize_mutation_result(op: &str, data: Value) -> Value {
    if op == "create" {
        match data {
            Value::Number(id) => json!([id]),
            other => other,
        }
    } else {
        data
    }
}

/// The call of `op`: create, write, unlink, or any other for `call`, with its kwargs.context taken out.
fn parse_mutation(
    op: &str,
    args: &mut Args,
    model: String,
    mut call_context: Map<String, Value>,
) -> Result<Mutation, ToolError> {
    let (method, positional, kwargs) = match op {
        "create" => {
            let values = args
                .raw("values")
                .ok_or_else(|| ToolError::invalid("missing values"))?;
            (op.to_owned(), vec![values], Map::new())
        }
        "write" => {
            let positional = vec![json!(ids(args)?), Value::Object(args.object("values")?)];
            (op.to_owned(), positional, Map::new())
        }
        "unlink" => (op.to_owned(), vec![json!(ids(args)?)], Map::new()),
        _ => {
            let method = args.str("method")?;
            if !valid_method(&method) {
                return Err(ToolError::invalid(format!("method not allowed: {method}")));
            }
            let positional = args.array("args")?.unwrap_or_default();
            let mut kwargs = args.object("kwargs")?;
            if let Some(ctx) = kwargs.remove("context") {
                if args.has("context") {
                    return Err(ToolError::invalid(
                        "set context in context or kwargs.context, not both",
                    ));
                }
                let Value::Object(ctx) = ctx else {
                    return Err(ToolError::invalid("kwargs.context must be an object"));
                };
                call_context = ctx;
            }
            (method, positional, kwargs)
        }
    };
    Ok(Mutation {
        model,
        method,
        positional,
        kwargs,
        call_context,
    })
}

/// Checks a mutation before anything is asked of Odoo; its effect is classified later, by field type.
fn check_mutation(call: &Mutation) -> Result<(), ToolError> {
    mutations::call_effect(&call.method, &call.positional, &call.kwargs, &[], 0)?;
    // Odoo applies default_* context values to the records a call creates, x2many commands included.
    if has_relational_delete(&Value::Object(call.call_context.clone())) {
        return Err(ToolError::invalid(
            "context cannot contain relational delete commands; send them in values",
        ));
    }
    Ok(())
}

fn prepare_batch_op(target: &Target, raw_op: Value) -> Result<PreparedBatchOp, ToolError> {
    let mut op_args = Args::new(
        raw_op,
        &[
            "op",
            "model",
            "ids",
            "values",
            "vals_list",
            "method",
            "args",
            "kwargs",
            "context",
        ],
    )?;
    let op = op_args.str("op")?;
    if !matches!(op.as_str(), "create" | "write" | "unlink" | "call") {
        return Err(ToolError::invalid(
            "op must be create, write, unlink or call",
        ));
    }
    let model = model(&mut op_args)?;
    let call_context = op_args.object("context")?;

    let disallowed: &[&str] = match op.as_str() {
        "create" => &["ids", "method", "args", "kwargs"],
        "write" => &["vals_list", "method", "args", "kwargs"],
        "unlink" => &["values", "vals_list", "method", "args", "kwargs"],
        _ => &["values", "vals_list"],
    };
    for key in disallowed {
        if op_args.has(key) {
            return Err(ToolError::invalid(format!(
                "{key} is not allowed for op {op}"
            )));
        }
    }

    match op.as_str() {
        "create" => match (op_args.raw("values"), op_args.raw("vals_list")) {
            (Some(_), Some(_)) => {
                return Err(ToolError::invalid("set values or vals_list, not both"));
            }
            (None, None) => {
                return Err(ToolError::invalid("missing values or vals_list"));
            }
            (Some(values), None) if !values.is_object() => {
                return Err(ToolError::invalid("values must be a JSON object"));
            }
            (Some(_), None) => {}
            (None, Some(list)) => {
                if !list.is_array() {
                    return Err(ToolError::invalid("vals_list must be a list"));
                }
                op_args.map.insert("values".into(), list);
            }
        },
        "write" if !op_args.has("values") => {
            ids(&mut op_args)?;
            return Err(ToolError::invalid("missing values"));
        }
        "call" => {
            let method = op_args.str("method")?;
            if is_read_method(&method) {
                return Err(ToolError::invalid(format!(
                    "method {method} is a read method; batch_write only supports write operations"
                )));
            }
        }
        _ => {}
    }

    let mut call = parse_mutation(&op, &mut op_args, model, call_context)?;
    if op == "call" {
        if op_args.has("ids") {
            let call_ids = ids(&mut op_args)?;
            if call.kwargs.contains_key("ids") {
                return Err(ToolError::invalid("set ids in ids or kwargs.ids, not both"));
            }
            if target.env.protocol == crate::config::Protocol::Json2 {
                call.kwargs.insert("ids".into(), json!(call_ids));
            } else {
                call.positional.insert(0, json!(call_ids));
            }
        }
        crate::odoo::json2::reject_positional(&target.env, &call.positional)?;
    }
    check_mutation(&call)?;
    Ok(PreparedBatchOp { op, call })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Environment, Protocol};

    #[test]
    fn batch_operations_keep_their_own_arguments_and_errors() {
        let prepare = |protocol, op: Value| {
            let target = Target {
                env: Environment {
                    protocol,
                    ..Environment::default()
                },
                global: json!({}),
                session: 0,
            };
            prepare_batch_op(&target, op)
                .map(|p| {
                    (
                        Value::Array(p.call.positional),
                        Value::Object(p.call.kwargs),
                    )
                })
                .map_err(|e| e.message)
        };
        let legacy = |op| prepare(Protocol::LegacyJsonrpc, op);
        assert_eq!(
            legacy(json!({"op":"create","model":"m","vals_list":[{"a":1},{"a":2}]})).unwrap(),
            (json!([[{"a":1},{"a":2}]]), json!({}))
        );
        // The ids of a call go first in args, or in kwargs for JSON-2.
        let call = json!({"op":"call","model":"m","method":"go","ids":[3],"kwargs":{"x":1}});
        assert_eq!(
            legacy(call.clone()).unwrap(),
            (json!([[3]]), json!({"x":1}))
        );
        assert_eq!(
            prepare(Protocol::Json2, call).unwrap(),
            (json!([]), json!({"x":1,"ids":[3]}))
        );
        for (op, message) in [
            (
                json!({"op":"create","model":"m"}),
                "missing values or vals_list",
            ),
            (
                json!({"op":"create","model":"m","values":{"a":1},"vals_list":[{"a":1}]}),
                "set values or vals_list, not both",
            ),
            (
                json!({"op":"create","model":"m","values":[{"a":1}]}),
                "values must be a JSON object",
            ),
            (json!({"op":"write","model":"m"}), "missing ids"),
            (
                json!({"op":"write","model":"m","ids":[1]}),
                "missing values",
            ),
            (
                json!({"op":"call","model":"m","method":"go","ids":[1],"kwargs":{"ids":[1]}}),
                "set ids in ids or kwargs.ids, not both",
            ),
            (
                json!({"op":"call","model":"m","method":"go","context":{},"kwargs":{"context":{}}}),
                "set context in context or kwargs.context, not both",
            ),
            // call_effect still validates before anything is sent.
            (
                json!({"op":"call","model":"m","method":"copy","args":[[1],{"t":[[2,1]]}]}),
                "copy forbids relational delete commands in defaults",
            ),
        ] {
            assert_eq!(legacy(op).unwrap_err(), message);
        }
    }
}
