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
    proxy::ProxySettings,
    shell::{ShellCall, ShellResult},
    vault::Vault,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::Arc,
};
use uuid::Uuid;

mod bridge;
mod context_rules;
mod credentials;
mod events;
mod facts;
mod fetch;
mod health;
mod links;
mod mcp_context;
mod rules;
mod sources;
mod strict;
mod validate;

pub use context_rules::*;
pub use credentials::*;
pub use events::*;
pub use facts::*;
pub use health::*;
pub use links::*;
pub(crate) use mcp_context::filter_plugin_mcp_context;
pub use mcp_context::*;
pub use rules::*;
pub use sources::*;
pub(crate) use strict::parse_strict;
use strict::strict;
pub(crate) use validate::clean_css;
use validate::*;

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
pub const MAX_PLUGIN_TABLE_VIEWS: usize = 10;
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
    /// the secrets the user stored for the plugin; the page does not get them (responses are masked).
    #[serde(rename = "net")]
    Net,
    /// Declare credential flows (`credential_flows`) that Odx runs to sign into environments in its scope.
    /// The plugin page never sees the captured credential.
    #[serde(rename = "credentials")]
    Credentials,
    /// Declare policy rule packs (`rule_packs`) that the user can activate globally or per environment.
    #[serde(rename = "rules")]
    Rules,
    /// Declare environment sources (`environment_sources`) that propose drafts for user-reviewed import.
    #[serde(rename = "environment_sources")]
    EnvironmentSources,
    /// Declare static MCP context (`resources` and `prompts`) that MCP agents can list and read.
    /// Odx serves the declared text directly; reading it never executes the plugin.
    #[serde(rename = "mcp_context")]
    McpContext,
    /// Add or remove Odoo context keys (`context_rules`) for calls matching their filters.
    #[serde(rename = "context_rules")]
    ContextRules,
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
    /// Replaces the default Terminal table for its declared `table_views` models.
    #[serde(rename = "table_view")]
    TableView,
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

/// One of a Terminal table's models that a plugin can render in its own view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PluginTableView {
    /// Technical model name whose Terminal tables it can render.
    pub model: String,
    /// Label shown on the toggle that switches to this view; 1 to 80 characters.
    pub label: String,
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

/// Whether a saved plugin reaches exactly what a new draft declares (permissions, models, placements,
/// table views, hosts, tools, environments and declarative contributions); only a change of reach turns it off.
pub(super) fn keeps_reach(plugin: &Plugin, draft: &PluginDraft, environments: &[String]) -> bool {
    plugin.permissions == draft.permissions
        && plugin.models == draft.models
        && plugin.placements == draft.placements
        && plugin.table_views == draft.table_views
        && plugin.hosts == draft.hosts
        && plugin.tools == draft.tools
        && plugin.environments == environments
        && plugin.credential_flows == draft.credential_flows
        && plugin.rule_packs == draft.rule_packs
        && plugin.health_checks == draft.health_checks
        && plugin.environment_sources == draft.environment_sources
        && plugin.resources == draft.resources
        && plugin.prompts == draft.prompts
        && plugin.environment_facts == draft.environment_facts
        && plugin.context_rules == draft.context_rules
        && plugin.links == draft.links
        && plugin.events == draft.events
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
    /// Terminal table views offered by this plugin when it holds the `table_view` placement.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginTableView>>", optional))]
    pub table_views: Vec<PluginTableView>,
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
    /// Declarative credential flows offered by this plugin when it holds the `credentials` permission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<CredentialFlow>>", optional))]
    pub credential_flows: Vec<CredentialFlow>,
    /// Declarative policy rule packs offered by this plugin when it holds the `rules` permission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginRulePack>>", optional))]
    pub rule_packs: Vec<PluginRulePack>,
    /// Per-environment health checks (declarative `search_count`/`read_group` or bridge-reported).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginHealthCheck>>", optional))]
    pub health_checks: Vec<PluginHealthCheck>,
    /// Environment sources offered by this plugin when it holds the `environment_sources` permission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginEnvironmentSource>>", optional))]
    pub environment_sources: Vec<PluginEnvironmentSource>,
    /// Static MCP resources offered by this plugin when it holds the `mcp_context` permission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginResource>>", optional))]
    pub resources: Vec<PluginResource>,
    /// Static MCP prompt templates offered by this plugin when it holds the `mcp_context` permission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginPrompt>>", optional))]
    pub prompts: Vec<PluginPrompt>,
    /// Per-environment computed metadata (declarative reads or bridge-reported facts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginEnvironmentFact>>", optional))]
    pub environment_facts: Vec<PluginEnvironmentFact>,
    /// Context transformation rules applied before calls when it holds the `context_rules` permission.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginContextRule>>", optional))]
    pub context_rules: Vec<PluginContextRule>,
    /// External links opened from environment details, Ctrl+K and Terminal tables (URL templates).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginLink>>", optional))]
    pub links: Vec<PluginLink>,
    /// Events its page may emit (`odx.emit`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginEvent>>", optional))]
    pub events: Vec<PluginEvent>,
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
    /// Required unless the plugin is declarative-only (no placements, tools, actions or bridge-driven
    /// contributions): a page, tool, action or bridge check/source needs its HTML.
    #[serde(default)]
    pub html: String,
    #[serde(default)]
    pub permissions: Vec<PluginPermission>,
    #[serde(default)]
    pub models: Vec<String>,
    /// Empty means no page for a declarative-only plugin, or a page otherwise.
    #[serde(default)]
    pub placements: Vec<PluginPlacement>,
    /// Terminal table views offered when the plugin declares the `table_view` placement.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginTableView>>", optional))]
    pub table_views: Vec<PluginTableView>,
    #[serde(default, deserialize_with = "strict")]
    pub actions: Vec<PluginAction>,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginTool>>", optional))]
    pub tools: Vec<PluginTool>,
    /// Environment ids or names it may use; empty means all.
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub environments: Vec<String>,
    /// Declarative credential flows offered when the plugin declares the `credentials` permission.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<CredentialFlow>>", optional))]
    pub credential_flows: Vec<CredentialFlow>,
    /// Declarative policy rule packs offered when the plugin declares the `rules` permission.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginRulePack>>", optional))]
    pub rule_packs: Vec<PluginRulePack>,
    /// Per-environment health checks declared by this plugin.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginHealthCheck>>", optional))]
    pub health_checks: Vec<PluginHealthCheck>,
    /// Environment sources offered when the plugin declares the `environment_sources` permission.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginEnvironmentSource>>", optional))]
    pub environment_sources: Vec<PluginEnvironmentSource>,
    /// Static MCP resources offered when the plugin declares the `mcp_context` permission.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginResource>>", optional))]
    pub resources: Vec<PluginResource>,
    /// Static MCP prompt templates offered when the plugin declares the `mcp_context` permission.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginPrompt>>", optional))]
    pub prompts: Vec<PluginPrompt>,
    /// Per-environment computed metadata declared by this plugin.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginEnvironmentFact>>", optional))]
    pub environment_facts: Vec<PluginEnvironmentFact>,
    /// Context transformation rules applied when the plugin declares the `context_rules` permission.
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginContextRule>>", optional))]
    pub context_rules: Vec<PluginContextRule>,
    /// External links opened from environment details, Ctrl+K and Terminal tables (URL templates).
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginLink>>", optional))]
    pub links: Vec<PluginLink>,
    /// Events its page may emit (`odx.emit`).
    #[serde(default, deserialize_with = "strict")]
    #[cfg_attr(test, ts(as = "Option<Vec<PluginEvent>>", optional))]
    pub events: Vec<PluginEvent>,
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

/// Every plugin, parsed once per change: policy, context rules, facts and links read them on each call.
fn plugins_in(vault: &Vault) -> Result<Arc<Vec<Plugin>>> {
    let mut cached = vault.plugins.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(plugins) = cached.as_ref() {
        return Ok(plugins.clone());
    }
    let plugins = Arc::new(list(vault, PLUGIN)?);
    *cached = Some(plugins.clone());
    Ok(plugins)
}

fn forget_plugins(vault: &Vault) {
    *vault.plugins.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Ids authors choose inside a manifest: 1 to 40 ASCII letters, digits, `_` or `-`.
fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Inserts into a cache of at most `max` entries, dropping the oldest one to make room.
fn insert_bounded<K: Eq + std::hash::Hash + Clone, V>(
    cache: &mut HashMap<K, V>,
    max: usize,
    key: K,
    value: V,
    recorded_at: impl Fn(&V) -> std::time::Instant,
) {
    if !cache.contains_key(&key)
        && cache.len() >= max
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, entry)| recorded_at(entry))
            .map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(key, value);
}

impl Plugin {
    /// Whether the user lets it use environment `id`: an empty scope means all of them.
    pub(crate) fn covers(&self, id: &str) -> bool {
        self.environments.is_empty() || self.environments.iter().any(|allowed| allowed == id)
    }
    pub(crate) fn active_in(&self, id: &str) -> bool {
        self.enabled && self.covers(id)
    }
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
    })?;
    if kind == PLUGIN {
        forget_plugins(vault);
    }
    Ok(())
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

/// Deletes `id` of `kind` (and what a plugin kept or the user set for it); whether it existed.
fn delete(vault: &Vault, kind: &str, id: &str) -> Result<bool> {
    let deleted = crate::database::blocking(|| {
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
                events::drop_events_and_routes(tx, id)?;
            }
            Ok(deleted > 0)
        })
    })?;
    if kind == PLUGIN {
        forget_plugins(vault);
    }
    Ok(deleted)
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
        Ok(plugins_in(s.vault()?)?.to_vec())
    }
    pub async fn save_plugin(&self, draft: PluginDraft) -> Result<Plugin> {
        self.save_plugin_as(draft, None).await
    }
    /// What an enabled plugin answered or computed under its previous version is not reused.
    fn forget_plugin_results(&self, id: &str) {
        self.clear_plugin_health_checks(id);
        self.clear_plugin_facts(id);
        self.dashboard_rpc_cache.clear();
    }
    /// `client`: the label of the MCP client saving it, `None` for the user in the window.
    pub(crate) async fn save_plugin_as(
        &self,
        draft: PluginDraft,
        client: Option<&str>,
    ) -> Result<Plugin> {
        let mut draft = clean_plugin(draft)?;
        let mut s = self.inner.lock().await;
        let v = s.vault()?;
        let existing = plugins_in(v)?;
        let ids: Vec<&str> = existing.iter().map(|p| p.id.as_str()).collect();
        let id = save_id(draft.id.as_deref(), &ids, MAX_PLUGINS, "plugin")?;
        let environments = scope_ids(v, &draft.environments)?;
        draft.resources = mcp_context::resolve_resources(v, draft.resources, &environments)?;
        draft.prompts = mcp_context::resolve_prompts(v, draft.prompts, &environments)?;
        resolve_context_rule_environments(v, &mut draft.context_rules, &environments)?;
        let previous = existing.iter().find(|p| p.id == id);
        let same_reach = |p: &Plugin| keeps_reach(p, &draft, &environments);
        // Renaming or new actions keep it on; anything that changes what it runs or reaches turns it off,
        // except new code of a plugin the user lets take code updates.
        let enabled = previous.is_some_and(|p| {
            p.enabled && same_reach(p) && (p.html == draft.html || p.code_updates)
        });
        let code_updates = previous.is_some_and(|p| p.code_updates && same_reach(p));
        let reach_changed = previous.is_some_and(|p| !same_reach(p));
        // Staying on needs the same reach, which includes identical rule packs: then they all stay in force.
        if client.is_some()
            && !enabled
            && let Some(p) = previous
        {
            rules::refuse_client_change(v, p)?;
        }
        if let Some(p) = previous {
            keep_revision(v, p)?;
            // What it logged under its old reach must not reach a client allowed only on the new one.
            if reach_changed {
                self.forget_plugin_logs(&id);
                events::drop_events(v, &id)?;
            }
        }
        let plugin = Plugin {
            id: id.clone(),
            name: draft.name,
            description: draft.description,
            icon: draft.icon,
            html: draft.html,
            permissions: draft.permissions,
            models: draft.models,
            placements: draft.placements,
            table_views: draft.table_views,
            actions: draft.actions,
            hosts: draft.hosts,
            tools: draft.tools,
            environments,
            credential_flows: draft.credential_flows,
            rule_packs: draft.rule_packs,
            health_checks: draft.health_checks,
            environment_sources: draft.environment_sources,
            resources: draft.resources,
            prompts: draft.prompts,
            environment_facts: draft.environment_facts,
            context_rules: draft.context_rules,
            links: draft.links,
            events: draft.events,
            enabled,
            code_updates,
            author: client.unwrap_or("user").to_owned(),
            // Always later than the version it replaces: rule revisions and reviews are told apart by it.
            updated_at: previous.map_or(v.now(), |p| {
                v.now()
                    .max(p.updated_at + chrono::Duration::microseconds(1))
            }),
        };
        put(
            v,
            PLUGIN,
            &plugin.id,
            plugin.updated_at,
            &serde_json::to_vec(&plugin)?,
        )?;
        if let Some(p) = previous {
            self.clear_dropped_credential_profiles(p, &plugin);
        }
        self.forget_plugin_results(&id);
        if reach_changed || !enabled {
            let prefix = rules::plugin_rule_id_prefix(&id, None);
            crate::policy::revoke_rules_with_prefix(&mut s, &prefix);
        }
        if let Some(p) = previous {
            rules::drop_changed_activations(s.vault_mut()?, p, &plugin.rule_packs)?;
        }
        Ok(plugin)
    }
    pub async fn delete_plugin(&self, id: &str) -> Result<()> {
        self.delete_plugin_as(id, false).await
    }
    pub(crate) async fn delete_plugin_as(&self, id: &str, by_client: bool) -> Result<()> {
        let mut s = self.inner.lock().await;
        if by_client && let Some(plugin) = plugins_in(s.vault()?)?.iter().find(|p| p.id == id) {
            rules::refuse_client_change(s.vault()?, plugin)?;
        }
        if !delete(s.vault()?, PLUGIN, id)? {
            return Err(invalid(format!("plugin {id} not found")));
        }
        if let Ok(v) = s.vault_mut()
            && v.data()
                .enabled_rule_packs
                .iter()
                .any(|a| a.plugin_id == id)
        {
            let _ = v.update(|data| {
                data.enabled_rule_packs.retain(|a| a.plugin_id != id);
                Ok(())
            });
        }
        let prefix = rules::plugin_rule_id_prefix(id, None);
        crate::policy::revoke_rules_with_prefix(&mut s, &prefix);
        drop(s);
        self.forget_plugin_logs(id);
        self.forget_plugin_results(id);
        let _ = self.clear_credential_profile(id, None);
        Ok(())
    }

    /// Turns on the version the user reviewed: refused when the plugin was saved again since `reviewed`
    /// (its `updated_at`), so a change made while the review was open is not approved unseen.
    pub async fn enable_reviewed_plugin(&self, id: &str, reviewed: &str) -> Result<Plugin> {
        let reviewed: DateTime<Utc> = reviewed
            .parse()
            .map_err(|_| invalid("reviewed: the plugin's updated_at"))?;
        self.set_enabled(id, true, Some(reviewed)).await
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

    /// Saves earlier version `revision` (its `updated_at`) as the current one; the usual rules say whether
    /// it stays on. `client` as in `save_plugin_as`.
    pub async fn restore_plugin_revision(
        &self,
        id: &str,
        revision: &str,
        client: Option<&str>,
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
                table_views: old.table_views,
                actions: old.actions,
                hosts: old.hosts,
                tools: old.tools,
                environments: old.environments,
                credential_flows: old.credential_flows,
                rule_packs: old.rule_packs,
                health_checks: old.health_checks,
                environment_sources: old.environment_sources,
                resources: old.resources,
                prompts: old.prompts,
                environment_facts: old.environment_facts,
                context_rules: old.context_rules,
                links: old.links,
                events: old.events,
            },
            client,
        )
        .await
    }

    /// The user's decision, from the window only: MCP clients cannot turn plugins on.
    pub async fn set_plugin_enabled(&self, id: &str, enabled: bool) -> Result<Plugin> {
        self.set_enabled(id, enabled, None).await
    }
    /// `reviewed` is checked under the same lock as the write, so no save slips in between.
    async fn set_enabled(
        &self,
        id: &str,
        enabled: bool,
        reviewed: Option<DateTime<Utc>>,
    ) -> Result<Plugin> {
        let mut s = self.inner.lock().await;
        let v = s.vault()?;
        let mut plugin: Plugin =
            get(v, PLUGIN, id)?.ok_or_else(|| invalid(format!("plugin {id} not found")))?;
        if reviewed.is_some_and(|at| at != plugin.updated_at) {
            return Err(OdxError::validation(
                "validation.extension.changed",
                "the plugin changed while you reviewed it; review it again",
            ));
        }
        plugin.enabled = enabled;
        put(
            v,
            PLUGIN,
            &plugin.id,
            plugin.updated_at,
            &serde_json::to_vec(&plugin)?,
        )?;
        self.forget_plugin_results(&plugin.id);
        if !enabled {
            let prefix = rules::plugin_rule_id_prefix(&plugin.id, None);
            crate::policy::revoke_rules_with_prefix(&mut s, &prefix);
        }
        Ok(plugin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn table_view_plugin_and_draft() -> (Plugin, PluginDraft) {
        let plugin: Plugin = serde_json::from_value(json!({
            "id": "p1",
            "name": "Order cards",
            "html": "<p>cards</p>",
            "placements": ["table_view"],
            "table_views": [{ "model": "sale.order", "label": "Order cards" }],
            "enabled": true,
            "code_updates": true,
            "author": "user",
            "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let draft: PluginDraft = serde_json::from_value(json!({
            "id": "p1",
            "name": "Order cards",
            "html": "<p>cards</p>",
            "placements": ["table_view"],
            "table_views": [{ "model": "sale.order", "label": "Order cards" }]
        }))
        .unwrap();
        (plugin, draft)
    }

    #[test]
    fn changing_table_views_or_their_placement_changes_reach() {
        let (plugin, draft) = table_view_plugin_and_draft();
        assert!(keeps_reach(&plugin, &draft, &[]));

        let mut changed_label: PluginDraft = serde_json::from_value(json!({
            "id": "p1",
            "name": "Order cards",
            "html": "<p>cards</p>",
            "placements": ["table_view"],
            "table_views": [{ "model": "sale.order", "label": "Sales" }]
        }))
        .unwrap();
        assert!(
            !keeps_reach(&plugin, &changed_label, &[]),
            "a changed label is a changed manifest"
        );

        changed_label.table_views[0].model = "res.partner".into();
        assert!(!keeps_reach(&plugin, &changed_label, &[]));

        let mut removed: PluginDraft = serde_json::from_value(json!({
            "id": "p1",
            "name": "Order cards",
            "html": "<p>cards</p>",
            "placements": ["page"],
            "table_views": [{ "model": "sale.order", "label": "Order cards" }]
        }))
        .unwrap();
        assert!(!keeps_reach(&plugin, &removed, &[]));

        removed.table_views.clear();
        assert!(!keeps_reach(&plugin, &removed, &[]));
    }
}
