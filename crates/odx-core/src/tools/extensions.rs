//! MCP tools for themes and plugins. A theme applies at once; a plugin is saved turned off and only
//! the user turns it on, in the window, after reviewing its permissions.
use crate::{
    clients::{Capability, ClientIdentity},
    execution::Core,
    extensions::{BUILTIN_THEMES, Plugin, PluginDraft, PluginPermission, THEME_TOKENS, ThemeDraft},
    output::{ErrorCode, Outcome, ToolError, ToolOutput},
    tools::{args::Args, terminal::DesktopRequest},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// `key` parsed as `T`, or its default when absent.
fn parse<T: DeserializeOwned + Default>(
    args: &mut Args,
    key: &'static str,
) -> Result<T, ToolError> {
    args.raw(key).map_or(Ok(T::default()), |value| {
        serde_json::from_value(value).map_err(|e| ToolError::invalid(format!("{key}: {e}")))
    })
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

    pub(crate) async fn tool_plugins(&self, arguments: Value) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("plugins", arguments)?;
        let wanted = args.str_opt("id")?;
        let plugins = self.plugins().await?;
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
            let mut out = serde_json::to_value(plugin).unwrap_or_default();
            out["revisions"] = Value::Array(revisions);
            return Ok(ToolOutput::compact(out));
        }
        let list: Vec<Value> = plugins
            .iter()
            .map(|p| {
                json!({
                    "id": p.id, "name": p.name, "description": p.description, "icon": p.icon,
                    "permissions": p.permissions, "models": p.models, "placements": p.placements, "table_views": p.table_views, "actions": p.actions, "hosts": p.hosts, "credential_flows": p.credential_flows, "rule_packs": p.rule_packs, "health_checks": p.health_checks, "environment_sources": p.environment_sources, "resources": p.resources, "prompts": p.prompts, "environment_facts": p.environment_facts, "context_rules": p.context_rules, "links": p.links, "enabled": p.enabled,
                    "author": p.author, "updated_at": p.updated_at, "html_bytes": p.html.len(),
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
            .restore_plugin_revision(&id, &revision, &author)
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
            table_views: parse(&mut args, "table_views")?,
            actions: parse(&mut args, "actions")?,
            hosts: parse(&mut args, "hosts")?,
            tools: parse(&mut args, "tools")?,
            environments: parse(&mut args, "environments")?,
            credential_flows: parse(&mut args, "credential_flows")?,
            rule_packs: parse(&mut args, "rule_packs")?,
            health_checks: parse(&mut args, "health_checks")?,
            environment_sources: parse(&mut args, "environment_sources")?,
            resources: parse(&mut args, "resources")?,
            prompts: parse(&mut args, "prompts")?,
            environment_facts: parse(&mut args, "environment_facts")?,
            context_rules: parse(&mut args, "context_rules")?,
            links: parse(&mut args, "links")?,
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
        let plugin = self.save_plugin_as(draft, &author).await?;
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
        self.delete_plugin(&id).await?;
        let _ = self.send_desktop(DesktopRequest::ExtensionsChanged);
        Ok(ToolOutput::compact(json!({ "deleted": true, "id": id })))
    }
}
