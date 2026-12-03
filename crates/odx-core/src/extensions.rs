//! Themes and plugins: user extensions kept in the vault's `extensions` table (outside the
//! configuration blob, like dashboards), editable from the window and by MCP agents.
//!
//! A theme is declarative (token values and a background layer, no code): it can be applied at
//! once. A plugin is a page of code run in the artifact sandbox (no network, its own origin) whose
//! bridge only does what its declared permissions allow. Any change to a plugin's code, permissions
//! or models turns it off until the user reviews it and turns it on again.
use crate::{
    audit::{AuditDetails, AuditOutcome},
    dashboards::{
        ArtifactDataset, ArtifactQuery, FieldInfo, MAX_ARTIFACT_QUERY_OFFSET, validate_dataset,
    },
    error::{OdxError, Result},
    execution::Core,
    output::ToolError,
    shell::{ShellCall, ShellResult},
    vault::Vault,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use uuid::Uuid;

const THEME: &str = "theme";
const PLUGIN: &str = "plugin";
const STORAGE: &str = "storage";
const MAX_THEMES: usize = 100;
const MAX_PLUGINS: usize = 100;
const MAX_NAME: usize = 80;
const MAX_DESCRIPTION: usize = 500;
const MAX_TOKEN_VALUE: usize = 300;
const MAX_BACKGROUND_IMAGE: usize = 1_500_000;
const MAX_THEME_CSS: usize = 1_500_000;
const MAX_THEME_ICONS: usize = 100;
const MAX_ICON_PATH: usize = 4000;
/// A widget's own CSS, kept in its dashboard.
pub const MAX_WIDGET_CSS: usize = 256 * 1024;
/// Below the 2 MB an artifact document may take, which also holds the bridge.
pub const MAX_PLUGIN_HTML: usize = 1_500_000;
const MAX_PLUGIN_MODELS: usize = 50;
const MAX_STORAGE_BYTES: usize = 256 * 1024;
const SECRETS: &str = "secrets";
const MAX_PLUGIN_ACTIONS: usize = 20;
const MAX_PLUGIN_TOOLS: usize = 20;
const MAX_PLUGIN_HOSTS: usize = 20;
const MAX_PLUGIN_SECRETS: usize = 20;
const MAX_FETCH_BODY: usize = 1024 * 1024;
const MAX_FETCH_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_FETCH_HEADERS: usize = 30;

/// Variables a theme may set: the ones style.css declares on :root and in @theme (keep in sync).
pub const THEME_TOKENS: &[&str] = &[
    "bg",
    "bg-chrome",
    "surface",
    "surface-2",
    "hover",
    "active",
    "border",
    "border-strong",
    "text",
    "text-2",
    "text-3",
    "accent",
    "accent-hover",
    "accent-fg",
    "accent-text",
    "accent-soft",
    "ok",
    "ok-soft",
    "info",
    "info-soft",
    "warn",
    "warn-soft",
    "danger",
    "danger-soft",
    "neutral",
    "neutral-soft",
    "overlay",
    "shadow",
    "shadow-sm",
    "font-sans",
    "font-mono",
    "radius-xs",
    "radius-sm",
    "radius-md",
    "radius-lg",
    "radius-xl",
    "widget-bg",
    "widget-header",
    "widget-border",
    "widget-radius",
    "widget-shadow",
    "widget-title",
    "icon-stroke",
    "chart-1",
    "chart-2",
    "chart-3",
    "chart-4",
    "chart-5",
    "chart-6",
    "chart-7",
    "chart-8",
    "code-number",
    "sidebar-bg",
    "titlebar-bg",
    "statusbar-bg",
];

/// Window areas a theme may style with zone_css (the desktop's data-odx-zone attributes); keep in sync.
pub const THEME_ZONES: &[&str] = &["sidebar", "titlebar", "statusbar"];

/// Themes the desktop defines itself (themes.ts `BUILTIN_THEMES`, plus "system"); keep in sync.
pub const BUILTIN_THEMES: &[&str] = &[
    "system", "dark", "light", "ocean", "forest", "paper", "contrast",
];

/// What scrollbars, form controls and chart contrast follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum ThemeBase {
    #[default]
    Dark,
    Light,
}

/// Built-in motion for the background layer; the OS reduced-motion setting stops it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum ThemeAnimation {
    #[default]
    None,
    Drift,
    Pulse,
    Hue,
    Float,
}

/// A layer drawn behind the whole window: gradients and data:image pictures (animated SVG included).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ThemeBackground {
    /// A CSS background-image value; every url() is a data:image/ URL.
    pub image: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub size: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub position: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub repeat: Option<String>,
    #[serde(default = "full")]
    pub opacity: f64,
    #[serde(default)]
    pub blur: u32,
    #[serde(default)]
    pub animation: ThemeAnimation,
    /// Seconds per animation cycle.
    #[serde(default = "default_duration")]
    pub duration: u32,
}
fn full() -> f64 {
    1.0
}
fn default_duration() -> u32 {
    30
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub base: ThemeBase,
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
    #[serde(default)]
    pub background: Option<ThemeBackground>,
    /// CSS for every dashboard widget while the theme is on, scoped to each card (see clean_css).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub widget_css: Option<String>,
    /// Icons drawn differently: an icon name (the desktop's set) to an SVG path on a 24×24 stroke grid.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(test, ts(as = "Option<BTreeMap<String, String>>", optional))]
    pub icons: BTreeMap<String, String>,
    /// CSS for a window area (THEME_ZONES) while the theme is on, scoped to it like widget_css.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(test, ts(as = "Option<BTreeMap<String, String>>", optional))]
    pub zone_css: BTreeMap<String, String>,
    /// Who saved it last: "user", or the MCP client's label.
    pub author: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct ThemeDraft {
    /// An existing theme to replace; a new one gets an id.
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub base: ThemeBase,
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub background: Option<ThemeBackground>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub widget_css: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<BTreeMap<String, String>>", optional))]
    pub icons: BTreeMap<String, String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<BTreeMap<String, String>>", optional))]
    pub zone_css: BTreeMap<String, String>,
}

/// What a plugin's bridge may do beyond the always-available UI calls (copy, open a record or link).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum PluginPermission {
    /// Read its models on any environment, through the same rules and redaction as everything else.
    #[serde(rename = "odoo:read")]
    OdooRead,
    /// Ask for writes on its models; the user confirms each one, and write modes and rules apply.
    #[serde(rename = "odoo:write")]
    OdooWrite,
    /// A small JSON value of its own kept in the vault.
    #[serde(rename = "storage")]
    Storage,
    /// Call the hosts it lists over HTTPS. Odx makes each call, records it in Activity and adds
    /// the secrets the user stored for the plugin; the page never sees them.
    #[serde(rename = "net")]
    Net,
}

/// Where a plugin shows up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub enum PluginPlacement {
    /// Its own page in the sidebar and Ctrl+K.
    Page,
    /// A button on each environment's detail, opening its page for that environment.
    Environment,
    /// A tab of its own on each environment's detail, showing it for that environment.
    EnvironmentTab,
    /// The code of Artifact dashboard widgets that name it, kept in one place.
    Widget,
    /// A panel in the detail of each pending approval of one of its models (any model when it lists none).
    Approval,
    /// Runs hidden while Odx is unlocked, to keep its status bar item (`odx.status`) and badge current.
    Status,
}

/// Something the plugin does on request, without its page: a Terminal command (`name args...`) and, through
/// `plugin_run`, a tool for MCP agents. Its code answers in `odx.onTool`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginTool {
    /// Lowercase letters, digits and -, starting with a letter: also the Terminal command.
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// An entry point the plugin adds. With a model: a button under Terminal tables of that model,
/// opening the plugin with the environment, the model and the rows' ids. Without: a Ctrl+K command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginAction {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub model: Option<String>,
}

/// What a plugin page printed or threw, kept in memory (not in the vault) for `plugin_logs`.
#[derive(Debug, Clone, Serialize)]
pub struct PluginLog {
    pub at: DateTime<Utc>,
    /// error, warn, info or log.
    pub level: &'static str,
    pub message: String,
}

pub(crate) type PluginLogs = std::sync::Mutex<HashMap<String, VecDeque<PluginLog>>>;
const MAX_PLUGIN_LOGS: usize = 200;
const MAX_LOG_MESSAGE: usize = 2000;

/// A call a plugin with `net` asks Odx to make (`odx.fetch`).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginFetch {
    pub url: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub method: Option<String>,
    /// Values may hold `{{secret:NAME}}`, replaced by Odx with a secret the user stored.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub body: Option<String>,
}

fn page_only() -> Vec<PluginPlacement> {
    vec![PluginPlacement::Page]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// An Odx icon name; the window shows a default for one it does not know.
    #[serde(default)]
    pub icon: String,
    pub html: String,
    #[serde(default)]
    pub permissions: Vec<PluginPermission>,
    /// Models its reads and writes may touch.
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default = "page_only")]
    pub placements: Vec<PluginPlacement>,
    #[serde(default)]
    pub actions: Vec<PluginAction>,
    /// Hosts `net` may call: `api.example.com`, `*.example.com`, with an optional `:port`.
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginTool>>", optional))]
    pub tools: Vec<PluginTool>,
    /// Ids of the environments it may use; empty means all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub environments: Vec<String>,
    /// Only the user turns a plugin on, after reviewing its permissions.
    #[serde(default)]
    pub enabled: bool,
    /// The user's choice, for a plugin under development: a new version of its code keeps it on as long as
    /// what it may reach (permissions, models, placements, hosts, tools, environments) stays the same.
    #[serde(default)]
    pub code_updates: bool,
    pub author: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginDraft {
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: String,
    pub html: String,
    #[serde(default)]
    pub permissions: Vec<PluginPermission>,
    #[serde(default)]
    pub models: Vec<String>,
    /// Empty means a page.
    #[serde(default)]
    pub placements: Vec<PluginPlacement>,
    #[serde(default)]
    pub actions: Vec<PluginAction>,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginTool>>", optional))]
    pub tools: Vec<PluginTool>,
    /// Environment ids or names it may use; empty means all.
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub environments: Vec<String>,
}

/// The message says what to change; it names fields and limits, never secret values.
/// Path data only: commands, numbers and separators, so an icon cannot carry markup.
fn clean_icons(icons: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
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

fn clean_zone_css(zones: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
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

fn invalid(message: impl Into<String>) -> OdxError {
    OdxError::validation("validation.extension.invalid", message)
}

fn clean_text(value: &str, what: &str, max: usize, required: bool) -> Result<String> {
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
fn only_data_images(value: &str) -> bool {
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
fn safe_token_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_VALUE
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, ';' | '{' | '}' | '<' | '>' | '\\' | '@' | '!'))
        && !value.to_ascii_lowercase().contains("url(")
}

fn clean_tokens(tokens: BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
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

fn clean_keyword(value: Option<String>, what: &str) -> Result<Option<String>> {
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

fn clean_background(background: ThemeBackground) -> Result<ThemeBackground> {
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

/// The draft with every field checked and normalized.
fn clean_plugin(draft: PluginDraft) -> Result<PluginDraft> {
    if draft.html.trim().is_empty() || draft.html.len() > MAX_PLUGIN_HTML {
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
        || models.iter().any(|m| !crate::tools::args::valid_model(m))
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
    if placements.is_empty() {
        placements = page_only();
    }
    let hosts = clean_hosts(&draft.hosts)?;
    if permissions.contains(&PluginPermission::Net) == hosts.is_empty() {
        return Err(invalid(
            "net needs the hosts the plugin may call, and hosts need net",
        ));
    }
    Ok(PluginDraft {
        name: clean_text(&draft.name, "name", MAX_NAME, true)?,
        description: clean_text(&draft.description, "description", MAX_DESCRIPTION, false)?,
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
        hosts,
        ..draft
    })
}

fn clean_tools(tools: &[PluginTool]) -> Result<Vec<PluginTool>> {
    if tools.len() > MAX_PLUGIN_TOOLS {
        return Err(invalid(format!(
            "a plugin offers up to {MAX_PLUGIN_TOOLS} tools"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    tools
        .iter()
        .map(|tool| {
            let name = tool.name.trim();
            let valid = name.len() <= 40
                && name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !valid {
                return Err(invalid(format!(
                    "tool {name}: lowercase letters, digits and -, starting with a letter, up to 40"
                )));
            }
            if !seen.insert(name.to_owned()) {
                return Err(invalid(format!("tool {name} is listed twice")));
            }
            Ok(PluginTool {
                name: name.to_owned(),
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

fn clean_actions(actions: &[PluginAction]) -> Result<Vec<PluginAction>> {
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
            if id.is_empty()
                || id.len() > 40
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                || !seen.insert(id.to_owned())
            {
                return Err(invalid(
                    "action ids are 1 to 40 letters, digits, _ or -, each used once",
                ));
            }
            let model = action
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty());
            if model.is_some_and(|m| !crate::tools::args::valid_model(m)) {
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

fn clean_hosts(hosts: &[String]) -> Result<Vec<String>> {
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

/// `name[:port]`, where name is a dotted DNS name (or IP), optionally starting with `*.`.
fn valid_host(pattern: &str) -> bool {
    let (name, port) = match pattern.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (pattern, None),
    };
    if port.is_some_and(|p| p.parse::<u16>().map_or(true, |p| p == 0)) {
        return false;
    }
    let name = name.strip_prefix("*.").unwrap_or(name);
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

/// Whether one of `hosts` covers `host` on `port`: a pattern without a port covers 443 only.
fn host_allowed(hosts: &[String], host: &str, port: u16) -> bool {
    hosts.iter().any(|pattern| {
        let (name, wanted) = match pattern.rsplit_once(':') {
            Some((name, port)) => (name, port.parse::<u16>().ok()),
            None => (pattern.as_str(), None),
        };
        let name_ok = match name.strip_prefix("*.") {
            Some(suffix) => host
                .strip_suffix(suffix)
                .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.')),
            None => host == name,
        };
        name_ok && wanted.unwrap_or(443) == port
    })
}

/// `value` with each `{{secret:NAME}}` replaced by the stored secret.
fn with_secrets(value: &str, secrets: &BTreeMap<String, String>) -> Result<String> {
    const OPEN: &str = "{{secret:";
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find(OPEN) {
        out.push_str(&rest[..start]);
        let after = &rest[start + OPEN.len()..];
        let end = after
            .find("}}")
            .ok_or_else(|| invalid("{{secret:NAME}} is not closed"))?;
        let name = &after[..end];
        out.push_str(secrets.get(name).ok_or_else(|| {
            invalid(format!(
                "no secret named {name}: the user sets it in Settings > Plugins"
            ))
        })?);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

fn list<T: DeserializeOwned>(vault: &Vault, kind: &str) -> Result<Vec<T>> {
    crate::database::blocking(|| {
        let conn = vault.database.lock()?;
        let mut stmt = conn.prepare("SELECT data FROM extensions WHERE kind=?1 ORDER BY rowid")?;
        let rows = stmt.query_map([kind], |r| r.get::<_, Vec<u8>>(0))?;
        rows.map(|row| serde_json::from_slice(&row?).map_err(crate::security::decode_error))
            .collect()
    })
}

fn get<T: DeserializeOwned>(vault: &Vault, kind: &str, id: &str) -> Result<Option<T>> {
    crate::database::blocking(|| {
        let conn = vault.database.lock()?;
        let mut stmt = conn.prepare("SELECT data FROM extensions WHERE kind=?1 AND id=?2")?;
        let mut rows = stmt.query(rusqlite::params![kind, id])?;
        match rows.next()? {
            Some(row) => Ok(Some(
                serde_json::from_slice(&row.get::<_, Vec<u8>>(0)?)
                    .map_err(crate::security::decode_error)?,
            )),
            None => Ok(None),
        }
    })
}

fn put(vault: &Vault, kind: &str, id: &str, at: DateTime<Utc>, data: &[u8]) -> Result<()> {
    crate::database::blocking(|| {
        vault.database.transaction(|tx| {
            // Not INSERT OR REPLACE: the rowid keeps the list in creation order.
            tx.execute(
                "INSERT INTO extensions(id,kind,updated_at,data) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(id) DO UPDATE SET kind=excluded.kind, updated_at=excluded.updated_at, data=excluded.data",
                rusqlite::params![id, kind, at.to_rfc3339(), data],
            )?;
            Ok(())
        })
    })
}

const PLUGIN_REVISION: &str = "plugin_revision";
const MAX_PLUGIN_REVISIONS: usize = 20;

/// Earlier versions of plugin `id`, newest first.
fn revisions(vault: &Vault, id: &str) -> Result<Vec<Plugin>> {
    // Ids are UUIDs; anything else could be a LIKE pattern reaching other plugins.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Ok(Vec::new());
    }
    crate::database::blocking(|| {
        let conn = vault.database.lock()?;
        let mut stmt = conn.prepare(
            "SELECT data FROM extensions WHERE kind=?1 AND id LIKE ?2 ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map(rusqlite::params![PLUGIN_REVISION, format!("{id}@%")], |r| {
            r.get::<_, Vec<u8>>(0)
        })?;
        rows.map(|row| serde_json::from_slice(&row?).map_err(crate::security::decode_error))
            .collect()
    })
}

/// Keeps `plugin` as an earlier version before it is replaced, dropping the oldest past MAX_PLUGIN_REVISIONS.
fn keep_revision(vault: &Vault, plugin: &Plugin) -> Result<()> {
    put(
        vault,
        PLUGIN_REVISION,
        &format!("{}@{}", plugin.id, plugin.updated_at.to_rfc3339()),
        plugin.updated_at,
        &serde_json::to_vec(plugin)?,
    )?;
    crate::database::blocking(|| {
        vault.database.transaction(|tx| {
            tx.execute(
                "DELETE FROM extensions WHERE kind=?1 AND id LIKE ?2 AND id NOT IN
                 (SELECT id FROM extensions WHERE kind=?1 AND id LIKE ?2 ORDER BY updated_at DESC LIMIT ?3)",
                rusqlite::params![PLUGIN_REVISION, format!("{}@%", plugin.id), MAX_PLUGIN_REVISIONS as i64],
            )?;
            Ok(())
        })
    })
}

/// Environment ids for a plugin's scope, from ids or names; an unknown one is refused.
fn scope_ids(vault: &Vault, wanted: &[String]) -> Result<Vec<String>> {
    let data = vault.data();
    let mut ids = wanted
        .iter()
        .map(|w| {
            let w = w.trim();
            data.environments
                .iter()
                .find(|e| e.id == w || e.name.eq_ignore_ascii_case(w))
                .map(|e| e.id.clone())
                .ok_or_else(|| invalid(format!("environments: no environment {w}")))
        })
        .collect::<Result<Vec<_>>>()?;
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// Bytes of a file a plugin saves (`odx.saveFile` with base64).
pub fn decode_plugin_file(encoded: &str) -> std::result::Result<Vec<u8>, ToolError> {
    crate::tools::files::decode(encoded)
}

/// Deletes `id` of `kind` (and a plugin's storage); whether it existed.
fn delete(vault: &Vault, kind: &str, id: &str) -> Result<bool> {
    crate::database::blocking(|| {
        vault.database.transaction(|tx| {
            let deleted = tx.execute(
                "DELETE FROM extensions WHERE kind=?1 AND id=?2",
                rusqlite::params![kind, id],
            )?;
            // Only for a plugin that existed: its id is then a UUID, not a LIKE pattern.
            if kind == PLUGIN && deleted > 0 {
                tx.execute(
                    "DELETE FROM extensions WHERE (kind=?1 AND id=?2) OR (kind=?3 AND id=?4) OR (kind=?5 AND id LIKE ?6)",
                    rusqlite::params![STORAGE, storage_id(id), SECRETS, secrets_id(id), PLUGIN_REVISION, format!("{id}@%")],
                )?;
            }
            Ok(deleted > 0)
        })
    })
}

fn storage_id(plugin: &str) -> String {
    format!("storage:{plugin}")
}

fn secrets_id(plugin: &str) -> String {
    format!("secrets:{plugin}")
}

/// The id to save under: `id` when it names one of `existing`, a new one otherwise.
fn save_id(id: Option<&str>, existing: &[&str], max: usize, what: &str) -> Result<String> {
    match id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) if existing.contains(&id) => Ok(id.to_owned()),
        Some(id) => Err(invalid(format!(
            "{what} {id} not found; omit id to create one"
        ))),
        None if existing.len() >= max => Err(invalid(format!("at most {max} {what}s"))),
        None => Ok(Uuid::new_v4().to_string()),
    }
}

impl Core {
    pub async fn themes(&self) -> Result<Vec<Theme>> {
        let s = self.inner.lock().await;
        list(s.vault()?, THEME)
    }
    pub async fn save_theme(&self, draft: ThemeDraft) -> Result<Theme> {
        self.save_theme_as(draft, "user").await
    }
    pub(crate) async fn save_theme_as(&self, draft: ThemeDraft, author: &str) -> Result<Theme> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let existing: Vec<Theme> = list(v, THEME)?;
        let ids: Vec<&str> = existing.iter().map(|t| t.id.as_str()).collect();
        let theme = Theme {
            id: save_id(draft.id.as_deref(), &ids, MAX_THEMES, "theme")?,
            name: clean_text(&draft.name, "name", MAX_NAME, true)?,
            base: draft.base,
            tokens: clean_tokens(draft.tokens)?,
            background: draft.background.map(clean_background).transpose()?,
            widget_css: clean_css(draft.widget_css.as_deref(), MAX_THEME_CSS)?,
            icons: clean_icons(draft.icons)?,
            zone_css: clean_zone_css(draft.zone_css)?,
            author: author.to_owned(),
            updated_at: v.now(),
        };
        put(
            v,
            THEME,
            &theme.id,
            theme.updated_at,
            &serde_json::to_vec(&theme)?,
        )?;
        Ok(theme)
    }
    pub async fn delete_theme(&self, id: &str) -> Result<()> {
        let s = self.inner.lock().await;
        if !delete(s.vault()?, THEME, id)? {
            return Err(invalid(format!("theme {id} not found")));
        }
        Ok(())
    }

    pub async fn plugins(&self) -> Result<Vec<Plugin>> {
        let s = self.inner.lock().await;
        list(s.vault()?, PLUGIN)
    }
    pub async fn save_plugin(&self, draft: PluginDraft) -> Result<Plugin> {
        self.save_plugin_as(draft, "user").await
    }
    pub(crate) async fn save_plugin_as(&self, draft: PluginDraft, author: &str) -> Result<Plugin> {
        let draft = clean_plugin(draft)?;
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let existing: Vec<Plugin> = list(v, PLUGIN)?;
        let ids: Vec<&str> = existing.iter().map(|p| p.id.as_str()).collect();
        let id = save_id(draft.id.as_deref(), &ids, MAX_PLUGINS, "plugin")?;
        let environments = scope_ids(v, &draft.environments)?;
        let previous = existing.iter().find(|p| p.id == id);
        let same_reach = |p: &Plugin| {
            p.permissions == draft.permissions
                && p.models == draft.models
                && p.placements == draft.placements
                && p.hosts == draft.hosts
                && p.tools == draft.tools
                && p.environments == environments
        };
        // Renaming or new actions keep it on; anything that changes what it runs or reaches turns it off,
        // except new code of a plugin the user lets take code updates.
        let enabled = previous.is_some_and(|p| {
            p.enabled && same_reach(p) && (p.html == draft.html || p.code_updates)
        });
        let code_updates = previous.is_some_and(|p| p.code_updates && same_reach(p));
        if let Some(p) = previous {
            keep_revision(v, p)?;
            // What it logged under its old reach must not reach a client allowed only on the new one.
            if !same_reach(p) {
                self.forget_plugin_logs(&id);
            }
        }
        let plugin = Plugin {
            id,
            name: draft.name,
            description: draft.description,
            icon: draft.icon,
            html: draft.html,
            permissions: draft.permissions,
            models: draft.models,
            placements: draft.placements,
            actions: draft.actions,
            hosts: draft.hosts,
            tools: draft.tools,
            environments,
            enabled,
            code_updates,
            author: author.to_owned(),
            updated_at: v.now(),
        };
        put(
            v,
            PLUGIN,
            &plugin.id,
            plugin.updated_at,
            &serde_json::to_vec(&plugin)?,
        )?;
        Ok(plugin)
    }
    pub async fn delete_plugin(&self, id: &str) -> Result<()> {
        let s = self.inner.lock().await;
        if !delete(s.vault()?, PLUGIN, id)? {
            return Err(invalid(format!("plugin {id} not found")));
        }
        self.forget_plugin_logs(id);
        Ok(())
    }

    /// Turns on the version the user reviewed: refused when the plugin was saved again since `reviewed`
    /// (its `updated_at`), so a change made while the review was open is not approved unseen.
    pub async fn enable_reviewed_plugin(&self, id: &str, reviewed: &str) -> Result<Plugin> {
        let reviewed: DateTime<Utc> = reviewed
            .parse()
            .map_err(|_| invalid("reviewed: the plugin's updated_at"))?;
        let current: Plugin = {
            let s = self.inner.lock().await;
            get(s.vault()?, PLUGIN, id)?.ok_or_else(|| invalid(format!("plugin {id} not found")))?
        };
        if current.updated_at != reviewed {
            return Err(OdxError::validation(
                "validation.extension.changed",
                "the plugin changed while you reviewed it; review it again",
            ));
        }
        self.set_plugin_enabled(id, true).await
    }
    /// The user's decision, from the window only: whether new code keeps the plugin on (see `Plugin::code_updates`).
    pub async fn set_plugin_code_updates(&self, id: &str, on: bool) -> Result<Plugin> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let mut plugin: Plugin =
            get(v, PLUGIN, id)?.ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        plugin.code_updates = on;
        put(
            v,
            PLUGIN,
            &plugin.id,
            plugin.updated_at,
            &serde_json::to_vec(&plugin)?,
        )?;
        Ok(plugin)
    }

    /// Earlier versions of a plugin, newest first (up to MAX_PLUGIN_REVISIONS).
    pub async fn plugin_revisions(&self, id: &str) -> Result<Vec<Plugin>> {
        let s = self.inner.lock().await;
        revisions(s.vault()?, id)
    }

    /// Saves earlier version `revision` (its `updated_at`) as the current one, as `author`; the usual rules
    /// say whether it stays on.
    pub async fn restore_plugin_revision(
        &self,
        id: &str,
        revision: &str,
        author: &str,
    ) -> Result<Plugin> {
        let old = self
            .plugin_revisions(id)
            .await?
            .into_iter()
            .find(|p| {
                revision
                    .parse::<DateTime<Utc>>()
                    .is_ok_and(|at| at == p.updated_at)
            })
            .ok_or_else(|| invalid(format!("plugin {id} has no version {revision}")))?;
        self.save_plugin_as(
            PluginDraft {
                id: Some(old.id),
                name: old.name,
                description: old.description,
                icon: old.icon,
                html: old.html,
                permissions: old.permissions,
                models: old.models,
                placements: old.placements,
                actions: old.actions,
                hosts: old.hosts,
                tools: old.tools,
                environments: old.environments,
            },
            author,
        )
        .await
    }

    /// The user's decision, from the window only: MCP clients cannot turn plugins on.
    pub async fn set_plugin_enabled(&self, id: &str, enabled: bool) -> Result<Plugin> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let mut plugin: Plugin =
            get(v, PLUGIN, id)?.ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        plugin.enabled = enabled;
        put(
            v,
            PLUGIN,
            &plugin.id,
            plugin.updated_at,
            &serde_json::to_vec(&plugin)?,
        )?;
        Ok(plugin)
    }

    /// The code of a turned-on plugin placed in widgets, for an Artifact widget that names it.
    pub(crate) async fn widget_plugin_html(
        &self,
        id: &str,
        envs: &[crate::dashboards::WidgetEnvironment],
    ) -> Result<String> {
        let s = self.inner.lock().await;
        let plugin: Plugin = get(s.vault()?, PLUGIN, id)?
            .ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        if !plugin.enabled || !plugin.placements.contains(&PluginPlacement::Widget) {
            return Err(invalid(format!(
                "plugin {} is turned off or not placed in widgets",
                plugin.name
            )));
        }
        // Its code (and what it logs) stays within the environments the user allowed it.
        if !plugin.environments.is_empty()
            && envs.iter().any(|e| !plugin.environments.contains(&e.id))
        {
            return Err(invalid(format!(
                "plugin {} may not run on all of this widget's environments",
                plugin.name
            )));
        }
        Ok(plugin.html)
    }

    /// A turned-on plugin holding `permission`.
    async fn allowed_plugin(&self, id: &str, permission: PluginPermission) -> Result<Plugin> {
        let s = self.inner.lock().await;
        let plugin: Plugin = get(s.vault()?, PLUGIN, id)?
            .ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        if !plugin.enabled {
            return Err(invalid("the plugin is turned off"));
        }
        if !plugin.permissions.contains(&permission) {
            return Err(OdxError::Denied);
        }
        Ok(plugin)
    }

    /// Keeps a line a plugin page logged; the oldest go first past MAX_PLUGIN_LOGS.
    pub fn plugin_log(&self, id: &str, level: &str, message: &str) {
        let level = match level {
            "error" => "error",
            "warn" => "warn",
            "info" => "info",
            _ => "log",
        };
        let mut logs = self
            .plugin_logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Bounded by ids too: the window names the plugin, and a stale id must not grow the map.
        if !logs.contains_key(id) && logs.len() >= MAX_PLUGINS {
            return;
        }
        let lines = logs.entry(id.to_owned()).or_default();
        if lines.len() >= MAX_PLUGIN_LOGS {
            lines.pop_front();
        }
        lines.push_back(PluginLog {
            at: Utc::now(),
            level,
            message: message.chars().take(MAX_LOG_MESSAGE).collect(),
        });
    }

    fn forget_plugin_logs(&self, id: &str) {
        self.plugin_logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id);
    }

    /// What a plugin page logged since the app started (or the last clear), oldest first.
    pub(crate) fn plugin_logs(&self, id: &str, clear: bool) -> Vec<PluginLog> {
        let mut logs = self
            .plugin_logs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if clear {
            logs.remove(id).map(Vec::from).unwrap_or_default()
        } else {
            logs.get(id)
                .map(|lines| lines.iter().cloned().collect())
                .unwrap_or_default()
        }
    }

    /// The id of the environment a plugin names by id or name.
    async fn plugin_environment(&self, plugin: &Plugin, wanted: Option<&str>) -> Result<String> {
        let wanted = wanted.map(str::trim).unwrap_or("");
        let s = self.inner.lock().await;
        let data = s.vault()?.data();
        let env = data
            .environments
            .iter()
            .find(|e| e.id == wanted || e.name.eq_ignore_ascii_case(wanted))
            .ok_or_else(|| invalid("environment: the id or name of an Odx environment"))?;
        if !plugin.environments.is_empty() && !plugin.environments.contains(&env.id) {
            return Err(invalid(format!(
                "environment {} is outside the plugin's environments",
                env.name
            )));
        }
        Ok(env.id.clone())
    }

    /// A read-only method a plugin calls (`odx.call`): one of the methods Odx treats as reads, on its models.
    pub async fn plugin_call(
        &self,
        id: &str,
        call: ShellCall,
    ) -> std::result::Result<ShellResult, ToolError> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooRead).await?;
        if !plugin.models.contains(&call.model) {
            return Err(ToolError::invalid(format!(
                "model {} is not among the plugin's models",
                call.model
            )));
        }
        if !crate::tools::registry::is_read_method(&call.method) {
            return Err(ToolError::invalid(format!(
                "{} is not a read method (read, search, search_read, search_count, read_group, name_search, fields_get, get_views, get_external_id, check_access_rights); writes go through odx.write",
                call.method
            )));
        }
        self.plugin_environment(&plugin, Some(&call.environment_id))
            .await?;
        self.shell_call(ShellCall {
            client_id: None,
            client_revision: None,
            ..call
        })
        .await
    }

    /// The fields of one of a plugin's models (`odx.fields`), for pages that build forms or columns.
    pub async fn plugin_fields(
        &self,
        id: &str,
        environment: &str,
        model: &str,
    ) -> Result<Vec<FieldInfo>> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooRead).await?;
        let model = model.trim();
        if !plugin.models.iter().any(|m| m == model) {
            return Err(invalid(format!(
                "model {model} is not among the plugin's models"
            )));
        }
        let env_id = self.plugin_environment(&plugin, Some(environment)).await?;
        self.dashboard_fields(&env_id, model).await
    }

    /// A read a plugin page asks for (`odx.query`): one of its models, on the environment it names.
    pub async fn plugin_query(&self, id: &str, query: ArtifactQuery) -> Result<Value> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooRead).await?;
        let model = query.model.trim().to_owned();
        if !plugin.models.contains(&model) {
            return Err(invalid(format!(
                "model {model} is not among the plugin's models"
            )));
        }
        if query.offset > MAX_ARTIFACT_QUERY_OFFSET {
            return Err(invalid("offset is limited to 100000"));
        }
        let env_id = self
            .plugin_environment(&plugin, query.environment.as_deref())
            .await?;
        let ds = ArtifactDataset {
            name: "query".into(),
            kind: query.kind,
            model,
            domain: query.domain,
            fields: query.fields.iter().map(|f| f.trim().to_owned()).collect(),
            groupby: query.groupby.iter().map(|g| g.trim().to_owned()).collect(),
            order: query
                .order
                .map(|o| o.trim().to_owned())
                .filter(|o| !o.is_empty()),
            limit: query.limit,
            environment_id: None,
        };
        validate_dataset(&ds)?;
        self.run_dataset(
            &env_id,
            &ds,
            query.offset,
            chrono::Local::now().date_naive(),
            Utc::now(),
            None,
        )
        .await
        .map(|(value, _)| value)
        .map_err(OdxError::Invalid)
    }

    /// A write the user confirmed in the window for a plugin: the Terminal's path, so write modes,
    /// rules and the audit apply as to any write the user makes.
    pub async fn plugin_write(
        &self,
        id: &str,
        call: ShellCall,
    ) -> std::result::Result<ShellResult, ToolError> {
        let plugin = self.allowed_plugin(id, PluginPermission::OdooWrite).await?;
        if !plugin.models.contains(&call.model) {
            return Err(ToolError::invalid(format!(
                "model {} is not among the plugin's models",
                call.model
            )));
        }
        self.plugin_environment(&plugin, Some(&call.environment_id))
            .await?;
        self.shell_call(ShellCall {
            client_id: None,
            client_revision: None,
            ..call
        })
        .await
    }

    pub async fn plugin_storage(&self, id: &str) -> Result<Value> {
        self.allowed_plugin(id, PluginPermission::Storage).await?;
        let s = self.inner.lock().await;
        Ok(get(s.vault()?, STORAGE, &storage_id(id))?.unwrap_or(Value::Null))
    }
    pub async fn set_plugin_storage(&self, id: &str, value: Value) -> Result<()> {
        self.allowed_plugin(id, PluginPermission::Storage).await?;
        let data = serde_json::to_vec(&value)?;
        if data.len() > MAX_STORAGE_BYTES {
            return Err(invalid(format!(
                "plugin storage holds up to {MAX_STORAGE_BYTES} bytes of JSON"
            )));
        }
        let s = self.inner.lock().await;
        let v = s.vault()?;
        put(v, STORAGE, &storage_id(id), v.now(), &data)
    }

    /// Names of the secrets stored for a plugin's calls; their values never leave the core.
    pub async fn plugin_secret_names(&self, id: &str) -> Result<Vec<String>> {
        let s = self.inner.lock().await;
        let secrets: BTreeMap<String, String> =
            get(s.vault()?, SECRETS, &secrets_id(id))?.unwrap_or_default();
        Ok(secrets.into_keys().collect())
    }

    /// From the window only: sets each named secret, or removes it when its value is None.
    pub async fn set_plugin_secrets(
        &self,
        id: &str,
        changes: BTreeMap<String, Option<String>>,
    ) -> Result<Vec<String>> {
        let s = self.inner.lock().await;
        let v = s.vault()?;
        let plugin: Plugin =
            get(v, PLUGIN, id)?.ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        if !plugin.permissions.contains(&PluginPermission::Net) {
            return Err(invalid("only plugins with the net permission use secrets"));
        }
        let mut secrets: BTreeMap<String, String> =
            get(v, SECRETS, &secrets_id(id))?.unwrap_or_default();
        for (name, value) in changes {
            if name.is_empty()
                || name.len() > 40
                || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(invalid("secret names are 1 to 40 letters, digits or _"));
            }
            match value {
                Some(value)
                    if value.is_empty()
                        || value.len() > 4096
                        || value.chars().any(char::is_control) =>
                {
                    return Err(invalid("a secret is 1 to 4096 characters on one line"));
                }
                Some(value) => {
                    secrets.insert(name, value);
                }
                None => {
                    secrets.remove(&name);
                }
            }
        }
        if secrets.len() > MAX_PLUGIN_SECRETS {
            return Err(invalid(format!(
                "a plugin keeps up to {MAX_PLUGIN_SECRETS} secrets"
            )));
        }
        put(
            v,
            SECRETS,
            &secrets_id(id),
            v.now(),
            &serde_json::to_vec(&secrets)?,
        )?;
        Ok(secrets.into_keys().collect())
    }

    /// A call to one of the plugin's hosts, made here so it is checked, recorded in Activity and
    /// given the plugin's secrets without the page seeing them. No redirects are followed.
    pub async fn plugin_fetch(&self, id: &str, request: PluginFetch) -> Result<Value> {
        let plugin = self.allowed_plugin(id, PluginPermission::Net).await?;
        let url = reqwest::Url::parse(request.url.trim())
            .map_err(|_| invalid("url must be an absolute https:// URL"))?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return Err(invalid("url must be https://, without credentials in it"));
        }
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let port = url.port_or_known_default().unwrap_or(443);
        if !host_allowed(&plugin.hosts, &host, port) {
            return Err(invalid(format!(
                "{host}:{port} is not among the plugin's hosts"
            )));
        }
        let method = request
            .method
            .as_deref()
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        if !["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].contains(&method.as_str()) {
            return Err(invalid("method: GET, POST, PUT, PATCH, DELETE or HEAD"));
        }
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|_| invalid("method is not valid"))?;
        let body = request.body.unwrap_or_default();
        if body.len() > MAX_FETCH_BODY {
            return Err(invalid(format!(
                "a request body is up to {MAX_FETCH_BODY} bytes"
            )));
        }
        let given = request.headers.unwrap_or_default();
        if given.len() > MAX_FETCH_HEADERS {
            return Err(invalid(format!("up to {MAX_FETCH_HEADERS} headers")));
        }
        let secrets: BTreeMap<String, String> = {
            let s = self.inner.lock().await;
            get(s.vault()?, SECRETS, &secrets_id(id))?.unwrap_or_default()
        };
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in given {
            let name = reqwest::header::HeaderName::from_bytes(name.trim().as_bytes())
                .map_err(|_| invalid(format!("header name {name} is not valid")))?;
            if matches!(
                name.as_str(),
                "host" | "content-length" | "connection" | "transfer-encoding"
            ) {
                return Err(invalid(format!("Odx sets the {name} header itself")));
            }
            let mut value =
                reqwest::header::HeaderValue::from_str(&with_secrets(&value, &secrets)?)
                    .map_err(|_| invalid(format!("header {name} has a value that is not valid")))?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        // The record names the call, never header values or the body: they may hold secrets.
        let operation = format!("fetch:{host}");
        let mut audit = self
            .log_as(
                None,
                "",
                &operation,
                AuditOutcome::Attempted,
                AuditDetails::outside(&serde_json::json!({
                    "plugin": plugin.name,
                    "method": method.as_str(),
                    "url": url.as_str(),
                    "headers": headers.keys().map(|k| k.as_str()).collect::<Vec<_>>(),
                    "body_bytes": body.len(),
                })),
            )
            .await?;
        // Some APIs echo the request, headers included: the page never gets a secret back.
        let result = fetch(method, url, headers, body).await.map(|mut response| {
            if let Some(text) = response["body"].as_str() {
                response["body"] = hide_secrets(text, &secrets).into();
            }
            response
        });
        let nowhere = crate::config::Environment::default();
        match &result {
            Ok(response) => audit.finish(
                &nowhere,
                Ok(&serde_json::json!({
                    "status": response["status"],
                    "truncated": response["truncated"],
                })),
            ),
            Err(error) => audit.finish_odx_error(&nowhere, error),
        }
        let outcome = if result.is_ok() {
            AuditOutcome::Succeeded
        } else {
            AuditOutcome::Failed
        };
        self.log_outcome_as(audit, None, "", &operation, outcome)
            .await?;
        result
    }
}

/// Each secret value replaced by its name; longest first, so a secret inside another one is not split.
fn hide_secrets(text: &str, secrets: &BTreeMap<String, String>) -> String {
    let mut secrets: Vec<_> = secrets.iter().collect();
    secrets.sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
    let mut text = text.to_owned();
    for (name, value) in secrets {
        text = text.replace(value.as_str(), &format!("[secret:{name}]"));
    }
    text
}

async fn fetch(
    method: reqwest::Method,
    url: reqwest::Url,
    headers: reqwest::header::HeaderMap,
    body: String,
) -> Result<Value> {
    let failed = |e: reqwest::Error| OdxError::Upstream(e.without_url().to_string());
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let client = match CLIENT.get() {
        Some(client) => client,
        None => {
            let client = reqwest::Client::builder()
                .user_agent(concat!("Odx/", env!("CARGO_PKG_VERSION")))
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .map_err(|_| OdxError::Upstream("could not create HTTP client".into()))?;
            CLIENT.get_or_init(|| client)
        }
    };
    let mut call = client.request(method, url).headers(headers);
    if !body.is_empty() {
        call = call.body(body);
    }
    let mut response = call.send().await.map_err(failed)?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        let room = MAX_FETCH_RESPONSE - bytes.len();
        if chunk.len() > room {
            bytes.extend_from_slice(&chunk[..room]);
            truncated = true;
            break;
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::json!({
        "status": status,
        "ok": (200..300).contains(&status),
        "content_type": content_type,
        "body": String::from_utf8_lossy(&bytes),
        "truncated": truncated,
    }))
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
            actions: Vec::new(),
            hosts: Vec::new(),
            tools: Vec::new(),
            environments: Vec::new(),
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
        ] {
            net.hosts = vec![bad.into()];
            assert!(clean_plugin(net.clone()).is_err(), "{bad}");
        }
        let mut hosts_only = draft(vec![], &[]);
        hosts_only.hosts = vec!["api.example.com".into()];
        assert!(clean_plugin(hosts_only).is_err(), "hosts without net");
    }

    #[test]
    fn calls_reach_only_listed_hosts_and_secrets_fill_headers() {
        let hosts = [
            "api.example.com".to_owned(),
            "*.example.org:8443".to_owned(),
        ];
        assert!(host_allowed(&hosts, "api.example.com", 443));
        assert!(!host_allowed(&hosts, "api.example.com", 8443));
        assert!(!host_allowed(&hosts, "evil-api.example.com", 443));
        assert!(host_allowed(&hosts, "eu.example.org", 8443));
        assert!(
            !host_allowed(&hosts, "example.org", 8443),
            "a wildcard needs a subdomain"
        );
        assert!(!host_allowed(&hosts, "badexample.org", 8443));
        let secrets = BTreeMap::from([("TOKEN".to_owned(), "s3cr3t".to_owned())]);
        assert_eq!(
            with_secrets("Bearer {{secret:TOKEN}}", &secrets).unwrap(),
            "Bearer s3cr3t"
        );
        assert!(with_secrets("{{secret:OTHER}}", &secrets).is_err());
        assert!(with_secrets("{{secret:TOKEN", &secrets).is_err());
        assert_eq!(with_secrets("plain", &secrets).unwrap(), "plain");
        assert_eq!(
            hide_secrets(r#"{"sent":"Bearer s3cr3t"}"#, &secrets),
            r#"{"sent":"Bearer [secret:TOKEN]"}"#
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
