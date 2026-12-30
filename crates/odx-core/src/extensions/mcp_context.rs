//! Agent MCP context: static resources and prompt templates declared by plugins that hold the
//! `mcp_context` permission. Reading a resource or rendering a prompt never runs plugin code:
//! Odx serves the validated static text directly, filtered by the client's environment scope.
use super::*;
use crate::clients::ClientIdentity;
use serde_json::{Map as JsonMap, Value, json};
use std::collections::HashSet;

pub const MAX_PLUGIN_RESOURCES: usize = 20;
pub const MAX_RESOURCE_BYTES: usize = 65_536;
pub const MAX_PLUGIN_TOTAL_CONTEXT_BYTES: usize = 262_144;
pub const MAX_PLUGIN_PROMPTS: usize = 10;
pub const MAX_PROMPT_BYTES: usize = 32_768;
const MAX_PROMPT_ARGUMENTS: usize = 10;
const MAX_RESOURCE_SLUG: usize = 60;
const MAX_PROMPT_NAME: usize = 60;
const MAX_RESOURCE_NAME: usize = 80;
const MAX_CONTEXT_DESCRIPTION: usize = 300;
const MAX_ENV_REF: usize = 200;

fn default_mime_type() -> String {
    "text/markdown".into()
}

/// A static, text-only MCP resource declared by a plugin with the `mcp_context` permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginResource {
    /// Path segment under `odx://plugin/<plugin_id>/<slug>`: 1 to 60 letters, digits, `.`, `_`, `/` or `-`, without `..` or leading/trailing `/`.
    pub slug: String,
    /// Display name shown to MCP clients.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Allowlisted plain text MIME type: `text/plain`, `text/markdown` (default) or `application/json`.
    #[serde(default = "default_mime_type")]
    pub mime_type: String,
    /// Optional Odoo model this resource documents, such as `res.partner`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub model: Option<String>,
    /// Environment ids or names within the plugin's scope; empty means every environment in that scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub environments: Vec<String>,
    /// Plain text content served on `resources/read`.
    pub content: String,
}

/// One argument of a static MCP prompt template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginPromptArgument {
    /// Placeholder name used as `{{name}}` in the template: 1 to 60 lowercase letters, digits, `_` or `-`.
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub required: bool,
}

/// A static, text-only MCP prompt template declared by a plugin with the `mcp_context` permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginPrompt {
    /// Prompt name exposed as `plugin.<plugin_id>.<name>`: 1 to 60 lowercase letters, digits, `_` or `-`.
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Optional Odoo model this prompt is about, such as `sale.order`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub model: Option<String>,
    /// Environment ids or names within the plugin's scope; empty means every environment in that scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub environments: Vec<String>,
    #[serde(default)]
    pub arguments: Vec<PluginPromptArgument>,
    /// Static template; `{{arg_name}}` placeholders are replaced by argument values on `prompts/get`.
    pub template: String,
}

/// One static resource exposed to an MCP client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpResourceEntry {
    pub uri: String,
    pub name: String,
    pub description: String,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Text returned by `resources/read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpResourceContent {
    pub uri: String,
    #[serde(rename = "mimeType")]
    pub mime_type: String,
    pub text: String,
}

/// One static prompt template exposed to an MCP client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpPromptEntry {
    pub name: String,
    pub description: String,
    pub arguments: Vec<PluginPromptArgument>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Rendered prompt returned by `prompts/get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpPromptResult {
    pub description: String,
    pub text: String,
}

fn clean_optional_model(model: Option<&str>) -> Result<Option<String>> {
    let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) else {
        return Ok(None);
    };
    if !crate::tools::args::valid_model(model) {
        return Err(invalid(format!(
            "model {model}: a technical Odoo model name such as res.partner"
        )));
    }
    Ok(Some(model.to_owned()))
}

/// Static text: 1..=max bytes, no control characters except line breaks and tabs, not only whitespace.
fn clean_plain_text(value: &str, what: &str, max: usize) -> Result<String> {
    if value.trim().is_empty()
        || value.len() > max
        || value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid(format!(
            "{what} must be 1 to {max} bytes of plain text"
        )));
    }
    Ok(value.to_owned())
}

fn clean_environments(environments: &[String], what: &str) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(environments.len());
    for raw in environments {
        let label = raw.trim();
        if label.is_empty()
            || label.chars().count() > MAX_ENV_REF
            || label.chars().any(|c| c.is_control())
        {
            return Err(invalid(format!(
                "{what}: environment ids or names are 1 to {MAX_ENV_REF} characters without control characters"
            )));
        }
        out.push(label.to_owned());
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// Resource slug: 1..=60 bytes from `[A-Za-z0-9._/-]`, no `..`, no leading or trailing `/`.
pub(super) fn valid_resource_slug(slug: &str) -> bool {
    let len = slug.len();
    (1..=MAX_RESOURCE_SLUG).contains(&len)
        && !slug.starts_with('/')
        && !slug.ends_with('/')
        && !slug.contains("..")
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
}

fn valid_prompt_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PROMPT_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn clean_mime_type(mime_type: &str) -> Result<String> {
    let mime = mime_type.trim().to_ascii_lowercase();
    if mime.is_empty() {
        return Ok(default_mime_type());
    }
    if !matches!(
        mime.as_str(),
        "text/plain" | "text/markdown" | "application/json"
    ) {
        return Err(invalid(
            "mime_type: one of text/plain, text/markdown or application/json",
        ));
    }
    Ok(mime)
}

pub(super) fn clean_resources(resources: &[PluginResource]) -> Result<Vec<PluginResource>> {
    if resources.len() > MAX_PLUGIN_RESOURCES {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_RESOURCES} resources"
        )));
    }
    let mut seen = HashSet::new();
    resources
        .iter()
        .map(|resource| {
            let slug = resource.slug.trim();
            if !valid_resource_slug(slug) {
                return Err(invalid(format!(
                    "resource slug {slug}: 1 to {MAX_RESOURCE_SLUG} letters, digits, ., _, / or -, without .. or leading/trailing /"
                )));
            }
            if !seen.insert(slug.to_owned()) {
                return Err(invalid(format!("resource slug {slug} is listed twice")));
            }
            Ok(PluginResource {
                slug: slug.to_owned(),
                name: clean_text(&resource.name, "resource name", MAX_RESOURCE_NAME, true)?,
                description: clean_text(
                    &resource.description,
                    "resource description",
                    MAX_CONTEXT_DESCRIPTION,
                    false,
                )?,
                mime_type: clean_mime_type(&resource.mime_type)?,
                model: clean_optional_model(resource.model.as_deref())?,
                environments: clean_environments(&resource.environments, "resource environments")?,
                content: clean_plain_text(&resource.content, "resource content", MAX_RESOURCE_BYTES)?,
            })
        })
        .collect()
}

pub(super) fn clean_prompts(prompts: &[PluginPrompt]) -> Result<Vec<PluginPrompt>> {
    if prompts.len() > MAX_PLUGIN_PROMPTS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_PROMPTS} prompts"
        )));
    }
    let mut seen = HashSet::new();
    prompts
        .iter()
        .map(|prompt| {
            let name = prompt.name.trim();
            if !valid_prompt_name(name) {
                return Err(invalid(format!(
                    "prompt name {name}: 1 to {MAX_PROMPT_NAME} lowercase letters, digits, _ or -"
                )));
            }
            if !seen.insert(name.to_owned()) {
                return Err(invalid(format!("prompt name {name} is listed twice")));
            }
            if prompt.arguments.len() > MAX_PROMPT_ARGUMENTS {
                return Err(invalid(format!(
                    "prompt {name}: up to {MAX_PROMPT_ARGUMENTS} arguments"
                )));
            }
            let mut seen_args = HashSet::new();
            let arguments = prompt
                .arguments
                .iter()
                .map(|argument| {
                    let arg = argument.name.trim();
                    if !valid_prompt_name(arg) {
                        return Err(invalid(format!(
                            "prompt {name} argument {arg}: 1 to {MAX_PROMPT_NAME} lowercase letters, digits, _ or -"
                        )));
                    }
                    if !seen_args.insert(arg.to_owned()) {
                        return Err(invalid(format!(
                            "prompt {name}: argument {arg} is listed twice"
                        )));
                    }
                    Ok(PluginPromptArgument {
                        name: arg.to_owned(),
                        description: clean_text(
                            &argument.description,
                            "prompt argument description",
                            MAX_CONTEXT_DESCRIPTION,
                            false,
                        )?,
                        required: argument.required,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(PluginPrompt {
                name: name.to_owned(),
                description: clean_text(
                    &prompt.description,
                    "prompt description",
                    MAX_CONTEXT_DESCRIPTION,
                    false,
                )?,
                model: clean_optional_model(prompt.model.as_deref())?,
                environments: clean_environments(&prompt.environments, "prompt environments")?,
                arguments,
                template: clean_plain_text(&prompt.template, "prompt template", MAX_PROMPT_BYTES)?,
            })
        })
        .collect()
}

pub(super) fn total_context_bytes(resources: &[PluginResource], prompts: &[PluginPrompt]) -> usize {
    resources
        .iter()
        .map(|r| r.content.len())
        .chain(prompts.iter().map(|p| p.template.len()))
        .try_fold(0usize, |total, bytes| total.checked_add(bytes))
        .unwrap_or(usize::MAX)
}

/// Resolve each resource's environments against the vault and keep them within the plugin's scope.
pub(super) fn resolve_resources(
    vault: &Vault,
    resources: Vec<PluginResource>,
    plugin_environments: &[String],
) -> Result<Vec<PluginResource>> {
    resources
        .into_iter()
        .map(|mut resource| {
            resource.environments =
                resolve_environments(vault, &resource.environments, plugin_environments)?;
            Ok(resource)
        })
        .collect()
}

/// Resolve each prompt's environments against the vault and keep them within the plugin's scope.
pub(super) fn resolve_prompts(
    vault: &Vault,
    prompts: Vec<PluginPrompt>,
    plugin_environments: &[String],
) -> Result<Vec<PluginPrompt>> {
    prompts
        .into_iter()
        .map(|mut prompt| {
            prompt.environments =
                resolve_environments(vault, &prompt.environments, plugin_environments)?;
            Ok(prompt)
        })
        .collect()
}

fn resolve_environments(
    vault: &Vault,
    environments: &[String],
    plugin_environments: &[String],
) -> Result<Vec<String>> {
    let ids = scope_ids(vault, environments)?;
    if !plugin_environments.is_empty()
        && let Some(outside) = ids.iter().find(|id| !plugin_environments.contains(id))
    {
        return Err(invalid(format!(
            "environments: {outside} is outside the plugin's environment scope"
        )));
    }
    Ok(ids)
}

fn resource_uri(plugin_id: &str, slug: &str) -> String {
    format!("odx://plugin/{plugin_id}/{slug}")
}

/// Parse `odx://plugin/<plugin_id>/<slug>`; the slug may itself contain slashes.
pub(super) fn parse_resource_uri(uri: &str) -> Option<(&str, &str)> {
    let rest = uri.strip_prefix("odx://plugin/")?;
    let (plugin_id, slug) = rest.split_once('/')?;
    if plugin_id.is_empty() || !valid_resource_slug(slug) {
        return None;
    }
    Some((plugin_id, slug))
}

fn prompt_mcp_name(plugin_id: &str, prompt_name: &str) -> String {
    format!("plugin.{plugin_id}.{prompt_name}")
}

fn parse_prompt_name(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("plugin.")?;
    let (plugin_id, prompt_name) = rest.split_once('.')?;
    if plugin_id.is_empty() || !valid_prompt_name(prompt_name) {
        return None;
    }
    Some((plugin_id, prompt_name))
}

/// Whether any environment in the resource's effective scope belongs to the client.
///
/// The plugin scope and the item scope both use empty for "every vault environment"; the effective
/// scope is their intersection.
pub(super) fn visible_to_client(
    client_environments: &[String],
    vault_environments: &[String],
    plugin_environments: &[String],
    item_environments: &[String],
) -> bool {
    let in_plugin_scope =
        |id: &str| !plugin_environments.is_empty() && plugin_environments.iter().any(|p| p == id);
    vault_environments.iter().any(|id| {
        (plugin_environments.is_empty() || in_plugin_scope(id))
            && (item_environments.is_empty() || item_environments.iter().any(|e| e == id))
            && client_environments.iter().any(|c| c == id)
    })
}

/// Whether `environment_id` is inside a plugin resource/prompt's effective environment scope.
fn covers_environment(
    plugin_environments: &[String],
    item_environments: &[String],
    environment_id: &str,
) -> bool {
    (plugin_environments.is_empty() || plugin_environments.iter().any(|id| id == environment_id))
        && (item_environments.is_empty() || item_environments.iter().any(|id| id == environment_id))
}

/// Current environment ids from the client's saved grant, revalidated on every MCP context request.
fn current_client_environments(
    data: &crate::config::VaultData,
    client: &ClientIdentity,
) -> Result<Vec<String>> {
    let grant = data
        .clients
        .iter()
        .find(|g| g.id == client.client_id && !g.revoked && g.revision == client.revision)
        .ok_or(OdxError::Unauthorized)?;
    Ok(crate::clients::identity(grant, data).environment_ids)
}

fn vault_environment_ids(data: &crate::config::VaultData) -> Vec<String> {
    data.environments.iter().map(|e| e.id.clone()).collect()
}

fn render_template(template: &str, values: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str("{{");
            rest = after;
            continue;
        };
        let name = after[..end].trim();
        if let Some(value) = values.get(name) {
            out.push_str(value);
            rest = &after[end + 2..];
        } else {
            out.push_str("{{");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

impl Core {
    /// Static MCP resources from enabled plugins with `mcp_context`, visible to this client's environments.
    pub async fn mcp_resources(&self, client: &ClientIdentity) -> Result<Vec<McpResourceEntry>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let data = v.data();
        let client_environments = current_client_environments(data, client)?;
        let vault_environments = vault_environment_ids(data);
        let plugins: Vec<Plugin> = list(v, PLUGIN)?;
        let mut entries = Vec::new();
        for plugin in plugins {
            if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::McpContext) {
                continue;
            }
            for resource in &plugin.resources {
                if !visible_to_client(
                    &client_environments,
                    &vault_environments,
                    &plugin.environments,
                    &resource.environments,
                ) {
                    continue;
                }
                entries.push(McpResourceEntry {
                    uri: resource_uri(&plugin.id, &resource.slug),
                    name: resource.name.clone(),
                    description: resource.description.clone(),
                    mime_type: resource.mime_type.clone(),
                    model: resource.model.clone(),
                });
            }
        }
        Ok(entries)
    }

    /// Read one static resource at `odx://plugin/<plugin_id>/<slug>` without running plugin code.
    pub async fn mcp_read_resource(
        &self,
        client: &ClientIdentity,
        uri: &str,
    ) -> Result<McpResourceContent> {
        let (plugin_id, slug) =
            parse_resource_uri(uri).ok_or_else(|| invalid(format!("resource {uri} not found")))?;
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let data = v.data();
        let client_environments = current_client_environments(data, client)?;
        let vault_environments = vault_environment_ids(data);
        let plugin: Plugin = get(v, PLUGIN, plugin_id)?
            .ok_or_else(|| invalid(format!("resource {uri} not found")))?;
        if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::McpContext) {
            return Err(invalid(format!("resource {uri} not found")));
        }
        let resource = plugin
            .resources
            .iter()
            .find(|r| r.slug == slug)
            .ok_or_else(|| invalid(format!("resource {uri} not found")))?;
        if !visible_to_client(
            &client_environments,
            &vault_environments,
            &plugin.environments,
            &resource.environments,
        ) {
            return Err(invalid(format!("resource {uri} not found")));
        }
        Ok(McpResourceContent {
            uri: resource_uri(&plugin.id, &resource.slug),
            mime_type: resource.mime_type.clone(),
            text: resource.content.clone(),
        })
    }

    /// Static MCP prompt templates from enabled plugins with `mcp_context`, visible to this client.
    pub async fn mcp_prompts(&self, client: &ClientIdentity) -> Result<Vec<McpPromptEntry>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let data = v.data();
        let client_environments = current_client_environments(data, client)?;
        let vault_environments = vault_environment_ids(data);
        let plugins: Vec<Plugin> = list(v, PLUGIN)?;
        let mut entries = Vec::new();
        for plugin in plugins {
            if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::McpContext) {
                continue;
            }
            for prompt in &plugin.prompts {
                if !visible_to_client(
                    &client_environments,
                    &vault_environments,
                    &plugin.environments,
                    &prompt.environments,
                ) {
                    continue;
                }
                entries.push(McpPromptEntry {
                    name: prompt_mcp_name(&plugin.id, &prompt.name),
                    description: prompt.description.clone(),
                    arguments: prompt.arguments.clone(),
                    model: prompt.model.clone(),
                });
            }
        }
        Ok(entries)
    }

    /// Render one static prompt template, substituting `{{arg_name}}` placeholders safely.
    pub async fn mcp_get_prompt(
        &self,
        client: &ClientIdentity,
        name: &str,
        arguments: Option<JsonMap<String, Value>>,
    ) -> Result<McpPromptResult> {
        let (plugin_id, prompt_name) =
            parse_prompt_name(name).ok_or_else(|| invalid(format!("prompt {name} not found")))?;
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let data = v.data();
        let client_environments = current_client_environments(data, client)?;
        let vault_environments = vault_environment_ids(data);
        let plugin: Plugin = get(v, PLUGIN, plugin_id)?
            .ok_or_else(|| invalid(format!("prompt {name} not found")))?;
        if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::McpContext) {
            return Err(invalid(format!("prompt {name} not found")));
        }
        let prompt = plugin
            .prompts
            .iter()
            .find(|p| p.name == prompt_name)
            .ok_or_else(|| invalid(format!("prompt {name} not found")))?;
        if !visible_to_client(
            &client_environments,
            &vault_environments,
            &plugin.environments,
            &prompt.environments,
        ) {
            return Err(invalid(format!("prompt {name} not found")));
        }
        let provided = arguments.unwrap_or_default();
        for (key, value) in &provided {
            if !prompt.arguments.iter().any(|a| a.name == *key) {
                return Err(invalid(format!("prompt {name} has no argument {key}")));
            }
            if !value.is_string() {
                return Err(invalid(format!("prompt argument {key} must be text")));
            }
        }
        let mut values: HashMap<&str, String> = HashMap::new();
        for argument in &prompt.arguments {
            let value = match provided.get(&argument.name) {
                Some(Value::String(text)) => text.clone(),
                Some(_) => unreachable!("checked above"),
                None if argument.required => {
                    return Err(invalid(format!(
                        "prompt {name} requires argument {}",
                        argument.name
                    )));
                }
                None => String::new(),
            };
            values.insert(argument.name.as_str(), value);
        }
        Ok(McpPromptResult {
            description: prompt.description.clone(),
            text: render_template(&prompt.template, &values),
        })
    }

    /// Static resource hints for `model` on `environment_id`, for the `fields` tool.
    pub(crate) async fn plugin_model_context_hints(
        &self,
        environment_id: &str,
        model: &str,
    ) -> Result<Vec<Value>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let plugins: Vec<Plugin> = list(v, PLUGIN)?;
        let mut hints = Vec::new();
        for plugin in plugins {
            if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::McpContext) {
                continue;
            }
            for resource in &plugin.resources {
                if resource.model.as_deref() == Some(model)
                    && covers_environment(
                        &plugin.environments,
                        &resource.environments,
                        environment_id,
                    )
                {
                    hints.push(json!({
                        "uri": resource_uri(&plugin.id, &resource.slug),
                        "name": resource.name,
                        "description": resource.description,
                    }));
                }
            }
        }
        Ok(hints)
    }

    /// Model-to-resource hints covering `environment_id`, for the `models` tool.
    pub(crate) async fn plugin_model_context_map(
        &self,
        environment_id: &str,
    ) -> Result<serde_json::Map<String, Value>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let plugins: Vec<Plugin> = list(v, PLUGIN)?;
        let mut by_model: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for plugin in plugins {
            if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::McpContext) {
                continue;
            }
            for resource in &plugin.resources {
                let Some(model) = &resource.model else {
                    continue;
                };
                if covers_environment(&plugin.environments, &resource.environments, environment_id)
                {
                    by_model.entry(model.clone()).or_default().push(json!({
                        "uri": resource_uri(&plugin.id, &resource.slug),
                        "name": resource.name,
                        "description": resource.description,
                    }));
                }
            }
        }
        Ok(by_model
            .into_iter()
            .map(|(model, hints)| (model, Value::Array(hints)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::validate::clean_plugin;

    fn resource(slug: &str) -> PluginResource {
        PluginResource {
            slug: slug.into(),
            name: "Partner guide".into(),
            description: "Documents res.partner".into(),
            mime_type: "text/markdown".into(),
            model: Some("res.partner".into()),
            environments: Vec::new(),
            content: "# res.partner\n\nGuide.".into(),
        }
    }

    fn prompt(name: &str) -> PluginPrompt {
        PluginPrompt {
            name: name.into(),
            description: "Summarize".into(),
            model: Some("sale.order".into()),
            environments: Vec::new(),
            arguments: vec![
                PluginPromptArgument {
                    name: "environment".into(),
                    description: "Environment name".into(),
                    required: true,
                },
                PluginPromptArgument {
                    name: "focus".into(),
                    description: "Extra focus".into(),
                    required: false,
                },
            ],
            template: "Review sale.order in {{environment}} ({{focus}}).".into(),
        }
    }

    fn draft(resources: Vec<PluginResource>, prompts: Vec<PluginPrompt>) -> PluginDraft {
        PluginDraft {
            id: None,
            name: "Context".into(),
            description: String::new(),
            icon: String::new(),
            html: "<p>context</p>".into(),
            permissions: vec![PluginPermission::McpContext],
            models: Vec::new(),
            placements: Vec::new(),
            actions: Vec::new(),
            hosts: Vec::new(),
            tools: Vec::new(),
            environments: Vec::new(),
            credential_flows: Vec::new(),
            rule_packs: Vec::new(),
            health_checks: Vec::new(),
            environment_sources: Vec::new(),
            resources,
            prompts,
            environment_facts: Vec::new(),
            context_rules: Vec::new(),
            table_views: Vec::new(),
            links: Vec::new(),
        }
    }

    #[test]
    fn manifest_requires_mcp_context_permission_with_resources_or_prompts() {
        assert!(clean_plugin(draft(vec![resource("partner")], vec![])).is_ok());
        assert!(clean_plugin(draft(vec![], vec![prompt("review")])).is_ok());
        let mut no_permission = draft(vec![resource("partner")], vec![]);
        no_permission.permissions.clear();
        assert!(clean_plugin(no_permission).is_err());
        let mut empty = draft(vec![], vec![]);
        assert!(clean_plugin(empty.clone()).is_err());
        empty.permissions.clear();
        assert!(
            clean_plugin(empty).is_ok(),
            "no mcp_context permission: no declarations needed"
        );
    }

    #[test]
    fn resource_slugs_are_validated_and_unique() {
        for ok in [
            "partner",
            "models/res.partner",
            "docs/v1.2_partner-notes",
            "A.b_c",
        ] {
            let clean = clean_resources(&[resource(ok)]).unwrap();
            assert_eq!(clean[0].slug, ok);
        }
        for bad in [
            "",
            "/leading",
            "trailing/",
            "a/../b",
            "..",
            "with space",
            "semi;colon",
            &"x".repeat(61),
        ] {
            assert!(clean_resources(&[resource(bad)]).is_err(), "{bad}");
        }
        assert!(clean_resources(&[resource("same"), resource("same")]).is_err());
    }

    #[test]
    fn limits_and_mime_allowlist_are_enforced() {
        let mut ok = resource("json");
        ok.mime_type = "application/json".into();
        assert_eq!(
            clean_resources(&[ok]).unwrap()[0].mime_type,
            "application/json"
        );
        let mut plain = resource("plain");
        plain.mime_type = "text/plain".into();
        assert_eq!(
            clean_resources(&[plain]).unwrap()[0].mime_type,
            "text/plain"
        );
        for bad in ["text/html", "image/png", "application/octet-stream"] {
            let mut item = resource("bad");
            item.mime_type = bad.into();
            assert!(clean_resources(&[item]).is_err(), "{bad}");
        }
        let mut defaulted = resource("default");
        defaulted.mime_type.clear();
        assert_eq!(
            clean_resources(&[defaulted]).unwrap()[0].mime_type,
            "text/markdown"
        );
        let mut huge = resource("huge");
        huge.content = "x".repeat(MAX_RESOURCE_BYTES + 1);
        assert!(clean_resources(&[huge]).is_err());
        let many: Vec<_> = (0..MAX_PLUGIN_RESOURCES + 1)
            .map(|i| resource(&format!("r{i}")))
            .collect();
        assert!(clean_resources(&many).is_err());
        let too_big_prompts: Vec<_> = (0..MAX_PLUGIN_PROMPTS + 1)
            .map(|i| prompt(&format!("p{i}")))
            .collect();
        assert!(clean_resources(&[]).is_ok());
        assert!(clean_prompts(&too_big_prompts).is_err());
        let mut total = draft(vec![], vec![]);
        for i in 0..5 {
            let mut r = resource(&format!("r{i}"));
            r.content = "x".repeat(MAX_RESOURCE_BYTES);
            total.resources.push(r);
        }
        total.prompts.push(prompt("review"));
        assert!(
            clean_plugin(total).is_err(),
            "64 KiB x 5 exceeds the 256 KiB total unless prompts are small"
        );
        let mut exact = draft(vec![], vec![]);
        for i in 0..4 {
            let mut r = resource(&format!("r{i}"));
            r.content = "x".repeat(MAX_RESOURCE_BYTES);
            exact.resources.push(r);
        }
        assert_eq!(
            total_context_bytes(&exact.resources, &exact.prompts),
            MAX_PLUGIN_TOTAL_CONTEXT_BYTES
        );
        assert!(clean_plugin(exact).is_ok());
    }

    #[test]
    fn prompt_names_arguments_models_and_environments_are_checked() {
        let mut bad_name = prompt("Review");
        assert!(clean_prompts(&[bad_name.clone()]).is_err());
        bad_name.name = "review_prompt-2".into();
        assert!(clean_prompts(&[bad_name]).is_ok());
        let mut dup = prompt("review");
        let mut second = prompt("review");
        assert!(clean_prompts(&[dup.clone(), second.clone()]).is_err());
        dup.name = "second".into();
        second.name = "second".into();
        assert!(clean_prompts(&[dup, second]).is_err());
        let mut args = prompt("args");
        args.arguments = (0..MAX_PROMPT_ARGUMENTS + 1)
            .map(|i| PluginPromptArgument {
                name: format!("a{i}"),
                description: String::new(),
                required: false,
            })
            .collect();
        assert!(clean_prompts(&[args]).is_err());
        let mut bad_model = resource("model");
        bad_model.model = Some("bad model".into());
        assert!(clean_resources(&[bad_model]).is_err());
        let mut template = prompt("template");
        template.template = "x".repeat(MAX_PROMPT_BYTES + 1);
        assert!(clean_prompts(&[template]).is_err());
        let mut envs = resource("envs");
        envs.environments = vec![" Prod ".into(), "prod".into(), " ".into()];
        assert!(clean_resources(&[envs]).is_err(), "blank environment");
    }

    #[test]
    fn uris_strip_the_plugin_prefix_and_reject_traversal() {
        assert_eq!(
            parse_resource_uri("odx://plugin/p-1/models/res.partner"),
            Some(("p-1", "models/res.partner"))
        );
        for bad in [
            "odx://plugin/p-1/../secret",
            "odx://plugin/p-1/",
            "odx://plugin//slug",
            "https://plugin/p-1/slug",
            "odx://plugin/p-1",
            "odx://plugin/p-1/slug?query",
        ] {
            assert!(parse_resource_uri(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn environment_visibility_intersects_vault_plugin_item_and_client_scopes() {
        let vault: Vec<String> = ["a", "b"].map(String::from).to_vec();
        let plugin_all: Vec<String> = vec![];
        let only_a = vec!["a".to_string()];
        let only_b = vec!["b".to_string()];
        let client_a = vec!["a".to_string()];
        let client_b = vec!["b".to_string()];
        assert!(visible_to_client(
            &client_a,
            &vault,
            &plugin_all,
            &plugin_all
        ));
        assert!(
            !visible_to_client(&[], &vault, &plugin_all, &plugin_all),
            "no environments"
        );
        assert!(visible_to_client(&client_a, &vault, &only_a, &only_a));
        assert!(!visible_to_client(&client_b, &vault, &only_a, &only_b));
        assert!(!visible_to_client(&client_a, &vault, &only_b, &plugin_all));
        assert!(!visible_to_client(&client_a, &vault, &plugin_all, &only_b));
        let empty_vault: Vec<String> = vec![];
        assert!(!visible_to_client(
            &client_a,
            &empty_vault,
            &plugin_all,
            &plugin_all
        ));
    }

    #[test]
    fn templates_substitute_argument_values_once_without_reparser_hazards() {
        let values = HashMap::from([
            ("environment", "prod".to_string()),
            ("focus", "{{environment}}".to_string()),
        ]);
        assert_eq!(
            render_template("In {{environment}}: {{ focus }} / {{unknown}}", &values),
            "In prod: {{environment}} / {{unknown}}"
        );
        assert_eq!(
            parse_prompt_name("plugin.p-1.review"),
            Some(("p-1", "review"))
        );
        assert!(parse_prompt_name("plugin.p-1.Bad").is_none());
    }
}
