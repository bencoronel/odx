//! Declarative rule packs contributed by plugins with the `rules` permission.
//!
//! A plugin declares one or more named packs using the same rule format as `policy.rs`.
//! The user enables packs globally or per environment; plugin rules disappear immediately if the
//! plugin is disabled or removed, and a plugin's auto-approval rule can never relax a block rule.
use super::*;
use crate::policy::{
    ModelSelector, Rule, RuleAction, RuleDraft, RuleKind, RuleScope, RuleView, Selector,
};

pub const MAX_PLUGIN_RULE_PACKS: usize = 10;
pub const MAX_RULES_PER_PACK: usize = 50;
const MAX_PACK_NAME: usize = 80;
const MAX_PACK_DESCRIPTION: usize = 300;

fn default_all() -> String {
    "all".into()
}
fn default_method_kind() -> RuleKind {
    RuleKind::Method
}
fn empty_object() -> Value {
    Value::Object(Default::default())
}
fn default_max_records() -> u32 {
    1
}

/// One rule inside a plugin's rule pack, using the exact same semantics and validation as `policy.rs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginRuleSpec {
    #[serde(default)]
    pub action: RuleAction,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub model_selector: Option<ModelSelector>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub operations: Vec<String>,
    #[serde(default = "default_all")]
    pub method: String,
    #[serde(default = "default_method_kind")]
    pub kind: RuleKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_selectors: Vec<Selector>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub fields: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(type = "Record<string, unknown>", optional))]
    pub values: Option<Value>,
    #[serde(default = "empty_object")]
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    pub context: Value,
    #[serde(default = "default_max_records")]
    pub max_records: u32,
}

/// A named bundle of policy rules declared by a plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginRulePack {
    /// Stable identifier (1 to 40 letters, digits, _ or -), unique within the plugin.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub rules: Vec<PluginRuleSpec>,
}

/// User activation of one plugin rule pack, globally (`environment_id: None`) or for one environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnabledRulePack {
    pub plugin_id: String,
    pub pack_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
}

/// Desktop view of one rule pack from an active plugin, with its current activation state.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct RulePackView {
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_icon: String,
    pub pack: PluginRulePack,
    pub enabled_global: bool,
    pub enabled_environments: Vec<String>,
}

fn valid_pack_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl PluginRuleSpec {
    fn to_draft(&self, scope: RuleScope, environment_id: String) -> RuleDraft {
        RuleDraft {
            id: None,
            action: self.action,
            scope,
            name: self.name.clone(),
            model_selector: self.model_selector.clone(),
            operations: self.operations.clone(),
            field_selectors: self.field_selectors.clone(),
            environment_id,
            model: self.model.clone(),
            method: self.method.clone(),
            kind: self.kind,
            fields: self.fields.clone(),
            values: self.values.clone(),
            context: self.context.clone(),
            max_records: u64::from(self.max_records),
            expires_at: None,
        }
    }

    fn clean(&self) -> Result<Self> {
        // Validate through the exact same `RuleDraft::into_rule` pipeline used for user rules.
        let rule = self
            .to_draft(RuleScope::Global, String::new())
            .into_rule(Utc::now())
            .map_err(|err| invalid(format!("rule pack rule is not valid: {err}")))?;
        Ok(Self {
            action: rule.action,
            name: rule.name,
            model_selector: Some(rule.model_selector),
            model: rule.model,
            operations: rule.operations,
            method: rule.method,
            kind: rule.kind,
            field_selectors: rule.field_selectors,
            fields: None,
            values: rule.values.map(Value::Object),
            context: Value::Object(rule.context),
            max_records: rule.max_records,
        })
    }

    fn materialize(
        &self,
        id: String,
        scope: RuleScope,
        environment_id: String,
        created_at: DateTime<Utc>,
    ) -> Option<Rule> {
        let mut rule = self
            .to_draft(scope, environment_id)
            .into_rule(created_at)
            .ok()?;
        rule.id = id;
        rule.revision = 1;
        rule.created_at = created_at;
        Some(rule)
    }
}

/// Validate and normalize `rule_packs` in a plugin draft.
pub(super) fn clean_rule_packs(packs: &[PluginRulePack]) -> Result<Vec<PluginRulePack>> {
    if packs.len() > MAX_PLUGIN_RULE_PACKS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_RULE_PACKS} rule packs"
        )));
    }
    let mut seen_ids = std::collections::HashSet::new();
    packs
        .iter()
        .map(|pack| {
            let id = pack.id.trim();
            if !valid_pack_id(id) || !seen_ids.insert(id.to_owned()) {
                return Err(invalid(
                    "rule pack ids are 1 to 40 letters, digits, _ or -, each used once",
                ));
            }
            let name = clean_text(&pack.name, "rule pack name", MAX_PACK_NAME, true)?;
            let description = clean_text(
                &pack.description,
                "rule pack description",
                MAX_PACK_DESCRIPTION,
                false,
            )?;
            if pack.rules.is_empty() || pack.rules.len() > MAX_RULES_PER_PACK {
                return Err(invalid(format!(
                    "rule pack {id} must contain 1 to {MAX_RULES_PER_PACK} rules"
                )));
            }
            let rules = pack
                .rules
                .iter()
                .map(PluginRuleSpec::clean)
                .collect::<Result<Vec<_>>>()?;
            Ok(PluginRulePack {
                id: id.to_owned(),
                name,
                description,
                rules,
            })
        })
        .collect()
}

pub(crate) fn plugin_rule_id_prefix(plugin_id: &str, pack_id: Option<&str>) -> String {
    match pack_id {
        Some(pack) => format!("plugin:{plugin_id}:{pack}:"),
        None => format!("plugin:{plugin_id}:"),
    }
}

/// Expand active plugin rule packs from enabled plugins respecting each plugin's `environments` scope.
fn expand_active_plugin_rules(vault: &Vault) -> Vec<(Rule, String, String, String, String)> {
    let activations = &vault.data().enabled_rule_packs;
    if activations.is_empty() {
        return Vec::new();
    }
    let plugins: Vec<Plugin> = list(vault, PLUGIN).unwrap_or_default();
    let mut out = Vec::new();

    for activation in activations {
        let Some(plugin) = plugins.iter().find(|p| p.id == activation.plugin_id) else {
            continue;
        };
        if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::Rules) {
            continue;
        }
        let Some(pack) = plugin
            .rule_packs
            .iter()
            .find(|p| p.id == activation.pack_id)
        else {
            continue;
        };

        match &activation.environment_id {
            None => {
                if plugin.environments.is_empty() {
                    for (idx, spec) in pack.rules.iter().enumerate() {
                        let id = format!("plugin:{}:{}:global:{idx}", plugin.id, pack.id);
                        if let Some(rule) = spec.materialize(
                            id,
                            RuleScope::Global,
                            String::new(),
                            plugin.updated_at,
                        ) {
                            out.push((
                                rule,
                                plugin.id.clone(),
                                plugin.name.clone(),
                                pack.id.clone(),
                                pack.name.clone(),
                            ));
                        }
                    }
                } else {
                    // A plugin restricted to specific environments never affects environments outside its scope.
                    for env_id in &plugin.environments {
                        for (idx, spec) in pack.rules.iter().enumerate() {
                            let id = format!("plugin:{}:{}:{env_id}:{idx}", plugin.id, pack.id);
                            if let Some(rule) = spec.materialize(
                                id,
                                RuleScope::Environment,
                                env_id.clone(),
                                plugin.updated_at,
                            ) {
                                out.push((
                                    rule,
                                    plugin.id.clone(),
                                    plugin.name.clone(),
                                    pack.id.clone(),
                                    pack.name.clone(),
                                ));
                            }
                        }
                    }
                }
            }
            Some(env_id) => {
                if !plugin.environments.is_empty()
                    && !plugin.environments.iter().any(|allowed| allowed == env_id)
                {
                    continue;
                }
                for (idx, spec) in pack.rules.iter().enumerate() {
                    let id = format!("plugin:{}:{}:{env_id}:{idx}", plugin.id, pack.id);
                    if let Some(rule) = spec.materialize(
                        id,
                        RuleScope::Environment,
                        env_id.clone(),
                        plugin.updated_at,
                    ) {
                        out.push((
                            rule,
                            plugin.id.clone(),
                            plugin.name.clone(),
                            pack.id.clone(),
                            pack.name.clone(),
                        ));
                    }
                }
            }
        }
    }
    out
}

/// All effective policy rules: user rules followed by active plugin pack rules.
/// `policy::decide` always checks every Block rule before any Approve rule, so a plugin pack
/// can never relax a block set by the user.
pub(crate) fn effective_rules(vault: &Vault) -> Vec<Rule> {
    let mut rules = vault.data().rules.clone();
    if vault.data().enabled_rule_packs.is_empty() {
        return rules;
    }
    rules.extend(
        expand_active_plugin_rules(vault)
            .into_iter()
            .map(|(rule, _, _, _, _)| rule),
    );
    rules
}

/// Rule views for the desktop Rules UI, tagging plugin-sourced rules with their origin.
pub(crate) fn effective_rule_views(vault: &Vault, environment_id: Option<&str>) -> Vec<RuleView> {
    let now = vault.now();
    let mut views: Vec<RuleView> = vault
        .data()
        .rules
        .iter()
        .filter(|r| {
            r.scope == RuleScope::Global || environment_id.is_none_or(|id| r.environment_id == id)
        })
        .map(|rule| RuleView {
            rule: rule.clone(),
            expired: rule.is_expired(now),
            plugin_id: None,
            plugin_name: None,
            pack_id: None,
            pack_name: None,
        })
        .collect();

    if !vault.data().enabled_rule_packs.is_empty() {
        for (rule, plugin_id, plugin_name, pack_id, pack_name) in expand_active_plugin_rules(vault)
        {
            if rule.scope == RuleScope::Global
                || environment_id.is_none_or(|id| rule.environment_id == id)
            {
                views.push(RuleView {
                    expired: rule.is_expired(now),
                    rule,
                    plugin_id: Some(plugin_id),
                    plugin_name: Some(plugin_name),
                    pack_id: Some(pack_id),
                    pack_name: Some(pack_name),
                });
            }
        }
    }
    views
}

fn rule_pack_views(vault: &Vault, environment_id: Option<&str>) -> Result<Vec<RulePackView>> {
    let plugins: Vec<Plugin> = list(vault, PLUGIN)?;
    let activations = &vault.data().enabled_rule_packs;
    let mut out = Vec::new();
    for plugin in plugins {
        if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::Rules) {
            continue;
        }
        if let Some(env_id) = environment_id
            && !plugin.environments.is_empty()
            && !plugin.environments.iter().any(|allowed| allowed == env_id)
        {
            continue;
        }
        for pack in plugin.rule_packs {
            let enabled_global = activations.iter().any(|a| {
                a.plugin_id == plugin.id && a.pack_id == pack.id && a.environment_id.is_none()
            });
            let enabled_environments = activations
                .iter()
                .filter_map(|a| {
                    (a.plugin_id == plugin.id && a.pack_id == pack.id)
                        .then_some(a.environment_id.clone())
                        .flatten()
                })
                .collect();
            out.push(RulePackView {
                plugin_id: plugin.id.clone(),
                plugin_name: plugin.name.clone(),
                plugin_icon: plugin.icon.clone(),
                pack,
                enabled_global,
                enabled_environments,
            });
        }
    }
    Ok(out)
}

impl Core {
    /// List rule packs declared by enabled plugins, optionally filtered to those covering `environment_id`.
    pub async fn rule_packs(&self, environment_id: Option<&str>) -> Result<Vec<RulePackView>> {
        let s = self.inner.lock().await;
        rule_pack_views(s.vault()?, environment_id)
    }

    /// Enable or disable a plugin's rule pack globally (`environment_id = None`) or for one environment.
    pub async fn set_rule_pack_enabled(
        &self,
        plugin_id: &str,
        pack_id: &str,
        environment_id: Option<&str>,
        enabled: bool,
    ) -> Result<Vec<RulePackView>> {
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        if enabled {
            let plugin: Plugin = get(v, PLUGIN, plugin_id)?
                .ok_or_else(|| invalid(format!("plugin {plugin_id} not found")))?;
            if !plugin.enabled || !plugin.permissions.contains(&PluginPermission::Rules) {
                return Err(invalid(
                    "plugin must be enabled and hold the rules permission",
                ));
            }
            if !plugin.rule_packs.iter().any(|p| p.id == pack_id) {
                return Err(invalid(format!("rule pack {pack_id} not found")));
            }
            if let Some(env_id) = environment_id {
                let _ = v.data().environment(env_id)?;
                if !plugin.environments.is_empty()
                    && !plugin.environments.iter().any(|allowed| allowed == env_id)
                {
                    return Err(invalid("plugin is not allowed on this environment"));
                }
            }
        }
        let target = EnabledRulePack {
            plugin_id: plugin_id.to_owned(),
            pack_id: pack_id.to_owned(),
            environment_id: environment_id.map(str::to_owned),
        };
        v.update(|data| {
            if enabled {
                if !data.enabled_rule_packs.contains(&target) {
                    data.enabled_rule_packs.push(target);
                }
            } else {
                data.enabled_rule_packs.retain(|item| item != &target);
            }
            Ok(())
        })?;
        let result = rule_pack_views(v, environment_id)?;
        if !enabled {
            let prefix = plugin_rule_id_prefix(plugin_id, Some(pack_id));
            crate::policy::revoke_rules_with_prefix(&mut s, &prefix);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_rule_packs_limits_and_policy_rules() {
        let pack: PluginRulePack = serde_json::from_value(json!({
            "id": "hardening",
            "name": "Hardening pack",
            "description": "Blocks reads on secrets and deletes.",
            "rules": [
                {
                    "action": "block",
                    "name": "Redact secrets",
                    "model_selector": { "kind": "all" },
                    "operations": ["read"],
                    "method": "all",
                    "kind": "fields",
                    "field_selectors": [{ "kind": "regex", "pattern": "(?i)(password|token)" }]
                },
                {
                    "action": "approve",
                    "name": "Approve partner name writes",
                    "model": "res.partner",
                    "method": "write",
                    "kind": "fields",
                    "fields": ["name"],
                    "max_records": 5
                }
            ]
        }))
        .unwrap();
        let cleaned = clean_rule_packs(std::slice::from_ref(&pack)).unwrap();
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].rules.len(), 2);

        // Duplicate pack IDs rejected.
        assert!(clean_rule_packs(&[pack.clone(), pack.clone()]).is_err());

        // Over MAX_PLUGIN_RULE_PACKS rejected.
        let too_many: Vec<_> = (0..=MAX_PLUGIN_RULE_PACKS)
            .map(|i| PluginRulePack {
                id: format!("pack-{i}"),
                ..pack.clone()
            })
            .collect();
        assert!(clean_rule_packs(&too_many).is_err());

        // Empty rules or > MAX_RULES_PER_PACK rejected.
        let mut empty_pack = pack.clone();
        empty_pack.rules.clear();
        assert!(clean_rule_packs(&[empty_pack]).is_err());

        let mut oversized = pack.clone();
        oversized.rules = vec![pack.rules[0].clone(); MAX_RULES_PER_PACK + 1];
        assert!(clean_rule_packs(&[oversized]).is_err());

        // Invalid regex (>256 bytes) rejected.
        let bad_regex: PluginRulePack = serde_json::from_value(json!({
            "id": "bad",
            "name": "Bad",
            "rules": [{
                "action": "block",
                "model_selector": { "kind": "all" },
                "operations": ["read"],
                "kind": "fields",
                "field_selectors": [{ "kind": "regex", "pattern": "a".repeat(257) }]
            }]
        }))
        .unwrap();
        assert!(clean_rule_packs(&[bad_regex]).is_err());

        // Approving unlink rejected.
        let bad_unlink: PluginRulePack = serde_json::from_value(json!({
            "id": "bad-unlink",
            "name": "Bad Unlink",
            "rules": [{
                "action": "approve",
                "model": "res.partner",
                "method": "unlink",
                "kind": "method",
                "max_records": 1
            }]
        }))
        .unwrap();
        assert!(clean_rule_packs(&[bad_unlink]).is_err());
    }
}
