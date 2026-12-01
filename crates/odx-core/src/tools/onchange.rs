//! The onchange tool: what a form would fill in for given values, without saving. It is an audited read of the
//! model's `onchange`, so read rules apply and field protection refuses it (its values cannot be filtered).
use crate::ErrorCode;
use crate::policed::CallSpec;
use crate::{
    clients::{Capability, ClientIdentity},
    config::Protocol,
    execution::{Core, Upstream},
    output::{ToolError, ToolOutput},
    tools::args::{Args, common, field_list, is_identifier, kw, model, record_id},
};
use serde_json::{Map, Value, json};
use std::time::Instant;

/// Odoo's major version, from the unauthenticated common.version, cached like field metadata.
async fn major_version(
    core: &Core,
    target: &crate::tools::registry::Target,
) -> Result<u32, ToolError> {
    let key = format!("\0version\0{}\0{}", target.env.id, target.env.revision);
    if let Some((at, value)) = core
        .field_cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        && at.elapsed() < crate::tools::nested::FIELD_TTL
        && let Some(major) = value.as_u64()
    {
        return Ok(major as u32);
    }
    let version = core.odoo.version(&target.env).await?.unwrap_or_default();
    let major = version
        .split(|c: char| !c.is_ascii_digit())
        .find(|part| !part.is_empty())
        .and_then(|part| part.parse::<u32>().ok())
        .ok_or_else(|| {
            ToolError::new(
                ErrorCode::IncompatibleProtocol,
                format!("cannot tell the Odoo version from {version:?}"),
                crate::output::Outcome::NotSent,
            )
        })?;
    core.field_cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, (Instant::now(), json!(major)));
    Ok(major)
}

/// Arguments of `onchange` for an Odoo major: 17+ takes field_names and a fields_spec, 16 field_name and
/// field_onchange. `fields` are the fields wanted back; every changed or given field is included.
fn onchange_kwargs(
    major: u32,
    values: &Map<String, Value>,
    changed: &[String],
    fields: &[String],
) -> Map<String, Value> {
    let mut wanted: Vec<&String> = fields.iter().collect();
    for field in values.keys().chain(changed) {
        if !wanted.contains(&field) {
            wanted.push(field);
        }
    }
    if major >= 17 {
        let spec: Map<String, Value> = wanted.iter().map(|f| ((*f).clone(), json!({}))).collect();
        kw(&[
            ("values", Value::Object(values.clone())),
            ("field_names", json!(changed)),
            ("fields_spec", Value::Object(spec)),
        ])
    } else {
        let spec: Map<String, Value> = wanted.iter().map(|f| ((*f).clone(), json!("1"))).collect();
        kw(&[
            ("values", Value::Object(values.clone())),
            ("field_name", json!(changed)),
            ("field_onchange", Value::Object(spec)),
        ])
    }
}

impl Core {
    pub(crate) async fn tool_onchange(
        &self,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("onchange", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let env_name = args.str("env")?;
        let call_context = Value::Object(args.object("context")?);
        let model = model(&mut args)?;
        let values = args.object("values")?;
        if let Some(bad) = values.keys().find(|key| !is_identifier(key, false)) {
            return Err(ToolError::invalid(format!("invalid field: {bad}")));
        }
        // [] is meaningful here (changed=[] asks for defaults), unlike in field_list.
        let mut names = |key| match args.array(key)? {
            Some(list) if list.is_empty() => Ok(vec![]),
            Some(_) => field_list(&mut args, key, &[]),
            None => Ok(vec![]),
        };
        let changed = names("changed")?;
        let fields = names("fields")?;
        if values.is_empty() && changed.is_empty() && fields.is_empty() {
            return Err(ToolError::invalid(
                "give values, changed or fields: an onchange with none of them returns nothing",
            ));
        }
        let id = if args.has("id") {
            Some(record_id(&mut args)?)
        } else {
            None
        };
        let target = self.target(client, &env_name, Capability::OdooRead).await?;
        let major = major_version(self, &target).await?;
        if major < 16 {
            return Err(ToolError::new(
                ErrorCode::IncompatibleProtocol,
                format!("onchange supports Odoo 16 and later; this server is {major}"),
                crate::output::Outcome::NotSent,
            ));
        }
        let mut kwargs = onchange_kwargs(major, &values, &changed, &fields);
        let ids = json!(id.into_iter().collect::<Vec<_>>());
        // JSON-2 names every argument; the legacy protocols take the records first.
        let positional = if target.env.protocol == Protocol::Json2 {
            kwargs.insert("ids".into(), ids);
            json!([])
        } else {
            json!([ids])
        };
        let mut up = Upstream::start();
        let mut data = self
            .read_call(
                CallSpec::read(
                    client,
                    &target,
                    &model,
                    "onchange",
                    positional,
                    kwargs,
                    &call_context,
                ),
                &mut up,
            )
            .await?;
        let mut meta = Map::new();
        // Odoo returns only what the onchange changed. A requested field it left alone keeps the value it was
        // given, or false (empty) when none was: report that, and list those fields in meta.unchanged.
        let mut unchanged = Vec::new();
        if let Some(value) = data.get_mut("value").and_then(Value::as_object_mut) {
            for field in &fields {
                if !value.contains_key(field) {
                    value.insert(
                        field.clone(),
                        values.get(field).cloned().unwrap_or(json!(false)),
                    );
                    unchanged.push(field.clone());
                }
            }
        }
        if !unchanged.is_empty() {
            meta.insert("unchanged".into(), json!(unchanged));
        }
        meta.insert("odoo_version".into(), json!(major));
        up.write_meta(&mut meta);
        Ok(ToolOutput {
            data,
            meta,
            format,
            trunc,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_follow_the_odoo_version() {
        let values = json!({"partner_id": 7}).as_object().unwrap().clone();
        let changed = vec!["partner_id".to_owned()];
        let fields = vec!["pricelist_id".to_owned()];
        let new = onchange_kwargs(17, &values, &changed, &fields);
        assert_eq!(new["field_names"], json!(["partner_id"]));
        assert_eq!(
            new["fields_spec"],
            json!({"pricelist_id": {}, "partner_id": {}})
        );
        let old = onchange_kwargs(16, &values, &changed, &fields);
        assert_eq!(old["field_name"], json!(["partner_id"]));
        assert_eq!(
            old["field_onchange"],
            json!({"pricelist_id": "1", "partner_id": "1"})
        );
    }
}
