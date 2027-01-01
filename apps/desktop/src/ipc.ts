// Generated types: `cargo test -p odx-core` (and `-p odx-desktop`) regenerate src/bindings; CI fails when they drift.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { confirmedContext } from "./appError";
import type { ActivityCursor } from "./bindings/ActivityCursor";
import type { AuditOutcome } from "./bindings/AuditOutcome";
import type { ActivityEvent as ActivityEventBinding } from "./bindings/ActivityEvent";
import type { ActivityFilter as ActivityFilterBinding } from "./bindings/ActivityFilter";
import type { ActivityPage as ActivityPageBinding } from "./bindings/ActivityPage";
import type { Agent } from "./bindings/Agent";
import type { AgentRequest } from "./bindings/AgentRequest";
import type { AgentSetup } from "./bindings/AgentSetup";
import type { AuditDetails } from "./bindings/AuditDetails";
import type { BackupFile } from "./bindings/BackupFile";
import type { BackupView } from "./bindings/BackupView";
import type { UndoPreview } from "./bindings/UndoPreview";
import type { Capability } from "./bindings/Capability";
import type { ClientView } from "./bindings/ClientView";
import type { CodeMode } from "./bindings/CodeMode";
import type { ContextEntry } from "./bindings/ContextEntry";
import type { ContextSettings } from "./bindings/ContextSettings";
import type { EnvironmentDraft } from "./bindings/EnvironmentDraft";
import type { EnvironmentProxyInput } from "./bindings/EnvironmentProxyInput";
import type { EnvironmentProxyView } from "./bindings/EnvironmentProxyView";
import type { EnvironmentView } from "./bindings/EnvironmentView";
import type { FaviconImage } from "./bindings/FaviconImage";
import type { FaviconPage } from "./bindings/FaviconPage";
import type { HeaderEntry } from "./bindings/HeaderEntry";
import type { HeaderSettings } from "./bindings/HeaderSettings";
import type { HealthReport } from "./bindings/HealthReport";
import type { HistoryEntry } from "./bindings/HistoryEntry";
import type { McpConnectionInfo } from "./bindings/McpConnectionInfo";
import type { PendingApproval } from "./bindings/PendingApproval";
import type { ProxiesView } from "./bindings/ProxiesView";
import type { ProxyInput } from "./bindings/ProxyInput";
import type { ProxyMode } from "./bindings/ProxyMode";
import type { ProxyTestReport } from "./bindings/ProxyTestReport";
import type { ProxyView } from "./bindings/ProxyView";
import type { RuleDraft as RuleDraftBinding } from "./bindings/RuleDraft";
import type { RuleView } from "./bindings/RuleView";
import type { SavedView } from "./bindings/SavedView";
import type { SavedViewDraft as SavedViewDraftBinding } from "./bindings/SavedViewDraft";
import type { Service } from "./bindings/Service";
import type { ServiceStatus } from "./bindings/ServiceStatus";
import type { Settings } from "./bindings/Settings";
import type { SettingsView as SettingsViewBinding } from "./bindings/SettingsView";
import type { ShellCall as ShellCallBinding } from "./bindings/ShellCall";
import type { ShellResult } from "./bindings/ShellResult";
import type { Stage } from "./bindings/Stage";
import type { ViewRunResult } from "./bindings/ViewRunResult";
import type { ViewScheduleDraft } from "./bindings/ViewScheduleDraft";
import type { WriteMode } from "./bindings/WriteMode";
import type { Bound } from "./bindings/Bound";
import type { ArtifactDataset } from "./bindings/ArtifactDataset";
import type { ArtifactDatasetKind } from "./bindings/ArtifactDatasetKind";
import type { ChartPoint } from "./bindings/ChartPoint";
import type { ChartType } from "./bindings/ChartType";
import type { Dashboard } from "./bindings/Dashboard";
import type { DashboardDraft } from "./bindings/DashboardDraft";
import type { DashboardRunResult } from "./bindings/DashboardRunResult";
import type { DashboardWidget } from "./bindings/DashboardWidget";
import type { KpiAggregate } from "./bindings/KpiAggregate";
import type { KpiFormat } from "./bindings/KpiFormat";
import type { WidgetRunData } from "./bindings/WidgetRunData";
import type { WidgetEnvironment } from "./bindings/WidgetEnvironment";
import type { KpiValue } from "./bindings/KpiValue";
import type { WidgetRunResult } from "./bindings/WidgetRunResult";
import type { WidgetSpec } from "./bindings/WidgetSpec";
import type { ComputedColumn } from "./bindings/ComputedColumn";
import type { DashboardPage } from "./bindings/DashboardPage";
import type { DashboardParam } from "./bindings/DashboardParam";
import type { ParamOption } from "./bindings/ParamOption";
import type { DashboardRevision } from "./bindings/DashboardRevision";
import type { PivotRow } from "./bindings/PivotRow";
import type { WidgetAction } from "./bindings/WidgetAction";
import type { FieldInfo } from "./bindings/FieldInfo";
import type { ModelInfo } from "./bindings/ModelInfo";
import type { TableColumn } from "./bindings/TableColumn";
import type { KpiSparkline } from "./bindings/KpiSparkline";
import type { Theme } from "./bindings/Theme";
import type { ThemeDraft } from "./bindings/ThemeDraft";
import type { Plugin } from "./bindings/Plugin";
import type { PluginDraft } from "./bindings/PluginDraft";
import type { PluginPlacement } from "./bindings/PluginPlacement";
import type { PluginTableView } from "./bindings/PluginTableView";
import type { PluginAction } from "./bindings/PluginAction";
import type { PluginFetch } from "./bindings/PluginFetch";
import type { PluginPermission } from "./bindings/PluginPermission";
import type { PluginPrompt } from "./bindings/PluginPrompt";
import type { PluginPromptArgument } from "./bindings/PluginPromptArgument";
import type { PluginResource } from "./bindings/PluginResource";
import type { CredentialApply } from "./bindings/CredentialApply";
import type { CredentialFlow } from "./bindings/CredentialFlow";
import type { CredentialFlowOutcome } from "./bindings/CredentialFlowOutcome";
import type { CredentialProvider } from "./bindings/CredentialProvider";
import type { CredentialStep } from "./bindings/CredentialStep";
import type { BrowserCapture } from "./bindings/BrowserCapture";
import type { BrowserProfile } from "./bindings/BrowserProfile";
import type { HttpCapture } from "./bindings/HttpCapture";
import type { BatchSignInItem } from "./bindings/BatchSignInItem";
import type { BatchSignInProgress } from "./bindings/BatchSignInProgress";
import type { BatchSignInReport } from "./bindings/BatchSignInReport";
import type { BatchSignInStatus } from "./bindings/BatchSignInStatus";
import type { PluginRulePack } from "./bindings/PluginRulePack";
import type { PluginRuleSpec } from "./bindings/PluginRuleSpec";
import type { RulePackView } from "./bindings/RulePackView";
import type { EnvironmentFactKind } from "./bindings/EnvironmentFactKind";
import type { EnvironmentFactValue } from "./bindings/EnvironmentFactValue";
import type { PluginEnvironmentFact } from "./bindings/PluginEnvironmentFact";
import type { PluginLink } from "./bindings/PluginLink";
import type { ResolvedPluginLink } from "./bindings/ResolvedPluginLink";
import type { HealthCheckKind } from "./bindings/HealthCheckKind";
import type { HealthCheckResult } from "./bindings/HealthCheckResult";
import type { HealthCheckStatus } from "./bindings/HealthCheckStatus";
import type { PluginHealthCheck } from "./bindings/PluginHealthCheck";
import type { EnvironmentSourceApply } from "./bindings/EnvironmentSourceApply";
import type { EnvironmentSourceApplyReport } from "./bindings/EnvironmentSourceApplyReport";
import type { EnvironmentSourceDiff } from "./bindings/EnvironmentSourceDiff";
import type { EnvironmentSourceDraft } from "./bindings/EnvironmentSourceDraft";
import type { EnvironmentSourceKind } from "./bindings/EnvironmentSourceKind";
import type { EnvironmentSourceMapping } from "./bindings/EnvironmentSourceMapping";
import type { EnvironmentSourceRef } from "./bindings/EnvironmentSourceRef";
import type { PluginEnvironmentSource } from "./bindings/PluginEnvironmentSource";
import type { PluginContextRule } from "./bindings/PluginContextRule";
import type { SourceDiffChanged } from "./bindings/SourceDiffChanged";
import type { EmittedEvent } from "./bindings/EmittedEvent";
import type { EventRoute } from "./bindings/EventRoute";
import type { PluginEventsView } from "./bindings/PluginEventsView";
import type { SourceDiffRemoved } from "./bindings/SourceDiffRemoved";
import type { SourceDiffSkipped } from "./bindings/SourceDiffSkipped";
import type { SourceHeader } from "./bindings/SourceHeader";

export type { ActivityCursor, Agent, AgentRequest, AgentSetup, ArtifactDataset, ArtifactDatasetKind, AuditDetails, BackupFile, BackupView, Capability, ChartPoint, ChartType, CodeMode, ContextEntry, ContextSettings, Dashboard, DashboardDraft, DashboardRunResult, DashboardWidget, EnvironmentDraft, EnvironmentProxyInput, EnvironmentProxyView, HeaderEntry, HeaderSettings, HistoryEntry, KpiAggregate, KpiFormat, ProxiesView, ProxyInput, ProxyMode, ProxyView, SavedView, Service, ServiceStatus, Settings, ShellResult, Stage, ViewRunResult, ViewScheduleDraft, WidgetRunData, WidgetRunResult, WidgetSpec, WidgetEnvironment, KpiValue, WriteMode, ComputedColumn, DashboardPage, DashboardParam, ParamOption, PivotRow, WidgetAction, DashboardRevision, FieldInfo, ModelInfo, TableColumn, KpiSparkline, UndoPreview };
export type { Theme, ThemeDraft, Plugin, PluginDraft, PluginPermission, PluginPlacement, PluginTableView, PluginAction, PluginFetch, PluginResource, PluginPrompt, PluginPromptArgument, CredentialApply, CredentialFlow, CredentialFlowOutcome, CredentialProvider, CredentialStep, BrowserCapture, BrowserProfile, HttpCapture, BatchSignInItem, BatchSignInProgress, BatchSignInReport, BatchSignInStatus, PluginRulePack, PluginRuleSpec, RulePackView, EnvironmentFactKind, EnvironmentFactValue, PluginEnvironmentFact, PluginLink, ResolvedPluginLink, HealthCheckKind, HealthCheckResult, HealthCheckStatus, PluginHealthCheck, EnvironmentSourceApply, EnvironmentSourceApplyReport, EnvironmentSourceDiff, EnvironmentSourceDraft, EnvironmentSourceKind, EnvironmentSourceMapping, EnvironmentSourceRef, PluginEnvironmentSource, PluginContextRule, SourceDiffChanged, SourceDiffRemoved, SourceDiffSkipped, SourceHeader };
export type { EmittedEvent, EventRoute, PluginEventsView };
export type { Authorization } from "./bindings/Authorization";
export type { AlertCondition } from "./bindings/AlertCondition";
export type { AuditPayload } from "./bindings/AuditPayload";
export type { Protocol } from "./bindings/Protocol";
export type { RuleAction } from "./bindings/RuleAction";
export type { RuleKind } from "./bindings/RuleKind";
export type { RuleScope } from "./bindings/RuleScope";
export type { RuleTrace } from "./bindings/RuleTrace";
export type { Selector as RuleSelector } from "./bindings/Selector";
export type { ModelSelector as RuleModelSelector } from "./bindings/ModelSelector";
export type { ViewRunSummary } from "./bindings/ViewRunSummary";
export type { ViewSchedule } from "./bindings/ViewSchedule";

// Names the frontend uses for the Rust view types.
export type Environment = EnvironmentView;
export type Pending = PendingApproval;
export type Health = HealthReport;
export type Client = ClientView;
export type McpConnection = McpConnectionInfo;
export type ProxyTest = ProxyTestReport;
export type Rule = RuleView;

export type Outcome = AuditOutcome;
export type ActivityEvent = ActivityEventBinding;
/** Values changed in a pending create or write before approving it: one map of fields per record. */
export type Corrections = Record<string, unknown>[];
export type ActivityPage = ActivityPageBinding;
// Request types: Rust defaults the fields the window may omit.
export type ActivityFilter = Partial<ActivityFilterBinding>;
/** `client_id`: an MCP client ran it through terminal_run; the core checks its grant and audits it under that client. */
export type ShellCall = Omit<ShellCallBinding, "confirmed"> & { confirmed?: boolean };
type RuleDraftDefaults = "action" | "scope" | "name" | "operations" | "field_selectors";
export type RuleDraft = Omit<RuleDraftBinding, RuleDraftDefaults> & Partial<Pick<RuleDraftBinding, RuleDraftDefaults>>;
export type SavedViewDraft = SavedViewDraftBinding;
/** A Terminal result to keep as a dashboard, on the environment it was read from. */
export type TerminalViewDraft = SavedViewDraft & { environment_id?: string };
/** `bounds` is keyed by every setting. */
export type SettingsView = Omit<SettingsViewBinding, "bounds"> & { bounds: Record<keyof Settings, Bound> };

export const ipc = {
 openTableWindow:(table:unknown,title:string)=>invoke<void>("table_window_open",{table,title}),
 agentTake:()=>invoke<AgentRequest[]>("agent_take"), agentReply:(id:number,result?:unknown,error?:string)=>invoke<void>("agent_reply",{id,result:result ?? null,error:error ?? null}),
 agentSetup:(agent:Agent)=>invoke<AgentSetup>("agent_setup",{agent}), agentInstall:(agent:Agent)=>invoke<AgentSetup>("agent_install",{agent}), codeMode:()=>invoke<CodeMode>("code_mode_get"), setCodeMode:(on:boolean)=>invoke<CodeMode>("code_mode_set",{on}),
 restart:()=>invoke<void>("desktop_restart"),
 settings:()=>invoke<SettingsView>("settings_get"), saveSettings:(settings:Settings)=>invoke<SettingsView>("settings_save",{settings}), mcpJson:()=>invoke<boolean>("mcp_json_get"), setMcpJson:(on:boolean)=>invoke<void>("mcp_json_set",{on}),
 faviconPage:(id:string)=>invoke<FaviconPage>("environment_favicon_page",{id}),
 faviconImage:(id:string,url:string)=>invoke<FaviconImage>("environment_favicon_image",{id,url}),
 context:(environmentId?:string)=>invoke<ContextSettings>("context_get",{environmentId:environmentId ?? null}),
 saveContext:(entries:ContextEntry[],environmentId?:string)=>invoke<void>("context_set",{environmentId:environmentId ?? null,entries}),
 headers:(environmentId?:string)=>invoke<HeaderSettings>("headers_get",{environmentId:environmentId ?? null}),
 saveHeaders:(headers:HeaderEntry[],environmentId?:string)=>invoke<void>("headers_set",{environmentId:environmentId ?? null,headers}),
 proxies:()=>invoke<ProxiesView>("proxies_get"), saveProxy:(id:string|null,proxy:ProxyInput)=>invoke<string>("proxy_save",{id,proxy}),
 deleteProxy:(id:string)=>invoke<void>("proxy_delete",{id}), testProxy:(id:string|null,proxy:ProxyInput,url:string)=>invoke<ProxyTest>("proxy_test",{id,proxy,url}),
 tagColors:()=>invoke<Record<string,string>>("tag_colors_get"), setTagColor:(tag:string,color:string|null)=>invoke<void>("tag_color_set",{tag,color}), setDefaultProxy:(id:string|null)=>invoke<void>("proxy_default_set",{id}),
 environmentProxy:(id:string)=>invoke<EnvironmentProxyView>("environment_proxy_get",{id}), saveEnvironmentProxy:(id:string,proxy:EnvironmentProxyInput)=>invoke<void>("environment_proxy_set",{id,proxy}),
 status:()=>invoke<string>("vault_status"), create:(password:string)=>invoke<void>("vault_create",{password}), unlock:(password:string)=>invoke<void>("vault_unlock",{password}), changePassword:(currentPassword:string,newPassword:string)=>invoke<void>("vault_change_password",{currentPassword,newPassword}), lock:()=>invoke<void>("vault_lock"), reset:()=>invoke<void>("vault_reset"),
 backups:()=>invoke<BackupView>("backups_get"), localBackups:()=>invoke<BackupFile[]>("backups_local"), saveBackupSettings:(enabled:boolean,folder:string|null)=>invoke<BackupView>("backup_settings_set",{enabled,folder}),
 backupNow:()=>invoke<BackupView>("backup_now"), restoreBackup:(path:string,password:string)=>invoke<void>("backup_restore",{path,password}),
 /** The system dialog; null when the user closes it. */
 uploadFolders:()=>invoke<string[]>("upload_folders_get"), saveUploadFolders:(folders:string[])=>invoke<string[]>("upload_folders_set",{folders}),
 pickPath:(folder:boolean,title:string)=>invoke<string|null>("path_pick",{folder,title}),
 environments:()=>invoke<Environment[]>("environments_list"), saveEnvironment:(draft:EnvironmentDraft)=>invoke<Environment>("environment_save",{draft}), updateEnvironment:(id:string,draft:EnvironmentDraft)=>invoke<Environment>("environment_update",{id,draft}), cloneEnvironment:(id:string,newName:string)=>invoke<Environment>("environment_clone",{id,newName}), deleteEnvironment:(id:string,confirmed:boolean)=>invoke<void>("environment_delete",{id,confirmed}), openUrl:(id:string,record?:{model:string;id:number})=>invoke<void>("environment_open_url",{id,record:record ?? null}), check:(id:string)=>invoke<Health>("environment_check",{id}), signInEnvironment:(id:string)=>invoke<CredentialFlowOutcome>("environment_sign_in",{id}), cancelSignIn:(id:string)=>invoke<boolean>("environment_sign_in_cancel",{id}), signInEnvironmentsBatch:(ids:string[])=>invoke<BatchSignInReport>("environments_sign_in_batch",{ids}), cancelBatchSignIn:()=>invoke<boolean>("environments_sign_in_batch_cancel"), checkDraft:(draft:EnvironmentDraft,proxy?:EnvironmentProxyInput)=>invoke<Health>("environment_check_draft",{draft,proxy:proxy ?? null}), databases:(url:string)=>invoke<string[]>("environment_databases",{url}), setTags:(id:string,tags:string[])=>invoke<Environment>("environment_tags_set",{id,tags}), setNotes:(id:string,notes:string)=>invoke<Environment>("environment_notes_set",{id,notes}), setOrganization:(id:string,project:string|null,stage:Stage|null)=>invoke<Environment>("environment_organization_set",{id,project,stage}), mode:(id:string,mode:WriteMode,minutes?:number)=>invoke<void>("environment_write_mode",{id,mode,minutes}),
 serviceStatus:()=>invoke<ServiceStatus>("service_status"), mcpDisconnect:(id:number)=>invoke<boolean>("mcp_disconnect",{id}), activity:(cursor:ActivityCursor|null,filter:ActivityFilter)=>invoke<ActivityPage>("activity_list",{cursor,filter}), activityDetail:(requestId:string)=>invoke<AuditDetails|null>("activity_detail",{requestId}), undoPreview:(requestId:string)=>invoke<UndoPreview>("activity_undo_preview",{requestId}), undoWrite:(requestId:string,seen:string)=>invoke<number>("activity_undo",{requestId,seen}), shell:(call:ShellCall)=>invoke<ShellResult>("shell_call",{call}), shellHistory:()=>invoke<HistoryEntry[]>("shell_history_list"), shellHistoryAdd:(command:string,environment?:string)=>invoke<void>("shell_history_add",{command,environment}), shellHistoryClear:()=>invoke<void>("shell_history_clear"), exportLog:()=>invoke<string>("log_export"), shellExport:(name:string,content:string)=>invoke<string>("shell_export",{name,content}), shellSessions:()=>invoke<string|null>("shell_sessions_load"), saveShellSessions:(data:string)=>invoke<void>("shell_sessions_save",{data}), clients:()=>invoke<Client[]>("clients_list"), updateClient:(id:string,label:string,environmentIds:string[]|null,capabilities:Capability[])=>invoke<Client>("client_update",{id,label,environmentIds,capabilities}),
 approvals:()=>invoke<Pending[]>("approvals_list"), decide:(id:string,approve:boolean,reason?:string,corrections?:Corrections)=>invoke<unknown>("approval_decide",{id,approve,reason:reason || null,corrections:corrections ?? null}),
 rules:(environmentId?:string)=>invoke<Rule[]>("rules_list",{environmentId:environmentId ?? null}), saveRule:(draft:RuleDraft)=>invoke<Rule>("rule_save",{draft}), deleteRule:(id:string)=>invoke<void>("rule_delete",{id}), rulePacks:(environmentId?:string)=>invoke<RulePackView[]>("rule_packs_list",{environmentId:environmentId ?? null}), setRulePackEnabled:(pluginId:string,packId:string,enabled:boolean,environmentId?:string)=>invoke<RulePackView[]>("rule_pack_set_enabled",{pluginId,packId,environmentId:environmentId ?? null,enabled}),
 views:()=>invoke<SavedView[]>("views_list"), saveView:(draft:SavedViewDraft)=>invoke<SavedView>("view_save",{draft}), deleteView:(id:string)=>invoke<void>("view_delete",{id}), runView:(id:string,environmentId:string)=>invoke<ViewRunResult>("view_run",{id,environmentId}),
 dashboards:()=>invoke<Dashboard[]>("dashboards_list"), saveDashboard:(draft:DashboardDraft)=>invoke<Dashboard>("dashboard_save",{draft}), deleteDashboard:(id:string)=>invoke<void>("dashboard_delete",{id}), runDashboardWidget:(id:string,widgetId:string,params?:Record<string,unknown>,offset?:number)=>invoke<WidgetRunResult>("dashboard_run_widget",{id,widgetId,params,offset}), dashboardsDeleted:()=>invoke<DashboardRevision[]>("dashboards_deleted"), dashboardModels:(environmentId:string,query:string)=>invoke<ModelInfo[]>("dashboard_models",{environmentId,query}), dashboardFields:(environmentId:string,model:string)=>invoke<FieldInfo[]>("dashboard_fields",{environmentId,model}), dashboardParamOptions:(id:string,paramId:string,query:string,params?:Record<string,unknown>)=>invoke<ParamOption[]>("dashboard_param_options",{id,paramId,query,params:params ?? null}), dashboardRevisions:(id:string)=>invoke<DashboardRevision[]>("dashboard_revisions",{id}), restoreDashboardRevision:(id:string,replacedAt:string)=>invoke<Dashboard>("dashboard_restore_revision",{id,replacedAt}), openExternal:(url:string)=>invoke<void>("open_external",{url}), artifactDocumentUrl:(html:string)=>invoke<string>("artifact_document",{html}).then((id)=>convertFileSrc(id,"odx-artifact")), artifactQuery:(id:string,widgetId:string,query:unknown)=>invoke<unknown>("dashboard_artifact_query",{id,widgetId,query}),
 themes:()=>invoke<Theme[]>("themes_list"), saveTheme:(draft:ThemeDraft)=>invoke<Theme>("theme_save",{draft}), deleteTheme:(id:string)=>invoke<void>("theme_delete",{id}),
 plugins:()=>invoke<Plugin[]>("plugins_list"), savePlugin:(draft:PluginDraft)=>invoke<Plugin>("plugin_save",{draft}), deletePlugin:(id:string)=>invoke<void>("plugin_delete",{id}), enablePlugin:(id:string,enabled:boolean,reviewed?:string)=>invoke<Plugin>("plugin_enable",{id,enabled,reviewed:reviewed ?? null}),
  pluginFetch:(id:string,request:PluginFetch)=>invoke<unknown>("plugin_fetch",{id,request}),
  pluginSecretNames:(id:string)=>invoke<string[]>("plugin_secret_names",{id}),
  setPluginSecrets:(id:string,secrets:Record<string,string|null>)=>invoke<string[]>("plugin_secrets_set",{id,secrets}),
  pluginEmit:(id:string,name:string,data:unknown)=>invoke<EmittedEvent>("plugin_emit",{id,name,data}),
  runPluginEvent:(eventId:string,program:string,args:string[],remember:boolean)=>invoke<void>("plugin_event_run",{eventId,program,args,remember}),
  declinePluginEvent:(eventId:string)=>invoke<void>("plugin_event_decline",{eventId}),
  pluginEvents:(id:string)=>invoke<PluginEventsView>("plugin_events_view",{id}),
  clearPluginEvents:(id:string)=>invoke<void>("plugin_events_clear",{id}),
  setEventRoute:(id:string,event:string,program:string,args:string[])=>invoke<void>("plugin_event_route_set",{id,event,program,args}),
  deleteEventRoute:(id:string,event:string)=>invoke<void>("plugin_event_route_delete",{id,event}),
  clearPluginCredentialProfile:(id:string,flowId?:string)=>invoke<boolean>("plugin_clear_credential_profile",{id,flowId:flowId ?? null}),
  reportPluginHealthCheck:(id:string,environment:string,checkId:string,status:HealthCheckStatus,label?:string,detail?:string)=>invoke<HealthCheckResult>("plugin_report_health_check",{id,environment,checkId,status,label:label ?? null,detail:detail ?? null}),
  reportPluginFact:(id:string,environment:string,key:string,value:string)=>invoke<EnvironmentFactValue>("plugin_report_fact",{id,environment,key,value}),
  environmentHealthChecks:(environmentId:string)=>invoke<HealthCheckResult[]>("environment_health_checks",{environmentId}),
  environmentFactsGet:(environmentId:string,refresh:boolean)=>invoke<EnvironmentFactValue[]>("environment_facts_get",{environmentId,refresh}),
  environmentFactsCached:()=>invoke<Record<string,EnvironmentFactValue[]>>("environment_facts_cached"),
  pluginLinksResolve:(environmentId:string,record?:{model:string;id:number})=>invoke<ResolvedPluginLink[]>("plugin_links_resolve",{environmentId,model:record?.model ?? null,recordId:record?.id ?? null}),
  pluginLinksResolveAll:()=>invoke<Record<string,ResolvedPluginLink[]>>("plugin_links_resolve_all"),
  fetchEnvironmentSource:(pluginId:string,sourceId:string)=>invoke<EnvironmentSourceDiff>("plugin_source_fetch",{pluginId,sourceId}),
  diffEnvironmentSource:(pluginId:string,sourceId:string,drafts:unknown[])=>invoke<EnvironmentSourceDiff>("plugin_source_diff",{pluginId,sourceId,drafts}),
  applyEnvironmentSource:(apply:EnvironmentSourceApply)=>invoke<EnvironmentSourceApplyReport>("plugin_source_apply",{apply}),
 pluginQuery:(id:string,query:unknown)=>invoke<unknown>("plugin_query",{id,query}), pluginWrite:(id:string,call:ShellCall)=>invoke<ShellResult>("plugin_write",{id,call:{...call,confirmed:true}}),
  /** The context the write would be sent with, as one line; empty too when it would be refused, as running it then tells. */
  pluginWriteContext:(id:string,call:ShellCall)=>invoke<ShellResult>("plugin_write",{id,call:{...call,confirmed:false}}).then(()=>"",confirmedContext),
 pluginStorage:(id:string)=>invoke<unknown>("plugin_storage_get",{id}), setPluginStorage:(id:string,value:unknown)=>invoke<void>("plugin_storage_set",{id,value}),
  pluginLog:(id:string,level:string,message:string)=>invoke<void>("plugin_log",{id,level,message}),
  pluginFields:(id:string,environment:string,model:string)=>invoke<FieldInfo[]>("plugin_fields",{id,environment,model}),
  pluginNotify:(id:string,message:string)=>invoke<void>("plugin_notify",{id,message}),
  pluginCall:(id:string,call:ShellCall)=>invoke<ShellResult>("plugin_call",{id,call}),
  pluginCodeUpdates:(id:string,on:boolean)=>invoke<Plugin>("plugin_code_updates",{id,on}),
  pluginRevisions:(id:string)=>invoke<Plugin[]>("plugin_revisions",{id}),
  pluginRestore:(id:string,revision:string)=>invoke<Plugin>("plugin_restore",{id,revision}),
  pluginSaveFile:(name:string,base64:string)=>invoke<string>("plugin_save_file",{name,base64})
};
