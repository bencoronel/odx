//! Models and fields of an environment, for the editor's pickers and table headers and totals. Read
//! like every other desktop read (`shell_call`), so rules and field protection apply.
use super::{
    FieldInfo, ModelInfo, TableColumn,
    run::{read_call, read_call_as},
};
use crate::{
    clients::ClientIdentity,
    error::{OdxError, Result},
    execution::Core,
    nested::FIELD_TTL,
};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, time::Instant};

/// Models one search returns at most.
const MAX_MODELS: u32 = 50;
/// Hard ceiling for cached field metadata entries across a session.
const MAX_FIELD_CACHE_ENTRIES: usize = 20_000;

/// The fields of a `fields_get` answer, by name.
fn field_infos(raw: &Value) -> Vec<FieldInfo> {
    raw.as_object()
        .into_iter()
        .flatten()
        .filter(|(_, f)| f.is_object())
        .map(|(name, f)| FieldInfo {
            name: name.clone(),
            label: f["string"].as_str().unwrap_or(name).to_owned(),
            field_type: f["type"].as_str().unwrap_or_default().to_owned(),
            relation: f["relation"]
                .as_str()
                .filter(|r| !r.is_empty())
                .map(str::to_owned),
            stored: f["store"] != false,
            required: f["required"] == true,
            selection: f["selection"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|pair| {
                    let value = match &pair[0] {
                        Value::String(s) => s.clone(),
                        Value::Null => return None,
                        other => other.to_string(),
                    };
                    Some((value, pair[1].as_str().unwrap_or_default().to_owned()))
                })
                .collect(),
        })
        .collect()
}

/// Headers and types of a table's fields; a path past a relation is labelled after its first field.
pub(super) fn table_columns(fields: &[String], meta: &[FieldInfo]) -> Vec<TableColumn> {
    if meta.is_empty() {
        return Vec::new();
    }
    fields
        .iter()
        .map(|path| {
            let (head, rest) = path.split_once('.').unwrap_or((path, ""));
            let found = meta.iter().find(|f| f.name == head);
            let label = found.map_or(head, |f| f.label.as_str());
            TableColumn {
                name: path.clone(),
                label: if rest.is_empty() {
                    label.to_owned()
                } else {
                    format!("{label} › {rest}")
                },
                field_type: found
                    .filter(|_| rest.is_empty())
                    .map(|f| f.field_type.clone()),
                selection: found
                    .filter(|_| rest.is_empty())
                    .map(|f| f.selection.clone())
                    .unwrap_or_default(),
            }
        })
        .collect()
}

/// Fields of a table a totals row sums: stored numbers, not ids.
fn summable<'a>(fields: &'a [String], meta: &[FieldInfo]) -> Vec<&'a str> {
    fields
        .iter()
        .map(String::as_str)
        .filter(|name| {
            *name != "id"
                && meta.iter().any(|f| {
                    f.name == *name
                        && f.stored
                        && matches!(f.field_type.as_str(), "integer" | "float" | "monetary")
                })
        })
        .collect()
}

impl Core {
    /// Models of an environment whose technical name or label contains `query` (transient ones left out).
    pub async fn dashboard_models(
        &self,
        environment_id: &str,
        query: &str,
    ) -> Result<Vec<ModelInfo>> {
        let query: String = query.trim().chars().take(100).collect();
        let mut kwargs = Map::new();
        kwargs.insert(
            "domain".into(),
            json!([
                ["transient", "=", false],
                "|",
                ["model", "ilike", query],
                ["name", "ilike", query]
            ]),
        );
        kwargs.insert("fields".into(), json!(["model", "name"]));
        kwargs.insert("limit".into(), json!(MAX_MODELS));
        kwargs.insert("order".into(), json!("model asc"));
        let res = self
            .shell_call(read_call(
                environment_id,
                "ir.model",
                "search_read",
                Vec::new(),
                kwargs,
            ))
            .await
            .map_err(|e| OdxError::Invalid(e.message))?;
        Ok(res
            .data
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                Some(ModelInfo {
                    model: r["model"].as_str()?.to_owned(),
                    name: r["name"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect())
    }

    /// Fields of a model, sorted by name; reused for a minute per environment version.
    pub async fn dashboard_fields(
        &self,
        environment_id: &str,
        model: &str,
    ) -> Result<Vec<FieldInfo>> {
        self.dashboard_fields_as(environment_id, model, None).await
    }

    pub(super) async fn dashboard_fields_as(
        &self,
        environment_id: &str,
        model: &str,
        client: Option<&ClientIdentity>,
    ) -> Result<Vec<FieldInfo>> {
        let (env_id, revision) = {
            let s = self.inner.lock().await;
            let env = s.vault()?.data().environment(environment_id)?;
            (env.id.clone(), env.revision)
        };
        let key = format!("dashboard-fields\0{env_id}\0{revision}\0{model}");
        let cached = self
            .field_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .filter(|(at, _)| at.elapsed() < FIELD_TTL)
            .map(|(_, raw)| raw.clone());
        let raw = match cached {
            Some(raw) => raw,
            None => {
                let mut kwargs = Map::new();
                kwargs.insert(
                    "attributes".into(),
                    json!([
                        "string",
                        "type",
                        "relation",
                        "store",
                        "required",
                        "selection"
                    ]),
                );
                // Widgets that ask at once share one request.
                let res = self
                    .dashboard_read_call(read_call_as(
                        &env_id,
                        model,
                        "fields_get",
                        Vec::new(),
                        kwargs,
                        client,
                    ))
                    .await
                    .map_err(|e| OdxError::Invalid(e.message))?;
                let mut cache = self
                    .field_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                cache.retain(|_, (at, _)| at.elapsed() < FIELD_TTL);
                if cache.len() >= MAX_FIELD_CACHE_ENTRIES {
                    cache.clear();
                }
                cache.insert(key, (Instant::now(), res.data.clone()));
                res.data
            }
        };
        let mut fields = field_infos(&raw);
        fields.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(fields)
    }

    /// The sum of each summable field over every record the (bound) domain matches; `None` when
    /// there is nothing to sum or Odoo refuses. `expanded`: the domain, placeholders expanded.
    pub(super) async fn table_totals(
        &self,
        environment_id: &str,
        model: &str,
        expanded: Value,
        fields: &[String],
        meta: &[FieldInfo],
        client: Option<&ClientIdentity>,
    ) -> Option<BTreeMap<String, f64>> {
        let names = summable(fields, meta);
        if names.is_empty() {
            return None;
        }
        let mut kwargs = Map::new();
        kwargs.insert("domain".into(), expanded);
        let aggregates: Vec<String> = names.iter().map(|n| format!("{n}:sum")).collect();
        kwargs.insert("fields".into(), json!(aggregates));
        kwargs.insert("groupby".into(), json!([]));
        kwargs.insert("lazy".into(), json!(false));
        let res = self
            .shell_call(read_call_as(
                environment_id,
                model,
                "read_group",
                Vec::new(),
                kwargs,
                client,
            ))
            .await
            .ok()?;
        let row = res.data.as_array()?.first()?.as_object()?.clone();
        Some(
            names
                .into_iter()
                .map(|n| (n.to_owned(), super::run::extract_number(&row, n)))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_give_headers_types_and_what_totals_sum() {
        let meta = field_infos(&json!({
            "partner_id": {"string": "Customer", "type": "many2one", "relation": "res.partner", "store": true},
            "amount_total": {"string": "Total", "type": "monetary", "store": true},
            "margin_pct": {"string": "Margin %", "type": "float", "store": false},
            "id": {"string": "ID", "type": "integer", "store": true},
            "state": {"string": "Status", "type": "selection", "store": true, "selection": [["draft", "Quotation"], ["sale", "Sales Order"]]}
        }));
        let fields: Vec<String> = [
            "partner_id.name",
            "amount_total",
            "margin_pct",
            "id",
            "gone",
            "state",
        ]
        .map(String::from)
        .to_vec();
        let cols = table_columns(&fields, &meta);
        assert_eq!(cols[0].label, "Customer › name");
        assert_eq!(cols[0].field_type, None);
        assert_eq!(
            (cols[1].label.as_str(), cols[1].field_type.as_deref()),
            ("Total", Some("monetary"))
        );
        assert_eq!(cols[4].label, "gone");
        assert_eq!(
            cols[5].selection,
            [
                ("draft".into(), "Quotation".into()),
                ("sale".into(), "Sales Order".into())
            ]
        );
        assert!(cols[1].selection.is_empty());
        assert_eq!(summable(&fields, &meta), ["amount_total"]);
        assert!(table_columns(&fields, &[]).is_empty());
    }
}
