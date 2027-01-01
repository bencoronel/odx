//! What Odoo accepts in a call: names, field paths, domains, record IDs and x2many commands, and which methods only
//! read. Used by every layer, so it depends on none of them.
use crate::error::{OdxError, Result};
use serde_json::Value;

pub(crate) fn is_identifier(s: &str, dotted: bool) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c == '_' || (!dotted && c.is_ascii_uppercase()))
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || (dotted && c == '.'))
}
/// Technical model name such as res.partner.
pub(crate) fn valid_model(m: &str) -> bool {
    is_identifier(m, true) && !m.contains("..") && !m.ends_with('.')
}
/// Public method name: private ones (leading underscore) are never exposed.
pub(crate) fn valid_method(m: &str) -> bool {
    is_identifier(m, false) && !m.starts_with('_')
}
/// Longest relational path read and search_read resolve: partner_id.country_id.code is three segments.
pub(crate) const MAX_PATH: usize = 4;
pub(crate) fn valid_path(s: &str, max_segments: usize) -> bool {
    s.split('.').count() <= max_segments
        && s.split('.').all(|segment| is_identifier(segment, false))
}
/// A field name or a relational path such as partner_id.country_id.code.
pub(crate) fn valid_field_path(s: &str) -> bool {
    valid_path(s, MAX_PATH)
}
/// read_group groupby: field or field:granularity.
pub(crate) fn valid_groupby(spec: &str) -> bool {
    match spec.split_once(':') {
        None => is_identifier(spec, false),
        Some((f, g)) => is_identifier(f, false) && is_identifier(g, false),
    }
}
/// read_group fields: field, field:aggregate or name:aggregate(field).
pub(crate) fn valid_aggregate(spec: &str) -> bool {
    match spec.split_once(':') {
        None => is_identifier(spec, false),
        Some((name, agg)) => {
            is_identifier(name, false)
                && match agg.split_once('(') {
                    None => is_identifier(agg, false),
                    Some((func, rest)) => {
                        is_identifier(func, false)
                            && rest
                                .strip_suffix(')')
                                .is_some_and(|f| is_identifier(f, false))
                    }
                }
        }
    }
}
/// Domain items are `&`, `|`, `!` or `[field, operator, value]`; the one check for MCP calls and saved views.
pub(crate) fn validate_domain(items: &[Value]) -> std::result::Result<(), String> {
    for item in items {
        let ok = match item {
            Value::String(op) => matches!(op.as_str(), "&" | "|" | "!"),
            Value::Array(t) => {
                t.len() == 3 && t[0].as_str().is_some_and(|f| !f.is_empty()) && t[1].is_string()
            }
            _ => false,
        };
        if !ok {
            return Err(format!(
                "invalid domain item: {item}; use [field, operator, value] or '&', '|', '!'"
            ));
        }
    }
    Ok(())
}

/// Methods call treats as reads; all others are potential writes.
const READ_METHODS: [&str; 10] = [
    "check_access_rights",
    "fields_get",
    "get_external_id",
    "get_views",
    "name_search",
    "read",
    "read_group",
    "search",
    "search_count",
    "search_read",
];

pub(crate) fn is_read_method(method: &str) -> bool {
    READ_METHODS.contains(&method)
}

/// Positional `index` or named `name`; an error when missing or given both ways.
pub(crate) fn parameter<'a>(
    args: &'a [Value],
    kwargs: &'a serde_json::Map<String, Value>,
    index: usize,
    name: &str,
) -> Result<&'a Value> {
    match (args.get(index), kwargs.get(name)) {
        (Some(_), Some(_)) => Err(OdxError::validation(
            "validation.console.parameter_duplicated",
            format!("duplicate parameter: {name}"),
        )),
        (Some(value), None) | (None, Some(value)) => Ok(value),
        (None, None) => Err(OdxError::validation(
            "validation.console.parameter_required",
            format!("missing {name}"),
        )),
    }
}

/// An ID list as integers; validate_ids checks the values.
pub(crate) fn integer_ids(value: &Value) -> Result<Vec<i64>> {
    serde_json::from_value(value.clone()).map_err(|_| {
        OdxError::validation(
            "validation.console.ids_must_be_integers",
            "ids must be an integer list",
        )
    })
}
pub(crate) fn validate_ids(ids: &[i64]) -> Result<()> {
    if ids.is_empty()
        || ids.len() > 1000
        || ids.iter().any(|v| *v <= 0)
        || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
    {
        return Err(OdxError::validation(
            "validation.console.ids_invalid",
            "IDs must be unique, positive and limited to 1000",
        ));
    }
    Ok(())
}
pub(crate) fn has_relational_delete(values: &Value) -> bool {
    relational_delete_count(values) > 0
}
/// Python treats 2.0 == 2; recognize integral floats as command codes. Treat fractional codes in range as potential deletes to prevent bypasses.
pub(crate) fn command_code(value: &Value) -> Option<Option<i64>> {
    let code = value.as_f64().filter(|code| (0.0..=6.0).contains(code))?;
    Some((code.fract() == 0.0).then_some(code as i64))
}
/// x2many command list: an array containing a command array such as [1, id, {..}] or [0, 0, {..}].
pub(crate) fn is_command_list(value: &Value) -> bool {
    value.as_array().is_some_and(|a| {
        a.iter().any(|c| {
            c.as_array()
                .and_then(|c| command_code(c.first()?))
                .is_some()
        })
    })
}
pub(crate) fn relational_delete_count(values: &Value) -> usize {
    fn visit(v: &Value) -> usize {
        match v {
            Value::Array(a) => a
                .iter()
                .map(|value| {
                    if let Some((command, code)) = value
                        .as_array()
                        .and_then(|c| Some((c, command_code(c.first()?)?)))
                    {
                        usize::from(!matches!(code, Some(0 | 1 | 4)))
                            + command
                                .iter()
                                .filter(|v| v.is_object())
                                .map(visit)
                                .sum::<usize>()
                    } else {
                        visit(value)
                    }
                })
                .sum(),
            Value::Object(o) => o.values().map(visit).sum(),
            _ => 0,
        }
    }
    visit(values)
}

/// Whether writing `new` changes the stored `old` as read returns it: many2one as [id, name], empty as false.
/// x2many commands always count as a change.
pub(crate) fn differs(old: &Value, new: &Value) -> bool {
    let empty = |v: &Value| matches!(v, Value::Null | Value::Bool(false)) || v == "";
    match (old, new) {
        (_, Value::Array(_)) => true,
        (Value::Array(pair), id) if pair.len() == 2 && pair[0].is_i64() => pair[0] != *id,
        (a, b) if empty(a) && empty(b) => false,
        (Value::Number(a), Value::Number(b)) => a.as_f64() != b.as_f64(),
        (a, b) => a != b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_relational_delete_commands() {
        assert!(has_relational_delete(
            &serde_json::json!({"tag_ids":[[3,12,0]]})
        ));
        assert!(!has_relational_delete(
            &serde_json::json!({"name":"fixture"})
        ));
        assert_eq!(
            relational_delete_count(&serde_json::json!({"tag_ids":[[2,12],[3,13]]})),
            2
        );
        assert_eq!(
            relational_delete_count(&serde_json::json!({"tag_ids":[[6,0,[3,5]]]})),
            1
        );
        assert!(!has_relational_delete(&serde_json::json!({"ids":[3,5]})));
        assert!(has_relational_delete(
            &serde_json::json!({"lines":[[1,8,{"tags":[[5,0,0]]}]]})
        ));
    }

    #[test]
    fn decimal_command_codes_never_hide_deletions() {
        use serde_json::json;
        // Python equates 2.0 with 2.
        assert_eq!(
            relational_delete_count(&json!({"tags":[[2.0,8],[3.0,9],[6.0,0,[1]]]})),
            3
        );
        assert!(!has_relational_delete(
            &json!({"tags":[[4.0,8],[1.0,8,{"name":"x"}]]})
        ));
        assert!(has_relational_delete(
            &json!({"lines":[[1.0,8,{"tags":[[5.0,0,0]]}]]})
        ));
        // Treat fractional codes as potential deletes.
        assert!(has_relational_delete(&json!({"tags":[[2.5,8]]})));
    }
}
