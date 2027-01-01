//! External links declared by plugins: strict URL templates shown per environment, in Ctrl+K and
//! under Terminal tables. Links never allow secrets, and rendering/validation lives here in one place.
use super::*;
use crate::config::Environment;

pub const MAX_PLUGIN_LINKS: usize = 20;
pub const MAX_LINK_URL: usize = 512;
pub const MAX_LINK_LABEL: usize = 80;
pub const MAX_LINK_ID: usize = 40;
/// Cap of a rendered link, matching what the window accepts to open externally.
const MAX_RENDERED_LINK_URL: usize = 2048;

/// One external link declared in a plugin manifest, as a URL template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginLink {
    /// Stable identifier (1 to 40 ASCII letters, digits, _ or -), unique within the plugin.
    pub id: String,
    /// Human label shown on the button or command palette entry.
    pub label: String,
    /// Optional Odx icon name (up to 20 lowercase letters).
    #[serde(default)]
    pub icon: String,
    /// URL template: `https://`, loopback `http://`, or `{env.url}`; no secrets.
    pub url: String,
    /// Optional Odoo model: when set, the link appears under Terminal tables of this model and may
    /// use `{model}` and `{id}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub model: Option<String>,
}

/// A declared link with every placeholder rendered for one environment (and optionally one record).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ResolvedPluginLink {
    pub plugin_id: String,
    pub plugin_name: String,
    pub link_id: String,
    pub label: String,
    pub icon: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplatePart<'a> {
    Literal(&'a str),
    EnvUrl,
    EnvHost,
    EnvDatabase,
    EnvName,
    EnvStage,
    EnvTags,
    Fact(&'a str),
    Model,
    Id,
}

fn parse_link_template<'a>(
    template: &'a str,
    has_model: bool,
) -> std::result::Result<Vec<TemplatePart<'a>>, String> {
    let mut parts = Vec::new();
    let mut rest = template;
    while !rest.is_empty() {
        let open = rest.find('{');
        let close = rest.find('}');
        match (open, close) {
            (None, None) => {
                parts.push(TemplatePart::Literal(rest));
                break;
            }
            (None, Some(_)) => return Err("unmatched } in URL template".into()),
            (Some(o), Some(c)) if c < o => return Err("unmatched } in URL template".into()),
            (Some(o), _) => {
                if o > 0 {
                    parts.push(TemplatePart::Literal(&rest[..o]));
                }
                let after = &rest[o + 1..];
                if after.starts_with('{') {
                    return Err("links never allow secrets".into());
                }
                let end = after
                    .find('}')
                    .ok_or_else(|| "unclosed {placeholder} in URL template".to_string())?;
                let tag = &after[..end];
                let part = match tag {
                    "env.url" => TemplatePart::EnvUrl,
                    "env.host" => TemplatePart::EnvHost,
                    "env.database" => TemplatePart::EnvDatabase,
                    "env.name" => TemplatePart::EnvName,
                    "env.stage" => TemplatePart::EnvStage,
                    "env.tags" => TemplatePart::EnvTags,
                    "model" if has_model => TemplatePart::Model,
                    "model" => {
                        return Err("{model} is only allowed on a link with a model".into());
                    }
                    "id" if has_model => TemplatePart::Id,
                    "id" => return Err("{id} is only allowed on a link with a model".into()),
                    _ => {
                        if let Some(key) = tag.strip_prefix("fact:") {
                            if !valid_id(key) {
                                return Err(format!(
                                    "invalid fact placeholder {{{tag}}}: keys are 1 to {MAX_FACT_KEY_CHARS} letters, digits, _ or -"
                                ));
                            }
                            TemplatePart::Fact(key)
                        } else if tag.starts_with("secret") {
                            return Err("links never allow secrets".into());
                        } else {
                            return Err(format!(
                                "unknown placeholder {{{tag}}}; use {{env.url}}, {{env.host}}, {{env.database}}, {{env.name}}, {{env.stage}}, {{env.tags}}, {{fact:KEY}} or, on model links, {{model}} and {{id}}"
                            ));
                        }
                    }
                };
                parts.push(part);
                rest = &after[end + 1..];
            }
        }
    }
    Ok(parts)
}

/// Percent-encode a substituted value for path or query safety (RFC 3986 unreserved characters stay).
pub(super) fn url_encode(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

pub(super) fn stage_name(stage: Option<crate::config::Stage>) -> &'static str {
    match stage {
        Some(crate::config::Stage::Dev) => "dev",
        Some(crate::config::Stage::Test) => "test",
        Some(crate::config::Stage::Pre) => "pre",
        Some(crate::config::Stage::Pro) => "pro",
        None => "",
    }
}

/// The one check every link passes, on save (rendered with sample values) and when shown: `https`,
/// loopback `http`, or `http` to the environment's own host when the template starts with `{env.url}`.
fn validate_final_url(url: &str, template: &str, env_url: &str) -> std::result::Result<(), String> {
    if url.is_empty()
        || url.len() > MAX_RENDERED_LINK_URL
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("must be a single-line URL up to 2048 characters".into());
    }
    let parsed = url::Url::parse(url).map_err(|_| "is not a valid URL".to_string())?;
    let own_host = || {
        template.starts_with("{env.url}")
            && url::Url::parse(env_url).is_ok_and(|env| env.host_str() == parsed.host_str())
    };
    let loopback = || matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    // The window only opens URLs written with `//`, which the parser does not require.
    let written_in_full = url[parsed.scheme().len()..].starts_with("://");
    match parsed.scheme() {
        "https" if written_in_full => Ok(()),
        "http" if written_in_full && (loopback() || own_host()) => Ok(()),
        "http" => Err("http is only allowed for localhost, 127.0.0.1, [::1] and {env.url}".into()),
        _ => Err("must start with https://, a loopback http:// URL or {env.url}".into()),
    }
}

fn validate_link_url_template(url: &str, link_id: &str, has_model: bool) -> Result<()> {
    let fail = |message: String| invalid(format!("link {link_id}: {message}"));
    if url.is_empty() || url.chars().count() > MAX_LINK_URL {
        return Err(fail(format!("url must be 1 to {MAX_LINK_URL} characters")));
    }
    let parts = parse_link_template(url, has_model).map_err(fail)?;
    // Sample-render the template so static errors (scheme, missing host, bad port...) fail on save.
    const SAMPLE_ENV: &str = "https://example.test";
    let mut sample = String::new();
    for part in parts {
        match part {
            TemplatePart::Literal(text) => sample.push_str(text),
            TemplatePart::EnvUrl => sample.push_str(SAMPLE_ENV),
            TemplatePart::EnvHost => sample.push_str("example.test"),
            TemplatePart::EnvDatabase => sample.push_str("db"),
            TemplatePart::EnvName => sample.push_str("Name"),
            TemplatePart::EnvStage => sample.push_str("pro"),
            TemplatePart::EnvTags => sample.push_str("a%2Cb"),
            TemplatePart::Fact(_) => sample.push_str("value"),
            TemplatePart::Model => sample.push_str("res.partner"),
            TemplatePart::Id => sample.push('1'),
        }
    }
    validate_final_url(&sample, url, SAMPLE_ENV).map_err(fail)
}

/// Validate and normalize `links` in a plugin draft.
pub(super) fn clean_plugin_links(links: &[PluginLink]) -> Result<Vec<PluginLink>> {
    if links.len() > MAX_PLUGIN_LINKS {
        return Err(invalid(format!(
            "a plugin declares up to {MAX_PLUGIN_LINKS} links"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    links
        .iter()
        .map(|link| {
            let id = link.id.trim();
            if !valid_id(id) || !seen.insert(id.to_owned()) {
                return Err(invalid(format!(
                    "link ids are 1 to {MAX_LINK_ID} ASCII letters, digits, _ or -, each used once"
                )));
            }
            let label = clean_text(&link.label, "link label", MAX_LINK_LABEL, true)?;
            let icon = link.icon.trim();
            if icon.chars().count() > 20 || !icon.chars().all(|c| c.is_ascii_lowercase()) {
                return Err(invalid(format!(
                    "link {id}: icon must be an Odx icon name (lowercase letters)"
                )));
            }
            let model = link
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty());
            if model.is_some_and(|m| !crate::odoo::vocabulary::valid_model(m)) {
                return Err(invalid(format!(
                    "link {id}: model must be a technical model name"
                )));
            }
            validate_link_url_template(&link.url, id, model.is_some())?;
            Ok(PluginLink {
                id: id.to_owned(),
                label,
                icon: icon.to_owned(),
                url: link.url.clone(),
                model: model.map(str::to_owned),
            })
        })
        .collect()
}

/// Render a link's URL template for `env` and optional `(model, id)` record.
///
/// Template substitutions:
/// - `{env.url}` and `{env.host}` substitute the URL and host directly.
/// - `{env.database}`, `{env.name}`, `{env.stage}`, `{env.tags}`, `{fact:KEY}`, `{model}` and
///   `{id}` are percent-encoded. `{env.tags}` is the sorted tags joined with `,`; an unset stage
///   is empty.
/// - `{fact:KEY}` takes the fact of `plugin_id`, else the one of the first other plugin by id. A
///   missing or empty fact returns `Ok(None)` so a link is never shown with a broken placeholder.
/// - A model link only renders when `record` matches its model (`Ok(None)` otherwise).
///
/// The final URL is parsed and limited to `https`, loopback `http` or the environment's own `http` host.
pub fn render_plugin_link(
    link: &PluginLink,
    plugin_id: &str,
    env: &Environment,
    facts: &[EnvironmentFactValue],
    record: Option<(&str, i64)>,
) -> Result<Option<String>> {
    let has_model = link.model.is_some();
    if let Some(model) = &link.model
        && record.is_none_or(|(record_model, _)| record_model != model)
    {
        return Ok(None);
    }
    let parts = parse_link_template(&link.url, has_model)
        .map_err(|message| invalid(format!("link {}: {message}", link.id)))?;
    let mut out = String::with_capacity(link.url.len());
    for part in parts {
        match part {
            TemplatePart::Literal(text) => out.push_str(text),
            TemplatePart::EnvUrl => out.push_str(env.url.trim_end_matches('/')),
            TemplatePart::EnvHost => out.push_str(&credentials::env_host_authority(&env.url)),
            TemplatePart::EnvDatabase => out.push_str(&url_encode(&env.database)),
            TemplatePart::EnvName => out.push_str(&url_encode(&env.name)),
            TemplatePart::EnvStage => out.push_str(&url_encode(stage_name(env.stage))),
            TemplatePart::EnvTags => {
                let mut tags = env.tags.clone();
                tags.sort();
                out.push_str(&url_encode(&tags.join(",")));
            }
            TemplatePart::Fact(key) => {
                let Some(fact) = facts
                    .iter()
                    .filter(|fact| fact.key == key && !fact.value.is_empty())
                    .min_by_key(|fact| (fact.plugin_id != plugin_id, &fact.plugin_id))
                else {
                    return Ok(None);
                };
                out.push_str(&url_encode(&fact.value));
            }
            TemplatePart::Model => {
                let Some((model, _)) = record else {
                    return Ok(None);
                };
                out.push_str(&url_encode(model));
            }
            TemplatePart::Id => {
                let Some((_, id)) = record else {
                    return Ok(None);
                };
                out.push_str(&url_encode(&id.to_string()));
            }
        }
    }
    validate_final_url(&out, &link.url, &env.url)
        .map_err(|message| invalid(format!("link {}: {message}", link.id)))?;
    Ok(Some(out))
}

impl Core {
    fn resolve_links_for(
        &self,
        plugins: &[Plugin],
        env: &Environment,
        facts: &[EnvironmentFactValue],
        record: Option<(&str, i64)>,
        environment_links_only: bool,
    ) -> Vec<ResolvedPluginLink> {
        let mut out = Vec::new();
        for plugin in plugins {
            if plugin.links.is_empty() || !plugin.active_in(&env.id) {
                continue;
            }
            for link in &plugin.links {
                if environment_links_only {
                    if link.model.is_some() {
                        continue;
                    }
                } else if let Some(model) = &link.model
                    && record.is_none_or(|(m, _)| m != model)
                {
                    continue;
                }
                // One unrenderable link (e.g. an invalid environment URL or a malformed template)
                // must never hide valid links on this or other environments; log it for the plugin.
                let url = match render_plugin_link(link, &plugin.id, env, facts, record) {
                    Ok(Some(url)) => url,
                    Ok(None) => continue,
                    Err(err) => {
                        self.plugin_log(&plugin.id, "warn", &format!("link {}: {err}", link.id));
                        continue;
                    }
                };
                out.push(ResolvedPluginLink {
                    plugin_id: plugin.id.clone(),
                    plugin_name: plugin.name.clone(),
                    link_id: link.id.clone(),
                    label: link.label.clone(),
                    icon: link.icon.clone(),
                    url,
                    model: link.model.clone(),
                });
            }
        }
        out
    }

    /// Resolved links for one environment. Environment-level links (`model` unset) always resolve;
    /// with `record` as `(model, id)`, links declared for that model also render with the record.
    /// Only enabled plugins whose `environments` scope covers `env_id` contribute.
    pub async fn resolve_plugin_links(
        &self,
        env_id: &str,
        record: Option<(&str, i64)>,
    ) -> Result<Vec<ResolvedPluginLink>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let env = v.data().environment(env_id)?;
        let plugins = plugins_in(v)?;
        let facts = self.cached_facts_in(v, env_id);
        Ok(self.resolve_links_for(&plugins, env, &facts, record, false))
    }

    /// Environment-level resolved links (`model` unset) for every environment, keyed by id.
    pub async fn resolve_all_plugin_links(
        &self,
    ) -> Result<BTreeMap<String, Vec<ResolvedPluginLink>>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let plugins = plugins_in(v)?;
        let mut out = BTreeMap::new();
        if !plugins
            .iter()
            .any(|p| p.enabled && p.links.iter().any(|link| link.model.is_none()))
        {
            return Ok(out);
        }
        for env in &v.data().environments {
            let facts = self.cached_facts_in(v, &env.id);
            let links = self.resolve_links_for(&plugins, env, &facts, None, true);
            if !links.is_empty() {
                out.insert(env.id.clone(), links);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn link(value: Value) -> PluginLink {
        serde_json::from_value(value).unwrap()
    }

    fn env_link(url: &str) -> PluginLink {
        link(json!({"id": "ops", "label": "Ops", "url": url}))
    }

    fn record_link(url: &str) -> PluginLink {
        link(json!({"id": "partner", "label": "Partner", "url": url, "model": "res.partner"}))
    }

    fn sample_env() -> Environment {
        Environment {
            id: "env-1".into(),
            name: "Prod Server".into(),
            url: "https://erp.example.test:8443/".into(),
            database: "prod_db".into(),
            tags: vec!["zeta".into(), "alpha".into()],
            stage: Some(crate::config::Stage::Pro),
            ..Default::default()
        }
    }

    fn fact(key: &str, value: &str) -> EnvironmentFactValue {
        EnvironmentFactValue {
            plugin_id: "other".into(),
            plugin_name: "Metadata".into(),
            key: key.into(),
            label: key.into(),
            value: value.into(),
            computed_at: Utc::now(),
        }
    }

    #[test]
    fn validates_ids_labels_icons_models_and_limits() {
        let links = clean_plugin_links(&[
            link(json!({"id": "ops", "label": " Ops ", "icon": "globe", "url": "https://ops.example.test/{env.database}"})),
            record_link("https://ops.example.test/{model}/{id}"),
        ])
        .unwrap();
        assert_eq!(links[0].label, "Ops");
        assert_eq!(links[0].icon, "globe");
        assert_eq!(links[1].model.as_deref(), Some("res.partner"));

        // Duplicate or malformed ids.
        for bad in [
            json!({"id": "", "label": "X", "url": "https://example.test"}),
            json!({"id": "bad id", "label": "X", "url": "https://example.test"}),
            json!({"id": "a".repeat(MAX_LINK_ID + 1), "label": "X", "url": "https://example.test"}),
        ] {
            assert!(clean_plugin_links(&[link(bad)]).is_err());
        }
        assert!(
            clean_plugin_links(&[
                link(json!({"id": "same", "label": "A", "url": "https://example.test"})),
                link(json!({"id": "same", "label": "B", "url": "https://example.test"})),
            ])
            .is_err()
        );

        // Labels and icons.
        assert!(
            clean_plugin_links(&[link(
                json!({"id": "a", "label": "", "url": "https://example.test"})
            )])
            .is_err()
        );
        assert!(
            clean_plugin_links(&[link(json!({"id": "a", "label": "x".repeat(MAX_LINK_LABEL + 1), "url": "https://example.test"}))])
                .is_err()
        );
        for icon in ["Globe", "bad icon", "a1", "x".repeat(21).as_str()] {
            assert!(
                clean_plugin_links(&[link(
                    json!({"id": "a", "label": "A", "icon": icon, "url": "https://example.test"})
                )])
                .is_err(),
                "{icon}"
            );
        }
        assert!(
            clean_plugin_links(&[link(
                json!({"id": "a", "label": "A", "icon": "", "url": "https://example.test"})
            )])
            .is_ok()
        );

        // Models and count limits.
        assert!(
            clean_plugin_links(&[link(json!({"id": "a", "label": "A", "url": "https://example.test", "model": "bad model"}))])
                .is_err()
        );
        let too_many: Vec<PluginLink> = (0..=MAX_PLUGIN_LINKS)
            .map(|i| {
                link(json!({"id": format!("l{i}"), "label": "L", "url": "https://example.test"}))
            })
            .collect();
        assert!(clean_plugin_links(&too_many).is_err());
    }

    #[test]
    fn validates_url_templates_strictly_and_rejects_secrets() {
        for ok in [
            "https://ops.example.test/instances/{env.database}",
            "HTTPS://ops.example.test/x",
            "http://localhost:8069/web",
            "http://127.0.0.1:8069/web",
            "http://[::1]:8069/web",
            "{env.url}/web",
            "https://ops.example.test/?v={fact:version}&n={env.name}",
        ] {
            assert!(clean_plugin_links(&[env_link(ok)]).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "ftp://example.test/x",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,hi",
            "http://example.test/x",
            "http://localhost.example.test/x",
            "http://127.0.0.1.example.test/x",
            "http://localhost{env.database}/x",
            "http://localhost@example.test/x",
            "http://{env.host}/x",
            "HTTP://example.test/x",
            "https:example.test/x",
            "http:localhost/x",
            "//example.test/x",
            "/web",
            "{env.host}/x",
            "{env.database}://example.test/x",
            "{fact:url}",
            " https://example.test/x",
            "https://example.test/{SECRET:TOKEN}",
            "https://",
            "https://example.test/a b",
            "https://example.test/a\nb",
            "https://example.test/{env.login}",
            "https://example.test/{unknown}",
            "https://example.test/{fact:}",
            "https://example.test/{fact:has space}",
            "https://example.test/{fact:}",
            "https://example.test/{{secret:TOKEN}}",
            "https://example.test/{secret:TOKEN}",
            "https://example.test/{secretTOKEN}",
            "https://example.test/unmatched}",
            "https://example.test/unclosed{env.name",
            "https://example.test/{model}/{id}",
        ] {
            assert!(clean_plugin_links(&[env_link(bad)]).is_err(), "{bad}");
        }
        let too_long = format!("https://example.test/{}", "a".repeat(MAX_LINK_URL));
        assert!(clean_plugin_links(&[env_link(&too_long)]).is_err());
        assert!(
            clean_plugin_links(&[env_link("https://example.test/{model}/{id}")]).is_err(),
            "model placeholders need a model on the link"
        );
        assert!(
            clean_plugin_links(&[record_link("https://ops.example.test/{model}/{id}")]).is_ok(),
            "model links may use model and id"
        );
    }

    #[test]
    fn renders_env_fact_and_record_placeholders_with_encoding() {
        let env = sample_env();
        let facts = [fact("version", "17.0"), fact("label", "Main & Co")];

        let rendered = render_plugin_link(
            &env_link(
                "https://ops.example.test/instances/{env.database}?name={env.name}&stage={env.stage}&tags={env.tags}&host={env.host}&v={fact:version}&label={fact:label}",
            ),
            "own",
            &env,
            &facts,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            rendered,
            "https://ops.example.test/instances/prod_db?name=Prod%20Server&stage=pro&tags=alpha%2Czeta&host=erp.example.test:8443&v=17.0&label=Main%20%26%20Co"
        );

        // {env.url} replaces the env URL directly (trailing slash trimmed followed by the path).
        let from_env_url = render_plugin_link(
            &env_link("{env.url}/web?db={env.database}"),
            "own",
            &env,
            &[],
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(from_env_url, "https://erp.example.test:8443/web?db=prod_db");

        // Loopback env URLs are allowed; an empty stage renders empty.
        let local = Environment {
            url: "http://127.0.0.1:8069".into(),
            stage: None,
            tags: Vec::new(),
            ..sample_env()
        };
        let loopback = render_plugin_link(
            &env_link("{env.url}/web?stage={env.stage}&tags={env.tags}"),
            "own",
            &local,
            &[],
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(loopback, "http://127.0.0.1:8069/web?stage=&tags=");

        // Missing facts hide the link rather than leaving a placeholder.
        assert_eq!(
            render_plugin_link(
                &env_link("https://ops.example.test/?v={fact:missing}"),
                "own",
                &env,
                &facts,
                None
            )
            .unwrap(),
            None
        );

        // An empty fact is like a missing one, also when another plugin has the same key.
        let version = env_link("https://ops.example.test/?v={fact:version}");
        assert_eq!(
            render_plugin_link(&version, "own", &env, &[fact("version", "")], None).unwrap(),
            None
        );
        // The plugin's own fact wins, then the first other plugin by id.
        let from = |plugin: &str, value: &str| EnvironmentFactValue {
            plugin_id: plugin.into(),
            ..fact("version", value)
        };
        for (facts, wanted) in [
            (vec![from("b", "2"), from("a", "1"), from("own", "3")], "3"),
            (vec![from("b", "2"), from("a", "1")], "1"),
        ] {
            assert_eq!(
                render_plugin_link(&version, "own", &env, &facts, None).unwrap(),
                Some(format!("https://ops.example.test/?v={wanted}"))
            );
        }

        // Record links only render for their model, and encode model/id.
        let rec = record_link("https://ops.example.test/{model}/{id}?m={model}&db={env.database}");
        assert_eq!(
            render_plugin_link(&rec, "own", &env, &[], Some(("res.partner", 42)))
                .unwrap()
                .as_deref(),
            Some("https://ops.example.test/res.partner/42?m=res.partner&db=prod_db")
        );
        assert_eq!(
            render_plugin_link(&rec, "own", &env, &[], Some(("sale.order", 42))).unwrap(),
            None
        );
        assert_eq!(
            render_plugin_link(&rec, "own", &env, &[], None).unwrap(),
            None
        );

        // Environment links can never use record placeholders.
        assert!(
            render_plugin_link(
                &env_link("https://ops.example.test/{id}"),
                "own",
                &env,
                &[],
                Some(("res.partner", 2))
            )
            .is_err()
        );
    }

    #[test]
    fn plain_http_is_only_for_the_environments_own_host() {
        let env = Environment {
            url: "http://erp.example.test:8069".into(),
            ..sample_env()
        };
        let render = |url: &str| render_plugin_link(&env_link(url), "own", &env, &[], None);
        assert_eq!(
            render("{env.url}/web").unwrap().as_deref(),
            Some("http://erp.example.test:8069/web")
        );
        for bad in [
            "{env.url}.evil.test/web",
            "{env.url}@evil.test/web",
            "http://{env.host}/web",
            "http://evil.test/?back={env.url}",
        ] {
            assert!(render(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_links_makes_a_plugin_declarative() {
        let draft: PluginDraft = serde_json::from_value(json!({
            "name": "Links Only",
            "links": [{"id": "docs", "label": "Docs", "url": "https://docs.example.test/{env.database}"}]
        }))
        .unwrap();
        assert!(is_declarative_only(&draft));
        let clean = clean_plugin(draft).unwrap();
        assert!(clean.placements.is_empty());
        assert_eq!(clean.html, "");
        assert_eq!(clean.links.len(), 1);
    }

    #[tokio::test]
    async fn changing_links_turns_the_plugin_off_and_resets_code_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fictional master password").await.unwrap();
        let draft = |url: &str| -> PluginDraft {
            serde_json::from_value(json!({
                "name": "Links",
                "links": [{"id": "ops", "label": "Ops", "url": url}]
            }))
            .unwrap()
        };
        let plugin = core
            .save_plugin(draft("https://ops.example.test/v1"))
            .await
            .unwrap();
        core.set_plugin_enabled(&plugin.id, true).await.unwrap();
        core.set_plugin_code_updates(&plugin.id, true)
            .await
            .unwrap();

        let same = core
            .save_plugin(PluginDraft {
                id: Some(plugin.id.clone()),
                ..draft("https://ops.example.test/v1")
            })
            .await
            .unwrap();
        assert!(same.enabled, "unchanged links keep it on");

        let changed = core
            .save_plugin(PluginDraft {
                id: Some(plugin.id.clone()),
                ..draft("https://ops.example.test/v2")
            })
            .await
            .unwrap();
        assert!(!changed.enabled);
        assert!(!changed.code_updates);

        // Restoring the earlier revision carries its links back.
        let restored = core
            .restore_plugin_revision(&plugin.id, &plugin.updated_at.to_rfc3339(), None)
            .await
            .unwrap();
        assert_eq!(restored.links[0].url, "https://ops.example.test/v1");
    }
}
