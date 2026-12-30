//! Values a person corrects in a pending `create` or `write` before approving it.
use super::ApprovalCall;
use crate::error::{OdxError, Result};
use serde_json::{Map, Value, json};

/// Changed fields per record, in the order of the request; a `write` has one.
pub type Corrections = Vec<Map<String, Value>>;

fn invalid() -> OdxError {
    OdxError::validation(
        "validation.approval.correction_invalid",
        "only plain values the request already sends can be corrected",
    )
}

pub(super) struct Corrected {
    /// All the values the call now sends.
    pub(super) sent: Value,
    /// What the client asked for in the fields that changed.
    pub(super) asked: Value,
}

/// Put the corrections in `call`; `None` when nothing changed. Only plain values already there: the effect of the call
/// (its records, fields and x2many commands) is the one that was classified.
pub(super) fn correct(
    call: &mut ApprovalCall,
    corrections: &Corrections,
) -> Result<Option<Corrected>> {
    if corrections.iter().all(Map::is_empty) {
        return Ok(None);
    }
    let (index, name) = match call.method.as_str() {
        "write" => (1, "vals"),
        "create" => (0, "vals_list"),
        _ => return Err(invalid()),
    };
    let sent = match call.args.get_mut(index) {
        Some(sent) => sent,
        None => call.kwargs.get_mut(name).ok_or_else(invalid)?,
    };
    let records = match &mut *sent {
        Value::Array(records) => records.as_mut_slice(),
        one => std::slice::from_mut(one),
    };
    if records.len() != corrections.len() {
        return Err(invalid());
    }
    let plain = |value: &Value| !value.is_array() && !value.is_object();
    let mut asked = vec![Map::new(); records.len()];
    for ((record, corrections), asked) in records.iter_mut().zip(corrections).zip(&mut asked) {
        let record = record.as_object_mut().ok_or_else(invalid)?;
        for (field, value) in corrections {
            let current = record.get_mut(field).ok_or_else(invalid)?;
            if !plain(current) || !plain(value) {
                return Err(invalid());
            }
            if current != value {
                asked.insert(field.clone(), std::mem::replace(current, value.clone()));
            }
        }
    }
    if asked.iter().all(Map::is_empty) {
        return Ok(None);
    }
    let asked = match asked.len() {
        1 => Value::Object(asked.remove(0)),
        _ => json!(asked),
    };
    Ok(Some(Corrected {
        sent: sent.clone(),
        asked,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(method: &str, args: Value, kwargs: Value) -> ApprovalCall {
        ApprovalCall {
            environment_id: "e".into(),
            model: "res.partner".into(),
            method: method.into(),
            args,
            kwargs,
            revision: 1,
            expires_at: chrono::Utc::now(),
        }
    }
    fn fix(call: &mut ApprovalCall, corrections: Value) -> Result<Option<Corrected>> {
        correct(call, &serde_json::from_value(corrections).unwrap())
    }

    #[test]
    fn changes_only_the_named_plain_values() {
        let mut write = call(
            "write",
            json!([[1], {"name":"a","tag_ids":[[4,2]],"n":1}]),
            json!({}),
        );
        let fixed = fix(&mut write, json!([{"name":"b","n":null}]))
            .unwrap()
            .unwrap();
        assert_eq!(fixed.sent, json!({"name":"b","tag_ids":[[4,2]],"n":null}));
        assert_eq!(fixed.asked, json!({"name":"a","n":1}));
        assert_eq!(write.args, json!([[1], fixed.sent]));

        let mut named = call("write", json!([]), json!({"ids":[1],"vals":{"name":"a"}}));
        fix(&mut named, json!([{"name":"b"}])).unwrap();
        assert_eq!(named.kwargs, json!({"ids":[1],"vals":{"name":"b"}}));

        let mut create = call("create", json!([[{"name":"a"},{"name":"b"}]]), json!({}));
        let fixed = fix(&mut create, json!([{}, {"name":"c"}]))
            .unwrap()
            .unwrap();
        assert_eq!(fixed.asked, json!([{}, {"name":"b"}]));
        assert_eq!(create.args, json!([[{"name":"a"},{"name":"c"}]]));
        assert!(fix(&mut create, json!([{}, {}])).unwrap().is_none());
        assert!(
            fix(&mut create, json!([{}, {"name":"c"}]))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn refuses_whatever_would_change_the_effect_of_the_call() {
        for bad in [
            json!([{"other":"x"}]),
            json!([{"tag_ids":false}]),
            json!([{"name":[[2,1]]}]),
            json!([{"name":{"a":1}}]),
            json!([{"name":"b"}, {}]),
        ] {
            let args = json!([[1], {"name":"a","tag_ids":[[4,2]]}]);
            assert!(
                fix(&mut call("write", args, json!({})), bad.clone()).is_err(),
                "{bad}"
            );
        }
        let mut unlink = call("unlink", json!([[1]]), json!({}));
        assert!(fix(&mut unlink, json!([{"ids":2}])).is_err());
    }
}
