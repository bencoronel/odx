//! Undo a write: what each `write` replaced is read right before sending it and kept, encrypted, as long as its
//! Activity entry. Only values that can be put back exactly are kept; creations, deletions and business methods are not.
use crate::{
    config::Environment,
    error::{OdxError, Result},
    execution::{Core, Upstream},
    output::ToolError,
    policed::CallSpec,
    policy,
    tools::{
        args::{is_identifier, kw},
        mutations::{differs, integer_ids, is_command_list, parameter},
        registry::Target,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

/// Previous values kept per write; a larger one is sent without an undo.
const MAX_PREVIOUS: usize = 1024 * 1024;

/// A call about to be sent.
pub(crate) struct SentCall<'a> {
    pub(crate) model: &'a str,
    pub(crate) method: &'a str,
    pub(crate) args: &'a Value,
    pub(crate) kwargs: &'a Value,
}

/// What a write replaced, as stored.
#[derive(Serialize, Deserialize)]
pub(crate) struct Previous {
    environment_id: String,
    model: String,
    context: Value,
    values: Map<String, Value>,
    /// The records as `read` returned them, with their id.
    records: Vec<Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct UndoChange {
    #[cfg_attr(test, ts(type = "number"))]
    pub id: i64,
    pub field: String,
    /// The value to put back.
    #[cfg_attr(test, ts(type = "unknown"))]
    pub before: Value,
    /// The value now in Odoo.
    #[cfg_attr(test, ts(type = "unknown"))]
    pub current: Value,
    /// `current` is not what this write left: someone changed it later.
    pub changed_since: bool,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct UndoPreview {
    pub environment_name: String,
    pub model: String,
    /// Fields that differ from what they were; empty when there is nothing to put back.
    pub changes: Vec<UndoChange>,
    /// Records that no longer exist or cannot be read.
    #[cfg_attr(test, ts(type = "number[]"))]
    pub missing: Vec<i64>,
    /// Sent back to apply exactly what was shown.
    pub seen: String,
}

fn unavailable() -> OdxError {
    OdxError::validation(
        "validation.undo.unavailable",
        "this write cannot be undone automatically",
    )
}

/// A value `write` can put back: plain ones, and links between existing records. Commands that create, change or
/// delete the related records are not undone by restoring the links.
fn restorable(value: &Value) -> bool {
    match value {
        Value::Object(_) => false,
        Value::Array(commands) => {
            is_command_list(value)
                && commands
                    .iter()
                    .all(|c| matches!(c[0].as_i64(), Some(3..=6)))
        }
        _ => true,
    }
}

/// Ids of a many2many after `commands`, starting from the ones it had.
fn linked(before: &Value, commands: &[Value]) -> BTreeSet<i64> {
    let mut ids: BTreeSet<i64> = ids_of(before);
    for command in commands {
        let id = command[1].as_i64();
        match (command[0].as_i64(), id) {
            (Some(3), Some(id)) => drop(ids.remove(&id)),
            (Some(4), Some(id)) => drop(ids.insert(id)),
            (Some(5), _) => ids.clear(),
            (Some(6), _) => ids = ids_of(&command[2]),
            _ => {}
        }
    }
    ids
}
fn ids_of(value: &Value) -> BTreeSet<i64> {
    let items = value.as_array().map(Vec::as_slice).unwrap_or_default();
    items.iter().filter_map(Value::as_i64).collect()
}

/// `value` as `read` returned it, in the form `write` takes.
fn writable(kind: &str, value: &Value) -> Value {
    match (kind, value) {
        ("many2many", _) => json!([[6, 0, ids_of(value)]]),
        ("many2one", Value::Array(pair)) => pair.first().cloned().unwrap_or(Value::Bool(false)),
        (_, Value::Null) => Value::Bool(false),
        (_, value) => value.clone(),
    }
}

impl Core {
    /// What `write` is about to replace, read with the write's own context. `None` when it cannot be undone or read:
    /// that never stops the write.
    pub(crate) async fn previous_values(
        &self,
        env: &Environment,
        uid: i64,
        sent: SentCall<'_>,
        up: &mut Upstream,
    ) -> Option<Previous> {
        let SentCall {
            model,
            method,
            args,
            kwargs,
        } = sent;
        if method != "write" {
            return None;
        }
        let (args, kwargs) = (args.as_array()?, kwargs.as_object()?);
        let ids = integer_ids(parameter(args, kwargs, 0, "ids").ok()?).ok()?;
        let values = parameter(args, kwargs, 1, "vals").ok()?.as_object()?;
        if ids.is_empty()
            || values.is_empty()
            || !values.iter().all(|(field, value)| {
                is_identifier(field, false)
                    && !crate::audit::sensitive_key(field)
                    && restorable(value)
            })
        {
            return None;
        }
        let context = kwargs.get("context").cloned().unwrap_or_else(|| json!({}));
        let read_args = json!([ids, values.keys().collect::<Vec<_>>()]);
        let read_kwargs = kw(&[("context", context.clone())]);
        // What the rules keep from being read is not stored either.
        let (rules, now) = self.policy_snapshot(&env.id).await.ok()?;
        let call = policy::EffectiveCall {
            environment_id: &env.id,
            model,
            method: "read",
            args: read_args.as_array()?,
            kwargs: &read_kwargs,
        };
        let blocked = matches!(
            policy::decide(&rules, env, &call, &policy::Effect::Read, now),
            policy::Decision::Blocked(blocks) if blocks.rule.is_some()
        );
        if blocked
            || values
                .keys()
                .any(|field| policy::field_is_blocked(&rules, &env.id, model, "read", field, now))
        {
            return None;
        }
        let started = std::time::Instant::now();
        let read = self
            .odoo
            .execute_kw_limited(
                env,
                uid,
                model,
                "read",
                read_args,
                Value::Object(read_kwargs),
                MAX_PREVIOUS,
            )
            .await;
        up.odoo += started.elapsed();
        up.calls += 1;
        let (rows, bytes) = read.ok()?;
        up.bytes += bytes;
        let records: Vec<Map<String, Value>> = serde_json::from_value(rows).ok()?;
        // Every field of every record, or none: half an undo is worse than no undo.
        let whole = |row: &Map<String, Value>| {
            row.get("id").is_some_and(Value::is_i64)
                && values.keys().all(|field| row.contains_key(field))
        };
        if records.len() != ids.len() || !records.iter().all(whole) {
            return None;
        }
        Some(Previous {
            environment_id: env.id.clone(),
            model: model.to_owned(),
            context,
            values: values.clone(),
            records,
        })
    }

    async fn stored_previous(&self, request_id: String) -> Result<(Previous, Target)> {
        let audit = {
            let s = self.inner.lock().await;
            s.vault()?;
            s.audit.clone().ok_or(OdxError::Locked)?
        };
        let previous = tokio::task::spawn_blocking(move || audit.previous(&request_id))
            .await
            .map_err(|_| OdxError::Persistence)??
            .ok_or_else(unavailable)?;
        let s = self.inner.lock().await;
        let data = s.vault()?.data();
        let target = Target {
            env: data.connection_environment(&previous.environment_id)?,
            global: data.global_context.clone(),
            session: s.session,
        };
        Ok((previous, target))
    }

    /// Compare what a write replaced with what Odoo has now.
    pub async fn undo_preview(&self, request_id: String) -> Result<UndoPreview, ToolError> {
        let (previous, target) = self.stored_previous(request_id).await?;
        Ok(self.compare_previous(&previous, &target).await?.0)
    }

    async fn compare_previous(
        &self,
        previous: &Previous,
        target: &Target,
    ) -> Result<(UndoPreview, BTreeMap<String, String>), ToolError> {
        let up = &mut Upstream::start();
        let fields: Vec<&str> = previous.values.keys().map(String::as_str).collect();
        let types = self
            .field_types(
                None,
                target,
                &previous.model,
                &fields,
                &previous.context,
                up,
            )
            .await?;
        let mut kinds = BTreeMap::new();
        for field in &fields {
            let kind = types
                .get(*field)
                .and_then(|t| t["type"].as_str())
                .unwrap_or("");
            // Unlinking a one2many may delete its records; the rest are not plain values.
            if matches!(
                kind,
                "" | "one2many" | "json" | "properties" | "properties_definition"
            ) {
                return Err(unavailable().into());
            }
            kinds.insert((*field).to_owned(), kind.to_owned());
        }
        let ids: Vec<i64> = previous
            .records
            .iter()
            .filter_map(|r| r["id"].as_i64())
            .collect();
        let mut current: BTreeMap<i64, Map<String, Value>> = BTreeMap::new();
        // Searched, not read: `read` fails altogether when one of them was deleted.
        let rows = self
            .read_call(
                CallSpec::read_as(
                    None,
                    target,
                    &previous.model,
                    "search_read",
                    json!([]),
                    kw(&[
                        ("domain", json!([["id", "in", ids]])),
                        ("fields", json!(fields)),
                    ]),
                    &with_archived(&previous.context),
                ),
                up,
            )
            .await?;
        for row in serde_json::from_value::<Vec<Map<String, Value>>>(rows).unwrap_or_default() {
            if let Some(id) = row.get("id").and_then(Value::as_i64) {
                current.insert(id, row);
            }
        }
        let mut changes = Vec::new();
        let mut missing = Vec::new();
        for record in &previous.records {
            let Some(id) = record["id"].as_i64() else {
                continue;
            };
            let Some(now) = current.get(&id) else {
                missing.push(id);
                continue;
            };
            for (field, written) in &previous.values {
                // Hidden by a rule added since.
                let value = now.get(field).ok_or_else(unavailable)?;
                let before = &record[field];
                let (same, as_written) = if kinds[field] == "many2many" {
                    let left = linked(
                        before,
                        written.as_array().map(Vec::as_slice).unwrap_or_default(),
                    );
                    (ids_of(before) == ids_of(value), left == ids_of(value))
                } else {
                    (
                        !differs(value, &writable(&kinds[field], before)),
                        !differs(value, written),
                    )
                };
                if !same {
                    changes.push(UndoChange {
                        id,
                        field: field.clone(),
                        before: before.clone(),
                        current: value.clone(),
                        changed_since: !as_written,
                    });
                }
            }
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_string(&(&changes, &missing))
            .map_err(OdxError::from)?
            .hash(&mut hasher);
        let preview = UndoPreview {
            environment_name: target.env.name.clone(),
            model: previous.model.clone(),
            changes,
            missing,
            seen: format!("{:016x}", hasher.finish()),
        };
        Ok((preview, kinds))
    }

    /// Put back what `undo_preview` showed, as the user's own writes: read-only mode and block rules still apply, each
    /// is in Activity and can be undone too. Refused when Odoo changed since the preview. Returns the records restored.
    pub async fn undo_write(&self, request_id: String, seen: &str) -> Result<usize, ToolError> {
        let (previous, target) = self.stored_previous(request_id).await?;
        let (preview, kinds) = self.compare_previous(&previous, &target).await?;
        if preview.seen != seen {
            return Err(OdxError::validation(
                "validation.undo.changed",
                "the records changed after they were shown",
            )
            .into());
        }
        // One write per record, joined when they get the same values.
        let mut records: BTreeMap<i64, Map<String, Value>> = BTreeMap::new();
        for change in &preview.changes {
            records.entry(change.id).or_default().insert(
                change.field.clone(),
                writable(&kinds[&change.field], &change.before),
            );
        }
        let mut writes: BTreeMap<String, (Map<String, Value>, Vec<i64>)> = BTreeMap::new();
        for (id, values) in records {
            let key = serde_json::to_string(&values).map_err(OdxError::from)?;
            writes
                .entry(key)
                .or_insert_with(|| (values, Vec::new()))
                .1
                .push(id);
        }
        let mut restored = 0;
        for (values, ids) in writes.into_values() {
            restored += ids.len();
            self.policed_call(
                CallSpec {
                    actor: None,
                    target: &target,
                    model: &previous.model,
                    method: "write",
                    args: Box::new(move |_| json!([ids, values])),
                    kwargs: Map::new(),
                    call_context: &previous.context,
                    max_response: crate::odoo::jsonrpc::MAX_RESPONSE,
                    write: true,
                    via: None,
                },
                &mut Upstream::start(),
            )
            .await?;
        }
        Ok(restored)
    }
}

/// `context` that also finds archived records: the write may have archived them.
fn with_archived(context: &Value) -> Value {
    let mut context = context.clone();
    context["active_test"] = json!(false);
    context
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_values_that_can_be_put_back_are_kept() {
        for value in [
            json!("x"),
            json!(false),
            json!(null),
            json!(3.5),
            json!([[6, 0, [1]], [4, 2]]),
        ] {
            assert!(restorable(&value), "{value}");
        }
        for value in [
            json!([[0, 0, {}]]),
            json!([[1, 5, {"a": 1}]]),
            json!([[2, 5]]),
            json!([5, 6]),
            json!({"a": 1}),
            json!([]),
        ] {
            assert!(!restorable(&value), "{value}");
        }
    }

    #[test]
    fn links_follow_the_commands_and_values_take_their_written_form() {
        let ids = |list: &[i64]| list.iter().copied().collect::<BTreeSet<_>>();
        let commands = json!([[4, 9], [3, 1]]);
        assert_eq!(
            linked(&json!([1, 2]), commands.as_array().unwrap()),
            ids(&[2, 9])
        );
        let commands = json!([[5], [4, 3, 0]]);
        assert_eq!(
            linked(&json!([1, 2]), commands.as_array().unwrap()),
            ids(&[3])
        );
        assert_eq!(writable("many2one", &json!([7, "Acme"])), json!(7));
        assert_eq!(writable("many2one", &json!(false)), json!(false));
        assert_eq!(writable("many2many", &json!([])), json!([[6, 0, []]]));
        assert_eq!(writable("char", &json!(null)), json!(false));
    }
}
