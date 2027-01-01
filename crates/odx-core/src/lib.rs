// Unit tests include tests/support (an integration-test module), which names this crate odx_core.
#[cfg(test)]
extern crate self as odx_core;

pub(crate) mod activity;
pub(crate) mod approval;
pub mod audit;
pub(crate) mod backup;
pub(crate) mod clients;
pub(crate) mod config;
pub mod context;
pub(crate) mod dashboards;
pub(crate) mod environments;
pub mod error;
pub(crate) mod execution;
pub(crate) mod extensions;
pub mod favicon;
pub mod headers;
pub(crate) mod limits;
pub(crate) mod nested;
pub(crate) mod odoo;
pub mod output;
pub(crate) mod policed;
pub mod policy;
pub mod proxy;
pub mod security;
pub(crate) mod shell;
pub(crate) mod tools;
pub mod transports;
#[cfg(test)]
mod ui_limits;
pub(crate) mod undo;
pub(crate) mod vault;
pub(crate) mod views;

pub use activity::{ActivityCursor, ActivityEvent, ActivityFilter, ActivityPage};
pub use approval::{ApprovalNotice, Corrections, PendingApproval};
pub use audit::AuditDetails;
pub use backup::{BackupFile, BackupView};
pub use clients::{
    AgentProcess, Capability, ClientIdentity, ClientScope, ClientView, ConnectionGuard,
    IssuedToken, McpConnectionInfo,
};
pub use config::{
    CredentialProvider, Environment, EnvironmentDraft, EnvironmentSourceRef, Protocol, Settings,
    Stage, WriteMode,
};
pub use dashboards::{
    AlertCondition, ArtifactDataset, ArtifactDatasetKind, ArtifactQuery, ChartPoint, ChartType,
    ColumnFormat, ComputedColumn, Dashboard, DashboardDraft, DashboardPage, DashboardParam,
    DashboardRevision, DashboardRunResult, DashboardWidget, FieldInfo, KpiAggregate, KpiFormat,
    KpiSparkline, KpiValue, ModelInfo, ParamKind, ParamOption, PivotRow, TableColumn, ViewAlert,
    ViewRunSummary, ViewSchedule, ViewScheduleDraft, WidgetAction, WidgetEnvironment,
    WidgetRunData, WidgetRunResult, WidgetSpec,
};
pub use environments::{EnvironmentView, HealthReport};
pub use execution::{Core, DesktopRequest, SettingsView};
pub use extensions::{
    BatchSignInItem, BatchSignInProgress, BatchSignInReport, BatchSignInStatus, BrowserCapture,
    BrowserFlowDriver, BrowserProfile, BrowserStepOutcome, BrowserStepRequest, CredentialApply,
    CredentialFlow, CredentialFlowOutcome, CredentialStep, DENIED_CONTEXT_KEYS, EmittedEvent,
    EnabledRulePack, EnvironmentFactKind, EnvironmentFactValue, EnvironmentSourceApply,
    EnvironmentSourceApplyReport, EnvironmentSourceDiff, EnvironmentSourceDraft,
    EnvironmentSourceKind, EnvironmentSourceMapping, EventRoute, HealthCheckKind,
    HealthCheckResult, HealthCheckStatus, HttpCapture, MAX_CACHED_FACTS, MAX_EVENT_DATA,
    MAX_FACT_KEY_CHARS, MAX_FACT_LABEL_CHARS, MAX_FACT_VALUE_CHARS, MAX_LINK_ID, MAX_LINK_LABEL,
    MAX_LINK_URL, MAX_PLUGIN_FACTS, MAX_PLUGIN_LINKS, MAX_PLUGIN_PROMPTS, MAX_PLUGIN_RESOURCES,
    MAX_PLUGIN_TABLE_VIEWS, MAX_PLUGIN_TOTAL_CONTEXT_BYTES, MAX_PROMPT_BYTES, MAX_QUEUED_EVENTS,
    MAX_RESOURCE_BYTES, McpPromptEntry, McpPromptResult, McpResourceContent, McpResourceEntry,
    Plugin, PluginAction, PluginContextRule, PluginDraft, PluginEnvironmentFact,
    PluginEnvironmentSource, PluginEvent, PluginEventsView, PluginFetch, PluginHealthCheck,
    PluginLink, PluginPermission, PluginPlacement, PluginPrompt, PluginPromptArgument,
    PluginResource, PluginRulePack, PluginRuleSpec, PluginTableView, PluginTool,
    ResolvedPluginLink, RulePackView, SourceDiffChanged, SourceDiffRemoved, SourceDiffSkipped,
    SourceHeader, Theme, ThemeAnimation, ThemeBackground, ThemeBase, ThemeDraft,
    browser_capture_url_allowed, capture_from_cookies, capture_from_fragment, capture_from_query,
    decode_plugin_file, evaluate_thresholds, extract_expires_in_from_url, is_denied_context_key,
    render_plugin_link, url_matches_pattern,
};
pub use host::host_command;
pub use limits::Limits;
pub use log::{log, log_text, start_log};
pub use output::{ErrorCode, Format, Outcome, ToolError, ToolOutput};
pub use policy::{Authorization, Rule, RuleDraft, RuleKind, RuleTrace, RuleView};
pub use shell::{HistoryEntry, ShellCall, ShellResult};
pub use tools::mutations::call_effect;
pub use tools::registry::{ToolDefinition, tool_definitions};
pub use transports::socket::{config_dir, home_dir, runtime_dir};
pub use undo::{UndoChange, UndoPreview};
pub use vault::Vault;
pub use views::{SavedView, SavedViewDraft, ViewRunResult};

mod database;
mod host;
mod log;
