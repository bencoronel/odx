//! Rows of a source turned into clean drafts. A bad row is reported on its own, never blocking the rest.
use super::*;
use crate::{
    config::{Stage, normalize_project, normalize_tags, validate_url},
    headers::{HeaderEntry, is_sensitive},
};

const MAX_REASON: usize = 300;

/// The drafts that can be imported, and why each other row cannot.
#[derive(Debug, Default)]
pub(super) struct SourceRows {
    pub drafts: Vec<EnvironmentSourceDraft>,
    pub skipped: Vec<SourceDiffSkipped>,
}

/// The value at `path`, `None` when the row does not send it. Odoo writes an empty field as `false`.
fn lookup_field<'a>(item: &'a Value, path: &str) -> Option<&'a Value> {
    let value = if path.starts_with('/') {
        item.pointer(path)
    } else {
        item.get(path)
    }?;
    Some(if value == &Value::Bool(false) {
        &Value::Null
    } else {
        value
    })
}

fn value_as_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Text of a mapped field: `None` when it is not mapped or not sent, empty when sent as null.
fn mapped_text(item: &Value, path: Option<&str>, field: &str) -> Result<Option<String>> {
    match path.and_then(|p| lookup_field(item, p)) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(String::new())),
        Some(v) => value_as_string(v)
            .map(Some)
            .ok_or_else(|| invalid(format!("{field} must be text"))),
    }
}

pub(super) fn parse_stage(raw: &str) -> Option<Stage> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dev" | "development" => Some(Stage::Dev),
        "test" | "testing" | "qa" => Some(Stage::Test),
        "pre" | "staging" | "preprod" => Some(Stage::Pre),
        "pro" | "prod" | "production" => Some(Stage::Pro),
        _ => None,
    }
}

fn parse_mapped_tags(val: &Value) -> Result<Vec<String>> {
    let bad = || invalid("tags must be text or a list of text");
    match val {
        Value::Null => Ok(Vec::new()),
        Value::String(s) => Ok(s.split(',').map(str::to_owned).collect()),
        Value::Array(items) => items
            .iter()
            .filter(|v| !v.is_null())
            .map(|v| value_as_string(v).ok_or_else(bad))
            .collect(),
        _ => Err(bad()),
    }
}

fn parse_mapped_headers(val: &Value) -> Result<Vec<SourceHeader>> {
    match val {
        Value::Null => Ok(Vec::new()),
        Value::Object(map) => map
            .iter()
            .map(|(name, v)| {
                let value = value_as_string(v)
                    .ok_or_else(|| invalid(format!("headers: {name} must be text")))?;
                Ok(SourceHeader {
                    name: name.clone(),
                    value,
                })
            })
            .collect(),
        Value::Array(items) => items
            .iter()
            .map(|entry| {
                let text = |key: &str| {
                    entry
                        .get(key)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(|| invalid(format!("headers: each one needs a {key}")))
                };
                Ok(SourceHeader {
                    name: text("name")?,
                    value: text("value")?,
                })
            })
            .collect(),
        _ => Err(invalid("headers must be an object or a list")),
    }
}

fn map_row(
    item: &Value,
    mapping: &EnvironmentSourceMapping,
    default_flow_id: Option<&str>,
) -> Result<EnvironmentSourceDraft> {
    let required = |path: &str, field: &str| {
        mapped_text(item, Some(path), field).map(Option::unwrap_or_default)
    };
    Ok(EnvironmentSourceDraft {
        external_key: required(&mapping.external_key, "external_key")?,
        name: required(&mapping.name, "name")?,
        url: required(&mapping.url, "url")?,
        database: required(&mapping.database, "database")?,
        login: mapped_text(item, mapping.login.as_deref(), "login")?
            .filter(|s| !s.trim().is_empty())
            .or_else(|| mapping.default_login.clone())
            .unwrap_or_default(),
        project: mapped_text(item, mapping.project.as_deref(), "project")?,
        // A stage Odx has no equivalent for says nothing about the environment: it stays unmanaged.
        stage: mapped_text(item, mapping.stage.as_deref(), "stage")?
            .filter(|s| s.trim().is_empty() || parse_stage(s).is_some()),
        tags: mapping
            .tags
            .as_deref()
            .and_then(|p| lookup_field(item, p))
            .map(parse_mapped_tags)
            .transpose()?,
        headers: mapping
            .headers
            .as_deref()
            .and_then(|p| lookup_field(item, p))
            .map(parse_mapped_headers)
            .transpose()?,
        credential_flow_id: mapped_text(
            item,
            mapping.credential_flow_id.as_deref(),
            "credential_flow_id",
        )?
        .or_else(|| default_flow_id.map(str::to_owned)),
    })
}

/// Extract drafts from a declarative JSON payload using `list_pointer` and `mapping`.
pub(super) fn map_source_json(
    body: &[u8],
    list_pointer: &str,
    mapping: &EnvironmentSourceMapping,
    default_flow_id: Option<&str>,
    plugin: &Plugin,
) -> Result<SourceRows> {
    let root: Value = serde_json::from_slice(body)
        .map_err(|_| invalid("environment source response was not valid JSON"))?;
    let list = root
        .pointer(list_pointer)
        .ok_or_else(|| invalid(format!("list_pointer {list_pointer} was not found")))?
        .as_array()
        .ok_or_else(|| {
            invalid("environment source list_pointer did not resolve to a JSON array")
        })?;
    clean_rows(
        list,
        plugin,
        |item| {
            lookup_field(item, &mapping.external_key)
                .and_then(value_as_string)
                .unwrap_or_default()
        },
        |item| map_row(item, mapping, default_flow_id),
    )
}

fn bridge_row(raw: &Value) -> Result<EnvironmentSourceDraft> {
    let row = raw
        .as_object()
        .ok_or_else(|| invalid("a draft must be an object"))?;
    for forbidden in ["secret", "password", "api_key", "apikey", "token"] {
        if row.contains_key(forbidden) {
            return Err(invalid(format!(
                "{forbidden}: environment sources cannot supply secrets, passwords or API keys"
            )));
        }
    }
    // Field by field, because a serde error does not say which one has the wrong type.
    fn field<T: DeserializeOwned>(
        row: &serde_json::Map<String, Value>,
        name: &str,
    ) -> Result<Option<T>> {
        match row.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => T::deserialize(v)
                .map(Some)
                .map_err(|_| invalid(format!("{name} has the wrong type"))),
        }
    }
    let draft = EnvironmentSourceDraft {
        external_key: field(row, "external_key")?.unwrap_or_default(),
        name: field(row, "name")?.unwrap_or_default(),
        url: field(row, "url")?.unwrap_or_default(),
        database: field(row, "database")?.unwrap_or_default(),
        login: field(row, "login")?.unwrap_or_default(),
        project: field(row, "project")?,
        stage: field(row, "stage")?,
        tags: field(row, "tags")?,
        headers: field(row, "headers")?,
        credential_flow_id: field(row, "credential_flow_id")?,
    };
    const FIELDS: [&str; 10] = [
        "external_key",
        "name",
        "url",
        "database",
        "login",
        "project",
        "stage",
        "tags",
        "headers",
        "credential_flow_id",
    ];
    match row.keys().find(|key| !FIELDS.contains(&key.as_str())) {
        Some(unknown) => Err(invalid(format!("{unknown} is not a field of a draft"))),
        None => Ok(draft),
    }
}

/// Parse raw bridge-provided drafts, refusing every row with a secret field or an unknown key.
pub(super) fn parse_bridge_source_drafts(rows: &[Value], plugin: &Plugin) -> Result<SourceRows> {
    clean_rows(
        rows,
        plugin,
        |raw| raw["external_key"].as_str().unwrap_or_default().to_owned(),
        bridge_row,
    )
}

fn clean_rows(
    rows: &[Value],
    plugin: &Plugin,
    key_of: impl Fn(&Value) -> String,
    read: impl Fn(&Value) -> Result<EnvironmentSourceDraft>,
) -> Result<SourceRows> {
    check_count(rows.len())?;
    let mut out = SourceRows::default();
    let mut seen = HashSet::new();
    for (index, row) in rows.iter().enumerate() {
        let external_key: String = key_of(row).trim().chars().take(MAX_EXTERNAL_KEY).collect();
        let draft = if !external_key.is_empty() && !seen.insert(external_key.clone()) {
            Err(invalid("external_key is repeated"))
        } else {
            read(row).and_then(|draft| clean_draft(draft, plugin))
        };
        match draft {
            Ok(draft) => out.drafts.push(draft),
            Err(err) => out.skipped.push(SourceDiffSkipped {
                external_key,
                reason: format!("row {}: {err}", index + 1)
                    .chars()
                    .take(MAX_REASON)
                    .collect(),
            }),
        }
    }
    Ok(out)
}

fn check_count(rows: usize) -> Result<()> {
    if rows > MAX_SOURCE_ENVIRONMENTS {
        return Err(invalid(format!(
            "environment source returned more than {MAX_SOURCE_ENVIRONMENTS} items"
        )));
    }
    Ok(())
}

/// Validate the drafts the user chose to import; here a bad one refuses the whole import.
pub(super) fn clean_import(
    drafts: Vec<EnvironmentSourceDraft>,
    plugin: &Plugin,
) -> Result<Vec<EnvironmentSourceDraft>> {
    check_count(drafts.len())?;
    let mut seen = HashSet::new();
    drafts
        .into_iter()
        .map(|draft| {
            let name = draft.name.clone();
            let draft =
                clean_draft(draft, plugin).map_err(|err| invalid(format!("{name}: {err}")))?;
            if !seen.insert(draft.external_key.clone()) {
                return Err(invalid(format!("{name}: external_key is repeated")));
            }
            Ok(draft)
        })
        .collect()
}

/// Validate and normalize one draft: rejects sensitive headers, bad URLs and other plugins' flows.
/// Every error names its field.
fn clean_draft(draft: EnvironmentSourceDraft, plugin: &Plugin) -> Result<EnvironmentSourceDraft> {
    let named = |field: &'static str| move |err: OdxError| invalid(format!("{field}: {err}"));
    let external_key = draft.external_key.trim().to_owned();
    if external_key.is_empty()
        || external_key.chars().count() > MAX_EXTERNAL_KEY
        || external_key.chars().any(char::is_control)
    {
        return Err(invalid(format!(
            "external_key must be 1 to {MAX_EXTERNAL_KEY} characters"
        )));
    }
    let name = clean_text(&draft.name, "name", MAX_ENV_NAME, true)?;
    let url = draft.url.trim().trim_end_matches('/').to_owned();
    validate_url(&url).map_err(named("url"))?;
    let database = clean_text(&draft.database, "database", 120, true)?;
    let login = clean_text(&draft.login, "login", 200, true)?;
    let project = draft
        .project
        .map(|p| normalize_project(Some(&p)).map(Option::unwrap_or_default))
        .transpose()
        .map_err(named("project"))?;
    let stage = draft
        .stage
        .map(|raw| match parse_stage(&raw) {
            None if !raw.trim().is_empty() => Err(invalid("stage must be dev, test, pre or pro")),
            stage => Ok(links::stage_name(stage).to_owned()),
        })
        .transpose()?;
    let tags = draft
        .tags
        .map(|tags| normalize_tags(&tags))
        .transpose()
        .map_err(named("tags"))?;
    let headers = draft
        .headers
        .map(clean_headers)
        .transpose()
        .map_err(named("headers"))?;
    let credential_flow_id = draft
        .credential_flow_id
        .map(|flow| {
            clean_flow_ref(
                Some(&flow),
                &plugin.credential_flows,
                plugin.permissions.contains(&PluginPermission::Credentials),
            )
            .map(Option::unwrap_or_default)
        })
        .transpose()?;
    Ok(EnvironmentSourceDraft {
        external_key,
        name,
        url,
        database,
        login,
        project,
        stage,
        tags,
        headers,
        credential_flow_id,
    })
}

fn clean_headers(headers: Vec<SourceHeader>) -> Result<Vec<SourceHeader>> {
    if headers.len() > MAX_SOURCE_HEADERS {
        return Err(invalid(format!("up to {MAX_SOURCE_HEADERS} are allowed")));
    }
    let headers: Vec<SourceHeader> = headers
        .into_iter()
        .map(|h| SourceHeader {
            name: h.name.trim().to_owned(),
            value: h.value,
        })
        .collect();
    if let Some(sensitive) = headers.iter().find(|h| is_sensitive(&h.name)) {
        return Err(invalid(format!(
            "environment sources cannot supply sensitive header {}",
            sensitive.name
        )));
    }
    let entries: Vec<HeaderEntry> = headers.iter().map(header_entry).collect();
    crate::headers::validate(&entries)?;
    Ok(headers)
}

pub(super) fn header_entry(header: &SourceHeader) -> HeaderEntry {
    HeaderEntry {
        name: header.name.clone(),
        value: header.value.clone(),
        enabled: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_plugin() -> Plugin {
        Plugin {
            id: "plug-1".into(),
            name: "Catalog".into(),
            description: String::new(),
            icon: "server".into(),
            html: "<p>Catalog</p>".into(),
            permissions: vec![
                PluginPermission::EnvironmentSources,
                PluginPermission::Credentials,
            ],
            models: Vec::new(),
            placements: vec![PluginPlacement::Page],
            table_views: Vec::new(),
            actions: Vec::new(),
            hosts: vec!["catalog.example.test".into()],
            tools: Vec::new(),
            environments: Vec::new(),
            credential_flows: vec![CredentialFlow {
                id: "sign-in".into(),
                label: "Sign-in".into(),
                steps: vec![CredentialStep::Browser {
                    url: "https://login.example.test/login".into(),
                    match_url: "https://{env.host}/cb*".into(),
                    capture: BrowserCapture::Query { name: "t".into() },
                    finish_url: None,
                    cancel_navigation: false,
                    save_as: None,
                    expires_in_param: None,
                }],
                apply: CredentialApply::Secret,
                browser_profile: BrowserProfile::Ephemeral,
                expires_in: None,
                timeout_secs: None,
            }],
            rule_packs: Vec::new(),
            health_checks: Vec::new(),
            environment_sources: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            environment_facts: Vec::new(),
            context_rules: Vec::new(),
            links: Vec::new(),
            events: Vec::new(),
            enabled: true,
            code_updates: false,
            author: "user".into(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn maps_every_declared_field() {
        let plugin = sample_plugin();
        let mapping = EnvironmentSourceMapping {
            external_key: "id".into(),
            name: "title".into(),
            url: "/endpoint/url".into(),
            database: "/endpoint/db".into(),
            login: Some("user".into()),
            default_login: Some("fallback@example.test".into()),
            project: Some("group".into()),
            stage: Some("tier".into()),
            tags: Some("labels".into()),
            headers: Some("extra_headers".into()),
            credential_flow_id: None,
        };
        let payload = serde_json::to_vec(&json!({
            "items": [
                {
                    "id": "inst-1",
                    "title": "Alpha Prod",
                    "endpoint": { "url": "https://alpha.example.test/", "db": "alpha_db" },
                    "user": "alice@example.test",
                    "group": "Alpha",
                    "tier": "production",
                    "labels": ["core", "eu"],
                    "extra_headers": { "Accept-Language": "en-US" }
                }
            ]
        }))
        .unwrap();
        let rows = map_source_json(&payload, "/items", &mapping, Some("sign-in"), &plugin).unwrap();
        assert_eq!(rows.skipped, []);
        assert_eq!(
            rows.drafts,
            [EnvironmentSourceDraft {
                external_key: "inst-1".into(),
                name: "Alpha Prod".into(),
                url: "https://alpha.example.test".into(),
                database: "alpha_db".into(),
                login: "alice@example.test".into(),
                project: Some("Alpha".into()),
                stage: Some("pro".into()),
                tags: Some(vec!["core".into(), "eu".into()]),
                headers: Some(vec![SourceHeader {
                    name: "Accept-Language".into(),
                    value: "en-US".into(),
                }]),
                credential_flow_id: Some("sign-in".into()),
            }]
        );
    }

    fn catalog_mapping() -> EnvironmentSourceMapping {
        serde_json::from_value(json!({
            "external_key": "id", "name": "name", "url": "url", "database": "db",
            "login": "login", "default_login": "admin", "project": "project", "stage": "stage",
            "tags": "tags", "headers": "headers", "credential_flow_id": "flow"
        }))
        .unwrap()
    }

    fn catalog_row(extra: Value) -> Value {
        let mut row =
            json!({ "id": "k", "name": "Env", "url": "https://a.example.test", "db": "db" });
        for (key, value) in extra.as_object().unwrap() {
            row[key] = value.clone();
        }
        row
    }

    fn map_rows(rows: Value, flow: Option<&str>) -> SourceRows {
        let body = serde_json::to_vec(&rows).unwrap();
        map_source_json(&body, "", &catalog_mapping(), flow, &sample_plugin()).unwrap()
    }

    #[test]
    fn a_field_not_sent_is_unmanaged_and_an_empty_one_clears() {
        let rows = map_rows(json!([catalog_row(json!({}))]), None);
        let absent = &rows.drafts[0];
        assert_eq!(absent.login, "admin");
        assert_eq!(
            (&absent.project, &absent.stage, &absent.tags),
            (&None, &None, &None)
        );
        assert_eq!(
            (&absent.headers, &absent.credential_flow_id),
            (&None, &None)
        );

        // Odoo sends `false` for an empty field.
        for empty in [json!(null), json!(""), json!(false)] {
            let rows = map_rows(
                json!([catalog_row(json!({
                    "project": empty, "stage": empty, "tags": empty, "flow": empty,
                    "headers": if empty == "" { json!({}) } else { empty.clone() }
                }))]),
                Some("sign-in"),
            );
            assert_eq!(rows.skipped, [], "{empty}");
            let cleared = &rows.drafts[0];
            assert_eq!(cleared.project.as_deref(), Some(""));
            assert_eq!(cleared.stage.as_deref(), Some(""));
            assert_eq!(cleared.tags.as_deref(), Some(&[][..]));
            assert_eq!(cleared.headers.as_deref(), Some(&[][..]));
            assert_eq!(cleared.credential_flow_id.as_deref(), Some(""));
        }

        let unknown = map_rows(json!([catalog_row(json!({ "stage": "sandbox" }))]), None);
        assert_eq!(unknown.drafts[0].stage, None);
    }

    #[test]
    fn a_bad_row_is_skipped_with_its_field_and_the_rest_come_back() {
        for (extra, field) in [
            (json!({ "id": null }), "external_key"),
            (json!({ "name": "" }), "name"),
            (json!({ "url": "nope" }), "url"),
            (json!({ "url": "https://u:p@a.example.test" }), "url"),
            (json!({ "db": ["x"] }), "database"),
            (json!({ "login": { "a": 1 } }), "login"),
            (json!({ "project": "x".repeat(81) }), "project"),
            (json!({ "tags": [{}] }), "tags"),
            (json!({ "headers": "x" }), "headers"),
            (
                json!({ "headers": { "Authorization": "Bearer x" } }),
                "headers",
            ),
            (json!({ "flow": "other" }), "credential_flow_id"),
        ] {
            let good = catalog_row(json!({ "id": "good" }));
            let rows = map_rows(json!([catalog_row(extra), good]), None);
            assert_eq!(rows.drafts.len(), 1, "{field}");
            assert_eq!(rows.drafts[0].external_key, "good");
            let reason = &rows.skipped[0].reason;
            assert!(
                reason.starts_with("row 1: ") && reason.contains(field),
                "{field}: {reason}"
            );
        }
        let repeated = map_rows(
            json!([
                catalog_row(json!({})),
                catalog_row(json!({ "name": "Two" }))
            ]),
            None,
        );
        assert_eq!(repeated.drafts[0].name, "Env");
        assert_eq!(repeated.skipped[0].external_key, "k");
        assert!(repeated.skipped[0].reason.contains("external_key"));
    }

    #[test]
    fn a_bridge_row_never_carries_a_secret_or_an_unknown_field() {
        for (key, value) in [
            ("secret", json!("hidden-value")),
            ("password", json!("hidden-value")),
            ("api_key", json!("hidden-value")),
            ("apikey", json!("hidden-value")),
            ("token", json!("hidden-value")),
            ("write_mode", json!("hidden-value")),
            ("tags", json!("hidden-value")),
            ("stage", json!("hidden-value")),
            ("credential_flow_id", json!("other-flow")),
        ] {
            let mut row = json!({
                "external_key": "k1", "name": "Bridge Env", "url": "https://b.example.test",
                "database": "db1", "login": "u@example.test"
            });
            row[key] = value;
            let rows = parse_bridge_source_drafts(&[row], &sample_plugin()).unwrap();
            assert_eq!(rows.drafts, [], "{key}");
            assert_eq!(rows.skipped[0].external_key, "k1");
            let reason = &rows.skipped[0].reason;
            assert!(reason.contains(key), "{reason}");
            assert!(!reason.contains("hidden-value"), "{reason}");
        }
    }
}
