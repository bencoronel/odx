//! Computed environment metadata declared by plugins.
//!
//! Plugins can declare per-environment `environment_facts`: declarative reads (the Odoo server
//! version, or `search_count`/`search_read` on their models) and bridge facts reported from their
//! sandboxed page via `odx.reportFact`. Declarative reads go through the same policed, redacted and
//! audited path as any other read, and every value is cached for its declared TTL.
use super::bridge::{PluginRun, crosses_relations};
use super::*;
use serde_json::{Map, json};
use std::time::{Duration, Instant};

pub const MAX_PLUGIN_FACTS: usize = 20;
pub const MAX_FACT_KEY_CHARS: usize = 40;
pub const MAX_FACT_LABEL_CHARS: usize = 80;
pub const MAX_FACT_VALUE_CHARS: usize = 200;
pub const MAX_CACHED_FACTS: usize = 4_000;
pub const MIN_FACT_TTL_SECS: u32 = 60;
pub const MAX_FACT_TTL_SECS: u32 = 604_800;
pub const DEFAULT_FACT_TTL_SECS: u32 = 3_600;
/// Short negative cache for failed declarative fact reads so repeated refreshes do not hammer Odoo.
const FAILED_FACT_BACKOFF_SECS: u32 = 60;
/// After this long no further fact is asked for: a hung server would hold each one for a whole request timeout.
const FACTS_BUDGET: Duration = Duration::from_secs(15);

/// How a plugin environment fact is computed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum EnvironmentFactKind {
    /// Odoo's `common.version` (`server_version`); needs no `odoo:read`.
    ServerVersion,
    /// Declarative `search_count` > 0 on one of the plugin's models.
    Exists {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
    },
    /// Declarative `search_count` as an integer string on one of the plugin's models.
    Count {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
    },
    /// Declarative `search_read(limit=1)` returning the formatted scalar or many2one display value of `field`.
    Field {
        model: String,
        #[serde(default = "empty_array")]
        #[cfg_attr(test, ts(type = "unknown[]"))]
        domain: Value,
        field: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(test, ts(optional))]
        order: Option<String>,
    },
    /// Reported by the plugin's sandboxed code via `odx.reportFact({ environment, key, value })`.
    Bridge,
}

fn empty_array() -> Value {
    Value::Array(Vec::new())
}

/// One per-environment fact declared in a plugin manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginEnvironmentFact {
    /// Stable identifier (1 to 40 ASCII letters, digits, _ or -), unique within the plugin.
    pub key: String,
    pub label: String,
    /// Cache lifetime in seconds (60 to 604800; default 3600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub ttl_secs: Option<u32>,
    #[serde(flatten)]
    pub fact: EnvironmentFactKind,
}

/// A computed environment fact value for one environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct EnvironmentFactValue {
    pub plugin_id: String,
    pub plugin_name: String,
    pub key: String,
    pub label: String,
    pub value: String,
    pub computed_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub(crate) struct CachedFact {
    /// `Some` for a computed value, `None` for a recent failed declarative attempt cached for backoff.
    pub value: Option<EnvironmentFactValue>,
    pub recorded_at: Instant,
    pub expires_at: Instant,
}

pub(crate) type FactCache = std::sync::Mutex<HashMap<(String, String, String), CachedFact>>;

fn clean_fact_domain(key: &str, domain: &Value, what: &str) -> Result<Value> {
    let items = domain
        .as_array()
        .ok_or_else(|| invalid(format!("fact {key}: {what} domain must be a JSON array")))?;
    crate::tools::args::validate_domain(items)
        .map_err(|msg| invalid(format!("fact {key}: {msg}")))?;
    if crosses_relations(domain) {
        return Err(invalid(format!(
            "fact {key}: domain may not follow relations (field.subfield)"
        )));
    }
    Ok(domain.clone())
}

fn clean_fact_model(
    key: &str,
    what: &str,
    model: &str,
    has_read: bool,
    models: &[String],
) -> Result<String> {
    let model = model.trim().to_owned();
    if !has_read || !models.contains(&model) {
        return Err(invalid(format!(
            "fact {key}: {what} requires odoo:read and model {model} in models"
        )));
    }
    Ok(model)
}

fn clean_fact_order(key: &str, order: Option<String>) -> Result<Option<String>> {
    let Some(raw) = order.map(|o| o.trim().to_owned()).filter(|o| !o.is_empty()) else {
        return Ok(None);
    };
    for part in raw.split(',') {
        let tokens: Vec<&str> = part.split_whitespace().collect();
        let valid = match tokens.as_slice() {
            [field] => crate::tools::args::is_identifier(field, false),
            [field, dir] => {
                crate::tools::args::is_identifier(field, false)
                    && matches!(dir.to_ascii_lowercase().as_str(), "asc" | "desc")
            }
            _ => false,
        };
        if !valid {
            return Err(invalid(format!("fact {key}: invalid order {raw}")));
        }
    }
    Ok(Some(raw))
}

/// Validate and normalize `environment_facts` in a plugin draft.
pub(super) fn clean_environment_facts(
    facts: &[PluginEnvironmentFact],
    permissions: &[PluginPermission],
    models: &[String],
) -> Result<Vec<PluginEnvironmentFact>> {
    if facts.len() > MAX_PLUGIN_FACTS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_FACTS} environment facts"
        )));
    }
    let has_read = permissions.contains(&PluginPermission::OdooRead);
    let mut keys = std::collections::HashSet::new();
    facts
        .iter()
        .map(|entry| {
            let key = entry.key.trim();
            if !valid_id(key) || !keys.insert(key.to_owned()) {
                return Err(invalid(format!(
                    "fact keys are 1 to {MAX_FACT_KEY_CHARS} letters, digits, _ or -, each used once"
                )));
            }
            let label = clean_text(&entry.label, "fact label", MAX_FACT_LABEL_CHARS, true)?;
            if let Some(secs) = entry.ttl_secs
                && !(MIN_FACT_TTL_SECS..=MAX_FACT_TTL_SECS).contains(&secs)
            {
                return Err(invalid(format!(
                    "fact {key}: ttl_secs must be between {MIN_FACT_TTL_SECS} and {MAX_FACT_TTL_SECS}"
                )));
            }
            let fact = match &entry.fact {
                EnvironmentFactKind::ServerVersion => EnvironmentFactKind::ServerVersion,
                EnvironmentFactKind::Exists { model, domain } => {
                    let model = clean_fact_model(key, "exists", model, has_read, models)?;
                    let domain = clean_fact_domain(key, domain, "exists")?;
                    EnvironmentFactKind::Exists { model, domain }
                }
                EnvironmentFactKind::Count { model, domain } => {
                    let model = clean_fact_model(key, "count", model, has_read, models)?;
                    let domain = clean_fact_domain(key, domain, "count")?;
                    EnvironmentFactKind::Count { model, domain }
                }
                EnvironmentFactKind::Field {
                    model,
                    domain,
                    field,
                    order,
                } => {
                    let model = clean_fact_model(key, "field", model, has_read, models)?;
                    let domain = clean_fact_domain(key, domain, "field")?;
                    let field = field.trim();
                    if !crate::tools::args::is_identifier(field, false) {
                        return Err(invalid(format!(
                            "fact {key}: field must be a single valid field name (no relation path)"
                        )));
                    }
                    let order = clean_fact_order(key, order.clone())?;
                    EnvironmentFactKind::Field {
                        model,
                        domain,
                        field: field.to_owned(),
                        order,
                    }
                }
                EnvironmentFactKind::Bridge => EnvironmentFactKind::Bridge,
            };
            Ok(PluginEnvironmentFact {
                key: key.to_owned(),
                label,
                ttl_secs: entry.ttl_secs,
                fact,
            })
        })
        .collect()
}

fn effective_ttl(fact: &PluginEnvironmentFact) -> u32 {
    fact.ttl_secs.unwrap_or(DEFAULT_FACT_TTL_SECS)
}

fn fresh_cached(
    cache: &HashMap<(String, String, String), CachedFact>,
    key: &(String, String, String),
    now: Instant,
) -> Option<CachedFact> {
    cache
        .get(key)
        .filter(|entry| entry.expires_at > now)
        .cloned()
}

/// A clean lowercase slug used to namespace facts in MCP responses and the bridge.
fn plugin_slug(name: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            pending_dash = true;
        }
    }
    if out.is_empty() { "plugin".into() } else { out }
}

/// Group computed fact values by a stable, collision-free plugin namespace:
/// `{ "<slug>__<plugin_id>": { "<key>": "<value>" } }`.
/// Including `<plugin_id>` keeps each plugin's key immutable even if another plugin with an
/// equivalent display name is installed later.
pub fn facts_namespaced(facts: &[EnvironmentFactValue]) -> Map<String, Value> {
    let mut ordered: Vec<&EnvironmentFactValue> = facts.iter().collect();
    ordered.sort_by(|a, b| {
        (a.plugin_id.as_str(), a.key.as_str()).cmp(&(b.plugin_id.as_str(), b.key.as_str()))
    });
    let mut out = Map::new();
    for fact in ordered {
        let namespace = format!("{}__{}", plugin_slug(&fact.plugin_name), fact.plugin_id);
        let entry = out
            .entry(namespace)
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(map) = entry.as_object_mut() {
            map.insert(fact.key.clone(), json!(fact.value));
        }
    }
    out
}

fn clean_fact_value_text(raw: &str) -> String {
    let single = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    single.chars().take(MAX_FACT_VALUE_CHARS).collect()
}

fn format_fact_value(value: &Value) -> String {
    match value {
        Value::String(s) => clean_fact_value_text(s),
        Value::Bool(b) => {
            if *b {
                "true".into()
            } else {
                "false".into()
            }
        }
        Value::Number(n) => clean_fact_value_text(&n.to_string()),
        Value::Array(items) => {
            // Many2one fields arrive as [id, display_name]: the display value is what people read.
            items
                .get(1)
                .map(format_fact_value)
                .unwrap_or_else(|| items.first().map(format_fact_value).unwrap_or_default())
        }
        Value::Null => String::new(),
        other => clean_fact_value_text(&other.to_string()),
    }
}

impl Core {
    pub(crate) fn clear_all_facts(&self) {
        self.fact_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    pub(crate) fn clear_plugin_facts(&self, plugin_id: &str) {
        self.fact_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(_, pid, _), _| pid != plugin_id);
    }

    pub(crate) fn clear_environment_facts(&self, env_id: &str) {
        self.fact_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(eid, _, _), _| eid != env_id);
    }

    fn insert_fact_cache(
        &self,
        key: (String, String, String),
        ttl_secs: u32,
        value: Option<EnvironmentFactValue>,
    ) {
        let now = Instant::now();
        let ttl = Duration::from_secs(u64::from(ttl_secs));
        let mut cache = self
            .fact_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = CachedFact {
            value,
            recorded_at: now,
            expires_at: now + ttl,
        };
        insert_bounded(&mut cache, MAX_CACHED_FACTS, key, entry, |e| e.recorded_at);
    }

    /// Cached (and still fresh) facts for `env_id` from enabled plugins in scope.
    pub(super) fn cached_facts_in(&self, vault: &Vault, env_id: &str) -> Vec<EnvironmentFactValue> {
        let plugins = plugins_in(vault).unwrap_or_default();
        let now = Instant::now();
        let cache = self
            .fact_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut out = Vec::new();
        for plugin in plugins.iter() {
            if plugin.environment_facts.is_empty() || !plugin.active_in(env_id) {
                continue;
            }
            for fact in &plugin.environment_facts {
                let key = (env_id.to_owned(), plugin.id.clone(), fact.key.clone());
                if let Some(value) = fresh_cached(&cache, &key, now).and_then(|e| e.value) {
                    out.push(value);
                }
            }
        }
        out
    }

    /// Cached, fresh facts for every environment, keyed by environment id.
    pub async fn cached_environment_facts_all(
        &self,
    ) -> Result<BTreeMap<String, Vec<EnvironmentFactValue>>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let ids: Vec<String> = v.data().environments.iter().map(|e| e.id.clone()).collect();
        let mut out = BTreeMap::new();
        for id in ids {
            let facts = self.cached_facts_in(v, &id);
            if !facts.is_empty() {
                out.insert(id, facts);
            }
        }
        Ok(out)
    }

    /// Cached facts for one environment, grouped by plugin namespace.
    pub fn cached_facts_namespaced_in(&self, vault: &Vault, env_id: &str) -> Map<String, Value> {
        facts_namespaced(&self.cached_facts_in(vault, env_id))
    }

    async fn compute_declarative_fact(
        &self,
        run: &PluginRun<'_>,
        env: &crate::config::Environment,
        fact: &PluginEnvironmentFact,
    ) -> std::result::Result<String, ToolError> {
        let count = async |model: &str, domain: &Value| {
            self.plugin_read(run, model, "search_count", vec![domain.clone()], Map::new())
                .await
                .map(|n| n.as_f64().unwrap_or(0.0) as i64)
        };
        match &fact.fact {
            EnvironmentFactKind::ServerVersion => {
                let resolved = if env.protocol == crate::config::Protocol::Auto {
                    self.resolve_protocol(env.clone(), run.session).await?
                } else {
                    env.clone()
                };
                let version = self
                    .odoo
                    .version(&resolved)
                    .await
                    .map_err(ToolError::from)?
                    .unwrap_or_default();
                Ok(clean_fact_value_text(&version))
            }
            EnvironmentFactKind::Exists { model, domain } => {
                Ok((count(model, domain).await? > 0).to_string())
            }
            EnvironmentFactKind::Count { model, domain } => {
                Ok(count(model, domain).await?.to_string())
            }
            EnvironmentFactKind::Field {
                model,
                domain,
                field,
                order,
            } => {
                let mut kwargs = Map::from_iter([
                    ("domain".into(), domain.clone()),
                    ("fields".into(), json!([field])),
                    ("limit".into(), json!(1)),
                ]);
                if let Some(order) = order {
                    kwargs.insert("order".into(), json!(order));
                }
                let rows = self
                    .plugin_read(run, model, "search_read", Vec::new(), kwargs)
                    .await?;
                let value = rows
                    .get(0)
                    .and_then(|row| row.get(field))
                    .unwrap_or(&Value::Null);
                // Odoo also answers false for an empty field of any other type: that is no value.
                if *value == json!(false) {
                    let attributes = Map::from_iter([("attributes".into(), json!(["type"]))]);
                    let described = self
                        .plugin_read(run, model, "fields_get", vec![json!([field])], attributes)
                        .await?;
                    if described[field]["type"] != "boolean" {
                        return Ok(String::new());
                    }
                }
                Ok(format_fact_value(value))
            }
            EnvironmentFactKind::Bridge => Ok(String::new()),
        }
    }

    /// Compute (respecting TTL, or forcing with `refresh`) the environment facts for `env_id`.
    /// Declarative reads go through `plugin_read` so policy, redaction and Activity apply.
    pub async fn environment_facts(
        &self,
        env_id: &str,
        refresh: bool,
    ) -> Result<Vec<EnvironmentFactValue>> {
        let (plugins, env, session) = {
            let s = self.inner.lock().await;
            let v = s.vault()?;
            let env = v.data().connection_environment(env_id)?;
            (plugins_in(v)?, env, s.session)
        };
        let mut results = Vec::new();
        let started = tokio::time::Instant::now();
        for plugin in plugins.iter() {
            if plugin.environment_facts.is_empty() || !plugin.active_in(env_id) {
                continue;
            }
            let run = PluginRun {
                plugin,
                env_id,
                revision: env.revision,
                session,
            };
            for fact in &plugin.environment_facts {
                let key = (env_id.to_owned(), plugin.id.clone(), fact.key.clone());
                let cached = {
                    let cache = self
                        .fact_cache
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    fresh_cached(&cache, &key, Instant::now())
                };
                let is_bridge = matches!(fact.fact, EnvironmentFactKind::Bridge);
                if let Some(entry) = cached
                    && (!refresh || is_bridge)
                {
                    if let Some(value) = entry.value {
                        results.push(value);
                    }
                    continue;
                }
                // Not remembered as failed: it is asked for next time.
                if is_bridge || started.elapsed() >= FACTS_BUDGET {
                    continue;
                }
                // Asked before the call too: a changed or disabled plugin sends nothing more.
                if self.if_current(&run, || ()).await.is_none() {
                    break;
                }
                let computed = self.compute_declarative_fact(&run, &env, fact).await;
                let ttl = match &computed {
                    Ok(_) => effective_ttl(fact),
                    Err(_) => effective_ttl(fact).min(FAILED_FACT_BACKOFF_SECS),
                };
                let result = computed.ok().map(|value| EnvironmentFactValue {
                    plugin_id: plugin.id.clone(),
                    plugin_name: plugin.name.clone(),
                    key: fact.key.clone(),
                    label: fact.label.clone(),
                    value,
                    computed_at: Utc::now(),
                });
                let stored = self
                    .if_current(&run, || self.insert_fact_cache(key, ttl, result.clone()))
                    .await;
                if stored.is_some() {
                    results.extend(result);
                }
            }
        }
        Ok(results)
    }

    /// Record a bridge environment fact reported by an active plugin page (`odx.reportFact`).
    pub async fn report_plugin_fact(
        &self,
        plugin_id: &str,
        environment: &str,
        key: &str,
        value: &str,
    ) -> Result<EnvironmentFactValue> {
        // Held until the value is stored: turning the plugin off meanwhile clears it.
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let (plugin, env_id, fact) = {
            let plugin: Plugin = get(v, PLUGIN, plugin_id)?
                .ok_or_else(|| invalid(format!("plugin {plugin_id} not found")))?;
            if !plugin.enabled {
                return Err(invalid("the plugin is turned off"));
            }
            let wanted = environment.trim();
            let env = v
                .data()
                .environments
                .iter()
                .find(|e| e.id == wanted || e.name.eq_ignore_ascii_case(wanted))
                .ok_or_else(|| invalid("environment not found"))?;
            if !plugin.covers(&env.id) {
                return Err(invalid("environment is outside the plugin's scope"));
            }
            let fact = plugin
                .environment_facts
                .iter()
                .find(|f| f.key == key.trim())
                .cloned()
                .ok_or_else(|| invalid(format!("environment fact {key} not found on plugin")))?;
            if !matches!(fact.fact, EnvironmentFactKind::Bridge) {
                return Err(invalid(
                    "only bridge environment facts can be reported by plugin code",
                ));
            }
            (plugin, env.id.clone(), fact)
        };
        let value = clean_text(value, "fact value", MAX_FACT_VALUE_CHARS, false)?;
        let result = EnvironmentFactValue {
            plugin_id: plugin.id.clone(),
            plugin_name: plugin.name.clone(),
            key: fact.key.clone(),
            label: fact.label.clone(),
            value,
            computed_at: Utc::now(),
        };
        let cache_key = (env_id, plugin.id, fact.key.clone());
        self.insert_fact_cache(cache_key, effective_ttl(&fact), Some(result.clone()));
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_facts_models_domains_fields_and_limits() {
        let perms = vec![PluginPermission::OdooRead];
        let models = vec!["res.company".into(), "res.partner".into()];
        let valid: Vec<PluginEnvironmentFact> = serde_json::from_value(json!([
            {"key": "version", "label": "Odoo version", "kind": "server_version"},
            {
                "key": "has-modules",
                "label": "Has modules",
                "kind": "exists",
                "model": "res.partner",
                "domain": [["name", "!=", ""]]
            },
            {
                "key": "partner-count",
                "label": "Partners",
                "kind": "count",
                "model": "res.partner",
                "domain": [],
                "ttl_secs": 120
            },
            {
                "key": "main-company",
                "label": "Main company",
                "kind": "field",
                "model": "res.company",
                "domain": [["id", "=", 1]],
                "field": "name",
                "order": "id asc"
            },
            {"key": "reported", "label": "Reported", "kind": "bridge"}
        ]))
        .unwrap();
        let cleaned = clean_environment_facts(&valid, &perms, &models).unwrap();
        assert_eq!(cleaned.len(), 5);
        assert_eq!(
            cleaned[3].fact,
            EnvironmentFactKind::Field {
                model: "res.company".into(),
                domain: json!([["id", "=", 1]]),
                field: "name".into(),
                order: Some("id asc".into()),
            }
        );

        // server_version needs no odoo:read or models.
        assert!(clean_environment_facts(&valid[..1], &[], &[]).is_ok());
        // Declarative model reads need odoo:read and a declared model.
        assert!(clean_environment_facts(&[valid[1].clone()], &[], &models).is_err());
        assert!(clean_environment_facts(&[valid[1].clone()], &perms, &[]).is_err());

        // Duplicate and invalid keys.
        let duplicate = vec![valid[0].clone(), valid[0].clone()];
        assert!(clean_environment_facts(&duplicate, &perms, &models).is_err());
        let mut bad_key = valid[0].clone();
        bad_key.key = "bad key".into();
        assert!(clean_environment_facts(&[bad_key], &perms, &models).is_err());

        // TTL range.
        let mut bad_ttl = valid[2].clone();
        bad_ttl.ttl_secs = Some(MIN_FACT_TTL_SECS - 1);
        assert!(clean_environment_facts(&[bad_ttl.clone()], &perms, &models).is_err());
        bad_ttl.ttl_secs = Some(MAX_FACT_TTL_SECS + 1);
        assert!(clean_environment_facts(&[bad_ttl], &perms, &models).is_err());

        // Relational domain and dotted field rejected.
        let relational: PluginEnvironmentFact = serde_json::from_value(json!({
            "key": "rel", "label": "Rel", "kind": "count",
            "model": "res.partner", "domain": [["parent_id.name", "=", "x"]]
        }))
        .unwrap();
        assert!(clean_environment_facts(&[relational], &perms, &models).is_err());
        let dotted: PluginEnvironmentFact = serde_json::from_value(json!({
            "key": "dotted", "label": "Dotted", "kind": "field",
            "model": "res.company", "domain": [], "field": "partner_id.name"
        }))
        .unwrap();
        assert!(clean_environment_facts(&[dotted], &perms, &models).is_err());

        // Over MAX_PLUGIN_FACTS rejected.
        let too_many: Vec<_> = (0..=MAX_PLUGIN_FACTS)
            .map(|i| PluginEnvironmentFact {
                key: format!("fact-{i}"),
                ..valid[0].clone()
            })
            .collect();
        assert!(clean_environment_facts(&too_many, &perms, &models).is_err());
    }

    #[test]
    fn formats_scalar_and_many2one_values_and_bounds_them() {
        assert_eq!(format_fact_value(&json!(true)), "true");
        assert_eq!(format_fact_value(&json!(false)), "false");
        assert_eq!(format_fact_value(&json!(12)), "12");
        assert_eq!(format_fact_value(&json!([7, "Main Co"])), "Main Co");
        assert_eq!(format_fact_value(&json!(null)), "");
        let long = "x".repeat(MAX_FACT_VALUE_CHARS + 50);
        assert_eq!(
            format_fact_value(&json!(long)).chars().count(),
            MAX_FACT_VALUE_CHARS
        );
        assert_eq!(facts_namespaced(&[]).len(), 0);
        let namespaced = facts_namespaced(&[EnvironmentFactValue {
            plugin_id: "p1".into(),
            plugin_name: "Ops Monitor".into(),
            key: "version".into(),
            label: "Version".into(),
            value: "17.0".into(),
            computed_at: Utc::now(),
        }]);
        assert_eq!(namespaced["ops-monitor__p1"]["version"], json!("17.0"));

        // Two plugins with equivalent names/slugs never overwrite or shift each other's key.
        let colliding = facts_namespaced(&[
            EnvironmentFactValue {
                plugin_id: "p1".into(),
                plugin_name: "Ops Info".into(),
                key: "version".into(),
                label: "Version".into(),
                value: "17.0".into(),
                computed_at: Utc::now(),
            },
            EnvironmentFactValue {
                plugin_id: "p2".into(),
                plugin_name: "Ops-Info".into(),
                key: "version".into(),
                label: "Version".into(),
                value: "18.0".into(),
                computed_at: Utc::now(),
            },
            EnvironmentFactValue {
                plugin_id: "p3".into(),
                plugin_name: "Unique Plugin".into(),
                key: "company".into(),
                label: "Company".into(),
                value: "Main".into(),
                computed_at: Utc::now(),
            },
        ]);
        assert!(colliding.get("ops-info").is_none());
        assert_eq!(colliding["ops-info__p1"]["version"], json!("17.0"));
        assert_eq!(colliding["ops-info__p2"]["version"], json!("18.0"));
        assert_eq!(colliding["unique-plugin__p3"]["company"], json!("Main"));
    }

    #[test]
    fn cached_facts_expire_after_their_ttl() {
        let cache: FactCache = FactCache::new(HashMap::new());
        let now = Instant::now();
        let value = EnvironmentFactValue {
            plugin_id: "p1".into(),
            plugin_name: "P".into(),
            key: "k".into(),
            label: "L".into(),
            value: "v".into(),
            computed_at: Utc::now(),
        };
        let key = ("e1".into(), "p1".into(), "k".into());
        cache.lock().unwrap().insert(
            key.clone(),
            CachedFact {
                value: Some(value.clone()),
                recorded_at: now - Duration::from_secs(120),
                expires_at: now - Duration::from_secs(60),
            },
        );
        let expired = cache.lock().unwrap().clone();
        assert!(fresh_cached(&expired, &key, Instant::now()).is_none());
        let mut fresh = expired;
        fresh.insert(
            key.clone(),
            CachedFact {
                value: Some(value),
                recorded_at: now,
                expires_at: now + Duration::from_secs(60),
            },
        );
        assert_eq!(
            fresh_cached(&fresh, &key, Instant::now())
                .and_then(|entry| entry.value)
                .map(|v| v.value),
            Some("v".into())
        );
    }
}
