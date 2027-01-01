//! Pre-call context transformation declared by plugins with the `context_rules` permission.
//!
//! Rules are purely declarative: they add (`set`) or remove (`unset`) Odoo context keys for calls
//! matching their environment, model and method filters. Odx applies them between the environment
//! context and the explicit call context (`global -> environment -> plugin -> call`), so an explicit
//! call always wins. Security-sensitive keys are denied both when a plugin is saved and at runtime.
use super::*;
use crate::config::Environment;
use serde_json::Map;

pub const MAX_PLUGIN_CONTEXT_RULES: usize = 20;
pub const MAX_CONTEXT_RULE_KEYS: usize = 32;
pub const MAX_CONTEXT_RULE_BYTES: usize = 64 * 1024;

/// Odoo context keys that change permissions, access rules or server internals. Plugins may never
/// `set` or `unset` any of them (matched case-insensitively).
pub const DENIED_CONTEXT_KEYS: &[&str] = &[
    "active_test",
    "_force_unlink",
    "check_move_validity",
    "dynamic_unlink",
    "force_delete",
    "no_vat_validation",
    "uid",
    "su",
    "sudo",
    "superuser",
    "bypass_access",
    "disable_access_rules",
    "install_mode",
    "module",
    "force_company",
    "allowed_company_ids",
    "prefetch_fields",
    "no_recompute",
    "tracking_disable",
    "mail_notrack",
    "mail_create_nosubscribe",
    "mail_create_nolog",
];

/// `default_*` sets field values on create (x2many commands included), `bin_size*` swaps binary values
/// for their size, and `skip_*` / `bypass_*` is how Odoo modules name the checks a call may leave out.
const DENIED_CONTEXT_PREFIXES: &[&str] = &["default_", "bin_size", "skip_", "bypass_"];

/// One declarative context transformation rule in a plugin manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginContextRule {
    /// Stable identifier (1 to 40 letters, digits, _ or -), unique within the plugin.
    pub id: String,
    /// Environment ids or names this rule applies to; empty means all environments in the plugin's scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub environments: Vec<String>,
    /// Optional exact model filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub model: Option<String>,
    /// Optional exact method filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub method: Option<String>,
    /// Context keys to add or override.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[cfg_attr(test, ts(type = "Record<string, unknown>", optional))]
    pub set: Map<String, Value>,
    /// Context keys to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub unset: Vec<String>,
}

/// True when `key` is in the security denylist, ignoring case and surrounding spaces.
pub fn is_denied_context_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    DENIED_CONTEXT_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        || DENIED_CONTEXT_KEYS.contains(&lower.as_str())
}

fn validate_key(rule_id: &str, key: &str, what: &str) -> Result<()> {
    if key.is_empty() || key.trim() != key || key.chars().any(char::is_control) {
        return Err(invalid(format!(
            "context rule {rule_id}: {what} keys must be non-empty and have no leading or trailing spaces"
        )));
    }
    if is_denied_context_key(key) {
        return Err(invalid(format!(
            "context rule {rule_id}: context key {key} is not allowed"
        )));
    }
    Ok(())
}

/// Validate and normalize `context_rules` in a plugin draft. Environment scope membership is
/// resolved against the vault by `resolve_context_rule_environments` when the plugin is saved.
pub(super) fn clean_context_rules(rules: &[PluginContextRule]) -> Result<Vec<PluginContextRule>> {
    if rules.len() > MAX_PLUGIN_CONTEXT_RULES {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_CONTEXT_RULES} context rules"
        )));
    }
    let mut seen_ids = std::collections::HashSet::new();
    let cleaned: Vec<PluginContextRule> = rules
        .iter()
        .map(|rule| {
            let id = rule.id.trim();
            if !valid_id(id) || !seen_ids.insert(id.to_owned()) {
                return Err(invalid(
                    "context rule ids are 1 to 40 letters, digits, _ or -, each used once",
                ));
            }
            let mut environments = Vec::new();
            for raw in &rule.environments {
                let env = raw.trim();
                if env.is_empty() || env.len() > 200 || env.chars().any(char::is_control) {
                    return Err(invalid(format!(
                        "context rule {id}: environments must be non-empty environment ids or names"
                    )));
                }
                if !environments
                    .iter()
                    .any(|existing: &String| existing.eq_ignore_ascii_case(env))
                {
                    environments.push(env.to_owned());
                }
            }
            let model = rule
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty());
            if model.is_some_and(|m| !crate::odoo::vocabulary::valid_model(m)) {
                return Err(invalid(format!(
                    "context rule {id}: model must be a technical model name"
                )));
            }
            let method = rule
                .method
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty());
            if method.is_some_and(|m| !crate::odoo::vocabulary::valid_method(m)) {
                return Err(invalid(format!(
                    "context rule {id}: method must be a public method name"
                )));
            }
            if rule.set.is_empty() && rule.unset.is_empty() {
                return Err(invalid(format!(
                    "context rule {id}: needs at least one key in set or unset"
                )));
            }
            if rule.set.len() + rule.unset.len() > MAX_CONTEXT_RULE_KEYS {
                return Err(invalid(format!(
                    "context rule {id}: touches up to {MAX_CONTEXT_RULE_KEYS} keys"
                )));
            }
            let mut set = Map::new();
            for (key, value) in &rule.set {
                validate_key(id, key, "set")?;
                if crate::odoo::vocabulary::has_relational_delete(value) {
                    return Err(invalid(format!(
                        "context rule {id}: context value for {key} cannot contain relational delete commands"
                    )));
                }
                set.insert(key.clone(), value.clone());
            }
            let mut unset = Vec::new();
            for key in &rule.unset {
                validate_key(id, key, "unset")?;
                if unset.iter().any(|existing| existing == key) {
                    return Err(invalid(format!(
                        "context rule {id}: key {key} is listed twice in unset"
                    )));
                }
                unset.push(key.clone());
            }
            let cleaned = PluginContextRule {
                id: id.to_owned(),
                environments,
                model: model.map(str::to_owned),
                method: method.map(str::to_owned),
                set,
                unset,
            };
            let bytes = serde_json::to_vec(&cleaned)?;
            if bytes.len() > MAX_CONTEXT_RULE_BYTES {
                return Err(invalid(format!(
                    "context rule {id}: JSON is up to {MAX_CONTEXT_RULE_BYTES} bytes"
                )));
            }
            crate::config::validate_json(&bytes)?;
            Ok(cleaned)
        })
        .collect::<Result<Vec<_>>>()?;
    let bytes = serde_json::to_vec(&cleaned)?;
    if bytes.len() > MAX_CONTEXT_RULE_BYTES {
        return Err(invalid(format!(
            "context_rules: JSON is up to {MAX_CONTEXT_RULE_BYTES} bytes"
        )));
    }
    Ok(cleaned)
}

/// Resolve each rule's `environments` to vault ids and ensure every referenced environment stays
/// inside the plugin's own environment scope.
pub(super) fn resolve_context_rule_environments(
    vault: &Vault,
    rules: &mut [PluginContextRule],
    plugin_environments: &[String],
) -> Result<()> {
    for rule in rules {
        if rule.environments.is_empty() {
            continue;
        }
        let ids = scope_ids(vault, &rule.environments).map_err(|_| {
            invalid(format!(
                "context rule {}: environments must name existing environments in the plugin's scope",
                rule.id
            ))
        })?;
        if !plugin_environments.is_empty() && ids.iter().any(|id| !plugin_environments.contains(id))
        {
            return Err(invalid(format!(
                "context rule {}: an environment is outside the plugin's environments",
                rule.id
            )));
        }
        rule.environments = ids;
    }
    Ok(())
}

impl PluginContextRule {
    fn matches(&self, env: &Environment, model: &str, method: &str) -> bool {
        let environment_matches = self.environments.is_empty()
            || self
                .environments
                .iter()
                .any(|allowed| env.is_called(allowed));
        environment_matches
            && self.model.as_deref().is_none_or(|filter| filter == model)
            && self.method.as_deref().is_none_or(|filter| filter == method)
    }

    /// Applies the rule, leaving alone the keys the user `disabled`; whether it changed the context.
    pub(crate) fn apply(
        &self,
        context: &mut Map<String, Value>,
        disabled: impl Fn(&str) -> bool,
    ) -> bool {
        let mut changed = false;
        for key in &self.unset {
            if !is_denied_context_key(key) {
                changed |= context.remove(key).is_some();
            }
        }
        for (key, value) in &self.set {
            if !is_denied_context_key(key)
                && !disabled(key)
                && !crate::odoo::vocabulary::has_relational_delete(value)
            {
                changed |= context.insert(key.clone(), value.clone()).as_ref() != Some(value);
            }
        }
        changed
    }
}

/// Matching rules from enabled plugins holding `context_rules`, respecting both the plugin's and
/// each rule's environment scope, in deterministic `(plugin id, rule index)` order.
pub(crate) fn matching_context_rules<'a>(
    plugins: &'a [Plugin],
    env: &Environment,
    model: &str,
    method: &str,
) -> Vec<(&'a Plugin, &'a PluginContextRule)> {
    let mut sorted: Vec<&Plugin> = plugins.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut rules = Vec::new();
    for plugin in sorted {
        if !plugin.active_in(&env.id)
            || !plugin.permissions.contains(&PluginPermission::ContextRules)
        {
            continue;
        }
        for rule in &plugin.context_rules {
            if rule.matches(env, model, method) {
                rules.push((plugin, rule));
            }
        }
    }
    rules
}

fn effective_context(
    global: &Value,
    environment: &Value,
    apply_rules: impl FnOnce(&mut Map<String, Value>),
    call: &Value,
) -> Value {
    let mut out = Map::new();
    fn merge_into(out: &mut Map<String, Value>, source: &Value) {
        if let Some(m) = source.as_object() {
            for (k, v) in m {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    merge_into(&mut out, global);
    merge_into(&mut out, environment);
    apply_rules(&mut out);
    merge_into(&mut out, call);
    Value::Object(out)
}

impl Core {
    /// Effective Odoo context for one call: `global -> environment -> plugin rules -> call`, and the
    /// rules that changed it as `plugin name/rule id`.
    pub(crate) async fn effective_context(
        &self,
        env: &Environment,
        global: &Value,
        call: &Value,
        model: &str,
        method: &str,
    ) -> Result<(Value, Vec<String>)> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let plugins = plugins_in(v)?;
        let rules = matching_context_rules(&plugins, env, model, method);
        let global_disabled = &v.data().global_disabled_context;
        let disabled =
            |key: &str| env.disabled_context.contains_key(key) || global_disabled.contains_key(key);
        let mut applied = Vec::new();
        let context = effective_context(
            global,
            &env.context,
            |context| {
                for (plugin, rule) in rules {
                    if rule.apply(context, disabled) {
                        applied.push(format!("{}/{}", plugin.name, rule.id));
                    }
                }
            },
            call,
        );
        Ok((context, applied))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(value: Value) -> PluginContextRule {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn validates_rules_limits_and_denylist() {
        let ok = rule(json!({
            "id": "defaults",
            "model": "res.partner",
            "method": "search_read",
            "set": {"lang": "es_ES", "tz": "Europe/Madrid"},
            "unset": ["active_id"]
        }));
        let cleaned = clean_context_rules(std::slice::from_ref(&ok)).unwrap();
        assert_eq!(cleaned[0].set["lang"], json!("es_ES"));
        assert_eq!(cleaned[0].unset, ["active_id"]);

        let scoped = rule(json!({
            "id": "scoped",
            "environments": [" Prod "],
            "set": {"lang": "es_ES"}
        }));
        let cleaned = clean_context_rules(&[scoped]).unwrap();
        assert_eq!(cleaned[0].environments, ["Prod"]);

        for bad in [
            json!({"id": "empty"}),
            json!({"id": "bad id", "set": {"lang": "x"}}),
            json!({"id": "keys", "set": {" lang": "x"}}),
            json!({"id": "keys2", "set": {"": "x"}}),
            json!({"id": "dup", "unset": ["lang", "lang"]}),
            json!({"id": "env", "environments": [" "], "set": {"lang": "x"}}),
            json!({"id": "model", "model": "bad model", "set": {"lang": "x"}}),
            json!({"id": "method", "method": "_private", "set": {"lang": "x"}}),
        ] {
            assert!(clean_context_rules(&[rule(bad.clone())]).is_err(), "{bad}");
        }

        // Duplicate ids and too many rules.
        assert!(clean_context_rules(&[ok.clone(), ok.clone()]).is_err());
        let many: Vec<PluginContextRule> = (0..=MAX_PLUGIN_CONTEXT_RULES)
            .map(|i| PluginContextRule {
                id: format!("r{i}"),
                ..ok.clone()
            })
            .collect();
        assert!(clean_context_rules(&many).is_err());

        // Key limit and JSON size limit.
        let mut many_keys = Map::new();
        for i in 0..=MAX_CONTEXT_RULE_KEYS {
            many_keys.insert(format!("k{i}"), json!(i));
        }
        assert!(
            clean_context_rules(&[PluginContextRule {
                id: "too-many".into(),
                environments: Vec::new(),
                model: None,
                method: None,
                set: many_keys,
                unset: Vec::new(),
            }])
            .is_err()
        );
        assert!(
            clean_context_rules(&[PluginContextRule {
                id: "too-big".into(),
                environments: Vec::new(),
                model: None,
                method: None,
                set: Map::from_iter([("blob".into(), json!("x".repeat(MAX_CONTEXT_RULE_BYTES)))]),
                unset: Vec::new(),
            }])
            .is_err()
        );

        // Denylist: both set and unset, case-insensitively.
        for denied in [
            "active_test",
            "ACTIVE_TEST",
            "uid",
            "su",
            "sudo",
            "Sudo",
            "superuser",
            "bypass_access",
            "disable_access_rules",
            "install_mode",
            "force_company",
            "allowed_company_ids",
            "mail_notrack",
            "bin_size_image_1920",
            "check_move_validity",
            "force_delete",
            "skip_invoice_sync",
            "bypass_lock_check",
            "default_line_ids",
            "DEFAULT_ORDER_LINE",
            " default_partner_id ",
        ] {
            let mut set_rule = rule(json!({"id": "deny-set"}));
            set_rule.set.insert(denied.into(), json!(true));
            assert!(clean_context_rules(&[set_rule]).is_err(), "set {denied}");
            let mut unset_rule = rule(json!({"id": "deny-unset"}));
            unset_rule.unset.push(denied.into());
            assert!(
                clean_context_rules(&[unset_rule]).is_err(),
                "unset {denied}"
            );
        }
        // Relational delete commands in any context value are also rejected.
        let mut rel_delete = rule(json!({"id": "rel-delete"}));
        rel_delete
            .set
            .insert("custom_commands".into(), json!([[5, 0, 0]]));
        assert!(clean_context_rules(&[rel_delete]).is_err());
        assert!(DENIED_CONTEXT_KEYS.contains(&"active_test"));
        assert!(is_denied_context_key("ACTIVE_TEST"));
        assert!(is_denied_context_key("allowed_company_ids"));
        assert!(is_denied_context_key("default_order_line"));
        assert!(is_denied_context_key("DEFAULT_line_ids"));
    }

    #[test]
    fn runtime_skips_denied_and_user_disabled_keys() {
        let denied = PluginContextRule {
            id: "legacy".into(),
            environments: Vec::new(),
            model: None,
            method: None,
            set: Map::from_iter([
                ("active_test".into(), json!(false)),
                ("SUDO".into(), json!(true)),
                ("default_line_ids".into(), json!([[5, 0, 0]])),
                ("sneaky_cmd".into(), json!([[2, 42, 0]])),
                ("lang".into(), json!("es_ES")),
                ("disabled".into(), json!(true)),
                ("ok".into(), json!("yes")),
            ]),
            unset: vec!["uid".into(), "default_name".into(), "unset_me".into()],
        };
        let mut context = Map::from_iter([
            ("active_test".into(), json!(true)),
            ("uid".into(), json!(1)),
            ("unset_me".into(), json!("gone")),
        ]);
        let disabled = Map::from_iter([("disabled".into(), json!(true))]);
        assert!(denied.apply(&mut context, |key| disabled.contains_key(key)));
        assert_eq!(
            Value::Object(context),
            json!({"active_test": true, "uid": 1, "lang": "es_ES", "ok": "yes"})
        );
    }

    #[test]
    fn context_precedence_is_global_then_environment_then_call() {
        assert_eq!(
            effective_context(
                &json!({"lang":"global","tz":"UTC","active_test":true}),
                &json!({"lang":"environment","allowed_company_ids":[1]}),
                |_| {},
                &json!({"lang":"call"}),
            ),
            json!({
                "lang":"call",
                "tz":"UTC",
                "active_test":true,
                "allowed_company_ids":[1]
            })
        );
    }
}
