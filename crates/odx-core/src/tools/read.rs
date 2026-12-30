//! The read tools: whoami, search_read, read, search, search_count, fields, models, name_search.
use crate::ErrorCode;
use crate::policed::CallSpec;
use crate::{
    clients::{Capability, ClientIdentity},
    execution::{Core, Upstream},
    output::{Outcome, ToolError, ToolOutput},
    tools::{
        args::{
            Args, common, domain, field_list, field_paths, ids, kw, model, order, paged, with_id,
        },
        files::OutputKind,
        nested::{self, ClientReader, Selection},
    },
};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

impl Core {
    pub(super) async fn tool_read(
        &self,
        client: &ClientIdentity,
        name: &str,
        arguments: Value,
    ) -> Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool(name, arguments)?;
        let (format, trunc) = common(&mut args)?;
        let env_name = args.str("env")?;
        let call_context = Value::Object(args.object("context")?);
        let mut up = Upstream::start();
        let mut meta = Map::new();
        let limit = args.int("limit", 50, 1, 1000)? as usize;
        let offset = args.int("offset", 0, 0, i64::MAX)? as usize;
        let to_file = args.bool("to_file")?;
        let count = args.bool("count")?;
        let all_pages = args.bool("all_pages")?;
        let xmlid = args.bool("xmlid")?;
        if all_pages && (!to_file || args.has("limit")) {
            return Err(ToolError::invalid(
                "all_pages requires to_file=true and no limit: every match goes to the file",
            ));
        }
        // Validate before accessing environments or the network.
        let plan = match name {
            "whoami" => ReadPlan::Whoami,
            "search_read" => ReadPlan::SearchRead {
                model: model(&mut args)?,
                domain: domain(&mut args)?,
                fields: nested::select(with_id(field_paths(&mut args, &["display_name"])?)),
                order: order(&mut args, "order")?,
            },
            "read" => ReadPlan::Read {
                model: model(&mut args)?,
                ids: ids(&mut args)?,
                fields: nested::select(with_id(field_paths(&mut args, &["display_name"])?)),
            },
            "search" => ReadPlan::Search {
                model: model(&mut args)?,
                domain: domain(&mut args)?,
                order: order(&mut args, "order")?,
            },
            "search_count" => ReadPlan::Count {
                model: model(&mut args)?,
                domain: domain(&mut args)?,
            },
            "fields" => ReadPlan::Fields {
                model: model(&mut args)?,
                q: args.text("q")?.unwrap_or_default(),
                names: if args.has("names") {
                    let names = field_list(&mut args, "names", &[])?;
                    if names.len() > 1000 {
                        return Err(ToolError::invalid("names accepts at most 1000 fields"));
                    }
                    Some(names)
                } else {
                    None
                },
            },
            "models" => ReadPlan::Models {
                q: args
                    .text("q")?
                    .ok_or_else(|| ToolError::invalid("missing q"))?,
            },
            "name_search" => ReadPlan::NameSearch {
                model: model(&mut args)?,
                name: match args.raw("name") {
                    Some(Value::String(s)) => s,
                    _ => return Err(ToolError::invalid("name must be text")),
                },
                domain: domain(&mut args)?,
            },
            _ => {
                return Err(ToolError::invalid(format!("unknown tool: {name}")));
            }
        };
        let target = self.target(client, &env_name, Capability::OdooRead).await?;
        let data = match plan {
            ReadPlan::Whoami => {
                let rows = self
                    .read_call(
                        CallSpec::read(
                            client,
                            &target,
                            "res.users",
                            "read",
                            Value::Null,
                            kw(&[(
                                "fields",
                                json!(["login", "name", "company_id", "company_ids"]),
                            )]),
                            &call_context,
                        )
                        .with_args(|uid| json!([[uid]])),
                        &mut up,
                    )
                    .await?;
                let user = rows.get(0).cloned().unwrap_or(json!({}));
                let mut who = json!({"uid": user["id"], "login": user["login"], "name": user["name"],
                       "company_id": user["company_id"], "company_ids": user["company_ids"]});
                // Only what is already known: computing facts would make an identity check run plugin reads.
                let namespaced = {
                    let s = self.inner.lock().await;
                    self.cached_facts_namespaced_in(s.vault()?, &target.env.id)
                };
                if !namespaced.is_empty() {
                    who["facts"] = Value::Object(namespaced);
                }
                who
            }
            ReadPlan::SearchRead {
                model,
                domain,
                fields,
                order,
            } => {
                // all_pages walks the matches in full pages up to MAX_ALL_ROWS or MAX_ALL_BYTES; otherwise one page of `limit`.
                // In id order it continues after the last id seen, so rows added or removed meanwhile neither
                // shift nor repeat the rest, and Odoo never scans a large offset.
                let page_size = if all_pages { 1000 } else { limit };
                let by_id = all_pages && order == "id asc";
                let mut collected: Vec<Value> = Vec::new();
                let mut has_more;
                loop {
                    let (page_domain, at) = match collected.last().map(|row| &row["id"]) {
                        Some(last) if by_id => {
                            let mut keyset = vec![json!(["id", ">", last])];
                            keyset.extend(domain.as_array().cloned().unwrap_or_default());
                            (Value::Array(keyset), 0)
                        }
                        _ => (domain.clone(), offset + collected.len()),
                    };
                    let rows = self
                        .read_call(
                            CallSpec::read(
                                client,
                                &target,
                                &model,
                                "search_read",
                                json!([]),
                                kw(&[
                                    ("domain", page_domain),
                                    ("fields", json!(fields.upstream)),
                                    ("offset", json!(at)),
                                    ("limit", json!(page_size + 1)),
                                    ("order", json!(order)),
                                ]),
                                &call_context,
                            ),
                            &mut up,
                        )
                        .await?;
                    let Value::Array(mut rows) = rows else {
                        return Err(ToolError::new(
                            ErrorCode::UpstreamError,
                            "search_read did not return a list",
                            Outcome::Failed,
                        ));
                    };
                    has_more = rows.len() > page_size;
                    rows.truncate(page_size);
                    let mut reader = ClientReader {
                        core: self,
                        client,
                        target: &target,
                        context: &call_context,
                        upstream: &mut up,
                    };
                    reader
                        .read_nested(&model, &mut rows, &fields, &mut meta)
                        .await?;
                    if xmlid {
                        reader.add_xmlids(&model, &mut rows, &mut meta).await?;
                    }
                    collected.extend(rows);
                    if !all_pages
                        || !has_more
                        || collected.len() >= MAX_ALL_ROWS
                        || up.bytes >= MAX_ALL_BYTES
                    {
                        break;
                    }
                }
                let mut page = json!({"limit": page_size, "offset": offset, "returned": collected.len(), "has_more": has_more});
                if has_more {
                    page["next_offset"] = json!(offset + collected.len());
                    if count {
                        page["total"] = self
                            .read_call(
                                CallSpec::read(
                                    client,
                                    &target,
                                    &model,
                                    "search_count",
                                    json!([domain]),
                                    Map::new(),
                                    &call_context,
                                ),
                                &mut up,
                            )
                            .await?;
                    }
                } else if offset == 0 || !collected.is_empty() {
                    // The last page shows where the matches end, at no extra call.
                    page["total"] = json!(offset + collected.len());
                }
                meta.insert("page".into(), page);
                Value::Array(collected)
            }
            ReadPlan::Read { model, ids, fields } => {
                let mut rows = self
                    .read_call(
                        CallSpec::read(
                            client,
                            &target,
                            &model,
                            "read",
                            json!([ids]),
                            kw(&[("fields", json!(fields.upstream))]),
                            &call_context,
                        ),
                        &mut up,
                    )
                    .await?;
                let found: HashSet<i64> = rows
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["id"].as_i64())
                    .collect();
                let missing: Vec<i64> =
                    ids.iter().copied().filter(|i| !found.contains(i)).collect();
                if !missing.is_empty() {
                    meta.insert("missing_ids".into(), json!(missing));
                }
                if let Value::Array(rows) = &mut rows {
                    let mut reader = ClientReader {
                        core: self,
                        client,
                        target: &target,
                        context: &call_context,
                        upstream: &mut up,
                    };
                    reader.read_nested(&model, rows, &fields, &mut meta).await?;
                    if xmlid {
                        reader.add_xmlids(&model, rows, &mut meta).await?;
                    }
                }
                rows
            }
            ReadPlan::Search {
                model,
                domain,
                order,
            } => {
                let ids = self
                    .read_call(
                        CallSpec::read(
                            client,
                            &target,
                            &model,
                            "search",
                            json!([domain]),
                            kw(&[
                                ("offset", json!(offset)),
                                ("limit", json!(limit + 1)),
                                ("order", json!(order)),
                            ]),
                            &call_context,
                        ),
                        &mut up,
                    )
                    .await?;
                paged(ids, limit, offset, &mut meta)
            }
            ReadPlan::Count { model, domain } => {
                self.read_call(
                    CallSpec::read(
                        client,
                        &target,
                        &model,
                        "search_count",
                        json!([domain]),
                        Map::new(),
                        &call_context,
                    ),
                    &mut up,
                )
                .await?
            }
            ReadPlan::Fields { model, q, names } => {
                let mut kwargs = kw(&[(
                    "attributes",
                    json!([
                        "type",
                        "relation",
                        "selection",
                        "string",
                        "required",
                        "readonly",
                        "store"
                    ]),
                )]);
                if let Some(names) = names {
                    kwargs.insert("allfields".into(), json!(names));
                }
                let raw = self
                    .read_call(
                        CallSpec::read(
                            client,
                            &target,
                            &model,
                            "fields_get",
                            json!([]),
                            kwargs,
                            &call_context,
                        ),
                        &mut up,
                    )
                    .await?;
                let q = q.to_lowercase();
                let mut rows: Vec<Value> = raw
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(name, f)| {
                        q.is_empty()
                            || name.to_lowercase().contains(&q)
                            || f["string"].as_str().is_some_and(|l| l.to_lowercase().contains(&q))
                    })
                    .map(|(name, f)| json!({
                        "name": name, "type": f["type"], "relation": f.get("relation").cloned().unwrap_or(Value::Null),
                        "selection": f.get("selection").cloned().unwrap_or(Value::Null), "label": f["string"],
                        "required": f["required"], "readonly": f["readonly"], "stored": f["store"],
                    }))
                    .collect();
                rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                let rows: Vec<Value> = rows.into_iter().skip(offset).take(limit + 1).collect();
                let page = paged(Value::Array(rows), limit, offset, &mut meta);
                let hints = self
                    .plugin_model_context(&target.env.id, &[&model])
                    .await
                    .unwrap_or_default()
                    .remove(&model);
                if let Some(hints) = hints {
                    meta.insert("plugin_context".into(), hints);
                }
                page
            }
            ReadPlan::Models { q } => {
                let rows = self
                    .read_call(
                        CallSpec::read(
                            client,
                            &target,
                            "ir.model",
                            "search_read",
                            json!([]),
                            kw(&[
                                (
                                    "domain",
                                    json!(["|", ["model", "ilike", q], ["name", "ilike", q]]),
                                ),
                                ("fields", json!(["model", "name", "transient"])),
                                ("offset", json!(offset)),
                                ("limit", json!(limit + 1)),
                                ("order", json!("model asc, id asc")),
                            ]),
                            &call_context,
                        ),
                        &mut up,
                    )
                    .await?;
                let rows: Vec<Value> = rows
                    .as_array()
                    .into_iter()
                    .flatten()
                    // Transient (wizard) models keep no data; Odoo has no flag for abstract ones.
                    .map(|r| json!({"model": r["model"], "name": r["name"], "transient": r["transient"] == true}))
                    .collect();
                let page = paged(Value::Array(rows), limit, offset, &mut meta);
                let hints = self
                    .plugin_model_context(
                        &target.env.id,
                        &page
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|row| row["model"].as_str())
                            .collect::<Vec<_>>(),
                    )
                    .await
                    .unwrap_or_default();
                if !hints.is_empty() {
                    meta.insert("plugin_context_models".into(), Value::Object(hints));
                }
                page
            }
            ReadPlan::NameSearch {
                model,
                name,
                domain,
            } => {
                let pairs = self
                    .read_call(
                        CallSpec::read(
                            client,
                            &target,
                            &model,
                            "name_search", // Pass domain positionally: args in Odoo 16–18, domain in 19.
                            json!([name, domain, "ilike", limit + 1]),
                            Map::new(),
                            &call_context,
                        ),
                        &mut up,
                    )
                    .await?;
                let mut rows: Vec<Value> = pairs
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|p| json!({"id": p[0], "name": p[1]}))
                    .collect();
                let more = rows.len() > limit;
                rows.truncate(limit);
                if more {
                    let mut out = ToolOutput {
                        data: json!(null),
                        meta: Map::new(),
                        format,
                        trunc,
                    };
                    out.warn(
                        "refine_query",
                        "more matches exist; refine name or domain (name_search has no offset)",
                    );
                    meta = out.meta;
                }
                Value::Array(rows)
            }
        };
        up.write_meta(&mut meta);
        let out = ToolOutput {
            data,
            meta,
            format,
            trunc,
        };
        if to_file {
            return self.output_to_file(out, OutputKind::Tsv, name).await;
        }
        Ok(out)
    }
}

/// Rows one search_read with all_pages writes to a file; the caller continues from next_offset.
const MAX_ALL_ROWS: usize = 100_000;
/// Odoo response bytes after which all_pages stops early, since the rows stay in memory until the file is written.
const MAX_ALL_BYTES: usize = 256 * 1024 * 1024;

enum ReadPlan {
    Whoami,
    SearchRead {
        model: String,
        domain: Value,
        fields: Selection,
        order: String,
    },
    Read {
        model: String,
        ids: Vec<i64>,
        fields: Selection,
    },
    Search {
        model: String,
        domain: Value,
        order: String,
    },
    Count {
        model: String,
        domain: Value,
    },
    Fields {
        model: String,
        q: String,
        names: Option<Vec<String>>,
    },
    Models {
        q: String,
    },
    NameSearch {
        model: String,
        name: String,
        domain: Value,
    },
}
