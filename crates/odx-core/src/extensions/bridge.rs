//! What a running plugin can ask of the core: its code, logs, Odoo reads and writes, storage and secrets.
use super::*;

/// The version of a plugin and of an environment that a background result is computed for.
pub(super) struct PluginRun<'a> {
    pub(super) plugin: &'a Plugin,
    pub(super) env_id: &'a str,
    pub(super) revision: u64,
    pub(super) session: u64,
}

impl Core {
    /// `then`, under the vault lock, only while nothing `run` depends on changed since it started.
    pub(super) async fn if_current<T>(
        &self,
        run: &PluginRun<'_>,
        then: impl FnOnce() -> T,
    ) -> Option<T> {
        let s = self.inner.lock().await;
        let v = s.vault().ok()?;
        let current = s.session == run.session
            && v.data().environment(run.env_id).ok()?.revision == run.revision
            && plugins_in(v).ok()?.iter().any(|p| {
                p.id == run.plugin.id
                    && p.updated_at == run.plugin.updated_at
                    && p.active_in(run.env_id)
            });
        current.then(then)
    }

    /// A read declared in a plugin's manifest, through the Terminal's path: policy, redaction and Activity apply.
    pub(super) async fn plugin_read(
        &self,
        run: &PluginRun<'_>,
        model: &str,
        method: &str,
        args: Vec<Value>,
        kwargs: serde_json::Map<String, Value>,
    ) -> std::result::Result<Value, ToolError> {
        if self.if_current(run, || ()).await.is_none() {
            return Err(ToolError::invalid(
                "the plugin or its environment changed meanwhile",
            ));
        }
        let call = ShellCall {
            environment_id: run.env_id.to_owned(),
            model: model.to_owned(),
            method: method.to_owned(),
            args,
            kwargs,
            context: serde_json::Map::new(),
            confirmed: false,
            client_id: None,
            client_revision: None,
        };
        Ok(self
            .shell_call_via(call, Some(&run.plugin.name))
            .await?
            .data)
    }

    /// The code of a turned-on plugin placed in widgets, for an Artifact widget that names it.
    pub(crate) async fn widget_plugin_html(
        &self,
        id: &str,
        envs: &[crate::dashboards::WidgetEnvironment],
    ) -> Result<String> {
        let s = self.inner.lock().await;
        let plugin: Plugin = get(s.vault()?, PLUGIN, id)?
            .ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        if !plugin.enabled || !plugin.placements.contains(&PluginPlacement::Widget) {
            return Err(invalid(format!(
                "plugin {} is turned off or not placed in widgets",
                plugin.name
            )));
        }
        // Its code (and what it logs) stays within the environments the user allowed it.
        if !plugin.environments.is_empty()
            && envs.iter().any(|e| !plugin.environments.contains(&e.id))
        {
            return Err(invalid(format!(
                "plugin {} may not run on all of this widget's environments",
                plugin.name
            )));
        }
        Ok(plugin.html)
    }

    /// A turned-on plugin holding `permission`.
    pub(super) async fn allowed_plugin(
        &self,
        id: &str,
        permission: PluginPermission,
    ) -> Result<Plugin> {
        let s = self.inner.lock().await;
        let plugin: Plugin = get(s.vault()?, PLUGIN, id)?
            .ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        if !plugin.enabled {
            return Err(invalid("the plugin is turned off"));
        }
        if !plugin.permissions.contains(&permission) {
            return Err(OdxError::Denied);
        }
        Ok(plugin)
    }

    /// Keeps a line a plugin page logged; the oldest go first past MAX_PLUGIN_LOGS.
    pub fn plugin_log(&self, id: &str, level: &str, message: &str) {
        let level = match level {
            "error" => "error",
            "warn" => "warn",
            "info" => "info",
            _ => "log",
        };
        let mut logs = self
            .plugin_logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Bounded by ids too: the window names the plugin, and a stale id must not grow the map.
        if !logs.contains_key(id) && logs.len() >= MAX_PLUGINS {
            return;
        }
        let lines = logs.entry(id.to_owned()).or_default();
        if lines.len() >= MAX_PLUGIN_LOGS {
            lines.pop_front();
        }
        lines.push_back(PluginLog {
            at: Utc::now(),
            level,
            message: message.chars().take(MAX_LOG_MESSAGE).collect(),
        });
    }

    pub(super) fn forget_plugin_logs(&self, id: &str) {
        self.plugin_logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
    }

    /// What a plugin page logged since the app started (or the last clear), oldest first.
    pub(crate) fn plugin_logs(&self, id: &str, clear: bool) -> Vec<PluginLog> {
        let mut logs = self
            .plugin_logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if clear {
            logs.remove(id).map(Vec::from).unwrap_or_default()
        } else {
            logs.get(id)
                .map(|lines| lines.iter().cloned().collect())
                .unwrap_or_default()
        }
    }

    /// The id of the environment a plugin names by id or name.
    async fn plugin_environment(&self, plugin: &Plugin, wanted: Option<&str>) -> Result<String> {
        let wanted = wanted.map(str::trim).unwrap_or("");
        let s = self.inner.lock().await;
        let data = s.vault()?.data();
        let env = data
            .environments
            .iter()
            .find(|e| e.id == wanted || e.name.eq_ignore_ascii_case(wanted))
            .ok_or_else(|| invalid("environment: the id or name of an Odx environment"))?;
        if !plugin.environments.is_empty() && !plugin.environments.contains(&env.id) {
            return Err(invalid(format!(
                "environment {} is outside the plugin's environments",
                env.name
            )));
        }
        Ok(env.id.clone())
    }

    /// A read-only method a plugin calls (`odx.call`): one of the methods Odx treats as reads, on its models.
    pub async fn plugin_call(
        &self,
        id: &str,
        call: ShellCall,
    ) -> std::result::Result<ShellResult, ToolError> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooRead).await?;
        if !plugin.models.contains(&call.model) {
            return Err(ToolError::invalid(format!(
                "model {} is not among the plugin's models",
                call.model
            )));
        }
        if call
            .args
            .iter()
            .chain(call.kwargs.values())
            .any(crosses_relations)
        {
            return Err(ToolError::invalid(
                "domains may not follow relations (field.subfield, any, not any): read the other model with its own call",
            ));
        }
        if !crate::tools::registry::is_read_method(&call.method) {
            return Err(ToolError::invalid(format!(
                "{} is not a read method (read, search, search_read, search_count, read_group, name_search, fields_get, get_views, get_external_id, check_access_rights); writes go through odx.write",
                call.method
            )));
        }
        self.plugin_environment(&plugin, Some(&call.environment_id))
            .await?;
        self.shell_call_via(
            ShellCall {
                client_id: None,
                client_revision: None,
                ..call
            },
            Some(&plugin.name),
        )
        .await
    }

    /// The fields of one of a plugin's models (`odx.fields`), for pages that build forms or columns.
    pub async fn plugin_fields(
        &self,
        id: &str,
        environment: &str,
        model: &str,
    ) -> Result<Vec<FieldInfo>> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooRead).await?;
        let model = model.trim();
        if !plugin.models.iter().any(|m| m == model) {
            return Err(invalid(format!(
                "model {model} is not among the plugin's models"
            )));
        }
        let env_id = self.plugin_environment(&plugin, Some(environment)).await?;
        self.dashboard_fields(&env_id, model).await
    }

    /// A read a plugin page asks for (`odx.query`): one of its models, on the environment it names.
    pub async fn plugin_query(&self, id: &str, query: ArtifactQuery) -> Result<Value> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooRead).await?;
        let model = query.model.trim().to_owned();
        if !plugin.models.contains(&model) {
            return Err(invalid(format!(
                "model {model} is not among the plugin's models"
            )));
        }
        if crosses_relations(&query.domain) || query.fields.iter().any(|f| f.contains('.')) {
            return Err(invalid(
                "domain and fields may not follow relations (field.subfield, any, not any): query the other model",
            ));
        }
        if query.offset > MAX_ARTIFACT_QUERY_OFFSET {
            return Err(invalid("offset is limited to 100000"));
        }
        let env_id = self
            .plugin_environment(&plugin, query.environment.as_deref())
            .await?;
        let ds = ArtifactDataset {
            name: "query".into(),
            kind: query.kind,
            model,
            domain: query.domain,
            fields: query.fields.iter().map(|f| f.trim().to_owned()).collect(),
            groupby: query.groupby.iter().map(|g| g.trim().to_owned()).collect(),
            order: query
                .order
                .map(|o| o.trim().to_owned())
                .filter(|o| !o.is_empty()),
            limit: query.limit,
            environment_id: None,
        };
        validate_dataset(&ds)?;
        self.run_dataset(
            &env_id,
            &ds,
            query.offset,
            chrono::Local::now().date_naive(),
            Utc::now(),
            None,
        )
        .await
        .map(|(value, _)| value)
        .map_err(OdxError::Invalid)
    }

    /// A write the user confirmed in the window for a plugin: the Terminal's path, so write modes,
    /// rules and the audit apply as to any write the user makes.
    pub async fn plugin_write(
        &self,
        id: &str,
        call: ShellCall,
    ) -> std::result::Result<ShellResult, ToolError> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooWrite).await?;
        if !plugin.models.contains(&call.model) {
            return Err(ToolError::invalid(format!(
                "model {} is not among the plugin's models",
                call.model
            )));
        }
        self.plugin_environment(&plugin, Some(&call.environment_id))
            .await?;
        // Unconfirmed only asks what the confirmation has to show: a read would run.
        if !call.confirmed && crate::tools::registry::is_read_method(&call.method) {
            return Err(ToolError::invalid("a read has nothing to confirm"));
        }
        self.shell_call_via(
            ShellCall {
                client_id: None,
                client_revision: None,
                ..call
            },
            Some(&plugin.name),
        )
        .await
    }

    pub async fn plugin_storage(&self, id: &str) -> Result<Value> {
        self.allowed_plugin(id, PluginPermission::Storage).await?;
        let s = self.inner.lock().await;
        Ok(get(s.vault()?, STORAGE, &storage_id(id))?.unwrap_or(Value::Null))
    }
    pub async fn set_plugin_storage(&self, id: &str, value: Value) -> Result<()> {
        self.allowed_plugin(id, PluginPermission::Storage).await?;
        let data = serde_json::to_vec(&value)?;
        if data.len() > MAX_STORAGE_BYTES {
            return Err(invalid(format!(
                "plugin storage holds up to {MAX_STORAGE_BYTES} bytes of JSON"
            )));
        }
        let s = self.inner.lock().await;
        let v = s.vault()?;
        put(v, STORAGE, &storage_id(id), v.now(), &data)
    }

    /// Names of the secrets stored for a plugin's calls; their values are only sent to its hosts.
    pub async fn plugin_secret_names(&self, id: &str) -> Result<Vec<String>> {
        let s = self.inner.lock().await;
        let secrets: BTreeMap<String, String> =
            get(s.vault()?, SECRETS, &secrets_id(id))?.unwrap_or_default();
        Ok(secrets.into_keys().collect())
    }

    /// From the window only: sets each named secret, or removes it when its value is None.
    pub async fn set_plugin_secrets(
        &self,
        id: &str,
        changes: BTreeMap<String, Option<String>>,
    ) -> Result<Vec<String>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let plugin: Plugin =
            get(v, PLUGIN, id)?.ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        if !plugin.permissions.contains(&PluginPermission::Net)
            && !plugin.permissions.contains(&PluginPermission::Credentials)
            && !plugin
                .permissions
                .contains(&PluginPermission::EnvironmentSources)
        {
            return Err(invalid(
                "only plugins with the net, credentials or environment_sources permission use secrets",
            ));
        }
        let mut secrets: BTreeMap<String, String> =
            get(v, SECRETS, &secrets_id(id))?.unwrap_or_default();
        for (name, value) in changes {
            if name.is_empty()
                || name.len() > 40
                || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(invalid("secret names are 1 to 40 letters, digits or _"));
            }
            match value {
                Some(value)
                    if value.is_empty()
                        || value.len() > 4096
                        || value.chars().any(char::is_control) =>
                {
                    return Err(invalid("a secret is 1 to 4096 characters on one line"));
                }
                Some(value) => {
                    secrets.insert(name, value);
                }
                None => {
                    secrets.remove(&name);
                }
            }
        }
        if secrets.len() > MAX_PLUGIN_SECRETS {
            return Err(invalid(format!(
                "a plugin keeps up to {MAX_PLUGIN_SECRETS} secrets"
            )));
        }
        put(
            v,
            SECRETS,
            &secrets_id(id),
            v.now(),
            &serde_json::to_vec(&secrets)?,
        )?;
        Ok(secrets.into_keys().collect())
    }
}

/// Whether a domain (or any call argument) has a leaf that reaches another model: a dotted field
/// path or an any/not any operator. A plugin's models only cover the model it names.
pub(super) fn crosses_relations(value: &Value) -> bool {
    let Some(items) = value.as_array() else {
        return false;
    };
    match (items.first().and_then(Value::as_str), items.get(1)) {
        (Some(field), Some(Value::String(op)))
            if items.len() == 3 && !["&", "|", "!"].contains(&field) =>
        {
            field.contains('.') || crate::policy::is_any_operator(op)
        }
        _ => items.iter().any(crosses_relations),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_domains_stay_on_their_model() {
        let crosses = |v: Value| crosses_relations(&v);
        assert!(!crosses(serde_json::json!([
            ["name", "in", ["a.b", "c", "d"]],
            ["id", ">", 1]
        ])));
        assert!(!crosses(serde_json::json!([
            [1, 2, 3],
            ["name", "email", "phone"]
        ])));
        assert!(crosses(serde_json::json!([[
            "partner_id.user_ids.login",
            "=",
            "x"
        ]])));
        assert!(crosses(serde_json::json!([
            "|",
            "!",
            ["partner_id.name", "=", "x"]
        ])));
        assert!(crosses(serde_json::json!([[
            "partner_id",
            "any",
            [["name", "=", "x"]]
        ]])));
    }
}
