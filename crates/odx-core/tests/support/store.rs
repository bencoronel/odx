//! `x.store`: the one simulated model that keeps what is written to it. `partner_id` is a many2one, `tag_ids` a many2many.
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, sync::Mutex};

#[derive(Default)]
pub struct Store(pub Mutex<BTreeMap<i64, Map<String, Value>>>);

fn ids(value: &Value) -> Vec<i64> {
    let list = value.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter().filter_map(Value::as_i64).collect()
}

impl Store {
    pub fn put(&self, id: i64, values: Value) {
        self.0
            .lock()
            .unwrap()
            .insert(id, values.as_object().unwrap().clone());
    }
    pub fn get(&self, id: i64) -> Value {
        self.0
            .lock()
            .unwrap()
            .get(&id)
            .map_or(Value::Null, |row| json!(row))
    }
    fn row(id: i64, stored: &Map<String, Value>, fields: &Value) -> Value {
        let mut row = Map::from_iter([("id".to_owned(), json!(id))]);
        let wanted = fields.as_array().cloned().unwrap_or_default();
        for field in wanted.iter().filter_map(Value::as_str) {
            let value = stored.get(field).cloned().unwrap_or(json!(false));
            let value = match (field, value.as_i64()) {
                ("partner_id", Some(id)) => json!([id, format!("Partner {id}")]),
                _ => value,
            };
            row.insert(field.to_owned(), value);
        }
        Value::Object(row)
    }
    pub fn respond(&self, method: &str, args: &[Value], kwargs: &Value) -> Option<Value> {
        let mut rows = self.0.lock().unwrap();
        Some(match method {
            "fields_get" => {
                json!({"name":{"type":"char"},"note":{"type":"html"},"active":{"type":"boolean"},"amount":{"type":"float"},
                "x_code":{"type":"char"},"partner_id":{"type":"many2one","relation":"res.partner"},
                "tag_ids":{"type":"many2many","relation":"x.tag"},"line_ids":{"type":"one2many","relation":"x.line"}})
            }
            "read" => {
                let fields = args.get(1).unwrap_or(&kwargs["fields"]);
                ids(&args[0])
                    .iter()
                    .filter_map(|id| rows.get(id).map(|row| Self::row(*id, row, fields)))
                    .collect()
            }
            "search_read" => {
                let domain = &kwargs["domain"];
                let archived = kwargs["context"]["active_test"] == false;
                rows.iter()
                    .filter(|(id, row)| {
                        let value = |field: &str| match field {
                            "id" => json!(id),
                            _ => row.get(field).cloned().unwrap_or(json!(false)),
                        };
                        (archived || row.get("active") != Some(&json!(false)))
                            && domain.as_array().is_none_or(|terms| {
                                terms.iter().all(|term| {
                                    let value = value(term[0].as_str().unwrap_or(""));
                                    match term[1].as_str() {
                                        Some("in") => {
                                            term[2].as_array().is_some_and(|l| l.contains(&value))
                                        }
                                        _ => value == term[2],
                                    }
                                })
                            })
                    })
                    .map(|(id, row)| Self::row(*id, row, &kwargs["fields"]))
                    .collect()
            }
            "write" => {
                for id in ids(&args[0]) {
                    let row = rows.entry(id).or_default();
                    for (field, value) in args[1].as_object().unwrap() {
                        let value = if field == "tag_ids" {
                            let mut tags = ids(row.get(field).unwrap_or(&json!([])));
                            for command in value.as_array().unwrap() {
                                let id = command[1].as_i64().unwrap_or(0);
                                match command[0].as_i64() {
                                    Some(3) => tags.retain(|tag| *tag != id),
                                    Some(4) => tags.push(id),
                                    Some(5) => tags.clear(),
                                    Some(6) => tags = ids(&command[2]),
                                    _ => {}
                                }
                            }
                            json!(tags)
                        } else {
                            value.clone()
                        };
                        row.insert(field.clone(), value);
                    }
                }
                json!(true)
            }
            "create" => {
                let list = match &args[0] {
                    Value::Array(list) => list.clone(),
                    one => vec![one.clone()],
                };
                let mut created = Vec::new();
                for values in list {
                    let id = rows.keys().max().copied().unwrap_or(0) + 1;
                    rows.insert(id, values.as_object().unwrap().clone());
                    created.push(id);
                }
                json!(created)
            }
            _ => return None,
        })
    }
}
