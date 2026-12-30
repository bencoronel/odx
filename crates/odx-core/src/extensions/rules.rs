//! Declarative rule packs contributed by plugins with the `rules` permission.
//!
//! A plugin declares one or more named packs using the same rule format as `policy.rs`.
//! The user enables packs globally or per environment; plugin rules disappear immediately if the
//! plugin is disabled or removed, and a plugin's auto-approval rule can never relax a block rule.
use super::*;
use crate::policy::{
    ModelSelector, Rule, RuleAction, RuleDraft, RuleKind, RuleOrigin, RuleScope, RuleView, Selector,
};

pub const MAX_PLUGIN_RULE_PACKS: usize = 10;
pub const MAX_RULES_PER_PACK: usize = 50;
pub const MAX_RULE_PACKS_BYTES: usize = 64 * 1024;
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

    /// The pack's rule at `index` as an enforceable rule. Its revision is the plugin's version, so a
    /// trace or an authorization taken under other rules never points at this one.
    fn materialize(
        &self,
        plugin: &Plugin,
        pack: &PluginRulePack,
        env: Option<&str>,
        index: usize,
    ) -> Result<Rule> {
        let scope = if env.is_some() {
            RuleScope::Environment
        } else {
            RuleScope::Global
        };
        let mut rule = self
            .to_draft(scope, env.unwrap_or_default().to_owned())
            .into_rule(plugin.updated_at)
            .map_err(|_| unreadable_pack(&format!("{} of plugin {}", pack.name, plugin.name)))?;
        rule.id = format!(
            "{}{}:{index}",
            plugin_rule_id_prefix(&plugin.id, Some(&pack.id)),
            env.unwrap_or("global")
        );
        rule.revision = plugin.updated_at.timestamp_micros().unsigned_abs();
        rule.origin = Some(RuleOrigin {
            plugin_id: plugin.id.clone(),
            plugin_name: plugin.name.clone(),
            pack_id: pack.id.clone(),
            pack_name: pack.name.clone(),
        });
        Ok(rule)
    }
}

/// A pack the user turned on that cannot be enforced stops every call: skipping it could drop a block.
fn unreadable_pack(which: &str) -> OdxError {
    OdxError::validation(
        "validation.rule.pack_unreadable",
        format!(
            "an active rule pack cannot be read ({which}); nothing was sent. The user must turn the pack off or fix the plugin in Odx"
        ),
    )
}

/// Validate and normalize `rule_packs` in a plugin draft.
pub(super) fn clean_rule_packs(packs: &[PluginRulePack]) -> Result<Vec<PluginRulePack>> {
    if packs.len() > MAX_PLUGIN_RULE_PACKS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_RULE_PACKS} rule packs"
        )));
    }
    let mut seen_ids = std::collections::HashSet::new();
    let cleaned = packs
        .iter()
        .map(|pack| {
            let id = pack.id.trim();
            if !valid_id(id) || !seen_ids.insert(id.to_owned()) {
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
        .collect::<Result<Vec<_>>>()?;
    if serde_json::to_vec(&cleaned)?.len() > MAX_RULE_PACKS_BYTES {
        return Err(invalid(format!(
            "rule_packs: JSON is up to {MAX_RULE_PACKS_BYTES} bytes"
        )));
    }
    Ok(cleaned)
}

pub(crate) fn plugin_rule_id_prefix(plugin_id: &str, pack_id: Option<&str>) -> String {
    match pack_id {
        Some(pack) => format!("plugin:{plugin_id}:{pack}:"),
        None => format!("plugin:{plugin_id}:"),
    }
}

/// Expand active plugin rule packs from enabled plugins respecting each plugin's `environments` scope.
fn active_pack_rules(vault: &Vault) -> Result<Vec<Rule>> {
    let activations = &vault.data().enabled_rule_packs;
    if activations.is_empty() {
        return Ok(Vec::new());
    }
    let plugins = plugins_in(vault).map_err(|_| unreadable_pack("the plugins cannot be read"))?;
    let mut out = Vec::new();
    for activation in activations {
        let Some((plugin, pack)) = plugins
            .iter()
            .find(|p| p.id == activation.plugin_id && enforces_packs(p))
            .and_then(|p| Some((p, p.rule_packs.iter().find(|k| k.id == activation.pack_id)?)))
        else {
            continue;
        };
        // A global activation of a plugin restricted to some environments covers those only.
        let scopes: Vec<Option<&str>> = match &activation.environment_id {
            Some(env) if plugin.covers(env) => vec![Some(env)],
            Some(_) => Vec::new(),
            None if plugin.environments.is_empty() => vec![None],
            None => plugin
                .environments
                .iter()
                .map(|e| Some(e.as_str()))
                .collect(),
        };
        for env in scopes {
            for (index, spec) in pack.rules.iter().enumerate() {
                out.push(spec.materialize(plugin, pack, env, index)?);
            }
        }
    }
    Ok(out)
}

fn enforces_packs(plugin: &Plugin) -> bool {
    plugin.enabled && plugin.permissions.contains(&PluginPermission::Rules)
}

/// All effective policy rules: user rules followed by active plugin pack rules. An error means the
/// policy is unknown: callers refuse the call.
/// `policy::decide` always checks every Block rule before any Approve rule, so a plugin pack
/// can never relax a block set by the user.
pub(crate) fn effective_rules(vault: &Vault) -> Result<Vec<Rule>> {
    let mut rules = vault.data().rules.clone();
    rules.extend(active_pack_rules(vault)?);
    Ok(rules)
}

/// Rule views for the desktop Rules UI, tagging plugin-sourced rules with their origin.
pub(crate) fn effective_rule_views(
    vault: &Vault,
    environment_id: Option<&str>,
) -> Result<Vec<RuleView>> {
    let now = vault.now();
    Ok(effective_rules(vault)?
        .into_iter()
        .filter(|r| {
            r.scope == RuleScope::Global || environment_id.is_none_or(|id| r.environment_id == id)
        })
        .map(|rule| RuleView::new(rule, now))
        .collect())
}

/// Refuses an MCP client's change that would stop enforcing a pack the user turned on.
pub(super) fn refuse_client_change(vault: &Vault, plugin: &Plugin) -> Result<()> {
    let activations = &vault.data().enabled_rule_packs;
    if plugin.enabled && activations.iter().any(|a| a.plugin_id == plugin.id) {
        return Err(invalid(format!(
            "plugin {:?} has a rule pack the user turned on, so an agent cannot change, restore or delete it (renaming is fine): ask the user to edit it in Odx Settings > Plugins, or to turn the pack off in Rules first",
            plugin.name
        )));
    }
    Ok(())
}

/// Drops the activations of packs whose rules are not the ones the user turned on (`previous`), so
/// turning the plugin on again never enforces different rules without asking.
pub(super) fn drop_changed_activations(
    vault: &mut Vault,
    previous: &Plugin,
    packs: &[PluginRulePack],
) -> Result<()> {
    let same = |id: &str| {
        let rules =
            |packs: &[PluginRulePack]| packs.iter().find(|p| p.id == id).map(|p| p.rules.clone());
        rules(packs).is_some_and(|now| Some(now) == rules(&previous.rule_packs))
    };
    let stale = |a: &EnabledRulePack| a.plugin_id == previous.id && !same(&a.pack_id);
    if !vault.data().enabled_rule_packs.iter().any(stale) {
        return Ok(());
    }
    vault.update(|data| {
        data.enabled_rule_packs.retain(|a| !stale(a));
        Ok(())
    })
}

fn rule_pack_views(vault: &Vault, environment_id: Option<&str>) -> Result<Vec<RulePackView>> {
    let plugins = plugins_in(vault)?;
    let activations = &vault.data().enabled_rule_packs;
    let mut out = Vec::new();
    for plugin in plugins.iter() {
        if !enforces_packs(plugin) {
            continue;
        }
        if let Some(env_id) = environment_id
            && !plugin.covers(env_id)
        {
            continue;
        }
        for pack in &plugin.rule_packs {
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
                pack: pack.clone(),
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
            if !enforces_packs(&plugin) {
                return Err(invalid(
                    "plugin must be enabled and hold the rules permission",
                ));
            }
            if !plugin.rule_packs.iter().any(|p| p.id == pack_id) {
                return Err(invalid(format!("rule pack {pack_id} not found")));
            }
            if let Some(env_id) = environment_id {
                let _ = v.data().environment(env_id)?;
                if !plugin.covers(env_id) {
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
        let result = rule_pack_views(v, environment_id);
        if !enabled {
            let prefix = plugin_rule_id_prefix(plugin_id, Some(pack_id));
            crate::policy::revoke_rules_with_prefix(&mut s, &prefix);
        }
        match environment_id {
            Some(env_id) => {
                self.clear_environment_health_checks(env_id);
                self.clear_environment_facts(env_id);
            }
            None => {
                self.clear_all_health_checks();
                self.clear_all_facts();
            }
        }
        result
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

    #[test]
    fn packs_fit_the_total_cap() {
        let rule = json!({
            "action": "block", "model_selector": { "kind": "all" }, "operations": ["read"],
            "kind": "fields",
            "field_selectors": [{ "kind": "regex", "pattern": "a".repeat(250) },
                                { "kind": "regex", "pattern": "b".repeat(250) }]
        });
        let packs = |count: usize| -> Vec<PluginRulePack> {
            (0..count)
                .map(|i| {
                    serde_json::from_value(
                        json!({"id": format!("p{i}"), "name": "Pack", "rules": vec![rule.clone(); 50]}),
                    )
                    .unwrap()
                })
                .collect()
        };
        assert!(clean_rule_packs(&packs(1)).is_ok());
        let error = clean_rule_packs(&packs(3)).unwrap_err();
        assert!(error.to_string().contains("65536 bytes"), "{error}");
    }

    #[test]
    fn an_unreadable_active_pack_refuses_every_call_and_revisions_follow_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault =
            Vault::create(dir.path().join("vault.sqlite3"), "fictional password").unwrap();
        let store = |vault: &Vault, pattern: &str, at: &str| {
            let plugin = json!({
                "id": "p1", "name": "Guard", "html": "", "permissions": ["rules"], "enabled": true,
                "author": "user", "updated_at": at,
                "rule_packs": [{ "id": "secrets", "name": "Secrets", "rules": [{
                    "action": "block", "model_selector": { "kind": "all" }, "operations": ["read"],
                    "kind": "fields", "field_selectors": [{ "kind": "regex", "pattern": pattern }]
                }]}]
            });
            put(
                vault,
                PLUGIN,
                "p1",
                vault.now(),
                &serde_json::to_vec(&plugin).unwrap(),
            )
            .unwrap();
        };
        store(&vault, "password", "2026-01-01T00:00:00Z");
        assert!(effective_rules(&vault).unwrap().is_empty());
        vault
            .update(|data| {
                data.enabled_rule_packs.push(EnabledRulePack {
                    plugin_id: "p1".into(),
                    pack_id: "secrets".into(),
                    environment_id: None,
                });
                Ok(())
            })
            .unwrap();
        let first = effective_rules(&vault).unwrap();
        assert_eq!(first.len(), 1);
        let trace = crate::policy::trace_rule(&first[0]);
        assert_eq!(trace.pack.as_deref(), Some("Secrets"));
        assert_eq!(trace.plugin.as_deref(), Some("Guard"));

        // The same rule id under a later version of the plugin is another revision.
        store(&vault, "token", "2026-01-02T00:00:00Z");
        let second = effective_rules(&vault).unwrap();
        assert_eq!(second[0].id, first[0].id);
        assert!(second[0].revision > first[0].revision);

        // A rule stored by another version that no longer compiles is a block Odx cannot enforce.
        store(&vault, "(", "2026-01-03T00:00:00Z");
        let error = effective_rules(&vault).unwrap_err();
        assert_eq!(error.code(), "validation.rule.pack_unreadable");
        assert!(
            error.to_string().contains("Secrets of plugin Guard"),
            "{error}"
        );
    }
}
