//! Relational field paths in read, search_read, saved views and compare. `partner_id.country_id.code` costs one
//! search_read per hop and related model, each an ordinary audited read of that model, so its rules and field
//! protection apply. Also the cached field metadata those paths and relational domains need, and XML IDs.
use crate::policed::CallSpec;
use crate::{
    clients::ClientIdentity,
    execution::{Core, Upstream},
    output::ToolError,
    tools::{
        args::{kw, valid_model},
        registry::Target,
    },
};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// Related records one hop may read for a page; beyond it the caller narrows the page.
const MAX_RELATED: usize = 10_000;
/// Ids per search_read on the related model.
const READ_CHUNK: usize = 1000;
/// How long a field's type and relation are reused. Installing a module changes them rarely and within a minute.
pub(crate) const FIELD_TTL: Duration = Duration::from_secs(60);
/// Cached fields across environments; the cache is emptied when it grows past this.
const MAX_CACHED_FIELDS: usize = 20_000;

/// Field type and relation by environment revision, Odoo session, model and field.
pub(crate) type FieldCache = std::sync::Mutex<HashMap<String, (Instant, Value)>>;

/// Requested fields split into what the model itself is asked for and the paths resolved afterwards.
pub(crate) struct Selection {
    /// Fields sent upstream: the plain ones plus the first segment of every path.
    pub(crate) upstream: Vec<String>,
    paths: Vec<Vec<String>>,
    /// First segments the caller did not ask for by themselves; removed from the rows at the end.
    helpers: Vec<String>,
}

pub(crate) fn select(fields: Vec<String>) -> Selection {
    let mut upstream: Vec<String> = Vec::new();
    let mut paths = Vec::new();
    for field in &fields {
        let segments: Vec<String> = field.split('.').map(str::to_owned).collect();
        if !upstream.contains(&segments[0]) {
            upstream.push(segments[0].clone());
        }
        if segments.len() > 1 {
            paths.push(segments);
        }
    }
    let mut helpers: Vec<String> = Vec::new();
    for path in &paths {
        if !fields.contains(&path[0]) && !helpers.contains(&path[0]) {
            helpers.push(path[0].clone());
        }
    }
    Selection {
        upstream,
        paths,
        helpers,
    }
}

/// Ids a relational value points at: [id, name] for many2one, a list of ids otherwise.
fn related_ids(value: &Value, many: bool) -> Vec<i64> {
    let items = value.as_array().map(Vec::as_slice).unwrap_or_default();
    if many {
        items.iter().filter_map(Value::as_i64).collect()
    } else {
        items.first().and_then(Value::as_i64).into_iter().collect()
    }
}

/// Add a `{code, message}` warning to meta.warnings.
pub(crate) fn warn(meta: &mut Map<String, Value>, code: &str, message: String) {
    if let Value::Array(list) = meta
        .entry("warnings")
        .or_insert_with(|| Value::Array(vec![]))
    {
        list.push(json!({"code": code, "message": message}));
    }
}

/// Odoo refused the read itself (access rights, a missing field), as opposed to an outage or an Odx rule.
fn refused(error: &ToolError) -> bool {
    error.code == "upstream_error" && error.ui_code != Some("upstream.http_status")
}

impl Core {
    /// `type` and `relation` of the given fields, from the cache when fresh. Fields Odoo does not return are absent.
    pub(crate) async fn field_types(
        &self,
        actor: Option<&str>,
        target: &Target,
        model: &str,
        fields: &[&str],
        call_context: &Value,
        upstream: &mut Upstream,
    ) -> Result<Map<String, Value>, ToolError> {
        let key = |field: &str| {
            format!(
                "{}\0{}\0{}\0{model}\0{field}",
                target.env.id, target.env.revision, target.session
            )
        };
        let mut found = Map::new();
        let mut missing = Vec::new();
        {
            let cache = self
                .field_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for field in fields {
                match cache.get(&key(field)) {
                    Some((at, value)) if at.elapsed() < FIELD_TTL => {
                        found.insert((*field).to_owned(), value.clone());
                    }
                    _ => missing.push(*field),
                }
            }
        }
        if missing.is_empty() {
            return Ok(found);
        }
        let metadata = Box::pin(self.read_call(
            CallSpec::read_as(
                actor,
                target,
                model,
                "fields_get",
                json!([]),
                kw(&[
                    ("allfields", json!(missing)),
                    ("attributes", json!(["type", "relation"])),
                ]),
                call_context,
            ),
            upstream,
        ))
        .await?;
        let mut cache = self
            .field_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.len() + missing.len() > MAX_CACHED_FIELDS {
            cache.clear();
        }
        for field in missing {
            if let Some(definition) = metadata.get(field).filter(|d| d.is_object()) {
                let value = json!({"type": definition["type"], "relation": definition["relation"]});
                cache.insert(key(field), (Instant::now(), value.clone()));
                found.insert(field.to_owned(), value);
            }
        }
        Ok(found)
    }
}

/// Reads as an MCP client: ordinary audited reads, so rules and field protection apply to every hop.
pub(crate) struct ClientReader<'a> {
    pub(crate) core: &'a Core,
    pub(crate) client: &'a ClientIdentity,
    pub(crate) target: &'a Target,
    pub(crate) context: &'a Value,
    pub(crate) upstream: &'a mut Upstream,
}
impl ClientReader<'_> {
    /// Add one `a.b.c` key per requested path to every row, then drop the helper fields. A many2one hop yields the
    /// related value or null; an x2many hop a list with one entry per related record. Related records Odoo does not
    /// let this user read come back as null with a warning, never as a failed call.
    pub(crate) async fn read_nested(
        &mut self,
        model: &str,
        rows: &mut [Value],
        selection: &Selection,
        meta: &mut Map<String, Value>,
    ) -> Result<HashSet<String>, ToolError> {
        apply(self, model, rows, selection, meta).await
    }

    /// Add `xmlid` (module.name, or null) to each row from ir.model.data, which every protocol can read.
    pub(crate) async fn add_xmlids(
        &mut self,
        model: &str,
        rows: &mut [Value],
        meta: &mut Map<String, Value>,
    ) -> Result<(), ToolError> {
        let ids: Vec<i64> = rows.iter().filter_map(|row| row["id"].as_i64()).collect();
        let mut names: HashMap<i64, String> = HashMap::new();
        for chunk in ids.chunks(READ_CHUNK) {
            let found = self
                .core
                .read_call(
                    CallSpec::read(
                        self.client,
                        self.target,
                        "ir.model.data",
                        "search_read",
                        json!([]),
                        kw(&[
                            (
                                "domain",
                                json!([["model", "=", model], ["res_id", "in", chunk]]),
                            ),
                            ("fields", json!(["module", "name", "res_id"])),
                            ("order", json!("id asc")),
                        ]),
                        self.context,
                    ),
                    self.upstream,
                )
                .await;
            match found {
                Ok(found) => {
                    for entry in found.as_array().into_iter().flatten() {
                        if let (Some(id), Some(module), Some(name)) = (
                            entry["res_id"].as_i64(),
                            entry["module"].as_str(),
                            entry["name"].as_str(),
                        ) {
                            // The oldest XML ID wins, as get_external_id does.
                            names
                                .entry(id)
                                .or_insert_with(|| format!("{module}.{name}"));
                        }
                    }
                }
                Err(error) if refused(&error) => {
                    warn(
                        meta,
                        "xmlid_unreadable",
                        format!("ir.model.data not readable: {}", error.message),
                    );
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        for row in rows.iter_mut() {
            let xmlid = row["id"]
                .as_i64()
                .and_then(|id| names.get(&id))
                .map_or(Value::Null, |name| json!(name));
            if let Some(row) = row.as_object_mut() {
                row.insert("xmlid".into(), xmlid);
            }
        }
        Ok(())
    }
}

/// The two reads a path needs, so tools (as an MCP client) and saved views (as the desktop) share one resolver.
pub(crate) trait Reader {
    /// `type` and `relation` of the given fields of `model`.
    async fn types(
        &mut self,
        model: &str,
        fields: &[&str],
    ) -> Result<Map<String, Value>, ToolError>;
    /// search_read on `model` with archived records included.
    async fn search(
        &mut self,
        model: &str,
        domain: Value,
        fields: &[String],
    ) -> Result<Value, ToolError>;
}

impl Reader for ClientReader<'_> {
    async fn types(
        &mut self,
        model: &str,
        fields: &[&str],
    ) -> Result<Map<String, Value>, ToolError> {
        self.core
            .field_types(
                Some(&self.client.client_id),
                self.target,
                model,
                fields,
                self.context,
                self.upstream,
            )
            .await
    }
    async fn search(
        &mut self,
        model: &str,
        domain: Value,
        fields: &[String],
    ) -> Result<Value, ToolError> {
        let mut context = self.context.clone();
        if let Value::Object(context) = &mut context {
            context.insert("active_test".into(), json!(false));
        }
        self.core
            .read_call(
                CallSpec::read(
                    self.client,
                    self.target,
                    model,
                    "search_read",
                    json!([]),
                    kw(&[
                        ("domain", domain),
                        ("fields", json!(fields)),
                        ("order", json!("id asc")),
                    ]),
                    &context,
                ),
                self.upstream,
            )
            .await
    }
}

/// Saved views and dashboards run through the Terminal's call path, forwarding an MCP client
/// identity when invoked via MCP.
pub(crate) struct ShellReader<'a> {
    pub(crate) core: &'a Core,
    pub(crate) environment_id: &'a str,
    pub(crate) upstream_ms: u64,
    pub(crate) client: Option<&'a ClientIdentity>,
}
impl ShellReader<'_> {
    async fn call(
        &mut self,
        model: &str,
        method: &str,
        args: Vec<Value>,
        kwargs: Map<String, Value>,
        context: Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let result = self
            .core
            .shell_call(crate::shell::ShellCall {
                environment_id: self.environment_id.to_owned(),
                model: model.to_owned(),
                method: method.to_owned(),
                args,
                kwargs,
                context,
                confirmed: false,
                client_id: self.client.map(|c| c.client_id.clone()),
                client_revision: self.client.map(|c| c.revision),
            })
            .await?;
        self.upstream_ms = self.upstream_ms.saturating_add(result.upstream_ms);
        Ok(result.data)
    }
}
impl Reader for ShellReader<'_> {
    async fn types(
        &mut self,
        model: &str,
        fields: &[&str],
    ) -> Result<Map<String, Value>, ToolError> {
        let found = self
            .call(
                model,
                "fields_get",
                vec![],
                kw(&[
                    ("allfields", json!(fields)),
                    ("attributes", json!(["type", "relation"])),
                ]),
                Map::new(),
            )
            .await?;
        Ok(found.as_object().cloned().unwrap_or_default())
    }
    async fn search(
        &mut self,
        model: &str,
        domain: Value,
        fields: &[String],
    ) -> Result<Value, ToolError> {
        self.call(
            model,
            "search_read",
            vec![domain],
            kw(&[("fields", json!(fields)), ("order", json!("id asc"))]),
            Map::from_iter([("active_test".into(), json!(false))]),
        )
        .await
    }
}

/// Resolve `selection`'s paths into `rows` and drop its helper fields; unreadable relations become warnings in meta.
/// Returns the first segments whose values may be null only because related records were unreadable or hidden.
pub(crate) async fn apply<R: Reader>(
    reader: &mut R,
    model: &str,
    rows: &mut [Value],
    selection: &Selection,
    meta: &mut Map<String, Value>,
) -> Result<HashSet<String>, ToolError> {
    let mut warnings = Vec::new();
    let incomplete = resolve_paths(reader, model, rows, &selection.paths, &mut warnings).await?;
    for row in rows.iter_mut().filter_map(Value::as_object_mut) {
        for helper in &selection.helpers {
            row.shift_remove(helper);
        }
    }
    for message in warnings {
        warn(meta, "related_unreadable", message);
    }
    Ok(incomplete)
}

/// Heads whose hop, or a deeper one, added a warning.
async fn resolve_paths<R: Reader>(
    reader: &mut R,
    model: &str,
    rows: &mut [Value],
    paths: &[Vec<String>],
    warnings: &mut Vec<String>,
) -> Result<HashSet<String>, ToolError> {
    let mut incomplete = HashSet::new();
    if paths.is_empty() || rows.is_empty() {
        return Ok(incomplete);
    }
    let mut heads: Vec<&str> = Vec::new();
    for path in paths {
        if !heads.contains(&path[0].as_str()) {
            heads.push(&path[0]);
        }
    }
    let metadata = reader.types(model, &heads).await?;
    for head in heads {
        let warned = warnings.len();
        let definition = metadata.get(head).cloned().unwrap_or(Value::Null);
        let many = match definition["type"].as_str() {
            Some("many2one") => false,
            Some("one2many" | "many2many") => true,
            _ => {
                return Err(ToolError::invalid(format!(
                    "{model}.{head} is not a many2one, one2many or many2many field; a path needs one before each dot"
                )));
            }
        };
        let relation = definition["relation"]
            .as_str()
            .filter(|relation| valid_model(relation))
            .ok_or_else(|| {
                ToolError::invalid(format!("{model}.{head} has no readable related model"))
            })?
            .to_owned();
        let tails: Vec<&[String]> = paths
            .iter()
            .filter(|path| path[0] == head)
            .map(|path| &path[1..])
            .collect();
        let mut seen = HashSet::new();
        let ids: Vec<i64> = rows
            .iter()
            .flat_map(|row| related_ids(&row[head], many))
            .filter(|id| seen.insert(*id))
            .collect();
        if ids.len() > MAX_RELATED {
            return Err(ToolError::invalid(format!(
                "{model}.{head} points at {} records on this page, over the {MAX_RELATED} limit; lower limit or narrow the domain",
                ids.len()
            )));
        }
        let mut fields = vec!["id".to_owned()];
        for tail in &tails {
            if !fields.contains(&tail[0]) {
                fields.push(tail[0].clone());
            }
        }
        let mut related: Vec<Value> = Vec::new();
        let mut unreadable = false;
        for chunk in ids.chunks(READ_CHUNK) {
            // search_read, not read: record rules leave out what this user may not see instead of failing.
            match reader
                .search(&relation, json!([["id", "in", chunk]]), &fields)
                .await
            {
                Ok(Value::Array(page)) => related.extend(page),
                Ok(_) => {}
                Err(error) if refused(&error) => {
                    warnings.push(format!(
                        "{model}.{head}: {relation} not readable, values left null: {}",
                        error.message
                    ));
                    unreadable = true;
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        let readable: HashSet<i64> = related.iter().filter_map(|r| r["id"].as_i64()).collect();
        let hidden = ids.iter().filter(|id| !readable.contains(id)).count();
        if hidden > 0 && !unreadable {
            warnings.push(format!(
                "{model}.{head}: {hidden} {relation} records not visible to this user, values left null"
            ));
        }
        let deeper: Vec<Vec<String>> = tails
            .iter()
            .filter(|tail| tail.len() > 1)
            .map(|tail| tail.to_vec())
            .collect();
        Box::pin(resolve_paths(
            reader,
            &relation,
            &mut related,
            &deeper,
            warnings,
        ))
        .await?;
        let by_id: HashMap<i64, &Value> = related
            .iter()
            .filter_map(|row| Some((row["id"].as_i64()?, row)))
            .collect();
        for row in rows.iter_mut() {
            let ids = related_ids(&row[head], many);
            let Some(row) = row.as_object_mut() else {
                continue;
            };
            for tail in &tails {
                let key = tail.join(".");
                // A field hidden by a rule or unreadable upstream is absent: null, never an error.
                let mut values = ids.iter().map(|id| {
                    by_id
                        .get(id)
                        .and_then(|related| related.get(&key))
                        .cloned()
                        .unwrap_or(Value::Null)
                });
                let value = if many {
                    Value::Array(values.collect())
                } else {
                    values.next().unwrap_or(Value::Null)
                };
                row.insert(format!("{head}.{key}"), value);
            }
        }
        if warnings.len() > warned {
            incomplete.insert(head.to_owned());
        }
    }
    Ok(incomplete)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_reads_each_head_once_and_drops_only_unrequested_helpers() {
        let selection = select(
            [
                "id",
                "partner_id",
                "partner_id.name",
                "line_ids.product_id.code",
                "line_ids.qty",
            ]
            .map(String::from)
            .to_vec(),
        );
        assert_eq!(selection.upstream, ["id", "partner_id", "line_ids"]);
        assert_eq!(selection.paths.len(), 3);
        assert_eq!(selection.helpers, ["line_ids"]);
        assert_eq!(related_ids(&json!([7, "Acme"]), false), [7]);
        assert_eq!(related_ids(&json!(false), false), Vec::<i64>::new());
        assert_eq!(related_ids(&json!([3, 4]), true), [3, 4]);
    }
}
