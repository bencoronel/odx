//! Validation of theme and plugin drafts: limits, safe values and declared permissions.
use super::*;

/// The message says what to change; it names fields and limits, never secret values.
/// Path data only: commands, numbers and separators, so an icon cannot carry markup.
pub(super) fn clean_icons(icons: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    if icons.len() > MAX_THEME_ICONS {
        return Err(invalid(format!(
            "a theme redraws up to {MAX_THEME_ICONS} icons"
        )));
    }
    icons
        .into_iter()
        .map(|(name, path)| {
            let path = path.trim().to_owned();
            if name.is_empty() || name.len() > 40 || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(invalid(format!("icon name {name}: letters and digits, up to 40")));
            }
            if path.is_empty()
                || path.len() > MAX_ICON_PATH
                || !path
                    .chars()
                    .all(|c| "MmLlHhVvCcSsQqTtAaZz0123456789.,eE+- \n\t".contains(c))
            {
                return Err(invalid(format!(
                    "icon {name}: SVG path data (M, L, C, A, Z... and numbers) up to {MAX_ICON_PATH} characters, on a 24x24 grid"
                )));
            }
            Ok((name, path))
        })
        .collect()
}

pub(super) fn clean_zone_css(zones: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (zone, css) in zones {
        if !THEME_ZONES.contains(&zone.as_str()) {
            return Err(invalid(format!(
                "unknown zone {zone}; use one of: {}",
                THEME_ZONES.join(", ")
            )));
        }
        if let Some(css) = clean_css(Some(&css), MAX_WIDGET_CSS)? {
            out.insert(zone, css);
        }
    }
    Ok(out)
}

/// Widget CSS, checked before the desktop scopes it to the cards (scopedCss.ts): no imports, no escapes that could
/// hide a word, and pictures only as data:image URLs (the window's CSP blocks any other load as well).
pub fn clean_css(css: Option<&str>, max: usize) -> Result<Option<String>> {
    let Some(css) = css.map(str::trim).filter(|css| !css.is_empty()) else {
        return Ok(None);
    };
    if css.len() > max {
        return Err(invalid(format!("css is up to {max} bytes")));
    }
    let lower = css.to_ascii_lowercase();
    for (bad, why) in [
        ("\\", "no backslash escapes"),
        ("<", "no < characters"),
        ("@import", "no @import"),
        ("expression(", "no expression()"),
        ("javascript:", "no javascript:"),
    ] {
        if lower.contains(bad) {
            return Err(invalid(format!("css: {why}")));
        }
    }
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        rest = &rest[at + 4..];
        let target = rest.trim_start().trim_start_matches(['"', '\'']);
        if !target.starts_with("data:image/") {
            return Err(invalid("css: url() only with data:image/ pictures"));
        }
    }
    Ok(Some(css.to_owned()))
}

pub(super) fn invalid(message: impl Into<String>) -> OdxError {
    OdxError::validation("validation.extension.invalid", message)
}

pub(super) fn clean_text(value: &str, what: &str, max: usize, required: bool) -> Result<String> {
    let value = value.trim();
    if (required && value.is_empty())
        || value.chars().count() > max
        || value.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err(invalid(format!(
            "{what} must be {}up to {max} characters",
            if required { "1 to " } else { "" }
        )));
    }
    Ok(value.to_owned())
}

/// Every url() in `value` is a data:image/ URL, and no other string can name a resource
/// (image-set() and src() only take strings, which are refused outside url()).
pub(super) fn only_data_images(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' | b'\\' => return false,
            _ if bytes[i..].starts_with(b"url(") => {
                let after = i + 4;
                let rest = lower[after..].trim_start();
                let start = lower.len() - rest.len();
                let (arg, end) = match rest.as_bytes().first() {
                    Some(&quote @ (b'"' | b'\'')) => match rest[1..].find(quote as char) {
                        Some(close) => (&rest[1..=close], start + close + 2),
                        None => return false,
                    },
                    _ => match rest.find(')') {
                        Some(close) => (&rest[..close], start + close),
                        None => return false,
                    },
                };
                if !arg.trim_start().starts_with("data:image/") {
                    return false;
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    true
}

/// A single CSS value: it cannot end its declaration or load anything.
pub(super) fn safe_token_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_VALUE
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, ';' | '{' | '}' | '<' | '>' | '\\' | '@' | '!'))
        && !value.to_ascii_lowercase().contains("url(")
}

pub(super) fn clean_tokens(tokens: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    tokens
        .into_iter()
        .map(|(name, value)| {
            let name = name.trim().trim_start_matches("--").to_owned();
            if !THEME_TOKENS.contains(&name.as_str()) {
                return Err(invalid(format!(
                    "unknown theme token {name}; use one of: {}",
                    THEME_TOKENS.join(", ")
                )));
            }
            let value = value.trim().to_owned();
            if !safe_token_value(&value) {
                return Err(invalid(format!(
                    "token {name}: a plain CSS value up to {MAX_TOKEN_VALUE} characters, without ; {{ }} < > \\ @ ! or url()"
                )));
            }
            Ok((name, value))
        })
        .collect()
}

pub(super) fn clean_keyword(value: Option<String>, what: &str) -> Result<Option<String>> {
    let Some(value) = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if value.len() > 80
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '%' | ',' | '-'))
    {
        return Err(invalid(format!(
            "background {what}: keywords, lengths and percentages only"
        )));
    }
    Ok(Some(value))
}

pub(super) fn clean_background(background: ThemeBackground) -> Result<ThemeBackground> {
    let image = background.image.trim().to_owned();
    if image.is_empty() || image.len() > MAX_BACKGROUND_IMAGE || !only_data_images(&image) {
        return Err(invalid(format!(
            "background image: gradients and url(data:image/...) only, up to {MAX_BACKGROUND_IMAGE} characters"
        )));
    }
    if !(0.0..=1.0).contains(&background.opacity) {
        return Err(invalid("background opacity goes from 0 to 1"));
    }
    if background.blur > 40 || !(1..=600).contains(&background.duration) {
        return Err(invalid(
            "background blur goes up to 40 px and duration from 1 to 600 s",
        ));
    }
    Ok(ThemeBackground {
        image,
        size: clean_keyword(background.size, "size")?,
        position: clean_keyword(background.position, "position")?,
        repeat: clean_keyword(background.repeat, "repeat")?,
        ..background
    })
}

/// Whether a plugin only declares contributions that Odx runs itself, with no page, tool, action or
/// bridge-driven contribution that requires running the plugin's own code.
pub(super) fn is_declarative_only(draft: &PluginDraft) -> bool {
    if !draft.placements.is_empty()
        || !draft.table_views.is_empty()
        || !draft.tools.is_empty()
        || !draft.actions.is_empty()
        || !draft.events.is_empty()
    {
        return false;
    }
    let has_bridge = draft
        .health_checks
        .iter()
        .any(|check| matches!(check.check, HealthCheckKind::Bridge))
        || draft
            .environment_sources
            .iter()
            .any(|source| matches!(source.source, EnvironmentSourceKind::Bridge))
        || draft
            .environment_facts
            .iter()
            .any(|fact| matches!(fact.fact, super::EnvironmentFactKind::Bridge));
    if has_bridge {
        return false;
    }
    !draft.credential_flows.is_empty()
        || !draft.rule_packs.is_empty()
        || !draft.health_checks.is_empty()
        || !draft.environment_sources.is_empty()
        || !draft.environment_facts.is_empty()
        || !draft.links.is_empty()
        || !draft.resources.is_empty()
        || !draft.prompts.is_empty()
        || !draft.context_rules.is_empty()
}

/// The draft with every field checked and normalized.
pub(super) fn clean_plugin(draft: PluginDraft) -> Result<PluginDraft> {
    let declarative_only = is_declarative_only(&draft);
    if declarative_only {
        if draft.html.len() > MAX_PLUGIN_HTML {
            return Err(invalid(format!(
                "html must be up to {MAX_PLUGIN_HTML} bytes"
            )));
        }
    } else if draft.html.trim().is_empty() || draft.html.len() > MAX_PLUGIN_HTML {
        return Err(invalid(format!(
            "html must be 1 to {MAX_PLUGIN_HTML} bytes"
        )));
    }
    let icon = draft.icon.trim();
    if icon.len() > 20 || !icon.chars().all(|c| c.is_ascii_lowercase()) {
        return Err(invalid("icon must be an Odx icon name (lowercase letters)"));
    }
    let mut permissions = draft.permissions.clone();
    permissions.sort();
    permissions.dedup();
    let mut models: Vec<String> = draft.models.iter().map(|m| m.trim().to_owned()).collect();
    models.sort();
    models.dedup();
    if models.len() > MAX_PLUGIN_MODELS
        || models
            .iter()
            .any(|m| !crate::odoo::vocabulary::valid_model(m))
    {
        return Err(invalid(format!(
            "models: up to {MAX_PLUGIN_MODELS} technical model names"
        )));
    }
    let odoo = permissions
        .iter()
        .any(|p| matches!(p, PluginPermission::OdooRead | PluginPermission::OdooWrite));
    if odoo && models.is_empty() {
        return Err(invalid(
            "odoo:read and odoo:write need the models the plugin may touch",
        ));
    }
    if !odoo && !models.is_empty() {
        return Err(invalid(
            "models need the odoo:read or odoo:write permission",
        ));
    }
    let mut placements = draft.placements.clone();
    placements.sort();
    placements.dedup();
    if placements.is_empty() && !declarative_only {
        placements = page_only();
    }
    let table_views = clean_table_views(&draft.table_views, &permissions, &models)?;
    if placements.contains(&PluginPlacement::TableView) == table_views.is_empty() {
        return Err(invalid(
            "table_view placement needs table_views, and table_views need the table_view placement",
        ));
    }
    let hosts = clean_hosts(&draft.hosts)?;
    let has_net = permissions.contains(&PluginPermission::Net);
    let has_credentials = permissions.contains(&PluginPermission::Credentials);
    let has_env_sources = permissions.contains(&PluginPermission::EnvironmentSources);
    if has_net && hosts.is_empty() {
        return Err(invalid(
            "net needs the hosts the plugin may call, and hosts need net",
        ));
    }
    if !has_net && !has_credentials && !has_env_sources && !hosts.is_empty() {
        return Err(invalid(
            "hosts need the net, credentials or environment_sources permission",
        ));
    }
    if has_credentials == draft.credential_flows.is_empty() {
        return Err(invalid(
            "credentials permission needs credential_flows, and credential_flows need credentials",
        ));
    }
    let credential_flows = credentials::clean_credential_flows(&draft.credential_flows, &hosts)?;
    let has_rules = permissions.contains(&PluginPermission::Rules);
    if has_rules == draft.rule_packs.is_empty() {
        return Err(invalid(
            "rules permission needs rule_packs, and rule_packs need rules",
        ));
    }
    let rule_packs = rules::clean_rule_packs(&draft.rule_packs)?;
    let health_checks = health::clean_health_checks(&draft.health_checks, &permissions, &models)?;
    let environment_facts =
        facts::clean_environment_facts(&draft.environment_facts, &permissions, &models)?;
    let links = links::clean_plugin_links(&draft.links)?;
    let events = events::clean_events(&draft.events)?;
    if has_env_sources == draft.environment_sources.is_empty() {
        return Err(invalid(
            "environment_sources permission needs environment_sources, and environment_sources need environment_sources permission",
        ));
    }
    let environment_sources = sources::clean_environment_sources(
        &draft.environment_sources,
        &hosts,
        &credential_flows,
        has_credentials,
    )?;
    let has_mcp_context = permissions.contains(&PluginPermission::McpContext);
    let resources = mcp_context::clean_resources(&draft.resources)?;
    let prompts = mcp_context::clean_prompts(&draft.prompts)?;
    if has_mcp_context != (!resources.is_empty() || !prompts.is_empty()) {
        return Err(invalid(
            "mcp_context permission needs resources or prompts, and resources or prompts need mcp_context",
        ));
    }
    if mcp_context::total_context_bytes(&resources, &prompts)
        > mcp_context::MAX_PLUGIN_TOTAL_CONTEXT_BYTES
    {
        return Err(invalid(format!(
            "resources and prompts total at most {} bytes per plugin",
            mcp_context::MAX_PLUGIN_TOTAL_CONTEXT_BYTES
        )));
    }
    let has_context_rules = permissions.contains(&PluginPermission::ContextRules);
    if has_context_rules == draft.context_rules.is_empty() {
        return Err(invalid(
            "context_rules permission needs context_rules, and context_rules need context_rules permission",
        ));
    }
    let context_rules = context_rules::clean_context_rules(&draft.context_rules)?;
    Ok(PluginDraft {
        name: clean_text(&draft.name, "name", MAX_NAME, true)?,
        description: clean_text(&draft.description, "description", MAX_DESCRIPTION, false)?,
        html: if declarative_only && draft.html.trim().is_empty() {
            String::new()
        } else {
            draft.html
        },
        icon: if icon.is_empty() {
            "code".into()
        } else {
            icon.to_owned()
        },
        actions: clean_actions(&draft.actions)?,
        tools: clean_tools(&draft.tools)?,
        permissions,
        models,
        placements,
        table_views,
        hosts,
        credential_flows,
        rule_packs,
        health_checks,
        environment_sources,
        resources,
        prompts,
        environment_facts,
        context_rules,
        links,
        events,
        id: draft.id,
        environments: draft.environments,
    })
}

/// The name of a tool or an event.
pub(super) fn clean_name(name: &str, what: &str) -> Result<String> {
    let name = name.trim();
    let valid = name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !valid {
        return Err(invalid(format!(
            "{what} {name}: lowercase letters, digits and -, starting with a letter, up to 40"
        )));
    }
    Ok(name.to_owned())
}

pub(super) fn clean_tools(tools: &[PluginTool]) -> Result<Vec<PluginTool>> {
    if tools.len() > MAX_PLUGIN_TOOLS {
        return Err(invalid(format!(
            "a plugin offers up to {MAX_PLUGIN_TOOLS} tools"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    tools
        .iter()
        .map(|tool| {
            let name = clean_name(&tool.name, "tool")?;
            if !seen.insert(name.clone()) {
                return Err(invalid(format!("tool {name} is listed twice")));
            }
            Ok(PluginTool {
                name,
                description: clean_text(
                    &tool.description,
                    "tool description",
                    MAX_DESCRIPTION,
                    false,
                )?,
            })
        })
        .collect()
}

pub(super) fn clean_table_views(
    views: &[PluginTableView],
    permissions: &[PluginPermission],
    models: &[String],
) -> Result<Vec<PluginTableView>> {
    if views.len() > MAX_PLUGIN_TABLE_VIEWS {
        return Err(invalid(format!(
            "a plugin adds up to {MAX_PLUGIN_TABLE_VIEWS} table views"
        )));
    }
    if !views.is_empty() && !permissions.contains(&PluginPermission::OdooRead) {
        return Err(invalid("table_views need the odoo:read permission"));
    }
    let mut seen = std::collections::HashSet::new();
    views
        .iter()
        .map(|view| {
            let model = view.model.trim();
            if !crate::odoo::vocabulary::valid_model(model) {
                return Err(invalid(format!(
                    "table view {model}: a technical model name, such as res.partner"
                )));
            }
            if !models.iter().any(|allowed| allowed == model) {
                return Err(invalid(format!(
                    "table view {model}: model must be listed in the plugin's models"
                )));
            }
            if !seen.insert(model.to_owned()) {
                return Err(invalid(format!("table view model {model} is listed twice")));
            }
            Ok(PluginTableView {
                model: model.to_owned(),
                label: clean_text(&view.label, "table view label", MAX_NAME, true)?,
            })
        })
        .collect()
}

pub(super) fn clean_actions(actions: &[PluginAction]) -> Result<Vec<PluginAction>> {
    if actions.len() > MAX_PLUGIN_ACTIONS {
        return Err(invalid(format!(
            "a plugin adds up to {MAX_PLUGIN_ACTIONS} actions"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    actions
        .iter()
        .map(|action| {
            let id = action.id.trim();
            if !valid_id(id) || !seen.insert(id.to_owned()) {
                return Err(invalid(
                    "action ids are 1 to 40 letters, digits, _ or -, each used once",
                ));
            }
            let model = action
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty());
            if model.is_some_and(|m| !crate::odoo::vocabulary::valid_model(m)) {
                return Err(invalid("an action's model is a technical model name"));
            }
            Ok(PluginAction {
                id: id.to_owned(),
                label: clean_text(&action.label, "action label", 60, true)?,
                model: model.map(str::to_owned),
            })
        })
        .collect()
}

pub(super) fn clean_hosts(hosts: &[String]) -> Result<Vec<String>> {
    let mut hosts: Vec<String> = hosts
        .iter()
        .map(|h| h.trim().to_ascii_lowercase())
        .collect();
    hosts.sort();
    hosts.dedup();
    if hosts.len() > MAX_PLUGIN_HOSTS || !hosts.iter().all(|h| valid_host(h)) {
        return Err(invalid(format!(
            "hosts: up to {MAX_PLUGIN_HOSTS} names such as api.example.com, *.example.com or api.example.com:8443, without scheme or path"
        )));
    }
    Ok(hosts)
}

/// `name[:port]`, where name is a dotted DNS name (not an IP address), optionally starting with `*.`.
pub(super) fn valid_host(pattern: &str) -> bool {
    let (name, port) = match pattern.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (pattern, None),
    };
    if port.is_some_and(|p| p.parse::<u16>().map_or(true, |p| p == 0)) {
        return false;
    }
    let name = name.strip_prefix("*.").unwrap_or(name);
    // A name ending in a number is an IPv4 address to URL parsers (127.1, 0x7f.1 too).
    let last = name.rsplit('.').next().unwrap_or_default();
    if last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return false;
    }
    name.len() <= 253
        && name.contains('.')
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn background(image: &str) -> ThemeBackground {
        serde_json::from_value(serde_json::json!({ "image": image })).unwrap()
    }

    #[test]
    fn backgrounds_only_load_data_images() {
        for ok in [
            "linear-gradient(135deg, #0e1014, #1b1f25)",
            "url(data:image/png;base64,iVBORw0KGgo=)",
            "url(\"data:image/svg+xml;utf8,<svg xmlns='http://www.w3.org/2000/svg'><rect fill='url(#g)'/></svg>\"), radial-gradient(#000, #111)",
            "url( 'data:image/gif;base64,R0lGOD==' )",
        ] {
            assert!(clean_background(background(ok)).is_ok(), "{ok}");
        }
        for bad in [
            "url(https://example.com/a.png)",
            "url('//example.com/a.png')",
            "url(a.png)",
            "image-set(\"a.png\" 1x)",
            "url(data:text/html,hi)",
            "u\\72l(https://example.com)",
            "url('data:image/png",
            "",
        ] {
            assert!(clean_background(background(bad)).is_err(), "{bad}");
        }
        let mut wide = background("linear-gradient(#000, #111)");
        wide.opacity = 1.5;
        assert!(clean_background(wide).is_err());
        let mut sized = background("linear-gradient(#000, #111)");
        sized.size = Some("cover; color: red".into());
        assert!(clean_background(sized).is_err());
    }

    #[test]
    fn tokens_are_known_names_with_plain_values() {
        let ok = clean_tokens(BTreeMap::from([
            ("--accent".into(), " #ff0066 ".into()),
            ("font-sans".into(), "\"Fira Sans\", system-ui".into()),
        ]))
        .unwrap();
        assert_eq!(ok["accent"], "#ff0066");
        for (name, value) in [
            ("nope", "#fff"),
            ("bg", "#fff; color: red"),
            ("bg", "url(data:image/png;base64,AA==)"),
            ("bg", "red !important"),
            ("bg", "}body{display:none"),
            ("bg", ""),
        ] {
            assert!(
                clean_tokens(BTreeMap::from([(name.into(), value.into())])).is_err(),
                "{name}: {value}"
            );
        }
    }

    #[test]
    fn plugins_declare_models_with_odoo_permissions() {
        let draft = |permissions: Vec<PluginPermission>, models: &[&str]| PluginDraft {
            id: None,
            name: " Monitor ".into(),
            description: String::new(),
            icon: String::new(),
            html: "<p>hi</p>".into(),
            permissions,
            models: models.iter().map(|m| m.to_string()).collect(),
            placements: Vec::new(),
            table_views: Vec::new(),
            actions: Vec::new(),
            hosts: Vec::new(),
            tools: Vec::new(),
            environments: Vec::new(),
            credential_flows: Vec::new(),
            rule_packs: Vec::new(),
            health_checks: Vec::new(),
            environment_sources: Vec::new(),
            resources: Vec::new(),
            prompts: Vec::new(),
            environment_facts: Vec::new(),
            context_rules: Vec::new(),
            links: Vec::new(),
            events: Vec::new(),
        };
        let PluginDraft {
            name,
            icon,
            permissions,
            models,
            placements,
            ..
        } = clean_plugin(draft(
            vec![
                PluginPermission::Storage,
                PluginPermission::OdooRead,
                PluginPermission::OdooRead,
            ],
            &["sale.order", "res.partner", "sale.order"],
        ))
        .unwrap();
        assert_eq!((name.as_str(), icon.as_str()), ("Monitor", "code"));
        assert_eq!(
            permissions,
            [PluginPermission::OdooRead, PluginPermission::Storage]
        );
        assert_eq!(models, ["res.partner", "sale.order"]);
        assert_eq!(placements, [PluginPlacement::Page], "a page by default");
        assert!(clean_plugin(draft(vec![PluginPermission::OdooRead], &[])).is_err());
        assert!(clean_plugin(draft(vec![], &["res.partner"])).is_err());
        assert!(clean_plugin(draft(vec![PluginPermission::OdooWrite], &["bad model"])).is_err());
        let mut empty = draft(vec![], &[]);
        empty.html = " ".into();
        assert!(clean_plugin(empty).is_err());

        let mut net = draft(vec![PluginPermission::Net], &[]);
        assert!(clean_plugin(net.clone()).is_err(), "net without hosts");
        net.hosts = vec![" API.Example.com ".into(), "*.example.org:8443".into()];
        net.actions = vec![
            PluginAction {
                id: "check".into(),
                label: " Check ".into(),
                model: Some("sale.order".into()),
            },
            PluginAction {
                id: "sync".into(),
                label: "Sync".into(),
                model: Some(" ".into()),
            },
        ];
        let clean = clean_plugin(net.clone()).unwrap();
        assert_eq!(clean.hosts, ["*.example.org:8443", "api.example.com"]);
        assert_eq!(clean.actions[0].label, "Check");
        assert_eq!(clean.actions[1].model, None, "a blank model is a command");
        for bad in [
            "https://api.example.com",
            "api.example.com/x",
            "localhost",
            "*.com:0",
            "a..b",
            "127.0.0.1:8443",
            "169.254.169.254",
            "127.1",
            "0x7f.1",
            "[::1]:8443",
        ] {
            net.hosts = vec![bad.into()];
            assert!(clean_plugin(net.clone()).is_err(), "{bad}");
        }
        let mut hosts_only = draft(vec![], &[]);
        hosts_only.hosts = vec!["api.example.com".into()];
        assert!(clean_plugin(hosts_only).is_err(), "hosts without net");
    }

    fn declarative_drafts() -> Vec<(&'static str, serde_json::Value)> {
        vec![
            (
                "credential_flows",
                serde_json::json!({
                    "name": "Sign-in",
                    "permissions": ["credentials"],
                    "hosts": ["login.example.test"],
                    "credential_flows": [{
                        "id": "sign-in",
                        "label": "Sign-in",
                        "steps": [{
                            "kind": "browser",
                            "url": "https://login.example.test/login",
                            "match_url": "https://{env.host}/cb*",
                            "capture": { "from": "query", "name": "t" }
                        }],
                        "apply": { "target": "secret" }
                    }]
                }),
            ),
            (
                "rule_packs",
                serde_json::json!({
                    "name": "Guard",
                    "permissions": ["rules"],
                    "rule_packs": [{
                        "id": "block-deletes",
                        "name": "Block deletes",
                        "rules": [{
                            "action": "block",
                            "name": "No delete",
                            "model_selector": { "kind": "exact", "value": "res.partner" },
                            "operations": ["delete"],
                            "method": "all",
                            "kind": "method"
                        }]
                    }]
                }),
            ),
            (
                "health_checks",
                serde_json::json!({
                    "name": "Monitor",
                    "permissions": ["odoo:read"],
                    "models": ["res.partner"],
                    "health_checks": [{
                        "id": "partner-count",
                        "label": "Partner count",
                        "kind": "search_count",
                        "model": "res.partner",
                        "warn_above": 1,
                        "domain": []
                    }]
                }),
            ),
            (
                "environment_sources",
                serde_json::json!({
                    "name": "Catalog",
                    "permissions": ["environment_sources"],
                    "hosts": ["catalog.example.test"],
                    "environment_sources": [{
                        "id": "catalog",
                        "label": "Catalog",
                        "kind": "http",
                        "url": "https://catalog.example.test/instances",
                        "mapping": {
                            "external_key": "id",
                            "name": "title",
                            "url": "url",
                            "database": "db",
                            "login": "user"
                        }
                    }]
                }),
            ),
        ]
    }

    #[test]
    fn declarative_only_plugins_need_no_page_or_html() {
        for (kind, base) in declarative_drafts() {
            for html in [None, Some(""), Some("  \n ")] {
                let mut value = base.clone();
                if let Some(html) = html {
                    value["html"] = serde_json::json!(html);
                }
                let draft: PluginDraft = serde_json::from_value(value).unwrap();
                assert!(is_declarative_only(&draft), "{kind}");
                let clean = clean_plugin(draft).unwrap();
                assert!(clean.placements.is_empty(), "{kind}: no page");
                assert_eq!(clean.html, "", "{kind}: empty html is normalized");
                assert!(is_declarative_only(&clean), "{kind}");
            }
        }

        let mut combined = serde_json::json!({
            "name": "Everything declarative",
            "permissions": ["credentials", "rules", "odoo:read", "environment_sources"],
            "models": ["res.partner"],
            "hosts": ["login.example.test", "catalog.example.test"],
        });
        let base = declarative_drafts();
        for (key, value) in [
            "credential_flows",
            "rule_packs",
            "health_checks",
            "environment_sources",
        ]
        .into_iter()
        .zip(base.into_iter().map(|(_, v)| v))
        {
            combined[key] = value[key].clone();
        }
        let draft: PluginDraft = serde_json::from_value(combined).unwrap();
        let clean = clean_plugin(draft).unwrap();
        assert!(clean.placements.is_empty());
        assert_eq!(clean.html, "");
    }

    #[test]
    fn plugins_with_code_require_html_and_keep_the_page_default() {
        let credential = declarative_drafts().remove(0).1;
        let require_html = |draft: PluginDraft, what: &str| {
            assert!(!is_declarative_only(&draft), "{what}");
            let err = clean_plugin(draft).unwrap_err();
            let message = err.to_string();
            assert!(message.contains("html"), "{what}: {message}");
        };

        // Empty placements with no declarative contribution keep the page default.
        let plain: PluginDraft =
            serde_json::from_value(serde_json::json!({ "name": "Plain", "html": "" })).unwrap();
        assert!(!is_declarative_only(&plain));
        assert!(clean_plugin(plain).is_err());
        let plain: PluginDraft =
            serde_json::from_value(serde_json::json!({ "name": "Plain", "html": "<p>hi</p>" }))
                .unwrap();
        assert_eq!(
            clean_plugin(plain).unwrap().placements,
            [PluginPlacement::Page]
        );

        // Placements, tools and actions need HTML even alongside a declarative contribution.
        let mut page = credential.clone();
        page["placements"] = serde_json::json!(["page"]);
        require_html(serde_json::from_value(page.clone()).unwrap(), "page");
        page["html"] = serde_json::json!("<p>page</p>");
        assert_eq!(
            clean_plugin(serde_json::from_value(page).unwrap())
                .unwrap()
                .placements,
            [PluginPlacement::Page]
        );

        for (key, value) in [
            ("tools", serde_json::json!([{ "name": "check" }])),
            (
                "actions",
                serde_json::json!([{ "id": "run", "label": "Run" }]),
            ),
        ] {
            let mut with_code = credential.clone();
            with_code[key] = value;
            require_html(serde_json::from_value(with_code.clone()).unwrap(), key);
            with_code["html"] = serde_json::json!("<p>code</p>");
            let clean = clean_plugin(serde_json::from_value(with_code).unwrap()).unwrap();
            assert_eq!(clean.placements, [PluginPlacement::Page], "{key}");
        }

        // A bridge health check runs plugin code and requires HTML, even with declarative checks.
        let mut bridge_check = credential.clone();
        bridge_check["permissions"] = serde_json::json!(["credentials", "odoo:read"]);
        bridge_check["models"] = serde_json::json!(["res.partner"]);
        bridge_check["health_checks"] = serde_json::json!([{
            "id": "custom",
            "label": "Custom",
            "kind": "bridge"
        }]);
        require_html(
            serde_json::from_value(bridge_check.clone()).unwrap(),
            "bridge health check",
        );
        bridge_check["health_checks"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "id": "declarative",
                "label": "Declarative",
                "kind": "search_count",
                "model": "res.partner",
                "warn_above": 1,
                "domain": []
            }));
        require_html(
            serde_json::from_value(bridge_check).unwrap(),
            "declarative + bridge health checks",
        );

        // A bridge environment source runs plugin code and requires HTML, even with an HTTP source.
        let mut bridge_source = credential.clone();
        bridge_source["environment_sources"] = serde_json::json!([{
            "id": "custom",
            "label": "Custom",
            "kind": "bridge"
        }]);
        require_html(
            serde_json::from_value(bridge_source.clone()).unwrap(),
            "bridge environment source",
        );
        bridge_source["environment_sources"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "id": "catalog",
                "label": "Catalog",
                "kind": "http",
                "url": "https://catalog.example.test/instances",
                "mapping": {
                    "external_key": "id",
                    "name": "title",
                    "url": "url",
                    "database": "db",
                    "login": "user"
                }
            }));
        require_html(
            serde_json::from_value(bridge_source).unwrap(),
            "http + bridge environment sources",
        );

        // Whitespace-only HTML is still empty for a plugin that needs code.
        let mut blank = credential;
        blank["placements"] = serde_json::json!(["page"]);
        blank["html"] = serde_json::json!("  \n ");
        require_html(serde_json::from_value(blank).unwrap(), "whitespace html");
    }

    #[test]
    fn table_view_placement_and_table_views_require_each_other_and_html() {
        let base = serde_json::json!({
            "name": "Table view",
            "html": "<p>custom table</p>",
            "permissions": ["odoo:read"],
            "models": ["sale.order"],
            "placements": ["table_view"],
            "table_views": [{ "model": "sale.order", "label": "Order cards" }]
        });
        let draft: PluginDraft = serde_json::from_value(base.clone()).unwrap();
        let clean = clean_plugin(draft).unwrap();
        assert_eq!(clean.placements, [PluginPlacement::TableView]);
        assert_eq!(
            clean.table_views,
            [PluginTableView {
                model: "sale.order".into(),
                label: "Order cards".into()
            }]
        );

        // table_views must require odoo:read and only target models listed in `models`.
        let mut no_read = base.clone();
        no_read["permissions"] = serde_json::json!([]);
        no_read["models"] = serde_json::json!([]);
        assert!(
            clean_plugin(serde_json::from_value(no_read).unwrap()).is_err(),
            "table_views without odoo:read must be rejected"
        );
        let mut unlisted_model = base.clone();
        unlisted_model["models"] = serde_json::json!(["res.partner"]);
        assert!(
            clean_plugin(serde_json::from_value(unlisted_model).unwrap()).is_err(),
            "table_view model outside plugin.models must be rejected"
        );

        // table_view placement without table_views is refused.
        let mut no_views = base.clone();
        no_views["table_views"] = serde_json::json!([]);
        assert!(clean_plugin(serde_json::from_value(no_views).unwrap()).is_err());
        let mut missing_views = base.clone();
        missing_views.as_object_mut().unwrap().remove("table_views");
        assert!(clean_plugin(serde_json::from_value(missing_views).unwrap()).is_err());

        // table_views without the table_view placement are refused too.
        let mut missing_placement = base.clone();
        missing_placement
            .as_object_mut()
            .unwrap()
            .remove("placements");
        assert!(clean_plugin(serde_json::from_value(missing_placement).unwrap()).is_err());
        let mut page_only = base.clone();
        page_only["placements"] = serde_json::json!(["page"]);
        assert!(clean_plugin(serde_json::from_value(page_only).unwrap()).is_err());

        // A table view runs plugin code: HTML is always required, never declarative-only.
        for html in ["", "  \n "] {
            let mut no_html = base.clone();
            no_html["html"] = serde_json::json!(html);
            let draft: PluginDraft = serde_json::from_value(no_html).unwrap();
            assert!(!is_declarative_only(&draft));
            let message = clean_plugin(draft).unwrap_err().to_string();
            assert!(message.contains("html"), "{message}");
        }
    }

    #[test]
    fn table_views_are_bounded_unique_and_use_technical_models() {
        let with_views = |views: serde_json::Value, models: Vec<String>| -> Result<PluginDraft> {
            let draft: PluginDraft = serde_json::from_value(serde_json::json!({
                "name": "Table views",
                "html": "<p>view</p>",
                "permissions": ["odoo:read"],
                "models": models,
                "placements": ["table_view"],
                "table_views": views
            }))
            .unwrap();
            clean_plugin(draft)
        };
        let model_names =
            |count: usize| -> Vec<String> { (0..count).map(|i| format!("x.model_{i}")).collect() };
        let views = |count: usize| -> serde_json::Value {
            (0..count)
                .map(|i| serde_json::json!({ "model": format!("x.model_{i}"), "label": format!("View {i}") }))
                .collect::<Vec<_>>()
                .into()
        };
        assert!(
            with_views(
                views(MAX_PLUGIN_TABLE_VIEWS),
                model_names(MAX_PLUGIN_TABLE_VIEWS)
            )
            .is_ok()
        );
        assert!(
            with_views(
                views(MAX_PLUGIN_TABLE_VIEWS + 1),
                model_names(MAX_PLUGIN_TABLE_VIEWS + 1)
            )
            .is_err()
        );
        assert!(
            with_views(
                serde_json::json!([
                    { "model": "res.partner", "label": "One" },
                    { "model": "res.partner", "label": "Two" }
                ]),
                vec!["res.partner".into()]
            )
            .is_err(),
            "duplicate model"
        );
        assert!(
            with_views(
                serde_json::json!([{ "model": "Bad Model", "label": "One" }]),
                vec!["res.partner".into()]
            )
            .is_err(),
            "invalid model"
        );
        assert!(
            with_views(
                serde_json::json!([{ "model": "sale.order", "label": " " }]),
                vec!["sale.order".into()]
            )
            .is_err(),
            "empty label"
        );
        assert!(
            with_views(
                serde_json::json!([{ "model": "sale.order", "label": "x".repeat(81) }]),
                vec!["sale.order".into()]
            )
            .is_err(),
            "label too long"
        );
    }

    #[test]
    fn tools_are_named_like_terminal_commands() {
        let tool = |name: &str| PluginTool {
            name: name.into(),
            description: String::new(),
        };
        assert_eq!(
            clean_tools(&[tool(" stock-check ")]).unwrap()[0].name,
            "stock-check"
        );
        for bad in ["Stock", "1st", "with space", "", "a_b"] {
            assert!(clean_tools(&[tool(bad)]).is_err(), "{bad}");
        }
        assert!(clean_tools(&[tool("same"), tool("same")]).is_err());
    }

    #[test]
    fn context_rules_require_permission_and_match_plugin_scope() {
        use serde_json::json;
        let draft = |permissions: &[&str], rules: Value, environments: &[&str]| -> PluginDraft {
            serde_json::from_value(json!({
                "name": "Context Rules",
                "html": "<p>rules</p>",
                "permissions": permissions,
                "environments": environments,
                "context_rules": rules
            }))
            .unwrap()
        };
        let rules = json!([{"id": "defaults", "set": {"lang": "es_ES"}}]);
        assert!(clean_plugin(draft(&["context_rules"], rules.clone(), &[])).is_ok());
        assert!(clean_plugin(draft(&[], rules.clone(), &[])).is_err());
        assert!(clean_plugin(draft(&["context_rules"], json!([]), &[])).is_err());
        assert!(clean_plugin(draft(&["context_rules"], rules, &["Prod"])).is_ok());
        let with_env = json!([{
            "id": "defaults",
            "environments": ["Prod"],
            "set": {"lang": "es_ES"}
        }]);
        assert!(clean_plugin(draft(&["context_rules"], with_env, &["Prod"])).is_ok());
        let bad_env = json!([{
            "id": "defaults",
            "environments": [""],
            "set": {"lang": "es_ES"}
        }]);
        assert!(clean_plugin(draft(&["context_rules"], bad_env, &["Prod"])).is_err());
    }

    #[test]
    fn widget_css_loads_only_data_pictures() {
        let ok = ":scope { border: 2px solid gold } :scope::before { background: url( 'data:image/svg+xml;base64,PHN2Zz4=' ) }";
        assert_eq!(clean_css(Some(ok), 1000).unwrap().as_deref(), Some(ok));
        assert_eq!(clean_css(Some("  "), 1000).unwrap(), None);
        for bad in [
            "@import 'x.css';",
            "a { background: url(https://example.com/a.png) }",
            "a { background: u\\72l(https://example.com) }",
            "a { content: '</style>' }",
        ] {
            assert!(clean_css(Some(bad), 1000).is_err(), "{bad}");
        }
        assert!(clean_css(Some(&"a{}".repeat(400)), 1000).is_err());
        let icon = |name: &str, path: &str| {
            clean_icons(BTreeMap::from([(name.to_owned(), path.to_owned())]))
        };
        assert!(icon("sun", "M12 3v2 M12 19v2 M5 5l1.5 1.5").is_ok());
        assert!(icon("sun", "M0 0\"/><script>").is_err());
        assert!(icon("su n", "M0 0").is_err());
    }
}
