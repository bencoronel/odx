//! Tool dispatch: grant checks, target resolution and the credential-call guard.
use super::registry::{Access, Target, is_read_method, tool};
use crate::ErrorCode;
use crate::audit::{AuditDetails, AuditOutcome};
use crate::{
    clients::{Capability, ClientIdentity},
    config::Environment,
    error::OdxError,
    execution::Core,
    output::{Outcome, ToolError, ToolOutput},
    policy,
    tools::args::{Args, common},
};
use serde_json::{Map, Value, json};
use std::sync::Arc;

fn lacks(capability: Capability) -> ToolError {
    ToolError::new(
        ErrorCode::Forbidden,
        match capability {
            Capability::OdooRead => "client lacks odoo:read capability",
            Capability::OdooWriteRequest => "client lacks odoo:write-request capability",
        },
        Outcome::NotSent,
    )
}

impl Core {
    /// Run as the specified client, revalidating its grant on every call.
    pub async fn run_tool(
        self: &Arc<Self>,
        client: &ClientIdentity,
        name: &str,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let (environment_ids, capabilities) = self.current_grant(client).await?;
        self.mark_used(&client.client_id);
        let client = ClientIdentity {
            environment_ids,
            capabilities,
            ..client.clone()
        };
        if let Some(tool) = tool(name)
            && !tool.access.allowed(&client.capabilities)
        {
            return Err(lacks(match tool.access {
                Access::Write => Capability::OdooWriteRequest,
                _ => Capability::OdooRead,
            }));
        }
        // Reject credential-returning calls before transport discovery probes.
        if tool(name).is_some()
            && let Some(model) = arguments.get("model").and_then(Value::as_str)
        {
            let method = if name == "call" {
                arguments
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("")
            } else {
                name
            };
            if policy::is_credential_call(model, method) {
                let capability = if ["create", "write", "unlink"].contains(&name)
                    || (name == "call" && !is_read_method(method))
                {
                    Capability::OdooWriteRequest
                } else {
                    Capability::OdooRead
                };
                for key in ["env", "env_a", "env_b"] {
                    if let Some(environment) = arguments.get(key).and_then(Value::as_str) {
                        let target = self
                            .configured_target(&client, environment, capability)
                            .await?;
                        self.reject_credential_call(
                            Some(&client.client_id),
                            &target.env,
                            model,
                            method,
                            arguments.get("args").unwrap_or(&json!([])),
                            arguments.get("kwargs").unwrap_or(&json!({})),
                        )
                        .await?;
                    }
                }
            }
        }
        if name == "batch_write"
            && let Some(environment) = arguments.get("env").and_then(Value::as_str)
            && let Some(operations) = arguments.get("operations").and_then(Value::as_array)
        {
            for op_val in operations {
                let Some(model) = op_val.get("model").and_then(Value::as_str) else {
                    continue;
                };
                let op = op_val.get("op").and_then(Value::as_str).unwrap_or("");
                let method = if op == "call" {
                    op_val.get("method").and_then(Value::as_str).unwrap_or("")
                } else {
                    op
                };
                if policy::is_credential_call(model, method) {
                    let target = self
                        .configured_target(&client, environment, Capability::OdooWriteRequest)
                        .await?;
                    self.reject_credential_call(
                        Some(&client.client_id),
                        &target.env,
                        model,
                        method,
                        op_val.get("args").unwrap_or(&json!([])),
                        op_val.get("kwargs").unwrap_or(&json!({})),
                    )
                    .await?;
                }
            }
        }
        match name {
            "envs" => self.tool_envs(&client, arguments).await,
            "whoami" | "search_read" | "read" | "search" | "search_count" | "fields" | "models"
            | "name_search" => self.tool_read(&client, name, arguments).await,
            "create" | "write" | "unlink" | "call" => {
                self.tool_mutation(&client, name, arguments).await
            }
            "batch_write" => self.tool_batch_write(&client, arguments).await,
            "wait" => self.tool_wait(&client, arguments).await,
            "read_group" => self.tool_read_group(&client, arguments).await,
            "ref" => self.tool_ref(&client, arguments).await,
            "history" => self.tool_history(&client, arguments).await,
            "view" => self.tool_view(&client, arguments).await,
            "access" => self.tool_access(&client, arguments).await,
            "compare" => self.tool_compare(&client, arguments).await,
            "copy_changes" => self.tool_copy_changes(&client, arguments).await,
            "download" => self.tool_download(&client, arguments).await,
            "upload" => self.tool_upload(&client, arguments).await,
            "terminals" => self.tool_terminals(&client, arguments).await,
            "terminal_read" => self.tool_terminal_read(&client, arguments).await,
            "terminal_run" => self.tool_terminal_run(&client, arguments).await,
            "show" => self.tool_show(&client, arguments).await,
            "show_table" => self.tool_show_table(&client, arguments).await,
            "open_record" => self.tool_open_record(&client, arguments).await,
            "export_csv" => self.tool_export_csv(arguments).await,
            "views" => self.tool_views(&client, arguments).await,
            "view_run" => self.tool_view_run(&client, arguments).await,
            "view_save" => self.tool_view_save(&client, arguments).await,
            "dashboards" => self.tool_dashboards(&client, arguments).await,
            "dashboard_get" => self.tool_dashboard_get(&client, arguments).await,
            "dashboard_save" => self.tool_dashboard_save(&client, arguments).await,
            "dashboard_patch_widget" => self.tool_dashboard_patch_widget(&client, arguments).await,
            "dashboard_run" => self.tool_dashboard_run(&client, arguments).await,
            "dashboard_delete" => self.tool_dashboard_delete(&client, arguments).await,
            "approval_status" => self.tool_approval_status(&client, arguments).await,
            "onchange" => self.tool_onchange(&client, arguments).await,
            "themes" => self.tool_themes(arguments).await,
            "theme_save" => self.tool_theme_save(&client, arguments).await,
            "theme_apply" => self.tool_theme_apply(arguments).await,
            "theme_delete" => self.tool_theme_delete(arguments).await,
            "plugins" => self.tool_plugins(&client, arguments).await,
            "plugin_save" => self.tool_plugin_save(&client, arguments).await,
            "plugin_logs" => self.tool_plugin_logs(&client, arguments).await,
            "plugin_events" => self.tool_plugin_events(&client, arguments).await,
            "plugin_run" => self.tool_plugin_run(&client, arguments).await,
            "plugin_restore" => self.tool_plugin_restore(&client, arguments).await,
            "plugin_delete" => self.tool_plugin_delete(&client, arguments).await,
            _ => Err(ToolError::invalid(format!("unknown tool: {name}"))),
        }
    }

    /// Current grant; fail if the token was replaced or revoked after authentication.
    pub(crate) async fn current_grant(
        &self,
        client: &ClientIdentity,
    ) -> Result<(Vec<String>, Vec<Capability>), ToolError> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let grant = v
            .data()
            .clients
            .iter()
            .find(|g| g.id == client.client_id && !g.revoked && g.revision == client.revision)
            .ok_or(OdxError::Unauthorized)?;
        // Resolved per call, so an all-environment grant includes environments added since.
        let current = crate::clients::identity(grant, v.data());
        Ok((current.environment_ids, current.capabilities))
    }

    pub(crate) async fn target(
        &self,
        client: &ClientIdentity,
        name: &str,
        capability: Capability,
    ) -> Result<Target, ToolError> {
        let target = self.configured_target(client, name, capability).await?;
        Ok(Target {
            env: self.resolve_protocol(target.env, target.session).await?,
            ..target
        })
    }

    pub(crate) async fn configured_target(
        &self,
        client: &ClientIdentity,
        name: &str,
        capability: Capability,
    ) -> Result<Target, ToolError> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let env = v
            .data()
            .environments
            .iter()
            .find(|e| e.name == name && client.environment_ids.contains(&e.id))
            .ok_or(OdxError::EnvironmentNotFound)?;
        let env = v.data().connection_environment(&env.id)?;
        if !client.capabilities.contains(&capability) {
            return Err(lacks(capability));
        }
        let target = Target {
            global: v.data().global_context.clone(),
            env,
            session: s.session,
        };
        drop(s);
        Ok(target)
    }

    pub(super) async fn tool_envs(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("envs", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let now = v.now();
        let mut envs: Vec<&Environment> = v
            .data()
            .environments
            .iter()
            .filter(|e| client.environment_ids.contains(&e.id))
            .collect();
        envs.sort_by(|a, b| a.name.cmp(&b.name));
        // Half a note can say the opposite of the whole one.
        let trunc = if envs.iter().any(|e| !e.notes.is_empty()) {
            0
        } else {
            trunc
        };
        let data = envs
            .iter()
            .map(|e| {
                let mut row = json!({
                    "name": e.name,
                    "project": e.project,
                    "stage": e.stage,
                    "protocol": if e.protocol == crate::config::Protocol::Auto { e.detected_protocol.unwrap_or(e.protocol) } else { e.protocol },
                    "write_mode": e.effective_write_mode(now),
                    "context": e.context,
                    "tags": e.tags,
                });
                if !e.notes.is_empty() {
                    row["notes"] = json!(e.notes);
                }
                if e.needs_sign_in {
                    row["needs_sign_in"] = json!(true);
                }
                let checks = self.cached_plugin_health_checks_in(v, &e.id);
                if !checks.is_empty() {
                    row["health_checks"] = json!(checks);
                }
                let facts = self.cached_facts_namespaced_in(v, &e.id);
                if !facts.is_empty() {
                    row["facts"] = Value::Object(facts);
                }
                row
            })
            .collect();
        Ok(ToolOutput {
            data: Value::Array(data),
            meta: Map::new(),
            format,
            trunc,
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
}
