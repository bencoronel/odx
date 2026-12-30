use crate::{
    config::{Environment, WriteMode},
    error::{OdxError, Result},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Read,
    Write,
    Delete,
}

/// Ok(true) requires human/rule approval; Err denies. Use the vault's nondecreasing expiry clock.
pub fn authorize(env: &Environment, effect: Effect, now: DateTime<Utc>) -> Result<bool> {
    match (effect, env.effective_write_mode(now)) {
        (Effect::Read, _) => Ok(false),
        (Effect::Write | Effect::Delete, WriteMode::ReadOnly) => Err(OdxError::Denied),
        (Effect::Delete, _) | (Effect::Write, WriteMode::Approval) => Ok(true),
        (Effect::Write, WriteMode::Temporary | WriteMode::Permanent) => Ok(false),
    }
}

impl Effect {
    /// The one effect classification from method and positional arguments: Delete for `unlink` or
    /// any relational delete command, Write otherwise. Callers that know the call is a read keep Read.
    pub fn classify(method: &str, args: &Value) -> Effect {
        if method == "unlink" || crate::tools::mutations::has_relational_delete(args) {
            Effect::Delete
        } else {
            Effect::Write
        }
    }
}

/// Every rule that blocks a call, by kind. A caller takes the one its order of checks reaches first.
#[derive(Debug, Clone, Copy)]
pub struct Blocks<'r> {
    /// A block rule matching the call itself.
    pub rule: Option<&'r Rule>,
    /// Field protection on a known read method.
    pub field: Option<&'r Rule>,
    /// Field protection on a method whose effect Odx cannot inspect.
    pub opaque: Option<&'r Rule>,
}

impl<'r> Blocks<'r> {
    /// The rule to trace when any kind blocks: call rule, then field, then opaque.
    pub fn first(&self) -> Option<&'r Rule> {
        self.rule.or(self.field).or(self.opaque)
    }
}

/// What may happen to a call, decided once from rules and the environment's write mode.
#[derive(Debug, Clone, Copy)]
pub enum Decision<'r> {
    Blocked(Blocks<'r>),
    /// The environment does not allow writes.
    ReadOnly,
    /// Sent without approval: reads and free-write modes.
    Free,
    /// An automatic approval rule authorizes it.
    Rule {
        id: &'r str,
        revision: u64,
    },
    /// A human must approve this specific request.
    Individual,
}

/// The single authorization decision: block rules, field protection and opaque methods first,
/// then the environment's write mode, then approval rules. Logging and audit stay with the caller.
pub fn decide<'r>(
    rules: &'r [Rule],
    env: &Environment,
    call: &EffectiveCall,
    effect: &Effect,
    now: DateTime<Utc>,
) -> Decision<'r> {
    decide_with(rules, env, call, effect, now, None)
}

/// `decide`, with the relations a read's domain paths resolved to: the call is then matched on
/// those relations instead of blocking every relational path that could not be resolved.
pub(crate) fn decide_with<'r>(
    rules: &'r [Rule],
    env: &Environment,
    call: &EffectiveCall,
    effect: &Effect,
    now: DateTime<Utc>,
    relations: Option<&ReadRelations>,
) -> Decision<'r> {
    let read_method = crate::tools::registry::is_read_method(call.method);
    let blocks = Blocks {
        rule: match relations {
            Some(relations) => matching_block_with_domain(rules, call, effect, now, true)
                .or_else(|| matching_read_relations(rules, call, relations, now)),
            None => matching_block(rules, call, effect, now),
        }
        .or_else(|| matching_opaque_read(rules, call, now)),
        field: (*effect == Effect::Read || read_method)
            .then(|| first_field_block(rules, call.environment_id, call.model, call.method, now))
            .flatten(),
        opaque: (!read_method && !matches!(call.method, "create" | "write" | "unlink"))
            .then(|| first_any_field_block(rules, call.environment_id, call.model, now))
            .flatten(),
    };
    if blocks.first().is_some() {
        return Decision::Blocked(blocks);
    }
    match authorize(env, effect.clone(), now) {
        Err(_) => Decision::ReadOnly,
        Ok(false) => Decision::Free,
        Ok(true) => matching_rule(rules, call, effect, now).map_or(Decision::Individual, |rule| {
            Decision::Rule {
                id: &rule.id,
                revision: rule.revision,
            }
        }),
    }
}

/// Write authorization source stored in requests and audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum Authorization {
    /// Human decision for this specific request.
    Individual,
    /// Automatic approval rule and the revision used to authorize.
    Rule {
        rule_id: String,
        #[cfg_attr(test, ts(as = "u32"))]
        rule_revision: u64,
    },
    /// Environment's temporary or permanent free-write mode.
    Free,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum RuleKind {
    /// Any method arguments with a known record count.
    Method,
    /// create/write values restricted to these fields.
    Fields,
    /// create/write values matching these exact values.
    Values,
}

/// What a rule does. Missing values in encrypted vaults mean the legacy approval action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum RuleAction {
    #[default]
    Approve,
    Block,
}

/// Rule scope. Environment rules retain the old environment_id field for vault compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum RuleScope {
    #[default]
    Environment,
    Global,
}

const MAX_REGEX_BYTES: usize = 256;
const MAX_REGEX_SIZE: usize = 1 << 16;
static COMPILED_REGEXES: OnceLock<Mutex<HashMap<String, Option<Arc<regex::Regex>>>>> =
    OnceLock::new();

fn compiled_regex(pattern: &str) -> Option<Arc<regex::Regex>> {
    let cache = COMPILED_REGEXES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(regex) = cache.lock().ok()?.get(pattern).cloned() {
        return regex;
    }
    let compiled = regex::RegexBuilder::new(pattern)
        .size_limit(MAX_REGEX_SIZE)
        .dfa_size_limit(MAX_REGEX_SIZE)
        .build()
        .ok()
        .map(Arc::new);
    if let Ok(mut cache) = cache.lock() {
        if cache.len() >= 1024 {
            cache.clear();
        }
        cache.insert(pattern.to_owned(), compiled.clone());
    }
    compiled
}

fn validate_selector(selector: &Selector) -> Result<()> {
    if let Selector::Regex { pattern } = selector
        && (pattern.len() > MAX_REGEX_BYTES || compiled_regex(pattern).is_none())
    {
        return Err(OdxError::validation(
            "validation.rule.regex_invalid",
            "invalid or oversized regular expression",
        ));
    }
    Ok(())
}

fn validate_model_selector(selector: &ModelSelector) -> Result<()> {
    if let ModelSelector::Regex { pattern } = selector {
        validate_selector(&Selector::Regex {
            pattern: pattern.clone(),
        })?;
    }
    Ok(())
}

/// Reject encrypted rules written by an older or externally modified vault when a persisted
/// selector cannot be compiled safely. Silently treating an invalid block regex as a miss would
/// turn a malformed policy into an access grant.
pub(crate) fn validate_persisted_rules(rules: &[Rule]) -> Result<()> {
    if rules.len() > MAX_RULES {
        return Err(OdxError::Persistence);
    }
    for rule in rules {
        validate_model_selector(&rule.model_selector).map_err(|_| OdxError::Persistence)?;
        for selector in &rule.field_selectors {
            validate_selector(selector).map_err(|_| OdxError::Persistence)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum Selector {
    Exact { value: String },
    Regex { pattern: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum ModelSelector {
    #[default]
    All,
    Exact {
        value: String,
    },
    Regex {
        pattern: String,
    },
}

/// Persisted approval or block rule. Approval rules never authorize unlink or relational deletes.
/// Always in the selector form: deserializing converts older shapes (see `StoredRule`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredRule")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct Rule {
    pub id: String,
    pub action: RuleAction,
    pub scope: RuleScope,
    pub name: String,
    pub model_selector: ModelSelector,
    /// read/write/delete. Never empty; approval rules are always `["write"]`.
    pub operations: Vec<String>,
    /// Fields rules: exact field names for approval rules; exact or regex for block rules,
    /// where none means every field.
    pub field_selectors: Vec<Selector>,
    pub environment_id: String,
    /// Kept for vaults read by alpha.8 builds, which require it. Matching uses `model_selector`.
    pub model: String,
    pub method: String,
    pub kind: RuleKind,
    /// Values rules only: exact values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    #[cfg_attr(test, ts(optional))]
    pub values: Option<Map<String, Value>>,
    /// Exact effective context match: global < environment < call.
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    pub context: Map<String, Value>,
    /// Maximum records per call; the count must be known.
    pub max_records: u32,
    /// No deadline means valid until deleted.
    pub expires_at: Option<DateTime<Utc>>,
    /// Increment on edits; requests authorized under older revisions cannot dispatch.
    #[cfg_attr(test, ts(as = "u32"))]
    pub revision: u64,
    pub created_at: DateTime<Utc>,
    /// The plugin pack it comes from; `None` for the user's own rules, the only ones stored.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub origin: Option<RuleOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleOrigin {
    pub plugin_id: String,
    pub plugin_name: String,
    pub pack_id: String,
    pub pack_name: String,
}

/// A rule as alpha.7 and the first selector-less builds stored it. Loading normalizes it once to
/// `Rule`: `id` and `revision` are kept, so stored `Authorization::Rule` entries stay valid.
///   - no `model_selector`: `Exact(model)`;
///   - no `operations`: every operation for a block rule, `["write"]` for an approval rule;
///   - `fields` (fields rules): approval rules take exactly these as their `field_selectors`
///     (matching never read the selectors); block rules add them to the selectors (matching
///     was the union of both). Absent `fields` keeps the selectors, so the conversion is idempotent.
#[derive(Deserialize)]
struct StoredRule {
    id: String,
    #[serde(default)]
    action: RuleAction,
    #[serde(default)]
    scope: RuleScope,
    #[serde(default)]
    name: String,
    #[serde(default)]
    model_selector: Option<ModelSelector>,
    #[serde(default)]
    operations: Vec<String>,
    #[serde(default)]
    field_selectors: Vec<Selector>,
    environment_id: String,
    model: String,
    method: String,
    kind: RuleKind,
    #[serde(default)]
    fields: Option<Vec<String>>,
    #[serde(default)]
    values: Option<Map<String, Value>>,
    context: Map<String, Value>,
    max_records: u32,
    expires_at: Option<DateTime<Utc>>,
    revision: u64,
    created_at: DateTime<Utc>,
}

fn canonical_operations(action: RuleAction, operations: Vec<String>) -> Vec<String> {
    match (operations.is_empty(), action) {
        (false, _) => operations,
        (true, RuleAction::Block) => ["read", "write", "delete"].map(String::from).to_vec(),
        (true, RuleAction::Approve) => vec!["write".into()],
    }
}

/// Add the exact `fields` list to the selectors of a fields rule.
fn merge_exact_fields(mut selectors: Vec<Selector>, fields: Vec<String>) -> Vec<Selector> {
    for value in fields {
        let selector = Selector::Exact { value };
        if !selectors.contains(&selector) {
            selectors.push(selector);
        }
    }
    selectors
}

impl From<StoredRule> for Rule {
    fn from(stored: StoredRule) -> Self {
        let field_selectors = match stored.fields {
            Some(fields) if stored.kind == RuleKind::Fields => {
                let mut selectors = stored.field_selectors;
                if stored.action == RuleAction::Approve {
                    selectors.clear();
                }
                merge_exact_fields(selectors, fields)
            }
            _ => stored.field_selectors,
        };
        Self {
            model_selector: stored.model_selector.unwrap_or(ModelSelector::Exact {
                value: stored.model.clone(),
            }),
            operations: canonical_operations(stored.action, stored.operations),
            field_selectors,
            id: stored.id,
            action: stored.action,
            scope: stored.scope,
            name: stored.name,
            environment_id: stored.environment_id,
            model: stored.model,
            method: stored.method,
            kind: stored.kind,
            values: stored.values,
            context: stored.context,
            max_records: stored.max_records,
            expires_at: stored.expires_at,
            revision: stored.revision,
            created_at: stored.created_at,
            origin: None,
        }
    }
}

/// Admin rule creation (no id) or update.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct RuleDraft {
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub id: Option<String>,
    #[serde(default)]
    pub action: RuleAction,
    #[serde(default)]
    pub scope: RuleScope,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub model_selector: Option<ModelSelector>,
    #[serde(default)]
    pub operations: Vec<String>,
    #[serde(default)]
    pub field_selectors: Vec<Selector>,
    pub environment_id: String,
    pub model: String,
    pub method: String,
    pub kind: RuleKind,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub fields: Option<Vec<String>>,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "unknown"))]
    #[cfg_attr(test, ts(optional = nullable))]
    pub values: Option<Value>,
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    pub context: Value,
    #[cfg_attr(test, ts(as = "u32"))]
    pub max_records: u64,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub expires_at: Option<DateTime<Utc>>,
}

/// Admin rule view with validity based on the vault clock.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct RuleView {
    #[serde(flatten)]
    pub rule: Rule,
    pub expired: bool,
    /// Origin plugin id when this rule comes from an active plugin rule pack (read-only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub plugin_id: Option<String>,
    /// Origin plugin display name when this rule comes from an active plugin rule pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub plugin_name: Option<String>,
    /// Origin rule pack id when this rule comes from an active plugin rule pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub pack_id: Option<String>,
    /// Origin rule pack name when this rule comes from an active plugin rule pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub pack_name: Option<String>,
}

impl RuleView {
    pub(crate) fn new(rule: Rule, now: DateTime<Utc>) -> Self {
        let origin = rule.origin.as_ref();
        Self {
            expired: rule.is_expired(now),
            plugin_id: origin.map(|o| o.plugin_id.clone()),
            plugin_name: origin.map(|o| o.plugin_name.clone()),
            pack_id: origin.map(|o| o.pack_id.clone()),
            pack_name: origin.map(|o| o.pack_name.clone()),
            rule,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct RuleTrace {
    pub rule_id: String,
    #[cfg_attr(test, ts(as = "u32"))]
    pub rule_revision: u64,
    /// The rule's name when it applied, or what it covers when it has none. Absent in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub pack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub plugin: Option<String>,
}

impl RuleTrace {
    /// Name, pack and plugin in one language-neutral line.
    pub fn label(&self) -> String {
        [
            Some(self.name.as_ref().unwrap_or(&self.rule_id)),
            self.pack.as_ref(),
            self.plugin.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" · ")
    }
    /// The same for an agent: `rule "x" (pack "y" of plugin "z")`.
    pub fn describe(&self) -> String {
        let rule = format!("rule {:?}", self.name.as_ref().unwrap_or(&self.rule_id));
        match (&self.pack, &self.plugin) {
            (Some(pack), Some(plugin)) => format!("{rule} (pack {pack:?} of plugin {plugin:?})"),
            _ => rule,
        }
    }
}

/// Rule record limit matches the per-call ID limit.
pub const MAX_RULE_RECORDS: u64 = 1000;

impl RuleDraft {
    /// Validate without broadening rules: reject unrepresentable conditions rather than ignoring fields.
    pub fn into_rule(self, now: DateTime<Utc>) -> Result<Rule> {
        let model_selector = self.model_selector.unwrap_or_else(|| ModelSelector::Exact {
            value: self.model.clone(),
        });
        validate_model_selector(&model_selector)?;
        if let ModelSelector::Exact { value } = &model_selector
            && !crate::tools::args::valid_model(value)
        {
            return Err(OdxError::validation(
                "validation.rule.model_invalid",
                "invalid model selector",
            ));
        }
        for selector in &self.field_selectors {
            validate_selector(selector)?;
            if self.action == RuleAction::Approve && matches!(selector, Selector::Regex { .. }) {
                return Err(OdxError::validation(
                    "validation.rule.regex_invalid",
                    "approval rules do not support regular expression selectors",
                ));
            }
        }
        if self.name.len() > 120 {
            return Err(OdxError::validation(
                "validation.rule.name_invalid",
                "rule name is too long",
            ));
        }
        if self.action == RuleAction::Block
            && (self.operations.is_empty()
                || self.operations.len() > 3
                || self
                    .operations
                    .iter()
                    .any(|op| !["read", "write", "delete"].contains(&op.as_str()))
                || self
                    .operations
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != self.operations.len())
        {
            return Err(OdxError::validation(
                "validation.rule.operations_invalid",
                "block rules require valid read/write/delete operations",
            ));
        }
        if self.field_selectors.len() > 1000 {
            return Err(OdxError::validation(
                "validation.rule.selectors_count",
                "at most 1000 field selectors are allowed",
            ));
        }
        if self.action == RuleAction::Block
            && self.kind == RuleKind::Fields
            && self.field_selectors.is_empty()
            && self.fields.as_deref().is_none_or(<[String]>::is_empty)
        {
            return Err(OdxError::validation(
                "validation.rule.selectors_required",
                "field block rules require at least one field selector",
            ));
        }
        for selector in &self.field_selectors {
            if let Selector::Exact { value } = selector
                && !crate::tools::args::is_identifier(value, false)
            {
                return Err(OdxError::validation(
                    "validation.rule.field_invalid",
                    "invalid exact field selector",
                ));
            }
        }
        if !crate::tools::args::valid_method(&self.method) && self.method != "all" {
            return Err(OdxError::validation(
                "validation.rule.method_invalid",
                "invalid method",
            ));
        }
        if self.action == RuleAction::Block && self.kind == RuleKind::Values {
            return Err(OdxError::validation(
                "validation.rule.block_values_unsupported",
                "block rules do not support value matching; use model or field selectors",
            ));
        }
        if self.action == RuleAction::Approve && self.method == "unlink" {
            return Err(OdxError::validation(
                "validation.rule.unlink_not_allowed",
                "unlink always requires individual approval; rules cannot authorize it",
            ));
        }
        if self.action == RuleAction::Approve && is_credential_call(&self.model, &self.method) {
            return Err(OdxError::validation(
                "validation.rule.credential_method_not_allowed",
                "methods generating or exposing API keys are always denied",
            ));
        }
        if self.action == RuleAction::Approve
            && crate::tools::registry::is_read_method(&self.method)
        {
            return Err(OdxError::validation(
                "validation.rule.read_method_not_needed",
                "reads do not need approval rules",
            ));
        }
        let payload_method = matches!(self.method.as_str(), "create" | "write");
        let (fields, values) = match (self.kind, self.fields, self.values) {
            (RuleKind::Fields, None, None) if self.action == RuleAction::Block => {
                (Vec::new(), None)
            }
            (RuleKind::Fields, None, None)
                if payload_method && !self.field_selectors.is_empty() =>
            {
                (Vec::new(), None)
            }
            (RuleKind::Method, None, None) => (Vec::new(), None),
            (RuleKind::Fields, Some(fields), None)
                if payload_method || self.action == RuleAction::Block =>
            {
                if fields.is_empty() || fields.len() > 1000 {
                    return Err(OdxError::validation(
                        "validation.rule.fields_count",
                        "field rules require 1–1000 fields",
                    ));
                }
                if fields
                    .iter()
                    .any(|f| !crate::tools::args::is_identifier(f, false))
                {
                    return Err(OdxError::validation(
                        "validation.rule.field_invalid",
                        "invalid field name",
                    ));
                }
                let mut sorted = fields.clone();
                sorted.sort();
                sorted.dedup();
                if sorted.len() != fields.len() {
                    return Err(OdxError::validation(
                        "validation.rule.duplicate_fields",
                        "duplicate fields",
                    ));
                }
                (sorted, None)
            }
            (RuleKind::Values, None, Some(Value::Object(values))) if payload_method => {
                if values.is_empty() {
                    return Err(OdxError::validation(
                        "validation.rule.values_required",
                        "value rules require at least one value",
                    ));
                }
                if crate::tools::mutations::has_relational_delete(&Value::Object(values.clone())) {
                    return Err(OdxError::validation(
                        "validation.rule.relational_delete_not_allowed",
                        "relational deletes require individual approval",
                    ));
                }
                (Vec::new(), Some(values))
            }
            (RuleKind::Fields | RuleKind::Values, _, _) if !payload_method => {
                return Err(OdxError::validation(
                    "validation.rule.kind_requires_write_method",
                    "field/value rules support only create and write",
                ));
            }
            _ => {
                return Err(OdxError::validation(
                    "validation.rule.shape_invalid",
                    "method rules have no fields/values; fields rules need a field list; values rules need an object",
                ));
            }
        };
        let Value::Object(context) = self.context else {
            return Err(OdxError::validation(
                "validation.rule.context_object_required",
                "context must contain the complete effective context object",
            ));
        };
        if self.action == RuleAction::Approve
            && (self.max_records == 0 || self.max_records > MAX_RULE_RECORDS)
        {
            return Err(OdxError::validation(
                "validation.rule.max_records",
                "max_records must be between 1 and 1000",
            ));
        }
        if self.expires_at.is_some_and(|at| at <= now) {
            return Err(OdxError::validation(
                "validation.rule.expiry_future",
                "expiry must be in the future",
            ));
        }
        // An approval rule matches exactly its field list, whatever selectors come with it.
        let mut selectors = self.field_selectors;
        if self.action == RuleAction::Approve && !fields.is_empty() {
            selectors.clear();
        }
        let field_selectors = merge_exact_fields(selectors, fields);
        if field_selectors.len() > 1000 {
            return Err(OdxError::validation(
                "validation.rule.selectors_count",
                "at most 1000 field selectors are allowed",
            ));
        }
        let environment_id = if self.scope == RuleScope::Global {
            String::new()
        } else {
            self.environment_id
        };
        Ok(Rule {
            id: self.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            action: self.action,
            scope: self.scope,
            name: self.name,
            model_selector,
            operations: canonical_operations(self.action, self.operations),
            field_selectors,
            environment_id,
            model: self.model,
            method: self.method,
            kind: self.kind,
            values,
            context,
            max_records: self.max_records as u32,
            expires_at: self.expires_at,
            revision: 1,
            created_at: now,
            origin: None,
        })
    }
}

/// Validated effective call; kwargs.context contains the merged context.
pub struct EffectiveCall<'a> {
    pub environment_id: &'a str,
    pub model: &'a str,
    pub method: &'a str,
    pub args: &'a [Value],
    pub kwargs: &'a Map<String, Value>,
}

impl Rule {
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|at| at <= now)
    }
    /// Authorize only when record count, values and context are known; otherwise require individual approval.
    pub fn matches(&self, call: &EffectiveCall, effect: &Effect, now: DateTime<Utc>) -> bool {
        self.matches_context(call) && self.matches_but_context(call, effect, now)
    }
    fn matches_context(&self, call: &EffectiveCall) -> bool {
        match call.kwargs.get("context") {
            Some(Value::Object(context)) => *context == self.context,
            None => self.context.is_empty(),
            Some(_) => false,
        }
    }
    fn matches_but_context(
        &self,
        call: &EffectiveCall,
        effect: &Effect,
        now: DateTime<Utc>,
    ) -> bool {
        if *effect != Effect::Write
            || self.action != RuleAction::Approve
            || call.method == "unlink"
            || (self.scope != RuleScope::Global && self.environment_id != call.environment_id)
            || !model_matches(self, call.model, false)
            || (self.method != "all" && self.method != call.method)
            || self.is_expired(now)
        {
            return false;
        }
        if !record_count(call).is_some_and(|n| n > 0 && n <= self.max_records as usize) {
            return false;
        }
        match self.kind {
            RuleKind::Method => true,
            RuleKind::Fields => {
                let allowed = |key: &str| {
                    self.field_selectors
                        .iter()
                        .any(|s| matches!(s, Selector::Exact { value } if value == key))
                };
                // No exact field listed authorizes nothing. Command lists write comodel records
                // outside the field list and max_records.
                !self.field_selectors.is_empty()
                    && payloads(call).is_some_and(|list| {
                        list.iter().all(|p| {
                            p.iter().all(|(k, v)| {
                                allowed(k) && !crate::tools::mutations::is_command_list(v)
                            })
                        })
                    })
            }
            RuleKind::Values => {
                let Some(values) = &self.values else {
                    return false;
                };
                payloads(call).is_some_and(|list| list.iter().all(|p| *p == values))
            }
        }
    }
}

/// The approval rule that would authorize `call` if its context were the rule's.
pub(crate) fn rule_missing_context<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall,
    effect: &Effect,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    rules
        .iter()
        .find(|rule| !rule.matches_context(call) && rule.matches_but_context(call, effect, now))
}

fn block_selector_matches(selector: &Selector, value: &str) -> bool {
    match selector {
        Selector::Exact { value: expected } => expected == value,
        Selector::Regex { pattern } if pattern.len() > MAX_REGEX_BYTES => true,
        Selector::Regex { pattern } => {
            compiled_regex(pattern).is_none_or(|regex| regex.is_match(value))
        }
    }
}

fn field_selector_matches(selector: &Selector, path: &str) -> bool {
    block_selector_matches(selector, path)
        || path
            .split('.')
            .any(|part| block_selector_matches(selector, part))
}

/// `fail_closed` (block rules): a regex that cannot be used matches every model, so a malformed
/// policy never turns into access. Approval rules never match on one.
fn model_matches(rule: &Rule, model: &str, fail_closed: bool) -> bool {
    match &rule.model_selector {
        ModelSelector::All => true,
        ModelSelector::Exact { value } => value == model,
        ModelSelector::Regex { pattern } if fail_closed => block_selector_matches(
            &Selector::Regex {
                pattern: pattern.clone(),
            },
            model,
        ),
        ModelSelector::Regex { pattern } => {
            compiled_regex(pattern).is_some_and(|regex| regex.is_match(model))
        }
    }
}

fn operation_matches(rule: &Rule, effect: &Effect) -> bool {
    let operation = match effect {
        Effect::Read => "read",
        Effect::Write => "write",
        Effect::Delete => "delete",
    };
    // An unknown operation in a block rule blocks everything.
    if rule.action == RuleAction::Block
        && rule
            .operations
            .iter()
            .any(|op| !["read", "write", "delete"].contains(&op.as_str()))
    {
        return true;
    }
    rule.operations.iter().any(|op| op == operation)
}

fn selected_field(field: &str, selectors: &[Selector]) -> bool {
    selectors.iter().any(|s| field_selector_matches(s, field))
}

fn contains_write_field(value: &Value, selectors: &[Selector]) -> bool {
    match value {
        Value::Array(values) => values.iter().any(|v| contains_write_field(v, selectors)),
        Value::Object(values) => values.iter().any(|(key, value)| {
            selected_field(key, selectors) || contains_write_field(value, selectors)
        }),
        _ => false,
    }
}

/// Odoo writes `default_<field>` context values to the records a call creates.
fn context_defaults_field(call: &EffectiveCall, selectors: &[Selector]) -> bool {
    call.kwargs
        .get("context")
        .and_then(Value::as_object)
        .is_some_and(|context| {
            context.keys().any(|key| {
                key.strip_prefix("default_")
                    .is_some_and(|field| selected_field(field, selectors))
            })
        })
}

fn query_field_matches(value: &str, selectors: &[Selector]) -> bool {
    let trimmed = value.trim();
    let head = trimmed.split([':', ' ', '\t']).next().unwrap_or("");
    if selected_field(head, selectors) {
        return true;
    }
    if let Some((_, rest)) = trimmed.split_once('(')
        && let Some(inner) = rest.split(')').next()
    {
        let inner = inner.trim();
        if !inner.is_empty() && selected_field(inner, selectors) {
            return true;
        }
    }
    false
}

fn domain_contains_field(value: &Value, selectors: &[Selector]) -> bool {
    match value {
        Value::Array(values) => {
            if values.len() >= 3
                && values[0]
                    .as_str()
                    .is_some_and(|field| query_field_matches(field, selectors))
            {
                return true;
            }
            values.iter().any(|v| domain_contains_field(v, selectors))
        }
        _ => false,
    }
}

// Until a relation can be resolved against authoritative metadata, fail closed. A rule on
// another model may apply to any segment or nested command; matching only the root model
// would silently bypass it.
fn contains_relational_path(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(contains_relational_path),
        Value::String(s) => s.split([',', ' ', '\t']).any(|part| part.contains('.')),
        _ => false,
    }
}

fn contains_relational_command(value: &Value) -> bool {
    match value {
        Value::Object(values) => values.values().any(contains_relational_command),
        Value::Array(values) => {
            crate::tools::mutations::is_command_list(value)
                || values.iter().any(contains_relational_command)
        }
        _ => false,
    }
}

fn uncertain_relation(call: &EffectiveCall<'_>, effect: &Effect) -> bool {
    if matches!(effect, Effect::Read) {
        !domain_paths(call).is_empty() || uncertain_non_domain_read(call)
    } else {
        let payload = match call.method {
            "create" => parameter(call, 0, "vals_list"),
            "write" | "web_save" => parameter(call, 1, "vals"),
            _ => None,
        };
        payload.is_some_and(contains_relational_command)
    }
}

/// Fields reached by a domain path, including each intermediate relation.
pub(crate) type ReadRelations = Vec<(String, String)>;

pub(crate) fn has_any_read_block(rules: &[Rule], environment_id: &str, now: DateTime<Utc>) -> bool {
    rules.iter().any(|rule| {
        rule.action == RuleAction::Block
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == environment_id)
            && operation_matches(rule, &Effect::Read)
    })
}

/// The domain of a read, by position or name; name_search called it `args` up to Odoo 18.
fn read_domain<'a>(call: &EffectiveCall<'a>) -> Option<&'a Value> {
    match call.method {
        "search_read" | "search" | "search_count" | "read_group" => parameter(call, 0, "domain"),
        "name_search" => parameter(call, 1, "domain").or_else(|| call.kwargs.get("args")),
        _ => None,
    }
}

/// `any` and `not any` (also `any!`, in any case, as Odoo accepts them) test a nested domain on the related model.
pub(crate) fn is_any_operator(op: &str) -> bool {
    op.to_ascii_lowercase().contains("any")
}

/// Relational paths a read's domain filters on, nested `any` domains included
/// (`["partner_id", "any", [["vat", ...]]]` is `partner_id.vat`). Values are never paths.
pub(crate) fn domain_paths(call: &EffectiveCall<'_>) -> Vec<String> {
    fn collect(domain: &[Value], prefix: &str, paths: &mut Vec<String>) {
        for item in domain {
            match item {
                Value::Array(leaf) => {
                    let (Some(field), Some(op), Some(value)) = (
                        leaf.first()
                            .and_then(Value::as_str)
                            .filter(|field| !matches!(*field, "&" | "|" | "!")),
                        leaf.get(1).and_then(Value::as_str),
                        leaf.get(2),
                    ) else {
                        collect(leaf, prefix, paths);
                        continue;
                    };
                    let path = format!("{prefix}{field}");
                    if is_any_operator(op) {
                        let nested = format!("{path}.");
                        match value {
                            Value::Array(domain) => collect(domain, &nested, paths),
                            // Not a domain Odx can read: an incomplete path never resolves.
                            _ => paths.push(nested),
                        }
                    }
                    if path.contains('.') {
                        paths.push(path);
                    }
                }
                // Not a valid domain item; keep a stray path so the call stays uncertain.
                Value::String(text) if text.contains('.') => paths.push(format!("{prefix}{text}")),
                _ => {}
            }
        }
    }
    let mut paths = Vec::new();
    match read_domain(call) {
        Some(Value::Array(domain)) => collect(domain, "", &mut paths),
        Some(Value::String(text)) if text.contains('.') => paths.push(text.clone()),
        _ => {}
    }
    paths
}

pub(crate) fn matching_read_relations<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall<'_>,
    relations: &ReadRelations,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    relations.iter().find_map(|(model, field)| {
        rules.iter().find(|rule| {
            rule.action == RuleAction::Block
                && !rule.is_expired(now)
                && (rule.scope == RuleScope::Global || rule.environment_id == call.environment_id)
                && model_matches(rule, model, true)
                && (rule.method == "all" || rule.method == call.method)
                && operation_matches(rule, &Effect::Read)
                && (rule.kind != RuleKind::Fields
                    || rule.field_selectors.is_empty()
                    || selected_field(field, &rule.field_selectors))
        })
    })
}

fn uncertain_non_domain_read(call: &EffectiveCall<'_>) -> bool {
    let positions: &[(&str, usize)] = match call.method {
        "search_read" => &[("fields", 1), ("order", 4)],
        "search" => &[("order", 3)],
        "read_group" => &[("fields", 1), ("groupby", 2), ("orderby", 5)],
        "read" => &[("fields", 1)],
        _ => &[],
    };
    positions
        .iter()
        .any(|(name, index)| parameter(call, *index, name).is_some_and(contains_relational_path))
}

fn named_or_positional<'a>(
    call: &'a EffectiveCall<'_>,
    index: usize,
    name: &str,
) -> Option<&'a Value> {
    parameter(call, index, name)
}

fn values_have_fields(value: Option<&Value>, selectors: &[Selector]) -> bool {
    match value {
        Some(Value::String(text)) => text.split(',').any(|part| {
            let field = part.split_whitespace().next().unwrap_or("");
            query_field_matches(field, selectors)
        }),
        Some(Value::Array(values)) => values.iter().any(|value| {
            value
                .as_str()
                .is_some_and(|field| query_field_matches(field, selectors))
        }),
        _ => false,
    }
}

fn read_inference_matches(
    call: &EffectiveCall<'_>,
    selectors: &[Selector],
    check_selection: bool,
) -> bool {
    if call.method == "fields_get" {
        return false;
    }
    if read_domain(call).is_some_and(|value| domain_contains_field(value, selectors)) {
        return true;
    }
    match call.method {
        "read" => {
            check_selection && values_have_fields(named_or_positional(call, 1, "fields"), selectors)
        }
        "search_read" => {
            (check_selection
                && values_have_fields(named_or_positional(call, 1, "fields"), selectors))
                || values_have_fields(named_or_positional(call, 4, "order"), selectors)
        }
        "search" => values_have_fields(named_or_positional(call, 3, "order"), selectors),
        "read_group" => {
            values_have_fields(named_or_positional(call, 1, "fields"), selectors)
                || values_have_fields(named_or_positional(call, 2, "groupby"), selectors)
                || values_have_fields(named_or_positional(call, 5, "orderby"), selectors)
        }
        _ => false,
    }
}

/// Return any active deny rule. Blocks intentionally ignore approval context and record limits.
pub fn matching_uncertain_relation<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall,
    effect: &Effect,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    if uncertain_relation(call, effect) {
        return rules.iter().find(|rule| {
            rule.action == RuleAction::Block
                && !rule.is_expired(now)
                && (rule.scope == RuleScope::Global || rule.environment_id == call.environment_id)
                && if matches!(effect, Effect::Read) {
                    operation_matches(rule, &Effect::Read)
                } else {
                    operation_matches(rule, &Effect::Write)
                        || operation_matches(rule, &Effect::Delete)
                }
        });
    }
    None
}

pub fn matching_block<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall,
    effect: &Effect,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    matching_block_with_domain(rules, call, effect, now, false)
}

pub(crate) fn matching_block_with_domain<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall,
    effect: &Effect,
    now: DateTime<Utc>,
    resolved: bool,
) -> Option<&'r Rule> {
    if (!resolved || !matches!(effect, Effect::Read) || uncertain_non_domain_read(call))
        && let Some(rule) = matching_uncertain_relation(rules, call, effect, now)
    {
        return Some(rule);
    }
    rules.iter().find(|rule| {
        rule.action == RuleAction::Block
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == call.environment_id)
            && model_matches(rule, call.model, true)
            && (rule.method == "all" || rule.method == call.method)
            && (operation_matches(rule, effect)
                || (matches!(effect, Effect::Delete)
                    && matches!(call.method, "write" | "create" | "web_save")
                    && operation_matches(rule, &Effect::Write))
                || (matches!(effect, Effect::Write)
                    && (crate::tools::mutations::has_relational_delete(&Value::Array(
                        call.args.to_vec(),
                    )) || crate::tools::mutations::has_relational_delete(&Value::Object(
                        call.kwargs.clone(),
                    )))
                    && operation_matches(rule, &Effect::Delete)))
            && (rule.kind != RuleKind::Fields || {
                if call.method == "fields_get" {
                    false
                } else {
                    let selectors = &rule.field_selectors;
                    if selectors.is_empty() {
                        true
                    } else if matches!(effect, Effect::Read) {
                        read_inference_matches(call, selectors, true)
                    } else {
                        let payload = match call.method {
                            "create" => parameter(call, 0, "vals_list"),
                            "write" | "web_save" => parameter(call, 1, "vals"),
                            _ => None,
                        };
                        payload.is_some_and(|value| contains_write_field(value, selectors))
                            || context_defaults_field(call, selectors)
                    }
                }
            })
    })
}

pub fn first_field_block<'r>(
    rules: &'r [Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    rules.iter().find(|rule| {
        rule.action == RuleAction::Block
            && rule.kind == RuleKind::Fields
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == environment_id)
            && model_matches(rule, model, true)
            && (rule.method == "all" || rule.method == method)
            && operation_matches(rule, &Effect::Read)
    })
}

/// Odoo methods outside the read catalog that return fields of related models.
const RELATIONAL_READERS: [&str; 10] = [
    "export_data",
    "formatted_read_group",
    "formatted_read_grouping_sets",
    "read_progress_bar",
    "search_fetch",
    "search_panel_select_multi_range",
    "search_panel_select_range",
    "web_read",
    "web_read_group",
    "web_search_read",
];

/// A read block on a method outside the catalog, which counts as a write but may return the model's data.
/// Known relational readers may return any model's, so any read block in the environment stops them.
fn matching_opaque_read<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    if matches!(call.method, "create" | "write" | "unlink")
        || crate::tools::registry::is_read_method(call.method)
    {
        return None;
    }
    // web_save answers with web_read: nested specifications read related models.
    let relational = RELATIONAL_READERS.contains(&call.method)
        || (call.method == "web_save"
            && parameter(call, 2, "specification")
                .and_then(Value::as_object)
                .is_some_and(|spec| {
                    spec.values()
                        .any(|field| field.as_object().is_some_and(|field| !field.is_empty()))
                }));
    rules.iter().find(|rule| {
        rule.action == RuleAction::Block
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == call.environment_id)
            && operation_matches(rule, &Effect::Read)
            && (relational
                || (model_matches(rule, call.model, true)
                    && (rule.method == "all" || rule.method == call.method)))
    })
}

pub fn first_any_field_block<'r>(
    rules: &'r [Rule],
    environment_id: &str,
    model: &str,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    rules.iter().find(|rule| {
        rule.action == RuleAction::Block
            && rule.kind == RuleKind::Fields
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == environment_id)
            && model_matches(rule, model, true)
    })
}

pub fn trace_rule(rule: &Rule) -> RuleTrace {
    let name = if rule.name.trim().is_empty() {
        let model = match &rule.model_selector {
            ModelSelector::All => "*",
            ModelSelector::Exact { value } => value,
            ModelSelector::Regex { pattern } => pattern,
        };
        format!("{} {model}", rule.operations.join("/"))
    } else {
        rule.name.clone()
    };
    RuleTrace {
        rule_id: rule.id.clone(),
        rule_revision: rule.revision,
        name: Some(name),
        pack: rule.origin.as_ref().map(|o| o.pack_name.clone()),
        plugin: rule.origin.as_ref().map(|o| o.plugin_name.clone()),
    }
}

pub fn matching_read_model_block(
    rules: &[Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    now: DateTime<Utc>,
) -> bool {
    first_read_model_block(rules, environment_id, model, method, now).is_some()
}

pub fn first_read_model_block<'r>(
    rules: &'r [Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    rules.iter().find(|rule| {
        rule.action == RuleAction::Block
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == environment_id)
            && model_matches(rule, model, true)
            && (rule.method == "all" || rule.method == method)
            && operation_matches(rule, &Effect::Read)
            && (rule.kind != RuleKind::Fields
                || (method != "fields_get" && rule.field_selectors.is_empty()))
    })
}

pub fn read_inference_blocked(rules: &[Rule], call: &EffectiveCall, now: DateTime<Utc>) -> bool {
    matching_read_inference_block(rules, call, now).is_some()
}

pub fn matching_read_inference_block<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    // `fields_get` returns definitions keyed by field name. Its output is filtered below, so
    // selecting a name there does not disclose the field's value or infer it through records.
    if call.method == "fields_get" {
        return None;
    }
    rules.iter().find(|rule| {
        if rule.action != RuleAction::Block
            || rule.kind != RuleKind::Fields
            || rule.is_expired(now)
            || (rule.scope != RuleScope::Global && rule.environment_id != call.environment_id)
            || !model_matches(rule, call.model, true)
            || (rule.method != "all" && rule.method != call.method)
            || !operation_matches(rule, &Effect::Read)
        {
            return false;
        }
        read_inference_matches(call, &rule.field_selectors, false)
    })
}

pub fn field_is_blocked(
    rules: &[Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    field: &str,
    now: DateTime<Utc>,
) -> bool {
    rules.iter().any(|rule| {
        rule.action == RuleAction::Block
            && rule.kind == RuleKind::Fields
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == environment_id)
            && model_matches(rule, model, true)
            && (rule.method == "all" || rule.method == method)
            && operation_matches(rule, &Effect::Read)
            && (rule.field_selectors.is_empty()
                || rule
                    .field_selectors
                    .iter()
                    .any(|s| field_selector_matches(s, field)))
    })
}

pub fn has_field_block(
    rules: &[Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    now: DateTime<Utc>,
) -> bool {
    first_field_block(rules, environment_id, model, method, now).is_some()
}

pub fn has_any_field_block(
    rules: &[Rule],
    environment_id: &str,
    model: &str,
    now: DateTime<Utc>,
) -> bool {
    first_any_field_block(rules, environment_id, model, now).is_some()
}

/// Read methods whose responses contain only IDs, counts, booleans or XML IDs, never model field values.
pub(crate) fn is_value_free_read(method: &str) -> bool {
    matches!(
        method,
        "search" | "search_count" | "check_access_rights" | "get_external_id"
    )
}

pub fn has_explicit_read_fields(args: &[Value], kwargs: &Map<String, Value>, method: &str) -> bool {
    if is_value_free_read(method) {
        return true;
    }
    let fields = match method {
        // Metadata results are sanitized by key before audit and return.
        "fields_get" => return true,
        "read" if kwargs.contains_key("fields") => {
            if args.len() > 1 {
                return false;
            }
            kwargs.get("fields").and_then(Value::as_array)
        }
        "read" => {
            if args.len() > 2 {
                return false;
            }
            args.get(1).and_then(Value::as_array)
        }
        "search_read" => {
            if kwargs.contains_key("fields") {
                if args.len() > 1 {
                    return false;
                }
                kwargs.get("fields").and_then(Value::as_array)
            } else {
                if args.len() > 5 {
                    return false;
                }
                args.get(1).and_then(Value::as_array)
            }
        }
        _ => return false,
    };
    fields.is_some_and(|fields| !fields.is_empty() && fields.iter().all(Value::is_string))
}

/// Field names the applicable rules name outright (a list or exact selectors) that they block. Regex
/// selectors cannot be listed: such fields are simply absent from the metadata and never requested.
pub(crate) fn declared_field_blocks(
    rules: &[Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    now: DateTime<Utc>,
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for rule in rules.iter().filter(|rule| {
        rule.action == RuleAction::Block
            && rule.kind == RuleKind::Fields
            && !rule.is_expired(now)
            && (rule.scope == RuleScope::Global || rule.environment_id == environment_id)
            && model_matches(rule, model, true)
            && (rule.method == "all" || rule.method == method)
    }) {
        let exact = rule.field_selectors.iter().filter_map(|s| match s {
            Selector::Exact { value } => Some(value.clone()),
            Selector::Regex { .. } => None,
        });
        for name in exact {
            if !names.contains(&name)
                && field_is_blocked(rules, environment_id, model, method, &name, now)
            {
                names.push(name);
            }
        }
    }
    names
}

pub fn trace_field_rules(
    rules: &[Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    fields: &[String],
    now: DateTime<Utc>,
) -> Vec<RuleTrace> {
    let mut seen = std::collections::HashSet::new();
    rules
        .iter()
        .filter(|rule| {
            rule.action == RuleAction::Block
                && !rule.is_expired(now)
                && (rule.scope == RuleScope::Global || rule.environment_id == environment_id)
                && model_matches(rule, model, true)
                && (rule.method == "all" || rule.method == method)
                && operation_matches(rule, &Effect::Read)
                && fields.iter().any(|field| {
                    field_is_blocked(
                        std::slice::from_ref(*rule),
                        environment_id,
                        model,
                        method,
                        field,
                        now,
                    )
                })
        })
        .filter(|rule| seen.insert((rule.id.clone(), rule.revision)))
        .map(trace_rule)
        .collect()
}

/// Recheck and sanitize row shaped read results before audit and return. It deliberately does
/// not recurse into arbitrary metadata or scalar/custom method results.
pub fn redact_read_rows(
    rules: &[Rule],
    environment_id: &str,
    model: &str,
    method: &str,
    value: &mut Value,
    now: DateTime<Utc>,
) -> Option<Vec<String>> {
    if !has_field_block(rules, environment_id, model, method, now) || is_value_free_read(method) {
        return Some(Vec::new());
    }
    if method == "fields_get" {
        let definitions = value.as_object_mut()?;
        let blocked: Vec<String> = definitions
            .keys()
            .filter(|field| field_is_blocked(rules, environment_id, model, method, field, now))
            .cloned()
            .collect();
        for field in &blocked {
            definitions.remove(field);
        }
        return Some(blocked);
    }
    if !matches!(method, "read" | "search_read") {
        return None;
    }
    let rows = value.as_array_mut()?;
    if rows.iter().any(|row| !row.is_object()) {
        return None;
    }
    let mut redacted = std::collections::BTreeSet::new();
    for row in rows.iter_mut().filter_map(Value::as_object_mut) {
        let fields: Vec<_> = row
            .keys()
            .filter(|field| field_is_blocked(rules, environment_id, model, method, field, now))
            .cloned()
            .collect();
        redacted.extend(fields.iter().cloned());
        if fields.is_empty() {
            continue;
        }
        for field in &fields {
            row.insert(field.clone(), Value::String("[REDACTED]".into()));
        }
        row.insert(
            "__odx_redacted_fields".into(),
            Value::Array(fields.into_iter().map(Value::String).collect()),
        );
    }
    Some(redacted.into_iter().collect())
}

/// First rule authorizing the call.
pub fn matching_rule<'r>(
    rules: &'r [Rule],
    call: &EffectiveCall,
    effect: &Effect,
    now: DateTime<Utc>,
) -> Option<&'r Rule> {
    rules.iter().find(|r| r.matches(call, effect, now))
}

/// Positional or named parameter; None if missing or supplied both ways.
fn parameter<'a>(call: &EffectiveCall<'a>, index: usize, name: &str) -> Option<&'a Value> {
    crate::tools::mutations::parameter(call.args, call.kwargs, index, name).ok()
}

/// Explicit IDs: nonempty unique positive integers, as call validation requires.
fn explicit_ids(value: &Value) -> Option<usize> {
    let ids = crate::tools::mutations::integer_ids(value).ok()?;
    crate::tools::mutations::validate_ids(&ids).ok()?;
    Some(ids.len())
}

/// Count create values or the first positional/named ids list for other methods. Does not bound internal effects of custom methods.
fn record_count(call: &EffectiveCall) -> Option<usize> {
    if call.method == "create" {
        return match parameter(call, 0, "vals_list")? {
            Value::Object(_) => Some(1),
            Value::Array(list) => Some(list.len()),
            _ => None,
        };
    }
    explicit_ids(parameter(call, 0, "ids")?)
}

/// Nonempty create/write values only for exact known signatures.
fn payloads<'a>(call: &EffectiveCall<'a>) -> Option<Vec<&'a Map<String, Value>>> {
    let (index, name, known): (usize, &str, &[&str]) = match call.method {
        "create" => (0, "vals_list", &["vals_list", "context"]),
        "write" => (1, "vals", &["ids", "vals", "context"]),
        _ => return None,
    };
    if call.args.len() > index + 1 || call.kwargs.keys().any(|k| !known.contains(&k.as_str())) {
        return None;
    }
    let list = match parameter(call, index, name)? {
        Value::Object(values) => vec![values],
        Value::Array(list) if call.method == "create" => list
            .iter()
            .map(Value::as_object)
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    (!list.is_empty() && list.iter().all(|values| !values.is_empty())).then_some(list)
}

/// Deny calls that generate or expose Odoo API keys in every mode, without approval. Private methods are already denied by their underscore prefix. Source: Odoo 16–19 odoo/addons/base/models/res_users.py.
pub fn is_credential_call(model: &str, method: &str) -> bool {
    matches!(
        model,
        // make_key wizard returns the new key in action context.
        "res.users.apikeys.description"
        // Abstract model whose key field exposes the newly created key.
        | "res.users.apikeys.show"
    ) || matches!(
        (model, method),
        // Odoo 19 generates and returns a new key.
        ("res.users.apikeys", "generate")
        // Opens the key wizard.
        | ("res.users", "api_key_wizard")
    )
}

/// Maximum stored rules.
const MAX_RULES: usize = 1000;

impl crate::execution::Core {
    pub(crate) async fn policy_snapshot(
        &self,
        environment_id: &str,
    ) -> Result<(Vec<Rule>, DateTime<Utc>)> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let now = v.now();
        Ok((
            crate::extensions::effective_rules(v)?
                .into_iter()
                .filter(|r| r.scope == RuleScope::Global || r.environment_id == environment_id)
                .collect(),
            now,
        ))
    }

    /// Stored user rules plus active plugin pack rules for one or all environments with current validity.
    pub async fn rules(&self, environment_id: Option<&str>) -> Result<Vec<RuleView>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        crate::extensions::effective_rule_views(v, environment_id)
    }
    /// Validate creates/updates; editing increments revision and prevents dispatch under older authorizations.
    pub async fn save_rule(&self, draft: RuleDraft) -> Result<RuleView> {
        let mut s = self.inner.lock().await;
        let v = s.vault_mut()?;
        let now = v.now();
        if draft.scope == RuleScope::Environment
            && !v
                .data()
                .environments
                .iter()
                .any(|e| e.id == draft.environment_id)
        {
            return Err(OdxError::EnvironmentNotFound);
        }
        let previous = match &draft.id {
            Some(id) => Some(
                v.data()
                    .rules
                    .iter()
                    .find(|r| r.id == *id)
                    .cloned()
                    .ok_or_else(|| {
                        OdxError::validation("validation.rule.not_found", "rule not found")
                    })?,
            ),
            None if v.data().rules.len() >= MAX_RULES => {
                return Err(OdxError::validation_with_params(
                    "validation.rule.limit_reached",
                    serde_json::json!({ "limit": MAX_RULES }),
                    format!("maximum {MAX_RULES} rules"),
                ));
            }
            None => None,
        };
        let mut rule = draft.into_rule(now)?;
        if let Some(previous) = &previous {
            if previous.environment_id != rule.environment_id || previous.scope != rule.scope {
                return Err(OdxError::validation(
                    "validation.rule.environment_immutable",
                    "a rule cannot change environment; create another",
                ));
            }
            if previous.action != rule.action {
                return Err(OdxError::validation(
                    "validation.rule.action_immutable",
                    "a rule cannot change action; create another",
                ));
            }
            rule.revision = previous.revision + 1;
            rule.created_at = previous.created_at;
        }
        let saved = rule.clone();
        v.update(|data| {
            match data.rules.iter_mut().find(|r| r.id == saved.id) {
                Some(slot) => *slot = saved,
                None => data.rules.push(saved),
            }
            Ok(())
        })?;
        if previous.is_some() {
            revoke_rule(&mut s, &rule.id);
        }
        match rule.scope {
            RuleScope::Global => {
                self.clear_all_health_checks();
                self.clear_all_facts();
            }
            RuleScope::Environment => {
                self.clear_environment_health_checks(&rule.environment_id);
                self.clear_environment_facts(&rule.environment_id);
            }
        }
        Ok(RuleView::new(rule, now))
    }
    /// Delete the rule and block its unsent authorizations.
    pub async fn delete_rule(&self, id: &str) -> Result<()> {
        let mut s = self.inner.lock().await;
        let mut removed_scope = None;
        s.vault_mut()?.update(|data| {
            let Some(pos) = data.rules.iter().position(|r| r.id == id) else {
                return Err(OdxError::validation(
                    "validation.rule.not_found",
                    "rule not found",
                ));
            };
            let removed = data.rules.remove(pos);
            removed_scope = Some((removed.scope, removed.environment_id));
            Ok(())
        })?;
        revoke_rule(&mut s, id);
        if let Some((scope, env_id)) = removed_scope {
            match scope {
                RuleScope::Global => {
                    self.clear_all_health_checks();
                    self.clear_all_facts();
                }
                RuleScope::Environment => {
                    self.clear_environment_health_checks(&env_id);
                    self.clear_environment_facts(&env_id);
                }
            }
        }
        Ok(())
    }
}

/// Revoked rule-authorized requests close as not sent through dispatch; pre-send revalidation also enforces this.
fn revoke_rule(s: &mut crate::execution::Inner, id: &str) {
    for approval in s.pending.values_mut() {
        if matches!(&approval.details.authorization, Some(Authorization::Rule { rule_id, .. }) if rule_id == id)
        {
            approval.revoke();
        }
    }
}

/// Revoke any pending requests authorized by rules whose ID begins with `prefix` (e.g. a plugin pack).
pub(crate) fn revoke_rules_with_prefix(s: &mut crate::execution::Inner, prefix: &str) {
    for approval in s.pending.values_mut() {
        if matches!(&approval.details.authorization, Some(Authorization::Rule { rule_id, .. }) if rule_id.starts_with(prefix))
        {
            approval.revoke();
        }
    }
}

/// What the post-response read policy needs to know about the call that ran.
pub(crate) struct ReadCheck<'a> {
    pub(crate) environment_id: &'a str,
    pub(crate) model: &'a str,
    pub(crate) method: &'a str,
    /// Positional arguments and keyword arguments as sent.
    pub(crate) args: &'a Value,
    pub(crate) kwargs: &'a Value,
    pub(crate) relations: Option<&'a ReadRelations>,
}

/// Post-response policy of a read: redact the rows, then refuse when a rule still blocks the call.
/// `rules` and `now` are the vault's current snapshot, `initial` the one the call started with (its
/// unexpired rules stay in force). The order of the checks decides which rule is reported.
pub(crate) fn apply_read_policy(
    (mut rules, now): (Vec<Rule>, DateTime<Utc>),
    (initial_rules, initial_now): (Vec<Rule>, DateTime<Utc>),
    check: &ReadCheck<'_>,
    value: &mut Value,
    details: &mut crate::audit::AuditDetails,
) -> Result<()> {
    let ReadCheck {
        environment_id,
        model,
        method,
        ..
    } = *check;
    if let Some(fields) = &details.redacted_fields
        && let Some(rows) = value.as_array_mut()
    {
        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
            for field in fields {
                row.insert(field.clone(), Value::String("[REDACTED]".into()));
            }
            row.insert(
                "__odx_redacted_fields".into(),
                Value::Array(fields.iter().cloned().map(Value::String).collect()),
            );
        }
    }
    rules.extend(
        initial_rules
            .into_iter()
            .filter(|rule| !rule.is_expired(initial_now))
            .map(|mut rule| {
                rule.expires_at = None;
                rule
            }),
    );
    let redacted_fields = redact_read_rows(&rules, environment_id, model, method, value, now);
    if let Some(fields) = &redacted_fields
        && !fields.is_empty()
    {
        details.redacted_fields = Some(fields.clone());
        details.policy_rules = Some(trace_field_rules(
            &rules,
            environment_id,
            model,
            method,
            fields,
            now,
        ));
    }
    let (Some(args), Some(kwargs)) = (check.args.as_array(), check.kwargs.as_object()) else {
        return Err(OdxError::Denied);
    };
    let effective = EffectiveCall {
        environment_id,
        model,
        method,
        args,
        kwargs,
    };
    let block_rule = matching_read_inference_block(&rules, &effective, now)
        .or_else(|| {
            if let Some(relations) = check.relations {
                matching_read_relations(&rules, &effective, relations, now)
            } else {
                matching_uncertain_relation(&rules, &effective, &Effect::Read, now)
            }
        })
        .or_else(|| first_read_model_block(&rules, environment_id, model, method, now));
    let missing_fields = has_field_block(&rules, environment_id, model, method, now)
        && !has_explicit_read_fields(args, kwargs, method);
    let block_rule = block_rule.or_else(|| {
        (redacted_fields.is_none() || missing_fields)
            .then(|| first_field_block(&rules, environment_id, model, method, now))
            .flatten()
    });
    if redacted_fields.is_none() || block_rule.is_some() || missing_fields {
        Err(block_rule.map_or(OdxError::Denied, |rule| {
            OdxError::RuleDenied(vec![trace_rule(rule)])
        }))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_calls_cover_generation_and_display_only() {
        for (model, method) in [
            ("res.users.apikeys", "generate"),
            ("res.users.apikeys.description", "make_key"),
            ("res.users.apikeys.description", "create"),
            ("res.users.apikeys.show", "read"),
            ("res.users", "api_key_wizard"),
        ] {
            assert!(is_credential_call(model, method), "{model}.{method}");
        }
        for (model, method) in [
            ("res.users.apikeys", "search_read"),
            ("res.users", "read"),
            ("res.partner", "generate"),
        ] {
            assert!(!is_credential_call(model, method), "{model}.{method}");
        }
    }

    #[test]
    fn legacy_rules_deserialize_as_local_approvals_and_regex_is_bounded() {
        let legacy = serde_json::json!({
            "id":"legacy", "environment_id":"e", "model":"res.partner", "method":"write",
            "kind":"method", "context":{}, "max_records":2, "expires_at":null,
            "revision":1, "created_at":Utc::now()
        });
        let rule: Rule = serde_json::from_value(legacy).unwrap();
        assert_eq!(rule.action, RuleAction::Approve);
        assert_eq!(rule.scope, RuleScope::Environment);
        assert!(rule.field_selectors.is_empty());

        let draft: RuleDraft = serde_json::from_value(serde_json::json!({
            "environment_id":"e", "model":"", "method":"all", "kind":"method",
            "action":"block", "scope":{"kind":"global"}, "operations":["read"],
            "model_selector":{"kind":"all"}, "field_selectors":[{"kind":"regex","pattern":"(?i)(token|password)"}],
            "context":{}, "max_records":0
        })).unwrap();
        assert!(draft.into_rule(Utc::now()).is_ok());

        let too_large: RuleDraft = serde_json::from_value(serde_json::json!({
            "environment_id":"e", "model":"", "method":"all", "kind":"method",
            "action":"block", "model_selector":{"kind":"all"},
            "field_selectors":[{"kind":"regex","pattern":"x".repeat(257)}],
            "context":{}, "max_records":0
        }))
        .unwrap();
        assert_eq!(
            too_large.into_rule(Utc::now()).unwrap_err().code(),
            "validation.rule.regex_invalid"
        );

        let invalid_persisted: Rule = serde_json::from_value(serde_json::json!({
            "id":"bad", "environment_id":"", "model":"", "method":"all", "kind":"fields",
            "action":"block", "scope":{"kind":"global"}, "name":"bad persisted selector",
            "model_selector":{"kind":"all"}, "operations":["read"],
            "field_selectors":[{"kind":"regex","pattern":"("}], "fields":null,
            "values":null, "context":{}, "max_records":0, "expires_at":null,
            "revision":1, "created_at":Utc::now()
        }))
        .unwrap();
        assert!(validate_persisted_rules(&[invalid_persisted]).is_err());

        let glob = Selector::Regex {
            pattern: "*token*".into(),
        };
        assert_eq!(
            validate_selector(&glob).unwrap_err().code(),
            "validation.rule.regex_invalid"
        );
    }

    #[test]
    fn model_regex_selectors_are_typed_and_match_as_regex_not_glob() {
        let draft: RuleDraft = serde_json::from_value(serde_json::json!({
            "environment_id":"", "model":"", "method":"all", "kind":"method",
            "action":"block", "scope":{"kind":"global"}, "operations":["read"],
            "model_selector":{"kind":"regex","pattern":"^res\\.partner$"},
            "context":{}, "max_records":0
        }))
        .unwrap();
        let rule = draft.into_rule(Utc::now()).unwrap();
        let args = [];
        let kwargs = Map::new();
        let matches = EffectiveCall {
            environment_id: "future-environment",
            model: "res.partner",
            method: "search_read",
            args: &args,
            kwargs: &kwargs,
        };
        assert!(
            matching_block(
                std::slice::from_ref(&rule),
                &matches,
                &Effect::Read,
                Utc::now()
            )
            .is_some()
        );
        let other = EffectiveCall {
            model: "res.users",
            ..matches
        };
        assert!(matching_block(&[rule], &other, &Effect::Read, Utc::now()).is_none());
    }

    #[test]
    fn global_blocks_ignore_context_and_match_any_selected_field() {
        let draft: RuleDraft = serde_json::from_value(serde_json::json!({
            "environment_id":"", "model":"", "method":"all", "kind":"fields",
            "action":"block", "scope":{"kind":"global"}, "operations":["read"],
            "model_selector":{"kind":"all"}, "field_selectors":[{"kind":"regex","pattern":"(?i)(token|password)"}],
            "context":{}, "max_records":0
        })).unwrap();
        let rule = draft.into_rule(Utc::now()).unwrap();
        let args = [serde_json::json!([1])];
        let kwargs = Map::from_iter([
            ("fields".into(), serde_json::json!(["id", "api_token"])),
            ("lang".into(), serde_json::json!("fr_FR")),
        ]);
        let call = EffectiveCall {
            environment_id: "future-env",
            model: "res.partner",
            method: "read",
            args: &args,
            kwargs: &kwargs,
        };
        assert!(matching_block(&[rule], &call, &Effect::Read, Utc::now()).is_some());
    }
    use chrono::Duration;

    #[test]
    fn free_writes_keep_individual_deletions_and_expired_grants_deny() {
        let now = Utc::now();
        let mut env = Environment::default();
        for mode in [WriteMode::Permanent, WriteMode::Temporary] {
            env.write_mode = mode;
            env.write_until = Some(now + Duration::minutes(1));
            assert!(!authorize(&env, Effect::Write, now).unwrap());
            assert!(authorize(&env, Effect::Delete, now).unwrap());
        }
        env.write_until = Some(now - Duration::seconds(1));
        assert!(authorize(&env, Effect::Write, now).is_err());
        assert!(authorize(&env, Effect::Delete, now).is_err());
        assert!(!authorize(&env, Effect::Read, now).unwrap());
        env.write_until = None;
        assert!(authorize(&env, Effect::Write, now).is_err());
        env.write_mode = WriteMode::Approval;
        assert!(authorize(&env, Effect::Write, now).unwrap());
        assert!(authorize(&env, Effect::Delete, now).unwrap());
    }

    #[test]
    fn stored_rules_convert_once_and_conversion_is_idempotent() {
        let stored = |action: &str, fields: Value, selectors: Value| {
            serde_json::json!({
                "id":"r", "action":action, "environment_id":"e", "model":"res.partner", "method":"write",
                "kind":"fields", "fields":fields, "field_selectors":selectors, "context":{},
                "max_records":1, "expires_at":null, "revision":7, "created_at":Utc::now()
            })
        };
        let exact = |v: &str| serde_json::json!({"kind":"exact","value":v});
        let regex = serde_json::json!({"kind":"regex","pattern":"x"});
        // Approval: only the exact list was ever matched, never the selectors next to it.
        let approve: Rule = serde_json::from_value(stored(
            "approve",
            serde_json::json!(["b", "a"]),
            serde_json::json!([exact("c")]),
        ))
        .unwrap();
        assert_eq!(
            approve.field_selectors,
            [
                Selector::Exact { value: "b".into() },
                Selector::Exact { value: "a".into() }
            ]
        );
        assert_eq!(approve.operations, ["write"]);
        assert_eq!(approve.revision, 7);
        // Block: the union of the selectors and the list.
        let block: Rule = serde_json::from_value(stored(
            "block",
            serde_json::json!(["a"]),
            serde_json::json!([regex, exact("a")]),
        ))
        .unwrap();
        assert_eq!(block.field_selectors.len(), 2);
        assert_eq!(block.operations, ["read", "write", "delete"]);
        assert_eq!(
            block.model_selector,
            ModelSelector::Exact {
                value: "res.partner".into()
            }
        );
        for rule in [approve, block] {
            let again: Rule = serde_json::from_value(serde_json::to_value(&rule).unwrap()).unwrap();
            assert_eq!(again, rule);
        }
    }

    #[test]
    fn approval_drafts_take_exact_selectors_with_or_without_the_fields_alias() {
        let draft = |extra: Value| -> Result<Rule> {
            let mut v = serde_json::json!({
                "environment_id":"e", "model":"res.partner", "method":"write", "kind":"fields",
                "context":{}, "max_records":1
            });
            v.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<RuleDraft>(v)
                .unwrap()
                .into_rule(Utc::now())
        };
        let exact = |v: &str| serde_json::json!({"kind":"exact","value":v});
        let selectors_only = draft(serde_json::json!({"field_selectors":[exact("a")]})).unwrap();
        let alias =
            draft(serde_json::json!({"fields":["a"], "field_selectors":[exact("b")]})).unwrap();
        assert_eq!(selectors_only.field_selectors, alias.field_selectors);
        assert!(draft(serde_json::json!({})).is_err());
    }

    #[test]
    fn fields_rules_never_match_x2many_commands() {
        let now = Utc::now();
        let rule = Rule {
            id: "r".into(),
            action: RuleAction::Approve,
            scope: RuleScope::Environment,
            name: String::new(),
            model_selector: ModelSelector::Exact {
                value: "sale.order".into(),
            },
            operations: vec!["write".into()],
            field_selectors: ["note", "order_line"]
                .map(|value| Selector::Exact {
                    value: value.into(),
                })
                .to_vec(),
            environment_id: "e".into(),
            model: "sale.order".into(),
            method: "write".into(),
            kind: RuleKind::Fields,
            values: None,
            context: Map::new(),
            max_records: 1,
            expires_at: None,
            revision: 1,
            created_at: now,
            origin: None,
        };
        let kwargs = Map::new();
        let matches = |vals: Value| {
            let args = [serde_json::json!([7]), vals];
            let call = EffectiveCall {
                environment_id: "e",
                model: "sale.order",
                method: "write",
                args: &args,
                kwargs: &kwargs,
            };
            rule.matches(&call, &Effect::Write, now)
        };
        assert!(matches(serde_json::json!({"note": "x"})));
        assert!(!matches(
            serde_json::json!({"order_line": [[1, 777, {"price_unit": 0}]]})
        ));
        assert!(!matches(
            serde_json::json!({"order_line": [[0, 0, {"name": "x"}]]})
        ));
        assert!(!matches(serde_json::json!({"order_line": [[4, 9]]})));
    }
}
