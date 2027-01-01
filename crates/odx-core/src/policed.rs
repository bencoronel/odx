//! The one pipeline every policed Odoo call goes through, whoever makes it: an MCP read, the desktop
//! Terminal, a saved view or monitor, or an agent's `terminal_run`. Credentials rejection, field
//! protection, relational domain paths, block rules, audit and the pre-send policy re-check live here only.
use crate::ErrorCode;
use crate::{
    audit::{AuditDetails, AuditOutcome},
    clients::ClientIdentity,
    config::{Environment, Protocol},
    error::OdxError,
    execution::{AuditedCall, Core, Target, Upstream},
    odoo::vocabulary::{has_relational_delete, is_identifier, valid_model},
    output::{Outcome, ToolError},
    policy,
};
use serde_json::{Map, Value, json};

/// Named arguments of a call.
pub(crate) fn kw(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

type UidArgs<'a> = Box<dyn Fn(Option<i64>) -> Value + Send + Sync + 'a>;

/// A call to send through the policy pipeline. `kwargs.context` is merged here from the target's
/// global and environment context and `call_context`.
pub(crate) struct CallSpec<'a> {
    /// The client making the call, `None` for the human at the desktop.
    pub(crate) actor: Option<&'a str>,
    pub(crate) target: &'a Target,
    pub(crate) model: &'a str,
    pub(crate) method: &'a str,
    /// Positional arguments from the session uid; `None` before login.
    pub(crate) args: UidArgs<'a>,
    pub(crate) kwargs: Map<String, Value>,
    pub(crate) call_context: &'a Value,
    pub(crate) max_response: usize,
    /// May modify data: a method outside the read catalog, confirmed by the caller.
    pub(crate) write: bool,
    /// The plugin the call is made for, named in the audit.
    pub(crate) via: Option<&'a str>,
}

impl<'a> CallSpec<'a> {
    /// A read for an MCP client, with the usual 16 MiB response limit.
    pub(crate) fn read(
        client: &'a ClientIdentity,
        target: &'a Target,
        model: &'a str,
        method: &'a str,
        args: Value,
        kwargs: Map<String, Value>,
        call_context: &'a Value,
    ) -> Self {
        Self::read_as(
            Some(&client.client_id),
            target,
            model,
            method,
            args,
            kwargs,
            call_context,
        )
    }
    pub(crate) fn read_as(
        actor: Option<&'a str>,
        target: &'a Target,
        model: &'a str,
        method: &'a str,
        args: Value,
        kwargs: Map<String, Value>,
        call_context: &'a Value,
    ) -> Self {
        Self {
            actor,
            target,
            model,
            method,
            args: Box::new(move |_| args.clone()),
            kwargs,
            call_context,
            max_response: crate::odoo::jsonrpc::MAX_RESPONSE,
            write: false,
            via: None,
        }
    }
    /// Build the arguments from the session uid instead.
    pub(crate) fn with_args(
        mut self,
        args: impl Fn(Option<i64>) -> Value + Send + Sync + 'a,
    ) -> Self {
        self.args = Box::new(args);
        self
    }
    /// Only download differs from the 16 MiB default.
    pub(crate) fn limited(mut self, max_response: usize) -> Self {
        self.max_response = max_response;
        self
    }
}

impl Core {
    /// The target with a protocol Odoo understands, for the metadata calls made before the real one.
    async fn network_target(
        &self,
        env: &mut crate::config::Environment,
        target: &Target,
    ) -> Result<Target, ToolError> {
        if env.protocol == Protocol::Auto {
            *env = self.resolve_protocol(env.clone(), target.session).await?;
        }
        Ok(Target {
            env: env.clone(),
            global: target.global.clone(),
            session: target.session,
        })
    }

    /// Deny and audit API-key generation/exposure in every mode. No approval request or Odoo call is made.
    pub(crate) async fn reject_credential_call(
        &self,
        client: Option<&str>,
        env: &Environment,
        model: &str,
        method: &str,
        args: &Value,
        kwargs: &Value,
    ) -> Result<(), ToolError> {
        if !policy::is_credential_call(model, method) {
            return Ok(());
        }
        self.log_as(
            client,
            &env.id,
            &format!("{method}:{model}"),
            AuditOutcome::Denied,
            AuditDetails::call(env, model, method, args, kwargs),
        )
        .await?;
        Err(ToolError::new(
            ErrorCode::Forbidden,
            format!(
                "{model}.{method} generates or exposes Odoo API keys; Odx never returns credentials to clients and denies this in every mode, without approval"
            ),
            Outcome::NotSent,
        ))
    }

    /// Read with permissions, audit and pre-send revision checks; discards the response size.
    pub(crate) async fn read_call(
        &self,
        spec: CallSpec<'_>,
        upstream: &mut Upstream,
    ) -> Result<Value, ToolError> {
        Ok(self.policed_call(spec, upstream).await?.0)
    }

    /// Credentials rejection, field protection, relation resolution, block rules and audit, then the
    /// call with the policy re-checked against the latest rules right before it is sent.
    pub(crate) async fn policed_call(
        &self,
        spec: CallSpec<'_>,
        upstream: &mut Upstream,
    ) -> Result<(Value, usize), ToolError> {
        let CallSpec {
            actor,
            target,
            model,
            method,
            args,
            mut kwargs,
            call_context,
            max_response,
            write,
            via,
        } = spec;
        let mut env = target.env.clone();
        let (context, context_rules) = self
            .effective_context(&env, &target.global, call_context, model, method)
            .await?;
        if write && has_relational_delete(&context) {
            return Err(ToolError::invalid(
                "context cannot contain relational delete commands; send them in values",
            ));
        }
        kwargs.insert("context".into(), context);
        self.reject_credential_call(
            actor,
            &env,
            model,
            method,
            &args(None),
            &Value::Object(kwargs.clone()),
        )
        .await?;
        let (policy_rules, now) = self
            .policy_snapshot(&env.id)
            .await
            .map_err(ToolError::from)?;
        let env_id = env.id.clone();
        let operation = format!("{method}:{model}");
        let denied =
            |message: &str| ToolError::new(ErrorCode::Forbidden, message, Outcome::NotSent);
        let log_denied = |rules: Vec<policy::RuleTrace>| {
            self.log_as(
                actor,
                &env_id,
                &operation,
                AuditOutcome::Denied,
                AuditDetails {
                    context_rules: context_rules.clone(),
                    ..AuditDetails::denied(rules)
                },
            )
        };
        // Refusals because of field protection name the rule that asks for it.
        let protected = |message: &str| {
            let rule = policy::first_field_block(&policy_rules, &target.env.id, model, method, now);
            match rule {
                Some(rule) => ToolError::blocked(message, vec![policy::trace_rule(rule)]),
                None => denied(message),
            }
        };
        // Odx cannot inspect what an opaque write method does, so field protection refuses it.
        if write
            && !matches!(method, "create" | "write" | "unlink")
            && let Some(rule) = policy::first_any_field_block(&policy_rules, &env.id, model, now)
        {
            let rules = vec![policy::trace_rule(rule)];
            log_denied(rules.clone()).await.map_err(ToolError::from)?;
            return Err(ToolError::blocked(
                "opaque methods are blocked while field protection applies",
                rules,
            ));
        }
        let mut positional = args(None);
        let domain_paths = positional
            .as_array()
            .filter(|_| !write)
            .map(|args| {
                policy::domain_paths(&policy::EffectiveCall {
                    environment_id: &env.id,
                    model,
                    method,
                    args,
                    kwargs: &kwargs,
                })
            })
            .unwrap_or_default();
        let mut resolved_domain = None;
        if !domain_paths.is_empty() && policy::has_any_read_block(&policy_rules, &env.id, now) {
            // The metadata calls need a protocol Odoo understands.
            let resolved = self.network_target(&mut env, target).await?;
            let target = &resolved;
            let mut relations = Vec::new();
            for path in domain_paths {
                let mut current = model.to_owned();
                let parts: Vec<_> = path.split('.').collect();
                if parts.len() > 16 || parts.iter().any(|part| !is_identifier(part, false)) {
                    return Err(denied("invalid relational domain path"));
                }
                for (index, field) in parts.iter().enumerate() {
                    let metadata = Box::pin(self.field_types(
                        actor,
                        target,
                        &current,
                        &[field],
                        call_context,
                        upstream,
                    ))
                    .await?;
                    let Some(definition) = metadata.get(*field).and_then(Value::as_object) else {
                        let traces = policy::trace_field_rules(
                            &policy_rules,
                            &env.id,
                            &current,
                            "fields_get",
                            &[(*field).to_owned()],
                            now,
                        );
                        log_denied(traces.clone()).await.map_err(ToolError::from)?;
                        return Err(if traces.is_empty() {
                            denied("relation metadata unavailable")
                        } else {
                            ToolError::blocked("relation metadata unavailable", traces)
                        });
                    };
                    relations.push((current.clone(), (*field).to_owned()));
                    if index + 1 < parts.len() {
                        let relation = definition
                            .get("relation")
                            .and_then(Value::as_str)
                            .filter(|v| valid_model(v))
                            .ok_or_else(|| denied("relation target unavailable"))?;
                        current = relation.to_owned();
                    }
                }
            }
            resolved_domain = Some(relations);
        }
        let field_rule = policy::has_field_block(&policy_rules, &env.id, model, method, now);
        let mut redacted_fields = Vec::<String>::new();
        let mut positional_fields_set = false;
        if !write && field_rule && method != "fields_get" && !policy::is_value_free_read(method) {
            let values = positional
                .as_array_mut()
                .ok_or_else(|| protected("ambiguous read arguments under field protection"))?;
            let (field_index, named_fields) = match method {
                "read" | "search_read" if kwargs.contains_key("fields") => {
                    if values.len() > 1 {
                        return Err(protected(
                            "ambiguous field selection under field protection",
                        ));
                    }
                    (None, true)
                }
                "read" | "search_read" => (Some(1usize), false),
                _ => {
                    return Err(protected(
                        "this read method cannot be safely filtered under field protection",
                    ));
                }
            };
            let request_fields = if named_fields {
                if kwargs.get("fields").is_some_and(|v| !v.is_array()) {
                    return Err(protected(
                        "ambiguous field selection under field protection",
                    ));
                }
                kwargs.get("fields").and_then(Value::as_array)
            } else {
                let max_positional = if method == "search_read" { 5 } else { 2 };
                if kwargs.contains_key("fields") || values.len() > max_positional {
                    return Err(protected(
                        "ambiguous field selection under field protection",
                    ));
                }
                field_index
                    .and_then(|index| values.get(index))
                    .and_then(Value::as_array)
            };
            let named = request_fields.cloned();
            let requested = match named {
                Some(fields) => fields,
                None if field_index.and_then(|index| values.get(index)).is_some() => {
                    return Err(protected(
                        "explicit fields are required when field protection applies",
                    ));
                }
                None => {
                    // No fields named: Odoo would answer with every field, protected ones included. Ask
                    // for the field names first and request only those that are not protected.
                    let resolved = self.network_target(&mut env, target).await?;
                    let described = Box::pin(self.read_call(
                        CallSpec::read_as(
                            actor,
                            &resolved,
                            model,
                            "fields_get",
                            json!([]),
                            kw(&[("attributes", json!(["type"]))]),
                            call_context,
                        ),
                        upstream,
                    ))
                    .await;
                    let names: Vec<Value> = described
                        .ok()
                        .and_then(|d| d.as_object().map(|d| d.keys().cloned().collect::<Vec<_>>()))
                        .unwrap_or_default()
                        .into_iter()
                        .chain(policy::declared_field_blocks(
                            &policy_rules,
                            &env.id,
                            model,
                            method,
                            now,
                        ))
                        .map(Value::String)
                        .collect();
                    if names.is_empty() {
                        return Err(protected(
                            "explicit fields are required when field protection applies",
                        ));
                    }
                    names
                }
            };
            let mut allowed = Vec::new();
            for value in &requested {
                let Some(field) = value.as_str() else {
                    return Err(protected("invalid field selection under field protection"));
                };
                if policy::field_is_blocked(&policy_rules, &env.id, model, method, field, now) {
                    if !redacted_fields.iter().any(|f| f == field) {
                        redacted_fields.push(field.to_owned());
                    }
                } else if !allowed.contains(value) {
                    allowed.push(value.clone());
                }
            }
            if allowed.is_empty() {
                let rules = policy::trace_field_rules(
                    &policy_rules,
                    &env.id,
                    model,
                    method,
                    &redacted_fields,
                    now,
                );
                log_denied(rules.clone()).await.map_err(ToolError::from)?;
                return Err(ToolError::blocked(
                    "all requested fields are blocked",
                    rules,
                ));
            }
            if named_fields {
                kwargs.insert("fields".into(), Value::Array(allowed));
            } else {
                positional_fields_set = true;
                if values.len() > 1 {
                    values[1] = Value::Array(allowed);
                } else {
                    values.push(Value::Array(allowed));
                }
            }
        }
        let effect = if write {
            match policy::Effect::classify(method, &positional) {
                policy::Effect::Delete => policy::Effect::Delete,
                _ => policy::Effect::Write,
            }
        } else {
            policy::Effect::Read
        };
        if let Some(positional_args) = positional.as_array() {
            let call = policy::EffectiveCall {
                environment_id: &env.id,
                model,
                method,
                args: positional_args,
                kwargs: &kwargs,
            };
            if let policy::Decision::Blocked(blocks) = policy::decide_with(
                &policy_rules,
                &env,
                &call,
                &effect,
                now,
                resolved_domain.as_ref(),
            ) && let Some(rule) = blocks.rule
            {
                let rules = vec![policy::trace_rule(rule)];
                log_denied(rules.clone()).await.map_err(ToolError::from)?;
                return Err(ToolError::blocked("operation blocked", rules));
            }
        }
        // Confirmation stands in for approval but never overrides read-only or an expired deadline.
        if write {
            policy::authorize(&env, policy::Effect::Write, now)?;
        }
        let env = self.resolve_protocol(env, target.session).await?;
        let mut audit_details = AuditDetails::call_via(
            via,
            &env,
            model,
            method,
            &positional,
            &Value::Object(kwargs.clone()),
        );
        audit_details.context_rules = context_rules.clone();
        if !redacted_fields.is_empty() {
            audit_details.redacted_fields = Some(redacted_fields.clone());
            audit_details.policy_rules = Some(policy::trace_field_rules(
                &policy_rules,
                &env.id,
                model,
                method,
                &redacted_fields,
                now,
            ));
        }
        let audit = self
            .audit_request(&uuid::Uuid::new_v4().to_string(), audit_details)
            .await?;
        let dispatch_args = args;
        let dispatched_kwargs = kwargs.clone();
        let filtered_positional_fields = positional
            .as_array()
            .and_then(|values| values.get(1))
            .cloned();
        let policy_args = positional.clone();
        let policy_kwargs = kwargs.clone();
        let call = AuditedCall {
            actor,
            env: &env,
            revision: env.revision,
            session: target.session,
            operation: &operation,
            model,
            method,
            args: move |uid: i64| {
                let mut call_args = dispatch_args(Some(uid));
                if positional_fields_set
                    && matches!(method, "read" | "search_read")
                    && !dispatched_kwargs.contains_key("fields")
                    && let Some(values) = call_args.as_array_mut()
                    && let Some(filtered_fields) = &filtered_positional_fields
                {
                    if values.len() > 1 {
                        values[1] = filtered_fields.clone();
                    } else {
                        values.push(filtered_fields.clone());
                    }
                }
                call_args
            },
            kwargs: Value::Object(kwargs),
            write,
            recorded: false,
            max_response,
            initial_policy: (!write).then(|| (policy_rules.clone(), now)),
            read_relations: resolved_domain.clone(),
        };
        let started_env = env.clone();
        let (value, bytes) = self
            .audited_call(audit, call, upstream, || async {
                if write {
                    // The wait for a slot and the login may outlast a change of write mode.
                    self.assert_environment_current(
                        &started_env.id,
                        started_env.revision,
                        target.session,
                    )
                    .await?;
                }
                let (current_rules, current_time) = self.policy_snapshot(&started_env.id).await?;
                let Some(policy_args) = policy_args.as_array() else {
                    return Err(OdxError::Denied);
                };
                let effective = policy::EffectiveCall {
                    environment_id: &started_env.id,
                    model,
                    method,
                    args: policy_args,
                    kwargs: &policy_kwargs,
                };
                let block_rule = match policy::decide_with(
                    &current_rules,
                    &started_env,
                    &effective,
                    &effect,
                    current_time,
                    resolved_domain.as_ref(),
                ) {
                    policy::Decision::Blocked(blocks) => {
                        blocks.rule.or(blocks.opaque.filter(|_| write)).or_else(|| {
                            blocks.field.filter(|_| {
                                !policy::has_explicit_read_fields(
                                    policy_args,
                                    &policy_kwargs,
                                    method,
                                )
                            })
                        })
                    }
                    // The temporary mode may have expired during that wait.
                    policy::Decision::ReadOnly => return Err(OdxError::Denied),
                    _ => None,
                };
                if let Some(rule) = block_rule {
                    return Err(OdxError::RuleDenied(vec![policy::trace_rule(rule)]));
                }
                Ok(started_env.clone())
            })
            .await?;
        Ok((value, bytes))
    }
}
