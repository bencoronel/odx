//! The write tools: create, write, unlink and call, plus dry_run, read_back and approval_status.
use super::registry::{Target, is_read_method};
use crate::ErrorCode;
use crate::policed::CallSpec;
use crate::{
    clients::{Capability, ClientIdentity},
    execution::{Core, Upstream},
    output::{Outcome, ToolError, ToolOutput},
    policy,
    tools::{
        args::{Args, common, ids, kw, model, valid_method, with_id},
        files::OutputKind,
        mutations,
        query::effective_context,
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
        let explicit_context = args.has("context");
        let mut call_context = args.object("context")?;
        let model = model(&mut args)?;
        // Method, args, kwargs without context, effect. create/write/unlink share call validation and delete policy.
        let (method, positional, mut kwargs, mut effect) = match name {
            "create" | "write" | "unlink" => {
                let positional = match name {
                    "create" => vec![
                        args.raw("values")
                            .ok_or_else(|| ToolError::invalid("missing values"))?,
                    ],
                    "write" => vec![
                        json!(ids(&mut args)?),
                        Value::Object(args.object("values")?),
                    ],
                    _ => vec![json!(ids(&mut args)?)],
                };
                let effect = mutations::call_effect(name, &positional, &Map::new(), &[], 0)?;
                (name.to_string(), positional, Map::new(), effect)
            }
            _ => {
                let method = args.str("method")?;
                if !valid_method(&method) {
                    return Err(ToolError::invalid(format!("method not allowed: {method}")));
                }
                let positional = args.array("args")?.unwrap_or_default();
                let mut kwargs = args.object("kwargs")?;
                if let Some(ctx) = kwargs.remove("context") {
                    if explicit_context {
                        return Err(ToolError::invalid(
                            "set context in context or kwargs.context, not both",
                        ));
                    }
                    let Value::Object(ctx) = ctx else {
                        return Err(ToolError::invalid("kwargs.context must be an object"));
                    };
                    call_context = ctx;
                }
                if is_read_method(&method) {
                    // Known reads share the read tools' execution path and permissions.
                    let target = self.target(client, &env_name, Capability::OdooRead).await?;
                    crate::odoo::json2::reject_positional(&target.env, &positional)?;
                    let request = super::query::prepare_read(
                        &method,
                        positional.clone(),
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
                            out.warn("refine_query", "more matches exist; refine name or domain (name_search has no offset)");
                        }
                    }
                    if to_file {
                        return self.output_to_file(out, OutputKind::Json, &method).await;
                    }
                    return Ok(out);
                }
                let effect = if is_read_method(&method) {
                    policy::Effect::Read
                } else {
                    mutations::call_effect(&method, &positional, &kwargs, &[], 0)?
                };
                (method, positional, kwargs, effect)
            }
        };
        // Odoo applies default_* context values to the records a call creates, x2many commands included.
        if mutations::has_relational_delete(&Value::Object(call_context.clone())) {
            return Err(ToolError::invalid(
                "context cannot contain relational delete commands; send them in values",
            ));
        }
        let target = self
            .target(client, &env_name, Capability::OdooWriteRequest)
            .await?;
        if name == "call" {
            crate::odoo::json2::reject_positional(&target.env, &positional)?;
        }
        // Odoo turns x2many false/null and flat id lists into clear/set; classify them by field type.
        let mut checked = Upstream::start();
        let args_list = &positional;
        let shorthand = mutations::shorthand_keys(&method, args_list, &kwargs);
        let nested = mutations::nested_shorthand_keys(&method, args_list, &kwargs);
        if !shorthand.is_empty() || !nested.is_empty() {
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
                        &target,
                        &model,
                        "fields_get",
                        json!([]),
                        Map::from_iter([
                            ("allfields".into(), json!(asked)),
                            ("attributes".into(), json!(["type", "relation"])),
                        ]),
                        &Value::Object(call_context.clone()),
                    ),
                    &mut checked,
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
                            &target,
                            comodel,
                            "fields_get",
                            json!([]),
                            Map::from_iter([
                                ("allfields".into(), json!(keys)),
                                ("attributes".into(), json!(["type"])),
                            ]),
                            &Value::Object(call_context.clone()),
                        ),
                        &mut checked,
                    )
                    .await?;
                nested_deletes += keys.iter().filter(|k| is_x2many(&comodel_types, k)).count();
            }
            effect = mutations::call_effect(&method, args_list, &kwargs, &x2many, nested_deletes)?;
        }
        if dry_run {
            // Match rules against the call the real run sends: its kwargs carry the effective context.
            let mut effective_kwargs = kwargs.clone();
            effective_kwargs.insert(
                "context".into(),
                effective_context(
                    &target.global,
                    &target.env.context,
                    &Value::Object(call_context.clone()),
                ),
            );
            let call = policy::EffectiveCall {
                environment_id: &target.env.id,
                model: &model,
                method: &method,
                args: &positional,
                kwargs: &effective_kwargs,
            };
            let (data, meta) = self
                .dry_run(
                    client,
                    &env_name,
                    &target,
                    call,
                    &effect,
                    &Value::Object(call_context),
                )
                .await?;
            return Ok(ToolOutput {
                data,
                meta,
                format,
                trunc,
            });
        }
        let read_context = Value::Object(call_context.clone());
        kwargs.insert(
            "context".into(),
            effective_context(
                &target.global,
                &target.env.context,
                &Value::Object(call_context),
            ),
        );
        // JSON-2 calls name their ids in kwargs; read_back then has none to read.
        let written_ids = (method == "write").then(|| {
            positional
                .first()
                .or_else(|| kwargs.get("ids"))
                .cloned()
                .unwrap_or(json!([]))
        });
        let written_fields = mutations::value_fields(&method, &positional);
        let submitted = self
            .submit(
                client,
                &target,
                &model,
                &method,
                Value::Array(positional),
                Value::Object(kwargs),
                effect,
                !wait_approval,
            )
            .await?;
        let (data, up, approval_wait) = match submitted {
            crate::approval::Submitted::Done(data, up, wait) => (data, up, wait),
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
        let data = if name == "create" {
            match data {
                Value::Number(id) => json!([id]),
                other => other,
            }
        } else {
            data
        };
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
        let deadline = std::time::Instant::now() + wait;
        let data = loop {
            let statuses = self.detached_status(&client.client_id, &ids).await;
            let open = statuses
                .iter()
                .any(|s| matches!(s["status"].as_str(), Some("pending" | "running")));
            if !open || std::time::Instant::now() >= deadline {
                break statuses;
            }
            // shortcut: polls each second; a notify per decision would answer sooner if that ever matters.
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        Ok(ToolOutput {
            data: Value::Array(data),
            meta: Map::new(),
            format,
            trunc,
        })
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
        let authorization = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let now = v.now();
            match policy::decide(&v.data().rules, &target.env, &call, effect, now) {
                policy::Decision::Blocked(_) => "blocked",
                policy::Decision::ReadOnly => "read_only",
                policy::Decision::Free => "free",
                policy::Decision::Rule { .. } => "rule",
                policy::Decision::Individual => "approval",
            }
        };
        let mut data = json!({
            "dry_run": true,
            "method": method,
            "authorization": authorization,
            "effect": if *effect == policy::Effect::Delete { "delete" } else { "write" },
        });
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
                            .filter(|field| mutations::differs(&row[field.as_str()], &values[field.as_str()]))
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
