//! Manifest parts as authors write them: a key Odx would ignore is refused, so a misspelled option is not
//! saved as if it worked. Only drafts come through here; plugins already stored keep loading.
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub(crate) fn parse_strict<T: DeserializeOwned + Serialize>(value: Value) -> Result<T, String> {
    let parsed: T = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    let kept = serde_json::to_value(&parsed).map_err(|e| e.to_string())?;
    match ignored_key(&value, &kept) {
        Some(path) => Err(format!("unknown key {path}")),
        None => Ok(parsed),
    }
}

/// `parse_strict` as a field's `deserialize_with`.
pub(super) fn strict<'de, D: Deserializer<'de>, T: DeserializeOwned + Serialize>(
    deserializer: D,
) -> Result<T, D::Error> {
    parse_strict(Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

/// Path of the first key of `given` that is not in `kept`, the same value once read and written again.
fn ignored_key(given: &Value, kept: &Value) -> Option<String> {
    match (given, kept) {
        (Value::Object(given), Value::Object(kept)) => given.iter().find_map(|(key, value)| {
            match (kept.get(key), value) {
                (Some(kept), _) => ignored_key(value, kept).map(|path| format!("{key}.{path}")),
                // Known keys left empty are not written back.
                (None, Value::Null) => None,
                (None, Value::Array(items)) if items.is_empty() => None,
                (None, Value::Object(fields)) if fields.is_empty() => None,
                (None, _) => Some(key.clone()),
            }
        }),
        (Value::Array(given), Value::Array(kept)) => given
            .iter()
            .zip(kept)
            .enumerate()
            .find_map(|(i, (given, kept))| ignored_key(given, kept).map(|p| format!("[{i}].{p}"))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::{Plugin, PluginDraft};
    use serde_json::json;

    #[test]
    fn drafts_refuse_ignored_keys_that_stored_plugins_may_have() {
        let manifest = |extra: Value| {
            let mut check = json!({"id": "a", "label": "A", "kind": "search_count", "model": "res.partner",
                                   "domain": [["name", "=", {"free": 1}]], "interval_secs": null});
            check
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            json!({"id": "p", "name": "P", "html": "", "author": "user", "enabled": false,
                   "updated_at": "2026-01-01T00:00:00Z", "health_checks": [check]})
        };
        assert!(serde_json::from_value::<PluginDraft>(manifest(json!({"warn_above": 1}))).is_ok());
        let typo = manifest(json!({"warn_over": 1}));
        let error = serde_json::from_value::<PluginDraft>(typo.clone()).unwrap_err();
        assert!(
            error.to_string().contains("unknown key [0].warn_over"),
            "{error}"
        );
        assert!(serde_json::from_value::<Plugin>(typo).is_ok());
        // Deeper levels, and free-form maps, which may hold any key.
        let packs = |rule: Value| json!({"name": "P", "rule_packs": [{"id": "a", "name": "A", "rules": [rule]}]});
        assert!(
            serde_json::from_value::<PluginDraft>(packs(
                json!({"model": "a.b", "context": {"x": 1}})
            ))
            .is_ok()
        );
        assert!(
            serde_json::from_value::<PluginDraft>(packs(
                json!({"model": "a.b", "opertions": ["read"]})
            ))
            .is_err()
        );
    }
}
