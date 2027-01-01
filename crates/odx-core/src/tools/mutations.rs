use crate::{
    error::{OdxError, Result},
    odoo::vocabulary::{
        command_code, has_relational_delete, integer_ids, is_identifier, parameter,
        relational_delete_count, validate_ids,
    },
};
use serde_json::Value;

pub(crate) fn validate_create(values: &Value) -> Result<()> {
    let valid = match values {
        Value::Object(values) => !values.is_empty(),
        Value::Array(list) => {
            !list.is_empty()
                && list.len() <= 1000
                && list
                    .iter()
                    .all(|v| v.as_object().is_some_and(|m| !m.is_empty()))
        }
        _ => false,
    };
    if !valid {
        return Err(OdxError::validation(
            "validation.console.write_values_invalid",
            "values must be a nonempty object or 1–1000 nonempty objects",
        ));
    }
    Ok(())
}

/// Values of a write that targets existing records: write(ids, vals) and web_save with IDs.
fn written_values<'a>(
    method: &str,
    args: &'a [Value],
    kwargs: &'a serde_json::Map<String, Value>,
) -> Option<&'a serde_json::Map<String, Value>> {
    let ids = args.first().or_else(|| kwargs.get("ids"))?;
    let has_ids = ids.as_array().is_some_and(|ids| !ids.is_empty());
    if method != "write" && !(method == "web_save" && has_ids) {
        return None;
    }
    args.get(1).or_else(|| kwargs.get("vals"))?.as_object()
}

/// Values Odoo turns into destructive x2many commands if the field is one2many/many2many:
/// false/null becomes Command.clear() and a list whose first item is not a list Command.set(),
/// as in Odoo's _X2Many.write ([5.0] and ["5"] included).
fn shorthand(v: &Value) -> bool {
    v.is_null()
        || *v == Value::Bool(false)
        || v.as_array()
            .is_some_and(|a| a.first().is_some_and(|f| !f.is_array()))
}

/// Keys with shorthand values. Only field types can tell them apart from `{"active": false}`,
/// so the caller resolves these names with fields_get.
pub(crate) fn shorthand_keys(
    method: &str,
    args: &[Value],
    kwargs: &serde_json::Map<String, Value>,
) -> Vec<String> {
    written_values(method, args, kwargs)
        .into_iter()
        .flatten()
        .filter(|(_, v)| shorthand(v))
        .map(|(k, _)| k.clone())
        .collect()
}

/// (x2many field, comodel key) pairs with shorthand values inside update commands ([1, id, {..}]).
/// A record being created ([0, 0, {..}]) has no links to remove. The caller resolves the comodel field types.
pub(crate) fn nested_shorthand_keys(
    method: &str,
    args: &[Value],
    kwargs: &serde_json::Map<String, Value>,
) -> Vec<(String, String)> {
    let mut keys = Vec::new();
    for (field, value) in written_values(method, args, kwargs).into_iter().flatten() {
        for command in value.as_array().into_iter().flatten() {
            let Some([code, _, Value::Object(values)]) = command.as_array().map(Vec::as_slice)
            else {
                continue;
            };
            if matches!(command_code(code), Some(Some(1))) {
                keys.extend(
                    values
                        .iter()
                        .filter(|(_, v)| shorthand(v))
                        .map(|(k, _)| (field.clone(), k.clone())),
                );
            }
        }
    }
    keys
}

/// `x2many`: names from shorthand_keys that fields_get reported as one2many/many2many.
/// `nested`: pairs from nested_shorthand_keys whose comodel field is one2many/many2many.
pub fn call_effect(
    method: &str,
    args: &[Value],
    kwargs: &serde_json::Map<String, Value>,
    x2many: &[String],
    nested: usize,
) -> Result<crate::policy::Effect> {
    let shorthand = nested
        + written_values(method, args, kwargs).map_or(0, |values| {
            x2many.iter().filter(|k| values.contains_key(*k)).count()
        });
    use crate::policy::Effect;
    let parameter = |index: usize, name: &str| parameter(args, kwargs, index, name);
    let ids = || integer_ids(parameter(0, "ids")?);
    match method {
        "unlink" | "write" => {
            let ids = ids()?;
            validate_ids(&ids)?;
            // One individual approval covers every listed ID.
            if method == "unlink" {
                return Ok(Effect::Delete);
            }
            let values = parameter(1, "vals")?;
            validate_write(&ids, values)?;
            single_delete(relational_delete_count(values) + shorthand, ids.len())
        }
        "create" => {
            let values = parameter(0, "vals_list")?;
            validate_create(values)?;
            if has_relational_delete(values) {
                return Err(OdxError::validation(
                    "validation.console.create_relational_delete",
                    "create forbids relational delete commands",
                ));
            }
            Ok(Effect::Write)
        }
        // web_save(ids, vals, specification) creates without IDs and writes otherwise.
        "web_save" => {
            let ids = ids()?;
            let values = parameter(1, "vals")?;
            if ids.is_empty() {
                validate_create(values)?;
                if has_relational_delete(values) {
                    return Err(OdxError::validation(
                        "validation.console.web_save_relational_delete",
                        "web_save without IDs creates records and forbids relational deletes",
                    ));
                }
                return Ok(Effect::Write);
            }
            validate_write(&ids, values)?;
            single_delete(relational_delete_count(values) + shorthand, ids.len())
        }
        // copy(ids, default) creates copies; defaults cannot contain relational deletes.
        "copy" => {
            let ids = ids()?;
            validate_ids(&ids)?;
            if args
                .iter()
                .skip(1)
                .chain(kwargs.values())
                .any(has_relational_delete)
            {
                return Err(OdxError::validation(
                    "validation.console.copy_relational_delete",
                    "copy forbids relational delete commands in defaults",
                ));
            }
            Ok(Effect::Write)
        }
        // Custom method effects are opaque; add known signatures when further restrictions are needed. Inspect arguments individually; the first IDs list is not a command. Relational deletes require individual approval, as in write.
        _ => {
            let deletes = args
                .iter()
                .chain(kwargs.values())
                .map(relational_delete_count)
                .sum();
            single_delete(deletes, 1)
        }
    }
}
/// Relational deletes require one record, one command and individual approval.
fn single_delete(deletes: usize, records: usize) -> Result<crate::policy::Effect> {
    use crate::policy::Effect;
    if deletes == 0 {
        return Ok(Effect::Write);
    }
    if records != 1 || deletes != 1 {
        return Err(OdxError::validation(
            "validation.console.single_relational_delete",
            "a relational delete must target one record and one command per request",
        ));
    }
    Ok(Effect::Delete)
}
pub(crate) fn validate_write(ids: &[i64], values: &Value) -> Result<()> {
    validate_ids(ids)?;
    if !values.is_object() || values.as_object().is_some_and(|m| m.is_empty()) {
        return Err(OdxError::validation(
            "validation.console.write_values_empty",
            "write values cannot be empty",
        ));
    }
    Ok(())
}

/// Top-level fields create or write sets, for dry_run and read_back.
pub(crate) fn value_fields(method: &str, positional: &[Value]) -> Vec<String> {
    let records: Vec<&Value> = match method {
        "write" => positional.get(1).into_iter().collect(),
        "create" => match positional.first() {
            Some(Value::Array(list)) => list.iter().collect(),
            other => other.into_iter().collect(),
        },
        _ => vec![],
    };
    let mut fields: Vec<String> = Vec::new();
    for key in records
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|values| values.keys())
    {
        if is_identifier(key, false) && !fields.contains(key) {
            fields.push(key.clone());
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_classifies_known_mutations_without_confusing_ids_with_commands() {
        use crate::policy::Effect;
        use serde_json::json;
        let effect = |method, args: Value, kwargs: Value| {
            call_effect(
                method,
                args.as_array().unwrap(),
                kwargs.as_object().unwrap(),
                &[],
                0,
            )
        };
        assert_eq!(
            effect("action_confirm", json!([[3, 5]]), json!({})).unwrap(),
            Effect::Write
        );
        assert_eq!(
            effect("write", json!([[3,5],{"name":"x"}]), json!({})).unwrap(),
            Effect::Write
        );
        assert_eq!(
            effect("create", json!([]), json!({"vals_list":{"name":"x"}})).unwrap(),
            Effect::Write
        );
        assert_eq!(
            effect("unlink", json!([]), json!({"ids":[3]})).unwrap(),
            Effect::Delete
        );
        for command in [
            json!([2, 8, 0]),
            json!([3, 8, 0]),
            json!([5, 0, 0]),
            json!([6, 0, [3, 5]]),
        ] {
            assert_eq!(
                effect("write", json!([[1]]), json!({"vals":{"tags":[command]}})).unwrap(),
                Effect::Delete
            );
        }
        assert_eq!(
            effect("unlink", json!([[1, 2]]), json!({})).unwrap(),
            Effect::Delete
        );
        assert!(effect("unlink", json!([[1]]), json!({"ids":[2]})).is_err());
        assert!(
            effect(
                "write",
                json!([[1],{"name":"x"}]),
                json!({"vals":{"name":"y"}})
            )
            .is_err()
        );
        assert!(effect("write", json!([[1,2],{"tags":[[3,8,0]]}]), json!({})).is_err());
        assert!(effect("create", json!([{"tags":[[2,8,0]]}]), json!({})).is_err());
    }

    #[test]
    fn shorthand_follows_odoo_first_item_rule_at_top_level_and_in_nested_commands() {
        use serde_json::json;
        let kwargs = |vals: Value| json!({"vals": vals}).as_object().unwrap().clone();
        let vals = kwargs(json!({
            "order_line": [5.0], "tag_ids": ["5"], "child_ids": false, "name": "x", "lines": [[0, 0, {}]],
        }));
        let mut keys = shorthand_keys("write", &[json!([1])], &vals);
        keys.sort();
        assert_eq!(keys, ["child_ids", "order_line", "tag_ids"]);
        let vals = kwargs(
            json!({"sale_order_ids": [[1, 5, {"order_line": false, "note": "x"}], [0, 0, {"tag_ids": [2]}], [4, 6, 0]]}),
        );
        assert_eq!(
            nested_shorthand_keys("write", &[json!([1])], &vals),
            // New children ([0, 0, ..]) have no links to clear.
            [("sale_order_ids".to_string(), "order_line".to_string())]
        );
        assert_eq!(
            call_effect("write", &[json!([1])], &vals, &[], 1).unwrap(),
            crate::policy::Effect::Delete
        );
    }

    #[test]
    fn web_save_copy_and_unknown_methods_detect_relational_deletions() {
        use crate::policy::Effect;
        use serde_json::json;
        let effect = |method, args: Value, kwargs: Value| {
            call_effect(
                method,
                args.as_array().unwrap(),
                kwargs.as_object().unwrap(),
                &[],
                0,
            )
        };
        let spec = json!({"name":{}});
        assert_eq!(
            effect("web_save", json!([[1],{"name":"x"},spec]), json!({})).unwrap(),
            Effect::Write
        );
        assert_eq!(
            effect(
                "web_save",
                json!([[1],{"tags":[[3.0,8]]}]),
                json!({"specification":spec})
            )
            .unwrap(),
            Effect::Delete
        );
        assert!(effect("web_save", json!([[1,2],{"tags":[[3,8]]}]), json!({})).is_err());
        assert!(effect("web_save", json!([[1]]), json!({"vals":{}})).is_err());
        assert_eq!(
            effect("web_save", json!([[],{"name":"x"}]), json!({})).unwrap(),
            Effect::Write
        );
        assert!(effect("web_save", json!([[],{"tags":[[2,8]]}]), json!({})).is_err());
        assert_eq!(
            effect("copy", json!([[1]]), json!({"default":{"name":"x"}})).unwrap(),
            Effect::Write
        );
        assert!(effect("copy", json!([[1],{"tags":[[6,0,[]]]}]), json!({})).is_err());
        assert!(effect("copy", json!([[1]]), json!({"default":{"tags":[[5,0,0]]}})).is_err());
        assert_eq!(
            effect("action_custom", json!([[1],{"tags":[[2,8]]}]), json!({})).unwrap(),
            Effect::Delete
        );
        assert_eq!(
            effect(
                "action_custom",
                json!([[1]]),
                json!({"vals":{"tags":[[3.0,8]]}})
            )
            .unwrap(),
            Effect::Delete
        );
        assert!(
            effect(
                "action_custom",
                json!([[1],{"tags":[[2,8],[3,9]]}]),
                json!({})
            )
            .is_err()
        );
    }
}
