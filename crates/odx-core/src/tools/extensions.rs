//! MCP tools for themes and plugins. A theme applies at once; a plugin is saved turned off and only
//! the user turns it on, in the window, after reviewing its permissions.
use crate::{
    clients::{Capability, ClientIdentity},
    execution::{Core, DesktopRequest},
    extensions::{BUILTIN_THEMES, Plugin, PluginDraft, PluginPermission, THEME_TOKENS, ThemeDraft},
    output::{ErrorCode, MAX_OUTPUT, Outcome, ToolError, ToolOutput},
    tools::args::Args,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::Duration;

/// `key` parsed as `T`, or its default when absent.
fn parse<T: DeserializeOwned + Default>(
    args: &mut Args,
    key: &'static str,
) -> Result<T, ToolError> {
    args.raw(key).map_or(Ok(T::default()), |value| {
        serde_json::from_value(value).map_err(|e| ToolError::invalid(format!("{key}: {e}")))
    })
}

/// `parse` for a manifest part, refusing keys Odx would ignore.
fn strict<T: DeserializeOwned + Default + Serialize>(
    args: &mut Args,
    key: &'static str,
) -> Result<T, ToolError> {
    args.raw(key).map_or(Ok(T::default()), |value| {
        crate::extensions::parse_strict(value)
            .map_err(|e| ToolError::invalid(format!("{key}: {e}")))
    })
}

/// A plugin's resources and prompts without their texts, which can be 256 KiB.
fn mcp_context_summary(plugin: &Plugin) -> (Value, Value) {
    (
        plugin
            .resources
            .iter()
            .map(|r| {
                json!({"slug": r.slug, "name": r.name, "mime_type": r.mime_type, "model": r.model,
                       "environments": r.environments, "bytes": r.content.len()})
            })
            .collect(),
        plugin
            .prompts
            .iter()
            .map(|p| {
                let arguments: Vec<&str> = p.arguments.iter().map(|a| a.name.as_str()).collect();
                json!({"name": p.name, "model": p.model, "environments": p.environments,
                       "arguments": arguments, "bytes": p.template.len()})
            })
            .collect(),
    )
}

/// Leaves out the largest parts of a plugin until it fits one answer, naming them and their bytes in `omitted`.
fn fit_plugin(mut out: Value, plugin: &Plugin) -> Value {
    // Room for the envelope around the text.
    const LIMIT: usize = MAX_OUTPUT - 8 * 1024;
    let bytes = |value: &Value| {
        serde_json::to_string(&value.to_string()).map_or(usize::MAX, |text| text.len())
    };
    let (resources, prompts) = mcp_context_summary(plugin);
    while bytes(&out) > LIMIT {
        let Some((key, size)) = out.as_object().and_then(|fields| {
            fields
                .iter()
                .map(|(key, value)| (key.clone(), bytes(value)))
                .max_by_key(|(_, size)| *size)
        }) else {
            break;
        };
        let summary = match key.as_str() {
            "resources" if out[&key] != resources => resources.clone(),
            "prompts" if out[&key] != prompts => prompts.clone(),
            _ => Value::Null,
        };
        out[&key] = summary;
        out["omitted"][&key] = json!(size);
    }
    if let Some(fields) = out.as_object_mut()
        && fields.contains_key("omitted")
    {
        fields.retain(|_, value| !value.is_null());
        fields.insert(
            "note".into(),
            json!("omitted lists the parts too large to return here, in bytes; the user can export the whole plugin from Odx."),
        );
    }
    out
}

/// A long picture is not worth an agent's context: its size stands for it.
fn short_image(mut value: Value) -> Value {
    if let Some(image) = value.pointer_mut("/background/image")
        && let Some(text) = image.as_str()
        && text.len() > 200
    {
        *image = json!(format!("<{} characters>", text.len()));
    }
    let shorten = |css: &mut Value| {
        if let Some(text) = css.as_str()
            && text.len() > 2000
        {
            *css = json!(format!("<{} characters>", text.len()));
        }
    };
    if let Some(css) = value.get_mut("widget_css") {
        shorten(css);
    }
    if let Some(zones) = value.get_mut("zone_css").and_then(Value::as_object_mut) {
        zones.values_mut().for_each(shorten);
    }
    value
}

impl Core {
    pub(crate) async fn tool_themes(&self, arguments: Value) -> Result<ToolOutput, ToolError> {
        Args::for_tool("themes", arguments)?;
        let themes: Vec<Value> = self
            .themes()
            .await?
            .into_iter()
            .map(|theme| short_image(serde_json::to_value(theme).unwrap_or_default()))
            .collect();
        Ok(ToolOutput::compact(json!({
            "builtin": BUILTIN_THEMES,
            "tokens": THEME_TOKENS,
            "animations": ["none", "drift", "pulse", "hue", "float"],
            "themes": themes,
        })))
    }

    pub(crate) async fn tool_theme_save(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("theme_save", arguments)?;
        let apply = args.bool("apply")?;
        let draft = ThemeDraft {
            id: args.str_opt("id")?,
            name: args.str("name")?,
            base: parse(&mut args, "base")?,
            tokens: parse(&mut args, "tokens")?,
            background: parse(&mut args, "background")?,
            widget_css: parse(&mut args, "widget_css")?,
            icons: parse(&mut args, "icons")?,
            zone_css: parse(&mut args, "zone_css")?,
        };
        let author = self.client_label(client).await?;
        let theme = self.save_theme_as(draft, &author).await?;
        let _ = self.send_desktop(DesktopRequest::ExtensionsChanged);
        let applied = apply
            && self
                .send_desktop(DesktopRequest::ApplyTheme {
                    id: theme.id.clone(),
                })
                .is_ok();
        Ok(ToolOutput::compact(json!({
            "saved": true,
            "id": theme.id,
            "name": theme.name,
            "applied": applied,
        })))
    }

    pub(crate) async fn tool_theme_apply(&self, arguments: Value) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("theme_apply", arguments)?;
        let id = args.str("id")?;
        if !BUILTIN_THEMES.contains(&id.as_str())
            && !self.themes().await?.iter().any(|t| t.id == id)
        {
            return Err(ToolError::invalid(format!(
                "theme {id} not found; use a builtin id or one from themes"
            )));
        }
        self.send_desktop(DesktopRequest::ApplyTheme { id: id.clone() })?;
        Ok(ToolOutput::compact(json!({ "applied": true, "id": id })))
    }

    pub(crate) async fn tool_theme_delete(
        &self,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("theme_delete", arguments)?;
        let id = args.str("id")?;
        self.delete_theme(&id).await?;
        let _ = self.send_desktop(DesktopRequest::ExtensionsChanged);
        Ok(ToolOutput::compact(json!({ "deleted": true, "id": id })))
    }

    pub(crate) async fn tool_plugins(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("plugins", arguments)?;
        let wanted = args.str_opt("id")?;
        let vault_envs: Vec<String> = {
            let s = self.inner.lock().await;
            s.vault()?
                .data()
                .environments
                .iter()
                .map(|e| e.id.clone())
                .collect()
        };
        let mut plugins = self.plugins().await?;
        for plugin in &mut plugins {
            crate::extensions::filter_plugin_mcp_context(
                plugin,
                &client.environment_ids,
                &vault_envs,
            );
        }
        if let Some(id) = wanted {
            let plugin = plugins
                .into_iter()
                .find(|p| p.id == id)
                .ok_or_else(|| ToolError::invalid(format!("plugin {id} not found")))?;
            let revisions: Vec<Value> = self
                .plugin_revisions(&plugin.id)
                .await?
                .iter()
                .map(|p| json!({"revision": p.updated_at.to_rfc3339(), "author": p.author, "html_bytes": p.html.len()}))
                .collect();
            let mut out = serde_json::to_value(&plugin).unwrap_or_default();
            out["revisions"] = Value::Array(revisions);
            // The texts of a plugin nobody turned on are not agent context yet.
            if !plugin.enabled {
                let (resources, prompts) = mcp_context_summary(&plugin);
                out["resources"] = resources;
                out["prompts"] = prompts;
            }
            return Ok(ToolOutput::compact(fit_plugin(out, &plugin)));
        }
        let list: Vec<Value> = plugins
            .iter()
            .map(|p| {
                let (resources, prompts) = mcp_context_summary(p);
                // No `..`: a new field does not compile until someone decides whether agents see it here.
                let Plugin {
                    id,
                    name,
                    description,
                    icon,
                    html,
                    permissions,
                    models,
                    placements,
                    table_views,
                    actions,
                    hosts,
                    tools,
                    environments: _,
                    credential_flows,
                    rule_packs,
                    health_checks,
                    environment_sources,
                    resources: _,
                    prompts: _,
                    environment_facts,
                    context_rules,
                    links,
                    events,
                    enabled,
                    code_updates: _,
                    author,
                    updated_at,
                } = p;
                json!({
                    "id": id,
                    "name": name,
                    "description": description,
                    "icon": icon,
                    "permissions": permissions,
                    "models": models,
                    "placements": placements,
                    "table_views": table_views,
                    "actions": actions,
                    "hosts": hosts,
                    "tools": tools,
                    "credential_flows": credential_flows,
                    "rule_packs": rule_packs,
                    "health_checks": health_checks,
                    "environment_sources": environment_sources,
                    "resources": resources,
                    "prompts": prompts,
                    "environment_facts": environment_facts,
                    "context_rules": context_rules,
                    "links": links,
                    "events": events,
                    "enabled": enabled,
                    "author": author,
                    "updated_at": updated_at,
                    "html_bytes": html.len(),
                })
            })
            .collect();
        Ok(ToolOutput::compact(Value::Array(list)))
    }

    pub(crate) async fn tool_plugin_logs(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("plugin_logs", arguments)?;
        let id = args.str("id")?;
        let clear = args.bool("clear")?;
        let plugin = self
            .plugins()
            .await?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| ToolError::invalid(format!("plugin {id} not found")))?;
        self.allowed_on_plugin_environments(client, &plugin, "plugin_logs")
            .await?;
        Ok(ToolOutput::compact(json!({
            "plugin": plugin.name,
            "enabled": plugin.enabled,
            "logs": self.plugin_logs(&id, clear),
        })))
    }

    /// What a plugin logs or returns may come from any environment it may use: only a client allowed on all
    /// of them (every environment, for a plugin without a scope) sees it.
    async fn allowed_on_plugin_environments(
        &self,
        client: &ClientIdentity,
        plugin: &Plugin,
        tool: &str,
    ) -> Result<(), ToolError> {
        let covered = if plugin.environments.is_empty() {
            let s = self.inner.lock().await;
            s.vault()?
                .data()
                .environments
                .iter()
                .all(|e| client.environment_ids.contains(&e.id))
        } else {
            plugin
                .environments
                .iter()
                .all(|id| client.environment_ids.contains(id))
        };
        if covered {
            Ok(())
        } else {
            Err(ToolError::invalid(format!(
                "{tool} needs a client allowed on every environment the plugin may use"
            )))
        }
    }

    /// Changing an existing plugin's code is running code on its environments (it may stay on, with code
    /// updates): only a client allowed on all of them may.
    async fn may_change_plugin(
        &self,
        client: &ClientIdentity,
        id: &str,
        tool: &str,
    ) -> Result<(), ToolError> {
        if let Some(plugin) = self.plugins().await?.into_iter().find(|p| p.id == id) {
            self.allowed_on_plugin_environments(client, &plugin, tool)
                .await?;
        }
        Ok(())
    }

    /// A plugin with odoo:write asks for Odoo writes: only a client that may request writes may run or
    /// change one (`permissions` is the version it would become; `id`'s current version counts too).
    async fn may_write_through(
        &self,
        client: &ClientIdentity,
        id: Option<&str>,
        permissions: &[PluginPermission],
        tool: &str,
    ) -> Result<(), ToolError> {
        let mut writes = permissions.contains(&PluginPermission::OdooWrite);
        if let Some(id) = id
            && !writes
        {
            writes = self
                .plugins()
                .await?
                .iter()
                .any(|p| p.id == id && p.permissions.contains(&PluginPermission::OdooWrite));
        }
        if writes && !client.capabilities.contains(&Capability::OdooWriteRequest) {
            return Err(ToolError::new(
                ErrorCode::Forbidden,
                format!(
                    "{tool} on a plugin with odoo:write needs the odoo:write-request capability"
                ),
                Outcome::NotSent,
            ));
        }
        Ok(())
    }

    pub(crate) async fn tool_plugin_restore(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("plugin_restore", arguments)?;
        let id = args.str("id")?;
        let revision = args.str("revision")?;
        self.may_change_plugin(client, &id, "plugin_restore")
            .await?;
        let permissions = self
            .plugin_revisions(&id)
            .await?
            .into_iter()
            .find(|p| {
                revision
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .is_ok_and(|at| at == p.updated_at)
            })
            .map(|p| p.permissions)
            .unwrap_or_default();
        self.may_write_through(client, Some(&id), &permissions, "plugin_restore")
            .await?;
        let author = self.client_label(client).await?;
        let plugin = self
            .restore_plugin_revision(&id, &revision, Some(&author))
            .await?;
        let _ = self.send_desktop(DesktopRequest::ExtensionsChanged);
        Ok(ToolOutput::compact(json!({
            "restored": true,
            "id": plugin.id,
            "enabled": plugin.enabled,
        })))
    }

    pub(crate) async fn tool_plugin_run(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("plugin_run", arguments)?;
        let id = args.str("id")?;
        let tool = args.str("tool")?;
        let input = args.raw("input").unwrap_or(Value::Null);
        let plugin = self
            .plugins()
            .await?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| ToolError::invalid(format!("plugin {id} not found")))?;
        if !plugin.enabled {
            return Err(ToolError::invalid(
                "the plugin is turned off: the user turns it on in Odx Settings > Plugins",
            ));
        }
        if !plugin.tools.iter().any(|t| t.name == tool) {
            let names: Vec<&str> = plugin.tools.iter().map(|t| t.name.as_str()).collect();
            return Err(ToolError::invalid(format!(
                "{} has no tool {tool}; its tools: {}",
                plugin.name,
                if names.is_empty() {
                    "none".into()
                } else {
                    names.join(", ")
                }
            )));
        }
        self.allowed_on_plugin_environments(client, &plugin, "plugin_run")
            .await?;
        self.may_write_through(client, None, &plugin.permissions, "plugin_run")
            .await?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.send_desktop(DesktopRequest::PluginTool {
            plugin: plugin.id,
            tool,
            input,
            reply,
        })?;
        // Long enough for a write the plugin asks the user to confirm.
        match tokio::time::timeout(std::time::Duration::from_secs(180), answer).await {
            Ok(Ok(Ok(result))) => Ok(ToolOutput::compact(json!({ "result": result }))),
            Ok(Ok(Err(message))) => Err(ToolError::new(
                ErrorCode::Terminal,
                message,
                Outcome::Uncertain,
            )),
            _ => Err(ToolError::new(
                ErrorCode::Unavailable,
                "the plugin did not answer in time; see plugin_logs",
                Outcome::Uncertain,
            )),
        }
    }

    /// Events of the plugins this client may see, oldest first. Waits for one when there is none and the
    /// client asks to.
    pub(crate) async fn tool_plugin_events(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        // Room for the envelope around the events.
        const BUDGET: usize = MAX_OUTPUT / 2;
        let mut args = Args::for_tool("plugin_events", arguments)?;
        let wanted = args.str_opt("plugin")?;
        let received: Vec<String> = parse(&mut args, "received")?;
        let wait = Duration::from_secs(args.int("wait_seconds", 0, 0, 300)? as u64);
        let until = tokio::time::Instant::now() + wait;
        // A wrong id would otherwise wait the whole time for nothing.
        if let Some(id) = &wanted
            && !self.plugins().await?.iter().any(|p| p.id == *id)
        {
            return Err(ToolError::invalid(format!("plugin {id} not found")));
        }
        let mut marked = 0;
        loop {
            // Listening before looking, so an event emitted in between still wakes it.
            let emitted = self.plugin_events_changed.notified();
            tokio::pin!(emitted);
            emitted.as_mut().enable();
            // The grant may have changed during the wait.
            let (environment_ids, capabilities) = self.current_grant(client).await?;
            let client = ClientIdentity {
                environment_ids,
                capabilities,
                ..client.clone()
            };
            let mut events = Vec::new();
            let mut hidden = false;
            for (event, plugin) in self.queued_plugin_events().await? {
                if wanted.as_ref().is_some_and(|id| *id != plugin.id) {
                    continue;
                }
                match self
                    .allowed_on_plugin_environments(&client, &plugin, "plugin_events")
                    .await
                {
                    Ok(()) => events.push((event, plugin.name)),
                    // Naming the plugin says why nothing arrives; the whole queue only skips it.
                    Err(error) if wanted.is_some() => return Err(error),
                    Err(_) => hidden = true,
                }
            }
            if marked == 0 && !received.is_empty() {
                let done: Vec<_> = events
                    .iter()
                    .map(|(event, _)| event)
                    .filter(|event| received.contains(&event.id))
                    .collect();
                marked = done.len();
                self.receive_plugin_events(&done).await?;
            }
            events.retain(|(event, _)| !received.contains(&event.id));
            if !events.is_empty() || tokio::time::timeout_at(until, emitted).await.is_err() {
                let total = events.len();
                let mut bytes = 0;
                let shown: Vec<Value> = events
                    .into_iter()
                    .map(|(event, name)| {
                        json!({"id": event.id, "plugin": {"id": event.plugin_id, "name": name},
                               "event": event.event, "at": event.at, "data": event.data})
                    })
                    .take_while(|event| {
                        bytes += event.to_string().len();
                        bytes <= BUDGET
                    })
                    .collect();
                let remaining = total - shown.len();
                let mut out = json!({"events": shown, "received": marked});
                if remaining > 0 {
                    out["remaining"] = json!(remaining);
                }
                if hidden {
                    out["note"] = json!(
                        "Some plugins have events this client may not see: it needs every environment those plugins may use."
                    );
                }
                return Ok(ToolOutput::compact(out));
            }
        }
    }

    pub(crate) async fn tool_plugin_save(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("plugin_save", arguments)?;
        let draft = PluginDraft {
            id: args.str_opt("id")?,
            name: args.str("name")?,
            description: args.text("description")?.unwrap_or_default(),
            icon: args.text("icon")?.unwrap_or_default(),
            html: args.text("html")?.unwrap_or_default(),
            permissions: parse(&mut args, "permissions")?,
            models: parse(&mut args, "models")?,
            placements: parse(&mut args, "placements")?,
            table_views: strict(&mut args, "table_views")?,
            actions: strict(&mut args, "actions")?,
            hosts: parse(&mut args, "hosts")?,
            tools: strict(&mut args, "tools")?,
            environments: parse(&mut args, "environments")?,
            credential_flows: strict(&mut args, "credential_flows")?,
            rule_packs: strict(&mut args, "rule_packs")?,
            health_checks: strict(&mut args, "health_checks")?,
            environment_sources: strict(&mut args, "environment_sources")?,
            resources: strict(&mut args, "resources")?,
            prompts: strict(&mut args, "prompts")?,
            environment_facts: strict(&mut args, "environment_facts")?,
            context_rules: strict(&mut args, "context_rules")?,
            links: strict(&mut args, "links")?,
            events: strict(&mut args, "events")?,
        };
        if let Some(id) = &draft.id {
            self.may_change_plugin(client, id, "plugin_save").await?;
        }
        self.may_write_through(
            client,
            draft.id.as_deref(),
            &draft.permissions,
            "plugin_save",
        )
        .await?;
        let author = self.client_label(client).await?;
        let plugin = self.save_plugin_as(draft, Some(&author)).await?;
        let _ = self.send_desktop(DesktopRequest::ExtensionsChanged);
        let mut out = json!({
            "saved": true,
            "id": plugin.id,
            "name": plugin.name,
            "enabled": plugin.enabled,
        });
        if !plugin.enabled {
            out["note"] = json!(
                "Saved turned off: the user reviews its permissions and turns it on in Odx Settings > Plugins; it then shows where its placements say."
            );
        }
        Ok(ToolOutput::compact(out))
    }

    pub(crate) async fn tool_plugin_delete(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("plugin_delete", arguments)?;
        let id = args.str("id")?;
        self.may_change_plugin(client, &id, "plugin_delete").await?;
        self.delete_plugin_as(&id, true).await?;
        let _ = self.send_desktop(DesktopRequest::ExtensionsChanged);
        Ok(ToolOutput::compact(json!({ "deleted": true, "id": id })))
    }
}
