//! The copy_changes tool: queue the writes that make chosen records of one environment match another. A person approves each one.
use super::*;
use crate::{
    approval::{Handling, Submitted},
    tools::{mutations, write::Mutation},
};

/// Records per call; each one is at least one approval and an environment holds 50 pending ones.
pub(crate) const MAX_KEYS: usize = 50;
/// Rows read per side: room for duplicated keys, which are reported and never written.
const MAX_ROWS: usize = 200;
const MAX_XMLIDS: usize = 5000;

/// One write to queue: a destination record and the values it gets.
struct Change {
    key: Value,
    id: Value,
    values: Map<String, Value>,
}

/// XML IDs of a compared relation: one for a many2one, none when it is empty.
fn xmlids_of(value: &Value) -> Vec<&str> {
    match value {
        Value::String(one) => vec![one],
        Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    }
}

/// Destination value of a field, and whether it removes links (that needs a request of its own).
fn destination_value(
    kind: &str,
    from: &Value,
    to: &Value,
    ids: &HashMap<String, i64>,
) -> Result<(Value, bool), String> {
    if !is_relational(kind) {
        return Ok((from.clone(), false));
    }
    let (wanted, current) = (xmlids_of(from), xmlids_of(to));
    let removes = kind == "many2many" && current.iter().any(|x| !wanted.contains(x));
    let mut found = Vec::new();
    for xmlid in wanted {
        if kind == "many2many" && !removes && current.contains(&xmlid) {
            continue;
        }
        let id = ids
            .get(xmlid)
            .ok_or_else(|| format!("{xmlid} does not exist in env_to"))?;
        found.push(*id);
    }
    Ok(match kind {
        "many2one" => (found.pop().map_or(json!(false), |id| json!(id)), false),
        _ if removes => (json!([[6, 0, found]]), true),
        _ => (found.into_iter().map(|id| json!([4, id])).collect(), false),
    })
}

impl Core {
    pub(crate) async fn tool_copy_changes(
        self: &Arc<Self>,
        client: &ClientIdentity,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("copy_changes", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let env_from = args.str("env_from")?;
        let env_to = args.str("env_to")?;
        if env_from == env_to {
            return Err(ToolError::invalid(
                "env_from and env_to must be distinct environments",
            ));
        }
        let call_context = args.object("context")?;
        let context = Value::Object(call_context.clone());
        let model = model(&mut args)?;
        if !args.has("fields") {
            return Err(ToolError::invalid("missing fields"));
        }
        let fields = crate::tools::args::field_paths(&mut args, &[])?;
        if let Some(field) = fields.iter().find(|f| f.contains('.') || *f == "id") {
            return Err(ToolError::invalid(format!(
                "{field} cannot be copied; name fields of {model} itself"
            )));
        }
        let key = match_key(&mut args)?;
        let keys = args
            .array("keys")?
            .filter(|keys| {
                (1..=MAX_KEYS).contains(&keys.len())
                    && keys
                        .iter()
                        .all(|k| k.is_number() || k.as_str().is_some_and(|k| !k.is_empty()))
                    && keys
                        .iter()
                        .map(Value::to_string)
                        .collect::<HashSet<_>>()
                        .len()
                        == keys.len()
            })
            .ok_or_else(|| {
                ToolError::invalid(format!(
                    "keys must be 1–{MAX_KEYS} distinct key values, as compare returns them"
                ))
            })?;
        // Authorize both environments before any Odoo call.
        let from = self.target(client, &env_from, Capability::OdooRead).await?;
        let to = self.target(client, &env_to, Capability::OdooRead).await?;
        let writable = self
            .target(client, &env_to, Capability::OdooWriteRequest)
            .await?;
        require_xmlids(&key, [&from, &to])?;
        let mut up = Upstream::start();
        let (domain_from, domain_to) = if key == "xmlid" {
            let xmlids: Vec<String> = keys
                .iter()
                .filter_map(|k| k.as_str().map(String::from))
                .collect();
            let mut domains = Vec::new();
            for target in [&from, &to] {
                let ids = self
                    .xmlid_ids(client, target, &model, &xmlids, &context, &mut up)
                    .await?;
                domains.push(json!([["id", "in", ids.values().collect::<Vec<_>>()]]));
            }
            let to = domains.pop().unwrap_or_default();
            (domains.pop().unwrap_or_default(), to)
        } else {
            let domain = json!([[key, "in", keys]]);
            (domain.clone(), domain)
        };
        let query = |domain| SideQuery {
            model: &model,
            fields: &fields,
            domain,
            key: &key,
            limit: MAX_ROWS,
            offset: 0,
            context: &context,
        };
        let (query_from, query_to) = (query(&domain_from), query(&domain_to));
        let (a, b) = tokio::join!(
            self.compare_side(client, &from, &query_from),
            self.compare_side(client, &to, &query_to),
        );
        let (a, b) = (a?, b?);
        up.absorb(&a.up);
        up.absorb(&b.up);
        if a.has_more || b.has_more {
            return Err(ToolError::invalid(format!(
                "more than {MAX_ROWS} records share these keys; send fewer keys or a key that identifies one record"
            )));
        }
        let warnings: Warnings = a.warnings.iter().chain(&b.warnings).cloned().collect();
        let compared = diff(&a, &b, &fields, 0);
        let mut skipped = Vec::new();
        for wanted in &keys {
            let count = |side: &Side| side.keys.iter().flatten().filter(|k| *k == wanted).count();
            let reason = match (count(&a), count(&b)) {
                (1, 1) => continue,
                (0, _) => "not found in env_from (or archived)",
                (_, 0) => "not found in env_to (or archived); copy_changes never creates records",
                _ => "several records have this key",
            };
            skipped.push(json!({"key": wanted, "field": "*", "reason": reason}));
        }
        skipped.extend(compared.non_comparable);
        // Differences outside `keys` are possible when Odoo matches a key loosely; they were not chosen.
        let chosen: Vec<&Value> = compared
            .differences
            .iter()
            .filter(|d| d["field"] != "*" && keys.contains(&d["key"]))
            .collect();
        let kind = |field: &str| {
            b.types
                .get(field)
                .map_or(("", None), |(t, r)| (t.as_str(), r.as_deref()))
        };
        let mut related: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for d in &chosen {
            if let (t, Some(relation)) = kind(d["field"].as_str().unwrap_or_default())
                && is_relational(t)
            {
                let wanted = related.entry(relation).or_default();
                wanted.extend(xmlids_of(&d["env_a"]).into_iter().map(String::from));
            }
        }
        let mut ids = HashMap::new();
        for (relation, xmlids) in related {
            let found = self
                .xmlid_ids(client, &to, relation, &xmlids, &context, &mut up)
                .await?;
            ids.insert(relation, found);
        }
        let none = HashMap::new();
        let mut changes: Vec<Change> = Vec::new();
        let mut removals: Vec<Change> = Vec::new();
        for d in chosen {
            let field = d["field"].as_str().unwrap_or_default();
            let (t, relation) = kind(field);
            let value = if b.readonly.contains(field) {
                Err("read-only field in env_to".into())
            } else if matches!(t, "one2many" | "properties" | "properties_definition") {
                Err(format!(
                    "{t} fields are not copied; copy the related records"
                ))
            } else {
                let ids = relation.and_then(|r| ids.get(r)).unwrap_or(&none);
                destination_value(t, &d["env_a"], &d["env_b"], ids)
            };
            let (value, removes) = match value {
                Ok(value) => value,
                Err(reason) => {
                    skipped.push(json!({"key": d["key"], "field": field, "reason": reason}));
                    continue;
                }
            };
            let change = |values| Change {
                key: d["key"].clone(),
                id: d["id_b"].clone(),
                values,
            };
            if removes {
                removals.push(change(Map::from_iter([(field.to_owned(), value)])));
            } else if let Some(last) = changes.last_mut().filter(|c| c.key == d["key"]) {
                last.values.insert(field.to_owned(), value);
            } else {
                changes.push(change(Map::from_iter([(field.to_owned(), value)])));
            }
        }
        changes.append(&mut removals);
        let mut requests = Vec::new();
        let mut pending_ids = Vec::new();
        for Change { key, id, values } in changes {
            let mut entry =
                json!({"key": key, "id": id, "fields": values.keys().collect::<Vec<_>>()});
            let submitted = self
                .queue_copy(client, &writable, &model, id, values, &call_context)
                .await;
            match submitted {
                Ok(Submitted::Pending { id, expires_at }) => {
                    entry["status"] = json!("pending");
                    entry["approval_id"] = json!(id);
                    entry["expires_at"] = json!(expires_at);
                    pending_ids.push(id);
                }
                Ok(Submitted::Done(_, sent, ..)) => {
                    up.absorb(&sent);
                    entry["status"] = json!("executed");
                }
                Err(e) => {
                    entry["status"] = json!("error");
                    entry["error"] =
                        json!({"code": e.code, "message": e.message, "outcome": e.outcome});
                }
            }
            requests.push(entry);
        }
        let mut data =
            json!({"requests": requests, "skipped": skipped, "pending_ids": pending_ids});
        if !pending_ids.is_empty() {
            data["hint"] = json!(
                "The user approves or rejects each request in Odx. Call approval_status(ids=pending_ids, wait_seconds=300) to wait for the decisions."
            );
        }
        let mut meta = Map::new();
        meta.insert("criteria".into(), json!({"key": key, "relations": "xmlid"}));
        Ok(finish(data, meta, warnings, &up, format, trunc))
    }

    /// Submit one write that always waits for a person, whatever the write mode and rules allow.
    async fn queue_copy(
        self: &Arc<Self>,
        client: &ClientIdentity,
        target: &Target,
        model: &str,
        id: Value,
        values: Map<String, Value>,
        call_context: &Map<String, Value>,
    ) -> Result<Submitted, ToolError> {
        let positional = vec![json!([id]), Value::Object(values)];
        let effect = mutations::call_effect("write", &positional, &Map::new(), &[], 0)?;
        let call = Mutation {
            model: model.into(),
            method: "write".into(),
            positional,
            kwargs: Map::new(),
            call_context: call_context.clone(),
        };
        self.submit_mutation(
            client,
            target,
            call,
            effect,
            Handling {
                detach: true,
                always_ask: true,
                upload: None,
            },
        )
        .await
    }

    /// Record IDs of `model` by XML ID in one environment; the ones it lacks are left out.
    async fn xmlid_ids(
        &self,
        client: &ClientIdentity,
        target: &Target,
        model: &str,
        xmlids: &[String],
        context: &Value,
        up: &mut Upstream,
    ) -> Result<HashMap<String, i64>, ToolError> {
        let names: std::collections::BTreeSet<&str> = xmlids
            .iter()
            .filter_map(|x| x.split_once('.').map(|(_, name)| name))
            .collect();
        if names.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = self
            .read_call(
                CallSpec::read(
                    client,
                    target,
                    "ir.model.data",
                    "search_read",
                    json!([]),
                    kw(&[
                        (
                            "domain",
                            json!([["model", "=", model], ["name", "in", names]]),
                        ),
                        ("fields", json!(["module", "name", "res_id"])),
                        ("limit", json!(MAX_XMLIDS)),
                    ]),
                    context,
                ),
                up,
            )
            .await?;
        let rows = rows.as_array().ok_or_else(|| unexpected("ir.model.data"))?;
        // Modules can repeat a name: keep the exact XML IDs only.
        Ok(rows
            .iter()
            .filter_map(|row| {
                let xmlid = format!("{}.{}", row["module"].as_str()?, row["name"].as_str()?);
                Some((xmlid, row["res_id"].as_i64()?))
            })
            .filter(|(xmlid, _)| xmlids.contains(xmlid))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_added_in_place_and_removals_are_told_apart() {
        let ids = HashMap::from([("l.a".to_string(), 1), ("l.b".to_string(), 2)]);
        let value = |kind, from: Value, to: Value| destination_value(kind, &from, &to, &ids);
        let m2m = "many2many";
        assert_eq!(
            value("char", json!("x"), json!("y")),
            Ok((json!("x"), false))
        );
        assert_eq!(
            value("many2one", json!("l.b"), json!(false)),
            Ok((json!(2), false))
        );
        assert_eq!(
            value("many2one", json!(false), json!("l.b")),
            Ok((json!(false), false))
        );
        assert_eq!(
            value(m2m, json!(["l.a", "l.b"]), json!(["l.a"])),
            Ok((json!([[4, 2]]), false))
        );
        assert_eq!(
            value(m2m, json!(["l.a"]), json!(["l.b"])),
            Ok((json!([[6, 0, [1]]]), true))
        );
        assert_eq!(
            value(m2m, json!([]), json!(["l.b"])),
            Ok((json!([[6, 0, []]]), true))
        );
        assert!(
            value("many2one", json!("l.z"), json!(false))
                .unwrap_err()
                .contains("l.z")
        );
    }
}
