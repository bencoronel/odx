import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ipc, type Dashboard, type DashboardDraft, type DashboardWidget, type Environment, type EnvironmentProxyInput, type Health, type Plugin, type PluginDraft, type ProxyView, type Rule, type RuleDraft, type SavedViewDraft, type Stage, type Theme, type ThemeDraft } from "./ipc";
import { Icon } from "./Icon";
import { MoreMenu } from "./Menu";
import { StageBadge } from "./StageBadge";
import { isHexColor, setTagColor, TAG_COLORS, type TagColor } from "./tagColors";
import type { FormDraft, Protocol } from "./EnvironmentForm";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import {
  readPendingBundleEnvsRaw,
  readPendingBundleRelinksRaw,
  readSnippets,
  writePendingBundleEnvsRaw,
  writePendingBundleRelinksRaw,
  writeSnippets,
} from "./prefs";
import { Banner, Button, IconButton, PanelHeader, cx, panel, panelBody, settingRow } from "./ui";


export type BundleProxy = {
  name: string;
  url: string;
};

export type BundleEnvironment = {
  name: string;
  url: string;
  database: string;
  protocol: Protocol;
  project?: string | null;
  stage?: Stage | null;
  tags: string[];
  /** Optional proxy profile name (or `"__direct__"`) to pre-select on import; never includes proxy credentials. */
  proxy_name?: string | null;
};

export type BundleView = {
  name: string;
  description: string;
  model: string;
  domain: unknown[];
  fields: string[];
  order?: string | null;
  limit: number;
};

export type BundleDashboard = {
  name: string;
  description: string;
  tags: string[];
  widgets: DashboardWidget[];
  pages?: Dashboard["pages"];
  params?: Dashboard["params"];
  /** Optional logical environment references (`url|database`) so imports can auto-relink to local env IDs. */
  environment_refs?: Record<string, string[]>;
  dataset_env_refs?: Record<string, Record<string, string>>;
  param_env_refs?: Record<string, string>;
};

export type BundleRule = Omit<RuleDraft, "id" | "environment_id" | "expires_at">;
export type BundleTheme = Omit<ThemeDraft, "id">;
/** `ref`: its id where it was exported, so imported widgets that name it point at the local copy. */
export type BundlePlugin = Omit<PluginDraft, "id"> & { ref: string };
export type BundleSnippet = { name: string; command: string };

export type TeamBundle = {
  version: 1;
  exported_at: string;
  /** Strictly no users (`login`), no API keys (`secret`), and no proxy credentials. */
  environments: BundleEnvironment[];
  proxies?: BundleProxy[];
  views: BundleView[];
  dashboards?: BundleDashboard[];
  global_rules: BundleRule[];
  snippets: BundleSnippet[];
  tag_colors: Record<string, string>;
  themes?: BundleTheme[];
  /** Imported turned off: each one waits for the user to review it in Settings > Plugins. */
  plugins?: BundlePlugin[];
};

type PendingRelink = {
  dashboardName: string;
  envKey: string;
  widgetId?: string;
  datasetName?: string;
  paramId?: string;
};

type PreviewStats = {
  newEnvs: BundleEnvironment[];
  existingEnvsCount: number;
  newProxiesCount: number;
  existingProxiesCount: number;
  newDashboardsCount: number;
  existingDashboardsCount: number;
  newViewsCount: number;
  existingViewsCount: number;
  newSnippetsCount: number;
  existingSnippetsCount: number;
  newRulesCount: number;
  existingRulesCount: number;
  newThemesCount: number;
  newPluginsCount: number;
};

type ExportSource = {
  envs: Environment[];
  envProxyNames: Record<string, string>;
  proxies: ProxyView[];
  views: Awaited<ReturnType<typeof ipc.views>>;
  dashboards: Dashboard[];
  rules: Rule[];
  tagColors: Record<string, string>;
  snippets: { name: string; command: string }[];
  themes: Theme[];
  plugins: Plugin[];
};

const STAGES: Stage[] = ["pro", "pre", "test", "dev"];

export function envKey(env: Pick<BundleEnvironment, "url" | "database">): string {
  return `${env.url.toLowerCase()}|${env.database}`;
}

function ruleSignature(r: Pick<BundleRule, "action" | "name" | "model_selector" | "operations" | "field_selectors" | "model" | "method" | "kind" | "values" | "max_records">): string {
  return JSON.stringify([
    r.action,
    r.name ?? "",
    r.model_selector ?? null,
    r.operations ?? [],
    r.field_selectors ?? [],
    r.model ?? "",
    r.method ?? "",
    r.kind ?? "",
    r.values ?? null,
    r.max_records ?? null,
  ]);
}

function parsePendingRelinks(raw: unknown): PendingRelink[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .filter((item): item is Record<string, unknown> => !!item && typeof item === "object")
    .map((item) => ({
      dashboardName: typeof item.dashboardName === "string" ? item.dashboardName : "",
      envKey: typeof item.envKey === "string" ? item.envKey : "",
      widgetId: typeof item.widgetId === "string" ? item.widgetId : undefined,
      datasetName: typeof item.datasetName === "string" ? item.datasetName : undefined,
      paramId: typeof item.paramId === "string" ? item.paramId : undefined,
    }))
    .filter((item) => Boolean(item.dashboardName && item.envKey && (item.widgetId || item.paramId)));
}

function parseBundleEnvironments(raw: unknown): BundleEnvironment[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: BundleEnvironment[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const e = item as Record<string, unknown>;
    const env: BundleEnvironment = {
      name: typeof e.name === "string" ? e.name.trim() : "",
      url: typeof e.url === "string" ? e.url.trim() : "",
      database: typeof e.database === "string" ? e.database.trim() : "",
      protocol: (["auto", "legacy_jsonrpc", "xmlrpc", "json2"].includes(String(e.protocol)) ? String(e.protocol) : "auto") as Protocol,
      project: typeof e.project === "string" && e.project.trim() ? e.project.trim() : null,
      stage: (["dev", "test", "pre", "pro"].includes(String(e.stage)) ? String(e.stage) : null) as Stage | null,
      tags: Array.isArray(e.tags) ? e.tags.filter((t): t is string => typeof t === "string" && !!t.trim()) : [],
      ...(typeof e.proxy_name === "string" && e.proxy_name.trim() ? { proxy_name: e.proxy_name.trim() } : {}),
    };
    if (!env.name || !env.url || !env.database) continue;
    const key = envKey(env);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(env);
  }
  return out;
}

/** A dashboard as shared: environment ids are local to this machine, so widgets, datasets and record filters drop them (optionally recording logical `url|database` refs for auto-relinking). */
export function bundleDashboard(d: Dashboard, envKeyById?: ReadonlyMap<string, string>): BundleDashboard {
  const environment_refs: Record<string, string[]> = {};
  const dataset_env_refs: Record<string, Record<string, string>> = {};
  const param_env_refs: Record<string, string> = {};

  const widgets = d.widgets.map((w) => {
    if (envKeyById) {
      const refs = w.environment_ids.map((id) => envKeyById.get(id)).filter((k): k is string => Boolean(k));
      if (refs.length) environment_refs[w.id] = refs;
    }
    if (w.spec.kind === "artifact" || w.spec.kind === "text") {
      if (envKeyById) {
        const dsRefs: Record<string, string> = {};
        for (const ds of w.spec.datasets) {
          const ref = ds.environment_id ? envKeyById.get(ds.environment_id) : undefined;
          if (ref) dsRefs[ds.name] = ref;
        }
        if (Object.keys(dsRefs).length) dataset_env_refs[w.id] = dsRefs;
      }
      return {
        ...w,
        environment_ids: [],
        spec: { ...w.spec, datasets: w.spec.datasets.map(({ environment_id: _, ...ds }) => ds) },
      };
    }
    return { ...w, environment_ids: [] };
  });

  const params = d.params.map((p) => {
    if (p.kind === "record") {
      const ref = envKeyById && p.environment_id ? envKeyById.get(p.environment_id) : undefined;
      if (ref) param_env_refs[p.id] = ref;
      return { ...p, environment_id: "" };
    }
    return p;
  });

  const out: BundleDashboard = {
    name: d.name,
    description: d.description,
    tags: d.tags,
    widgets,
    pages: d.pages,
    params,
  };
  if (Object.keys(environment_refs).length) out.environment_refs = environment_refs;
  if (Object.keys(dataset_env_refs).length) out.dataset_env_refs = dataset_env_refs;
  if (Object.keys(param_env_refs).length) out.param_env_refs = param_env_refs;
  return out;
}

export function relinkBundleDashboard(
  d: BundleDashboard,
  localEnvIdByKey: ReadonlyMap<string, string>,
): { widgets: DashboardWidget[]; params: Dashboard["params"]; unresolved: PendingRelink[] } {
  const unresolved: PendingRelink[] = [];
  const envRefs = d.environment_refs ?? {};
  const dsEnvRefs = d.dataset_env_refs ?? {};
  const paramRefs = d.param_env_refs ?? {};

  const widgets = d.widgets.map((w) => {
    const refs = envRefs[w.id] ?? [];
    const resolvedIds: string[] = [];
    for (const ref of refs) {
      const id = localEnvIdByKey.get(ref);
      if (id) {
        if (!resolvedIds.includes(id)) resolvedIds.push(id);
      } else {
        unresolved.push({ dashboardName: d.name, envKey: ref, widgetId: w.id });
      }
    }
    let spec = w.spec;
    if (spec.kind === "artifact" || spec.kind === "text") {
      const dsRefs = dsEnvRefs[w.id] ?? {};
      spec = {
        ...spec,
        datasets: spec.datasets.map((ds) => {
          const ref = dsRefs[ds.name];
          if (!ref) return ds;
          const id = localEnvIdByKey.get(ref);
          if (id) return { ...ds, environment_id: id };
          unresolved.push({ dashboardName: d.name, envKey: ref, widgetId: w.id, datasetName: ds.name });
          return ds;
        }),
      };
    }
    return {
      ...w,
      environment_ids: resolvedIds.length ? resolvedIds : w.environment_ids,
      spec,
    };
  });

  const params = (d.params ?? []).map((p) => {
    if (p.kind !== "record") return p;
    const ref = paramRefs[p.id];
    if (!ref) return p;
    const id = localEnvIdByKey.get(ref);
    if (id) return { ...p, environment_id: id };
    unresolved.push({ dashboardName: d.name, envKey: ref, paramId: p.id });
    return p;
  });

  return { widgets, params, unresolved };
}

export const bundleTheme = (theme: Theme): BundleTheme => ({ name: theme.name, base: theme.base, tokens: theme.tokens, background: theme.background ?? null, widget_css: theme.widget_css ?? null, icons: theme.icons ?? {}, zone_css: theme.zone_css ?? {} });
export const bundlePlugin = (plugin: Plugin): BundlePlugin => ({
  ref: plugin.id, name: plugin.name, description: plugin.description, icon: plugin.icon, html: plugin.html,
  permissions: plugin.permissions, models: plugin.models, placements: plugin.placements,
  ...(plugin.table_views?.length ? { table_views: plugin.table_views } : {}), actions: plugin.actions, hosts: plugin.hosts, tools: plugin.tools ?? [],
  ...(plugin.credential_flows?.length ? { credential_flows: plugin.credential_flows } : {}),
  ...(plugin.rule_packs?.length ? { rule_packs: plugin.rule_packs } : {}),
  ...(plugin.health_checks?.length ? { health_checks: plugin.health_checks } : {}),
  ...(plugin.environment_sources?.length ? { environment_sources: plugin.environment_sources } : {}),
  ...(plugin.resources?.length ? { resources: plugin.resources } : {}),
  ...(plugin.prompts?.length ? { prompts: plugin.prompts } : {}),
  ...(plugin.environment_facts?.length ? { environment_facts: plugin.environment_facts } : {}),
  ...(plugin.context_rules?.length ? { context_rules: plugin.context_rules } : {}),
  ...(plugin.links?.length ? { links: plugin.links } : {}),
});

const objects = (raw: unknown): Record<string, unknown>[] =>
  Array.isArray(raw) ? raw.filter((item): item is Record<string, unknown> => !!item && typeof item === "object" && !Array.isArray(item)) : [];
const strings = (raw: unknown): string[] => Array.isArray(raw) ? raw.filter((item): item is string => typeof item === "string") : [];
const asText = (raw: unknown): string => typeof raw === "string" ? raw : "";

// Shape only: the core validates tokens, images and permissions again on save.
function parseThemes(raw: unknown): BundleTheme[] {
  return objects(raw).filter((th) => asText(th.name).trim()).map((th) => ({
    name: asText(th.name).trim(),
    base: th.base === "light" ? "light" : "dark",
    tokens: Object.fromEntries(Object.entries(th.tokens && typeof th.tokens === "object" ? th.tokens : {}).filter(([, v]) => typeof v === "string")) as Record<string, string>,
    background: th.background && typeof th.background === "object" ? th.background as BundleTheme["background"] : null,
    widget_css: typeof th.widget_css === "string" ? th.widget_css : null,
    icons: Object.fromEntries(Object.entries(th.icons && typeof th.icons === "object" ? th.icons : {}).filter(([, v]) => typeof v === "string")) as Record<string, string>,
    zone_css: Object.fromEntries(Object.entries(th.zone_css && typeof th.zone_css === "object" ? th.zone_css : {}).filter(([, v]) => typeof v === "string")) as Record<string, string>,
  }));
}

/** Identity of a plugin's code and declarative manifest: empty HTML needs more than `html` to avoid collisions. */
const pluginKey = (plugin: Omit<PluginDraft, "id">) => plugin.html.trim() || JSON.stringify({
  permissions: plugin.permissions, models: plugin.models, placements: plugin.placements, table_views: plugin.table_views ?? [], actions: plugin.actions, hosts: plugin.hosts,
  tools: plugin.tools ?? [], credential_flows: plugin.credential_flows ?? [], rule_packs: plugin.rule_packs ?? [],
  health_checks: plugin.health_checks ?? [], environment_sources: plugin.environment_sources ?? [], links: plugin.links ?? [],
});

export function parsePlugins(raw: unknown): BundlePlugin[] {
  const permissions = ["odoo:read", "odoo:write", "storage", "net", "credentials", "rules", "environment_sources", "mcp_context", "context_rules"];
  const placements = ["page", "environment", "environment_tab", "widget", "approval", "status", "table_view"];
  const cleanPlacements = (p: Record<string, unknown>) => strings(p.placements).filter((x) => placements.includes(x)) as BundlePlugin["placements"];
  return objects(raw).filter((p) => asText(p.name).trim() && (asText(p.html).trim() || cleanPlacements(p).length === 0)).map((p) => ({
    ref: asText(p.ref),
    name: asText(p.name).trim(),
    description: asText(p.description),
    icon: asText(p.icon),
    html: asText(p.html),
    permissions: strings(p.permissions).filter((x) => permissions.includes(x)) as BundlePlugin["permissions"],
    models: strings(p.models),
    placements: cleanPlacements(p),
    ...(Array.isArray(p.table_views) ? { table_views: p.table_views as BundlePlugin["table_views"] } : {}),
    actions: objects(p.actions).filter((a) => asText(a.id) && asText(a.label))
      .map((a) => ({ id: asText(a.id), label: asText(a.label), ...(asText(a.model) ? { model: asText(a.model) } : {}) })),
    hosts: strings(p.hosts),
    tools: objects(p.tools).filter((tool) => asText(tool.name)).map((tool) => ({ name: asText(tool.name), description: asText(tool.description) })),
    ...(Array.isArray(p.credential_flows) ? { credential_flows: p.credential_flows as BundlePlugin["credential_flows"] } : {}),
    ...(Array.isArray(p.rule_packs) ? { rule_packs: p.rule_packs as BundlePlugin["rule_packs"] } : {}),
    ...(Array.isArray(p.health_checks) ? { health_checks: p.health_checks as BundlePlugin["health_checks"] } : {}),
    ...(Array.isArray(p.environment_sources) ? { environment_sources: p.environment_sources as BundlePlugin["environment_sources"] } : {}),
    ...(Array.isArray(p.resources) ? { resources: p.resources as BundlePlugin["resources"] } : {}),
    ...(Array.isArray(p.prompts) ? { prompts: p.prompts as BundlePlugin["prompts"] } : {}),
    ...(Array.isArray(p.environment_facts) ? { environment_facts: p.environment_facts as BundlePlugin["environment_facts"] } : {}),
    ...(Array.isArray(p.context_rules) ? { context_rules: p.context_rules as BundlePlugin["context_rules"] } : {}),
    ...(Array.isArray(p.links) ? { links: p.links as BundlePlugin["links"] } : {}),
  }));
}

/** Widgets naming a plugin by its exported id point at the local plugin it became (by name, or the new copy). */
export function relinkPluginWidgets(widgets: DashboardWidget[], pluginIds: ReadonlyMap<string, string>): DashboardWidget[] {
  return widgets.map((w) => {
    if (w.spec.kind !== "artifact" || !w.spec.plugin) return w;
    const id = pluginIds.get(w.spec.plugin);
    return id ? { ...w, spec: { ...w.spec, plugin: id } } : w;
  });
}

export function parseBundleDashboard(d: Record<string, unknown>): BundleDashboard {
  const out: BundleDashboard = {
    name: typeof d.name === "string" ? d.name.trim() : "",
    description: typeof d.description === "string" ? d.description.trim() : "",
    tags: Array.isArray(d.tags) ? d.tags.filter((t): t is string => typeof t === "string" && !!t.trim()) : [],
    widgets: Array.isArray(d.widgets) ? (d.widgets as DashboardWidget[]) : [],
    pages: Array.isArray(d.pages) ? (d.pages as Dashboard["pages"]) : [],
    params: Array.isArray(d.params) ? (d.params as Dashboard["params"]) : [],
  };
  if (d.environment_refs && typeof d.environment_refs === "object") {
    out.environment_refs = d.environment_refs as Record<string, string[]>;
  }
  if (d.dataset_env_refs && typeof d.dataset_env_refs === "object") {
    out.dataset_env_refs = d.dataset_env_refs as Record<string, Record<string, string>>;
  }
  if (d.param_env_refs && typeof d.param_env_refs === "object") {
    out.param_env_refs = d.param_env_refs as Record<string, string>;
  }
  return out;
}

function parseBundle(text: string): TeamBundle | null {
  try {
    const raw = JSON.parse(text);
    if (!raw || typeof raw !== "object" || raw.version !== 1) return null;
    const environments = parseBundleEnvironments(raw.environments);
    const proxies: BundleProxy[] = Array.isArray(raw.proxies)
      ? raw.proxies
          .filter((p: unknown): p is Record<string, unknown> => !!p && typeof p === "object")
          .map((p: Record<string, unknown>) => ({
            name: typeof p.name === "string" ? p.name.trim() : "",
            url: typeof p.url === "string" ? p.url.trim() : "",
          }))
          .filter((p: BundleProxy) => p.name && p.url)
      : [];
    const views: BundleView[] = Array.isArray(raw.views)
      ? raw.views
          .filter((v: unknown): v is Record<string, unknown> => !!v && typeof v === "object")
          .map((v: Record<string, unknown>) => ({
            name: typeof v.name === "string" ? v.name.trim() : "",
            description: typeof v.description === "string" ? v.description.trim() : "",
            model: typeof v.model === "string" ? v.model.trim() : "",
            domain: Array.isArray(v.domain) ? v.domain : [],
            fields: Array.isArray(v.fields) ? v.fields.filter((f): f is string => typeof f === "string") : [],
            order: typeof v.order === "string" && v.order.trim() ? v.order.trim() : null,
            limit: typeof v.limit === "number" && Number.isInteger(v.limit) && v.limit >= 1 && v.limit <= 500 ? v.limit : 50,
          }))
          .filter((v: BundleView) => v.name && v.model)
      : [];
    const dashboards: BundleDashboard[] = Array.isArray(raw.dashboards)
      ? raw.dashboards
          .filter((d: unknown): d is Record<string, unknown> => !!d && typeof d === "object")
          .map(parseBundleDashboard)
          .filter((d: BundleDashboard) => d.name)
      : [];
    const global_rules: BundleRule[] = Array.isArray(raw.global_rules)
      ? raw.global_rules.filter((r: unknown): r is BundleRule => !!r && typeof r === "object" && typeof (r as Record<string, unknown>).method === "string")
      : [];
    const snippets: BundleSnippet[] = Array.isArray(raw.snippets)
      ? raw.snippets
          .filter((s: unknown): s is Record<string, unknown> => !!s && typeof s === "object" && typeof (s as Record<string, unknown>).name === "string" && typeof (s as Record<string, unknown>).command === "string")
          .map((s: Record<string, unknown>) => ({ name: String(s.name).trim(), command: String(s.command).trim() }))
          .filter((s: BundleSnippet) => s.name && s.command)
      : [];
    const tag_colors: Record<string, string> = raw.tag_colors && typeof raw.tag_colors === "object"
      ? Object.fromEntries(Object.entries(raw.tag_colors as Record<string, unknown>).filter(([, v]) => typeof v === "string") as [string, string][])
      : {};
    const themes = parseThemes(raw.themes);
    const plugins = parsePlugins(raw.plugins);
    return {
      version: 1,
      exported_at: typeof raw.exported_at === "string" ? raw.exported_at : "",
      ...(themes.length ? { themes } : {}),
      ...(plugins.length ? { plugins } : {}),
      environments,
      ...(proxies.length ? { proxies } : {}),
      views,
      dashboards,
      global_rules,
      snippets,
      tag_colors,
    };
  } catch { return null; }
}

type PendingCreds = { login: string; secret: string };
type CheckResult = { ok: boolean; text: string };

function proxyInputFor(value: string | undefined): EnvironmentProxyInput {
  if (value === "direct") return { mode: "direct" };
  if (value?.startsWith("profile:")) return { mode: "profile", id: value.slice("profile:".length) };
  return { mode: "inherit" };
}

export default function TeamBundlePanel({
  onConfigureEnvironment,
  onEnvironmentSaved,
  onExtensionsChanged,
}: {
  onConfigureEnvironment?: (draft: FormDraft) => void;
  onEnvironmentSaved?: () => Promise<void> | void;
  /** Themes or plugins were imported. */
  onExtensionsChanged?: () => void;
}) {
  const { t } = useTranslation();
  const fileInput = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ErrorState>("");
  const [note, setNote] = useState("");
  const [preview, setPreview] = useState<TeamBundle | null>(null);
  const [previewStats, setPreviewStats] = useState<PreviewStats | null>(null);
  const [pickViews, setPickViews] = useState(true);
  const [pickDashboards, setPickDashboards] = useState(true);
  const [pickSnippets, setPickSnippets] = useState(true);
  const [pickRules, setPickRules] = useState(true);
  const [pickColors, setPickColors] = useState(true);
  const [pickProxies, setPickProxies] = useState(true);
  const [pickEnvs, setPickEnvs] = useState(true);
  const [selectedImportEnvs, setSelectedImportEnvs] = useState<Record<string, boolean>>({});
  const [showImportEnvPicker, setShowImportEnvPicker] = useState(false);
  const [pasteOpen, setPasteOpen] = useState(false);
  const [pasteText, setPasteText] = useState("");

  // Selective export panel state.
  const [exportSource, setExportSource] = useState<ExportSource | null>(null);
  const [expEnvIds, setExpEnvIds] = useState<Record<string, boolean>>({});
  const [expDashIds, setExpDashIds] = useState<Record<string, boolean>>({});
  const [expIncludeRules, setExpIncludeRules] = useState(true);
  const [expIncludeSnippets, setExpIncludeSnippets] = useState(true);
  const [expIncludeColors, setExpIncludeColors] = useState(true);
  const [expIncludeThemes, setExpIncludeThemes] = useState(true);
  const [expIncludePlugins, setExpIncludePlugins] = useState(true);
  const [pickThemes, setPickThemes] = useState(true);
  const [pickPlugins, setPickPlugins] = useState(true);

  // Persisted templates (strictly no login/secret) so users can configure environments across sessions.
  const [pendingEnvs, setPendingEnvs] = useState<BundleEnvironment[]>(() => parseBundleEnvironments(readPendingBundleEnvsRaw()));
  const [creds, setCreds] = useState<Record<string, PendingCreds>>({});
  const [rowProxies, setRowProxies] = useState<Record<string, string>>({});
  const [proxyProfiles, setProxyProfiles] = useState<ProxyView[]>([]);
  const [defaultProxyId, setDefaultProxyId] = useState<string | null>(null);
  const [bulkProxy, setBulkProxy] = useState("inherit");
  const [rowErrors, setRowErrors] = useState<Record<string, ErrorState>>({});
  const [rowChecks, setRowChecks] = useState<Record<string, CheckResult>>({});
  const [checkingKeys, setCheckingKeys] = useState<Record<string, boolean>>({});
  const [savingKeys, setSavingKeys] = useState<Record<string, boolean>>({});
  const [bulkEmail, setBulkEmail] = useState("");
  const [quickFillOpen, setQuickFillOpen] = useState(false);
  const [envSearch, setEnvSearch] = useState("");
  const [stageFilter, setStageFilter] = useState<Stage | "all">("all");

  function updatePendingEnvs(updater: (cur: BundleEnvironment[]) => BundleEnvironment[]) {
    setPendingEnvs((cur) => {
      const next = updater(cur);
      writePendingBundleEnvsRaw(next);
      return next;
    });
  }

  // Load saved proxy profiles whenever there are pending environments to configure, and pre-select matching proxy hints.
  useEffect(() => {
    if (pendingEnvs.length === 0) return;
    let alive = true;
    void ipc.proxies().then((view) => {
      if (!alive || !view) return;
      const list = Array.isArray(view.proxies) ? view.proxies : [];
      setProxyProfiles(list);
      setDefaultProxyId(view.default ?? null);
      if (list.length > 0) {
        const byName = new Map(list.map((p) => [p.name.toLowerCase(), p.id]));
        setRowProxies((cur) => {
          const next = { ...cur };
          let changed = false;
          for (const env of pendingEnvs) {
            const key = envKey(env);
            if (next[key] || !env.proxy_name) continue;
            if (env.proxy_name === "__direct__") {
              next[key] = "direct";
              changed = true;
            } else {
              const id = byName.get(env.proxy_name.toLowerCase());
              if (id) {
                next[key] = `profile:${id}`;
                changed = true;
              }
            }
          }
          return changed ? next : cur;
        });
      }
    }).catch(() => {});
    return () => { alive = false; };
  }, [pendingEnvs]);

  // Drop stored pending templates that already exist in the vault (e.g. created via the full form).
  useEffect(() => {
    if (pendingEnvs.length === 0) return;
    let alive = true;
    void ipc.environments().then((existing) => {
      if (!alive) return;
      const existingTargets = new Set(existing.map((e) => envKey(e)));
      updatePendingEnvs((cur) => {
        const filtered = cur.filter((e) => !existingTargets.has(envKey(e)));
        return filtered.length === cur.length ? cur : filtered;
      });
    }).catch(() => {});
    return () => { alive = false; };
  // Reconcile once on mount.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function loadExportSource(): Promise<ExportSource> {
    const [envs, views, dashboards, rules, tagColors, proxyView, themes, plugins] = await Promise.all([
      ipc.environments(),
      ipc.views().catch(() => []),
      ipc.dashboards().catch(() => []),
      ipc.rules().catch(() => []),
      ipc.tagColors().catch(() => ({})),
      ipc.proxies ? ipc.proxies().catch(() => ({ proxies: [], default: null })) : Promise.resolve({ proxies: [], default: null }),
      Promise.resolve().then(() => ipc.themes()).catch(() => []),
      Promise.resolve().then(() => ipc.plugins()).catch(() => []),
    ]);
    const proxies = Array.isArray(proxyView?.proxies) ? proxyView.proxies : [];
    const proxyNameById = new Map(proxies.map((p) => [p.id, p.name]));
    const envProxyNames: Record<string, string> = {};
    if (proxies.length > 0 && ipc.environmentProxy) {
      await Promise.all(envs.map(async (e) => {
        const ep = await ipc.environmentProxy(e.id).catch(() => null);
        if (!ep) return;
        if (ep.mode === "direct") envProxyNames[e.id] = "__direct__";
        else if (ep.mode === "profile" && ep.id) {
          const name = proxyNameById.get(ep.id);
          if (name) envProxyNames[e.id] = name;
        }
      }));
    }
    return {
      envs,
      envProxyNames,
      proxies,
      views,
      dashboards,
      rules: rules.filter((r) => r.scope?.kind === "global"),
      tagColors,
      snippets: readSnippets().map(({ name, command }) => ({ name, command })),
      themes: Array.isArray(themes) ? themes : [],
      plugins: Array.isArray(plugins) ? plugins : [],
    };
  }

  function buildBundle(
    source: ExportSource,
    filter?: { envIds?: Record<string, boolean>; dashIds?: Record<string, boolean>; rules?: boolean; snippets?: boolean; colors?: boolean; themes?: boolean; plugins?: boolean },
  ): TeamBundle {
    const pickedEnvs = filter?.envIds ? source.envs.filter((e) => filter.envIds?.[e.id]) : source.envs;
    const pickedDashboards = filter?.dashIds ? source.dashboards.filter((d) => filter.dashIds?.[d.id]) : source.dashboards;
    const envKeyById = new Map(source.envs.map((e) => [e.id, envKey(e)]));
    const exportedProxies: BundleProxy[] = source.proxies.map((p) => ({ name: p.name, url: p.url }));
    return {
      version: 1,
      exported_at: new Date().toISOString(),
      // Never export login, secret, headers, context or proxy credentials.
      environments: pickedEnvs.map((e) => ({
        name: e.name,
        url: e.url,
        database: e.database,
        protocol: (["auto", "legacy_jsonrpc", "xmlrpc", "json2"].includes(e.protocol) ? e.protocol : "auto") as Protocol,
        project: e.project ?? null,
        stage: e.stage ?? null,
        tags: e.tags,
        ...(source.envProxyNames[e.id] ? { proxy_name: source.envProxyNames[e.id] } : {}),
      })),
      ...(exportedProxies.length ? { proxies: exportedProxies } : {}),
      views: source.views.map((v) => ({
        name: v.name,
        description: v.description,
        model: v.model,
        domain: v.domain,
        fields: v.fields,
        order: v.order ?? null,
        limit: v.limit,
      })),
      dashboards: pickedDashboards.map((d) => bundleDashboard(d, envKeyById)),
      global_rules: filter?.rules === false ? [] : source.rules.map((r) => ({
        action: r.action,
        scope: { kind: "global" },
        name: r.name,
        model_selector: r.model_selector ?? null,
        operations: r.operations,
        field_selectors: r.field_selectors,
        model: r.model,
        method: r.method,
        kind: r.kind,
        values: r.values,
        context: {},
        max_records: r.max_records,
      })),
      snippets: filter?.snippets === false ? [] : source.snippets,
      tag_colors: filter?.colors === false ? {} : source.tagColors,
      ...(filter?.themes !== false && source.themes.length ? { themes: source.themes.map(bundleTheme) } : {}),
      ...(filter?.plugins !== false && source.plugins.length ? { plugins: source.plugins.map(bundlePlugin) } : {}),
    };
  }

  async function exportBundle(target: "file" | "clipboard" = "file", useSelection = false) {
    setBusy(true);
    setError("");
    setNote("");
    try {
      const source = useSelection && exportSource ? exportSource : await loadExportSource();
      const bundle = useSelection
        ? buildBundle(source, { envIds: expEnvIds, dashIds: expDashIds, rules: expIncludeRules, snippets: expIncludeSnippets, colors: expIncludeColors, themes: expIncludeThemes, plugins: expIncludePlugins })
        : buildBundle(source);
      const json = JSON.stringify(bundle, null, 2);
      if (target === "clipboard") {
        await navigator.clipboard.writeText(json);
        setNote(t("settingsPage.bundle.copied"));
      } else {
        const stamp = new Date().toISOString().slice(0, 19).replace(/[-:]/g, "").replace("T", "-");
        const path = await ipc.shellExport(`odx-team-bundle-${stamp}.json`, json);
        setNote(t("settingsPage.bundle.exported", { path }));
      }
      if (useSelection) setExportSource(null);
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally { setBusy(false); }
  }

  async function openSelectiveExport() {
    if (exportSource) { setExportSource(null); return; }
    setBusy(true);
    setError("");
    try {
      const source = await loadExportSource();
      setExportSource(source);
      setExpEnvIds(Object.fromEntries(source.envs.map((e) => [e.id, true])));
      setExpDashIds(Object.fromEntries(source.dashboards.map((d) => [d.id, true])));
      setExpIncludeRules(source.rules.length > 0);
      setExpIncludeSnippets(source.snippets.length > 0);
    setExpIncludeThemes(source.themes.length > 0);
    setExpIncludePlugins(source.plugins.length > 0);
      setExpIncludeColors(Object.keys(source.tagColors).length > 0);
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally { setBusy(false); }
  }

  async function loadPreviewText(text: string) {
    setError("");
    setNote("");
    const parsed = parseBundle(text);
    if (!parsed) {
      setError(t("settingsPage.bundle.invalid"));
      return;
    }
    const [existingEnvs, existingDashboards, existingViews, existingRules, existingProxyView, existingThemes, existingPlugins] = await Promise.all([
      ipc.environments().catch(() => []),
      ipc.dashboards().catch(() => []),
      ipc.views().catch(() => []),
      ipc.rules().catch(() => []),
      ipc.proxies ? ipc.proxies().catch(() => ({ proxies: [], default: null })) : Promise.resolve({ proxies: [], default: null }),
      Promise.resolve().then(() => ipc.themes()).catch(() => [] as Theme[]),
      Promise.resolve().then(() => ipc.plugins()).catch(() => [] as Plugin[]),
    ]);
    const themeNames = new Set((existingThemes ?? []).map((th) => th.name.toLowerCase()));
    const newThemesCount = (parsed.themes ?? []).filter((th) => !themeNames.has(th.name.toLowerCase())).length;
    const pluginCode = new Set((existingPlugins ?? []).map(pluginKey));
    const newPluginsCount = (parsed.plugins ?? []).filter((p) => !pluginCode.has(pluginKey(p))).length;
    const existingEnvKeys = new Set(existingEnvs.map((e) => envKey(e)));
    const newEnvs = parsed.environments.filter((e) => !existingEnvKeys.has(envKey(e)));
    const existingProxyNames = new Set((existingProxyView?.proxies ?? []).map((p) => p.name.toLowerCase()));
    const bundleProxies = parsed.proxies ?? [];
    const newProxiesCount = bundleProxies.filter((p) => !existingProxyNames.has(p.name.toLowerCase())).length;
    const existingDashNames = new Set(existingDashboards.map((d) => d.name.toLowerCase()));
    const bundleDashboards = parsed.dashboards ?? [];
    const newDashboardsCount = bundleDashboards.filter((d) => !existingDashNames.has(d.name.toLowerCase())).length;
    const existingViewNames = new Set(existingViews.map((v) => v.name.toLowerCase()));
    const newViewsCount = parsed.views.filter((v) => !existingViewNames.has(v.name.toLowerCase())).length;
    const existingSnippets = new Set(readSnippets().map((s) => s.command));
    const newSnippetsCount = parsed.snippets.filter((s) => !existingSnippets.has(s.command)).length;
    const existingRuleSigs = new Set(existingRules.filter((r) => r.scope?.kind === "global").map((r) => ruleSignature(r)));
    const newRulesCount = parsed.global_rules.filter((r) => !existingRuleSigs.has(ruleSignature(r))).length;

    setPreview(parsed);
    setPreviewStats({
      newEnvs,
      existingEnvsCount: parsed.environments.length - newEnvs.length,
      newProxiesCount,
      existingProxiesCount: bundleProxies.length - newProxiesCount,
      newDashboardsCount,
      existingDashboardsCount: bundleDashboards.length - newDashboardsCount,
      newViewsCount,
      existingViewsCount: parsed.views.length - newViewsCount,
      newSnippetsCount,
      existingSnippetsCount: parsed.snippets.length - newSnippetsCount,
      newRulesCount,
      existingRulesCount: parsed.global_rules.length - newRulesCount,
      newThemesCount,
      newPluginsCount,
    });
    setPickThemes(newThemesCount > 0);
    setPickPlugins(newPluginsCount > 0);
    setPickViews(newViewsCount > 0);
    setPickDashboards(newDashboardsCount > 0);
    setPickSnippets(newSnippetsCount > 0);
    setPickRules(newRulesCount > 0);
    setPickColors(Object.keys(parsed.tag_colors).length > 0);
    setPickProxies(newProxiesCount > 0);
    setPickEnvs(newEnvs.length > 0);
    setSelectedImportEnvs(Object.fromEntries(newEnvs.map((e) => [envKey(e), true])));
    setShowImportEnvPicker(false);
    setPasteOpen(false);
    setPasteText("");
  }

  async function onFileSelected(file: File | undefined) {
    if (!file) return;
    try {
      await loadPreviewText(await file.text());
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally {
      if (fileInput.current) fileInput.current.value = "";
    }
  }

  async function onPasteClick() {
    if (pasteOpen) { setPasteOpen(false); return; }
    setError("");
    try {
      if (navigator.clipboard?.readText) {
        const text = await navigator.clipboard.readText();
        if (text.trim() && parseBundle(text)) {
          await loadPreviewText(text);
          return;
        }
      }
    } catch {
      // Clipboard read may be denied; fall back to manual paste textarea.
    }
    setPasteOpen(true);
  }

  async function relinkDashboardsForEnvironment(created: Environment) {
    const key = envKey(created);
    const stored = parsePendingRelinks(readPendingBundleRelinksRaw());
    const matching = stored.filter((r) => r.envKey === key);
    if (matching.length === 0) return;
    const dashboards = await ipc.dashboards().catch(() => []);
    const byName = new Map(dashboards.map((d) => [d.name.toLowerCase(), d]));
    const byDash = new Map<string, PendingRelink[]>();
    // Relinks stay pending unless their dashboard was found and saved (or needed nothing).
    const done = new Set<PendingRelink>();
    for (const item of matching) {
      const k = item.dashboardName.toLowerCase();
      byDash.set(k, [...(byDash.get(k) ?? []), item]);
    }
    for (const [dashName, relinks] of byDash) {
      const dash = byName.get(dashName);
      if (!dash) continue;
      let changed = false;
      const widgets = dash.widgets.map((w) => {
        let next = w;
        if (relinks.some((r) => r.widgetId === w.id && !r.datasetName) && !w.environment_ids.includes(created.id)) {
          next = { ...next, environment_ids: [...next.environment_ids, created.id] };
          changed = true;
        }
        if (next.spec.kind === "artifact" || next.spec.kind === "text") {
          const dsRelinks = new Set(relinks.filter((r) => r.widgetId === w.id && r.datasetName).map((r) => r.datasetName!));
          if (dsRelinks.size > 0) {
            next = {
              ...next,
              spec: {
                ...next.spec,
                datasets: next.spec.datasets.map((ds) => {
                  if (dsRelinks.has(ds.name) && !ds.environment_id) {
                    changed = true;
                    return { ...ds, environment_id: created.id };
                  }
                  return ds;
                }),
              },
            };
          }
        }
        return next;
      });
      const paramRelinks = new Set(relinks.filter((r) => r.paramId).map((r) => r.paramId!));
      const params = dash.params.map((p) => {
        if (p.kind === "record" && paramRelinks.has(p.id) && !p.environment_id) {
          changed = true;
          return { ...p, environment_id: created.id };
        }
        return p;
      });
      const saved = !changed || await ipc.saveDashboard({
        id: dash.id,
        name: dash.name,
        description: dash.description,
        tags: dash.tags,
        widgets,
        pages: dash.pages,
        params,
        schedule: dash.schedule ?? null,
        monitor_widget_id: dash.monitor_widget_id ?? null,
        expected_updated_at: dash.updated_at,
      }).then(() => true, () => false);
      if (saved) relinks.forEach((r) => done.add(r));
    }
    writePendingBundleRelinksRaw(stored.filter((r) => !done.has(r)));
  }

  async function applyImport() {
    if (!preview) return;
    setBusy(true);
    setError("");
    setNote("");
    try {
      let viewsAdded = 0;
      let snippetsAdded = 0;
      let rulesAdded = 0;
      let pendingAdded = 0;
      const existingEnvs = await ipc.environments().catch(() => []);
      const localEnvIdByKey = new Map(existingEnvs.map((e) => [envKey(e), e.id]));
      const unresolvedRelinks: PendingRelink[] = [];

      // Plugins first, so imported widgets can point at them. A local plugin with the same code is reused;
      // other code under a taken name is saved as a copy, so a widget never runs code the bundle did not ship.
      let themesAdded = 0;
      let pluginsAdded = 0;
      const pluginIds = new Map<string, string>();
      if (preview.plugins?.length) {
        const existing = await Promise.resolve().then(() => ipc.plugins()).catch(() => [] as Plugin[]);
        const byKey = new Map(existing.map((p) => [pluginKey(p), p.id]));
        const names = new Set(existing.map((p) => p.name.toLowerCase()));
        for (const { ref, ...draft } of preview.plugins) {
          const key = pluginKey(draft);
          let id = byKey.get(key);
          if (!id && pickPlugins) {
            let name = draft.name;
            for (let n = 2; names.has(name.toLowerCase()); n++) name = `${draft.name} (${n})`;
            id = (await ipc.savePlugin({ ...draft, name, id: null })).id;
            byKey.set(key, id);
            names.add(name.toLowerCase());
            pluginsAdded++;
          }
          if (id && ref) pluginIds.set(ref, id);
        }
      }
      if (pickThemes && preview.themes?.length) {
        const existing = await Promise.resolve().then(() => ipc.themes()).catch(() => [] as Theme[]);
        const names = new Set(existing.map((th) => th.name.toLowerCase()));
        for (const theme of preview.themes) {
          if (names.has(theme.name.toLowerCase())) continue;
          names.add(theme.name.toLowerCase());
          await ipc.saveTheme({ ...theme, id: null });
          themesAdded++;
        }
      }

      const bundleDashboards = preview.dashboards ?? [];
      // A bundle with dashboards carries its views inside them; older bundles only have views.
      if (bundleDashboards.length ? pickDashboards : pickViews && preview.views.length) {
        if (bundleDashboards.length) {
          const existing = await ipc.dashboards().catch(() => []);
          const existingNames = new Set(existing.map((d) => d.name.toLowerCase()));
          for (const d of bundleDashboards) {
            if (existingNames.has(d.name.toLowerCase())) continue;
            const relinked = relinkBundleDashboard(d, localEnvIdByKey);
            unresolvedRelinks.push(...relinked.unresolved);
            const draft: DashboardDraft = {
              id: null,
              name: d.name,
              description: d.description,
              tags: d.tags,
              widgets: relinkPluginWidgets(relinked.widgets, pluginIds),
              pages: d.pages ?? [],
              params: relinked.params,
              schedule: null,
              monitor_widget_id: null,
            };
            await ipc.saveDashboard(draft);
            viewsAdded++;
          }
        } else {
          const existing = await ipc.views().catch(() => []);
          const existingNames = new Set(existing.map((v) => v.name.toLowerCase()));
          for (const v of preview.views) {
            if (existingNames.has(v.name.toLowerCase())) continue;
            const draft: SavedViewDraft = { ...v, schedule: null };
            await ipc.saveView(draft);
            viewsAdded++;
          }
        }
      }
      if (unresolvedRelinks.length > 0) {
        const prevRelinks = parsePendingRelinks(readPendingBundleRelinksRaw());
        writePendingBundleRelinksRaw([...prevRelinks, ...unresolvedRelinks]);
      }
      if (pickSnippets && preview.snippets.length) {
        const current = readSnippets();
        const existingCmds = new Set(current.map((s) => s.command));
        const next = [...current];
        for (const s of preview.snippets) {
          if (existingCmds.has(s.command)) continue;
          next.unshift({ id: `u-${Date.now()}-${snippetsAdded}`, name: s.name, command: s.command });
          snippetsAdded++;
        }
        writeSnippets(next);
      }
      if (pickRules && preview.global_rules.length) {
        const existingRules = await ipc.rules().catch(() => []);
        const existingSigs = new Set(existingRules.filter((r) => r.scope?.kind === "global").map((r) => ruleSignature(r)));
        for (const r of preview.global_rules) {
          const sig = ruleSignature(r);
          if (existingSigs.has(sig)) continue;
          existingSigs.add(sig);
          await ipc.saveRule({ ...r, scope: { kind: "global" }, environment_id: "", expires_at: null });
          rulesAdded++;
        }
      }
      if (pickColors) {
        for (const [tag, color] of Object.entries(preview.tag_colors)) {
          if ((TAG_COLORS as readonly string[]).includes(color) || isHexColor(color)) {
            setTagColor(tag, color as TagColor);
          }
        }
      }
      if (pickProxies && preview.proxies?.length && ipc.saveProxy) {
        const existingProxyView = ipc.proxies ? await ipc.proxies().catch(() => ({ proxies: [], default: null })) : { proxies: [], default: null };
        const existingNames = new Set((existingProxyView?.proxies ?? []).map((p) => p.name.toLowerCase()));
        for (const p of preview.proxies) {
          if (existingNames.has(p.name.toLowerCase())) continue;
          existingNames.add(p.name.toLowerCase());
          await ipc.saveProxy(null, { name: p.name, url: p.url, username: "", password: "" }).catch(() => {});
        }
      }
      if (pickEnvs && preview.environments.length) {
        const incoming = preview.environments.filter((e) => {
          const k = envKey(e);
          return !localEnvIdByKey.has(k) && (selectedImportEnvs[k] ?? true);
        });
        const kept = pendingEnvs.filter((e) => !localEnvIdByKey.has(envKey(e)));
        const seen = new Set(kept.map((e) => envKey(e)));
        const additions = incoming.filter((e) => !seen.has(envKey(e)));
        pendingAdded = additions.length;
        const next = [...kept, ...additions];
        writePendingBundleEnvsRaw(next);
        setPendingEnvs(next);
      }
      setPreview(null);
      setPreviewStats(null);
      const imported = pendingAdded > 0
        ? t("settingsPage.bundle.importedWithEnvs", { views: viewsAdded, snippets: snippetsAdded, rules: rulesAdded, envs: pendingAdded })
        : t("settingsPage.bundle.imported", { views: viewsAdded, snippets: snippetsAdded, rules: rulesAdded });
      const extensions = themesAdded + pluginsAdded > 0 ? " " + t("settingsPage.bundle.importedExtensions", { themes: themesAdded, plugins: pluginsAdded }) : "";
      setNote(imported + extensions);
      if (themesAdded + pluginsAdded > 0) onExtensionsChanged?.();
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally { setBusy(false); }
  }

  function setEnvCred(key: string, field: keyof PendingCreds, value: string) {
    setCreds((cur) => ({ ...cur, [key]: { login: cur[key]?.login ?? "", secret: cur[key]?.secret ?? "", [field]: value } }));
    setRowErrors((cur) => (cur[key] ? { ...cur, [key]: "" } : cur));
    setRowChecks((cur) => {
      if (!cur[key]) return cur;
      const next = { ...cur };
      delete next[key];
      return next;
    });
  }

  function applyBulkEmail() {
    const email = bulkEmail.trim();
    if (!email) return;
    setCreds((cur) => {
      const next = { ...cur };
      for (const env of pendingEnvs) {
        const key = envKey(env);
        if (!next[key]?.login?.trim()) {
          next[key] = { login: email, secret: next[key]?.secret ?? "" };
        }
      }
      return next;
    });
  }

  function applyBulkProxy() {
    setRowProxies((cur) => {
      const next = { ...cur };
      for (const env of pendingEnvs) {
        next[envKey(env)] = bulkProxy;
      }
      return next;
    });
    setRowChecks({});
  }

  async function checkOnePending(env: BundleEnvironment) {
    const key = envKey(env);
    const login = (creds[key]?.login ?? "").trim();
    const secret = (creds[key]?.secret ?? "").trim();
    if (!login || !secret) return;
    setCheckingKeys((cur) => ({ ...cur, [key]: true }));
    setRowErrors((cur) => ({ ...cur, [key]: "" }));
    try {
      const proxy = proxyInputFor(rowProxies[key]);
      const health: Health = await ipc.checkDraft({
        name: env.name,
        url: env.url,
        database: env.database,
        login,
        secret,
        protocol: env.protocol,
        context: {},
      }, proxy);
      if (health.status === "ok") {
        const version = health.server_version ? `Odoo ${health.server_version}` : "OK";
        setRowChecks((cur) => ({ ...cur, [key]: { ok: true, text: `${version} · ${health.latency_ms}ms` } }));
      } else {
        setRowChecks((cur) => ({ ...cur, [key]: { ok: false, text: health.error || t("settingsPage.bundle.checkFailed") } }));
      }
    } catch (reason) {
      const err = normalizeAppError(reason);
      setRowChecks((cur) => ({ ...cur, [key]: { ok: false, text: typeof err === "string" ? err : formatAppError(err) } }));
    } finally {
      setCheckingKeys((cur) => {
        const next = { ...cur };
        delete next[key];
        return next;
      });
    }
  }

  async function saveOnePending(env: BundleEnvironment, notifyRefresh = true): Promise<boolean> {
    const key = envKey(env);
    const login = (creds[key]?.login ?? "").trim();
    const secret = (creds[key]?.secret ?? "").trim();
    if (!login || !secret) return false;
    setSavingKeys((cur) => ({ ...cur, [key]: true }));
    setRowErrors((cur) => ({ ...cur, [key]: "" }));
    try {
      const proxy = proxyInputFor(rowProxies[key]);
      const created = await ipc.saveEnvironment({
        name: env.name,
        url: env.url,
        database: env.database,
        login,
        secret,
        protocol: env.protocol,
        context: {},
      });
      if (env.tags.length) await ipc.setTags(created.id, env.tags).catch(() => {});
      if (proxy.mode !== "inherit") await ipc.saveEnvironmentProxy(created.id, proxy).catch(() => {});
      if (env.project || env.stage) await ipc.setOrganization(created.id, env.project ?? null, env.stage ?? null).catch(() => {});
      await relinkDashboardsForEnvironment(created);
      updatePendingEnvs((cur) => cur.filter((e) => envKey(e) !== key));
      setCreds((cur) => { const next = { ...cur }; delete next[key]; return next; });
      setRowProxies((cur) => { const next = { ...cur }; delete next[key]; return next; });
      setRowChecks((cur) => { const next = { ...cur }; delete next[key]; return next; });
      if (notifyRefresh) await onEnvironmentSaved?.();
      return true;
    } catch (reason) {
      setRowErrors((cur) => ({ ...cur, [key]: normalizeAppError(reason) }));
      return false;
    } finally {
      setSavingKeys((cur) => {
        const next = { ...cur };
        delete next[key];
        return next;
      });
    }
  }

  const readyEnvs = useMemo(
    () => pendingEnvs.filter((e) => {
      const c = creds[envKey(e)];
      return Boolean(c?.login.trim() && c?.secret.trim());
    }),
    [pendingEnvs, creds],
  );

  async function saveAllConfigured() {
    if (readyEnvs.length === 0) return;
    setBusy(true);
    setError("");
    setNote("");
    let saved = 0;
    try {
      for (const env of readyEnvs) {
        if (await saveOnePending(env, false)) saved++;
      }
      if (saved > 0) {
        await onEnvironmentSaved?.();
        setNote(t("settingsPage.bundle.savedEnvs", { count: saved }));
      }
    } finally {
      setBusy(false);
    }
  }

  const availableStages = useMemo(() => {
    const present = new Set(pendingEnvs.map((e) => e.stage).filter((s): s is Stage => Boolean(s)));
    return STAGES.filter((s) => present.has(s));
  }, [pendingEnvs]);

  const visiblePendingEnvs = useMemo(() => {
    const q = envSearch.trim().toLowerCase();
    return pendingEnvs.filter((e) => {
      if (stageFilter !== "all" && e.stage !== stageFilter) return false;
      if (!q) return true;
      return (
        e.name.toLowerCase().includes(q)
        || e.url.toLowerCase().includes(q)
        || e.database.toLowerCase().includes(q)
        || (e.stage ?? "").toLowerCase().includes(q)
        || (e.project ?? "").toLowerCase().includes(q)
      );
    });
  }, [pendingEnvs, envSearch, stageFilter]);

  const selectedImportEnvCount = useMemo(
    () => (previewStats?.newEnvs ?? []).filter((e) => selectedImportEnvs[envKey(e)] ?? true).length,
    [previewStats, selectedImportEnvs],
  );

  // Artifacts run their own code: the preview says how many come in.
  const artifactCount = (preview?.dashboards ?? []).flatMap((d) => d.widgets).filter((w) => w.spec?.kind === "artifact").length;

  return <section className={panel}>
    <PanelHeader><h3>{t("settingsPage.bundle.title")}</h3></PanelHeader>
    <div className={settingRow}>
      <div>
        <strong>{t("settingsPage.bundle.subtitle")}</strong>
        <p className="text-fg-3 text-xs mt-px">{t("settingsPage.bundle.noSecretsNote")}</p>
      </div>
      <span className="inline-flex items-center gap-1.5">
        <Button size="sm" disabled={busy} onClick={() => void exportBundle("file", false)}><Icon name="external" />{t("settingsPage.bundle.export")}</Button>
        <Button size="sm" disabled={busy} onClick={() => fileInput.current?.click()}><Icon name="plus" />{t("settingsPage.bundle.import")}</Button>
        <MoreMenu
          label={t("settingsPage.bundle.moreActions")}
          disabled={busy}
          items={[
            { label: t("settingsPage.bundle.selectExport"), icon: "filter", run: () => void openSelectiveExport() },
            { label: t("settingsPage.bundle.copyJson"), icon: "copy", run: () => void exportBundle("clipboard", false) },
            null,
            { label: t("settingsPage.bundle.pasteJson"), icon: "code", run: () => void onPasteClick() },
          ]}
        />
        <input ref={fileInput} type="file" accept=".json,application/json" className="hidden" onChange={(e) => void onFileSelected(e.target.files?.[0])} />
      </span>
    </div>
    {error && <div className={cx(panelBody, "border-t border-line")}><Banner tone="danger" compact role="alert"><Icon name="alert" />{typeof error === "string" ? error : formatAppError(error)}</Banner></div>}
    {note && <div className={cx(panelBody, "border-t border-line")}><Banner tone="ok" compact role="status"><Icon name="check" />{note}</Banner></div>}

    {exportSource && (
      <div className={cx(panelBody, "grid gap-2.5 border-t border-line bg-surface-2 min-w-0")}>
        <div className="flex items-center justify-between gap-2">
          <strong className="text-sm text-fg">{t("settingsPage.bundle.selectExportTitle")}</strong>
          <IconButton size="sm" aria-label={t("common.cancel")} onClick={() => setExportSource(null)}><Icon name="x" /></IconButton>
        </div>
        {exportSource.envs.length > 0 && (
          <div className="grid gap-1">
            <div className="flex items-center justify-between text-xs text-fg-2">
              <strong>{t("settingsPage.bundle.envsCount", { count: exportSource.envs.filter((e) => expEnvIds[e.id]).length })}</strong>
              <span className="inline-flex gap-2">
                <button type="button" className="text-2xs text-accent bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpEnvIds(Object.fromEntries(exportSource.envs.map((e) => [e.id, true])))}>{t("settingsPage.bundle.selectAll")}</button>
                <button type="button" className="text-2xs text-fg-3 bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpEnvIds({})}>{t("settingsPage.bundle.selectNone")}</button>
              </span>
            </div>
            <div className="max-h-36 overflow-y-auto grid grid-cols-2 max-sm:grid-cols-1 gap-1 p-1.5 rounded-sm border border-line bg-surface">
              {exportSource.envs.map((e) => (
                <label key={e.id} className="flex items-center gap-1.5 text-xs text-fg-2 cursor-pointer min-w-0">
                  <input type="checkbox" checked={Boolean(expEnvIds[e.id])} onChange={(ev) => setExpEnvIds((cur) => ({ ...cur, [e.id]: ev.target.checked }))} />
                  <StageBadge stage={e.stage} compact />
                  <span className="truncate">{e.name}</span>
                </label>
              ))}
            </div>
          </div>
        )}
        {exportSource.dashboards.length > 0 && (
          <div className="grid gap-1">
            <div className="flex items-center justify-between text-xs text-fg-2">
              <strong>{t("settingsPage.bundle.dashboardsCount", { count: exportSource.dashboards.filter((d) => expDashIds[d.id]).length })}</strong>
              <span className="inline-flex gap-2">
                <button type="button" className="text-2xs text-accent bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpDashIds(Object.fromEntries(exportSource.dashboards.map((d) => [d.id, true])))}>{t("settingsPage.bundle.selectAll")}</button>
                <button type="button" className="text-2xs text-fg-3 bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpDashIds({})}>{t("settingsPage.bundle.selectNone")}</button>
              </span>
            </div>
            <div className="max-h-28 overflow-y-auto grid grid-cols-2 max-sm:grid-cols-1 gap-1 p-1.5 rounded-sm border border-line bg-surface">
              {exportSource.dashboards.map((d) => (
                <label key={d.id} className="flex items-center gap-1.5 text-xs text-fg-2 cursor-pointer min-w-0">
                  <input type="checkbox" checked={Boolean(expDashIds[d.id])} onChange={(ev) => setExpDashIds((cur) => ({ ...cur, [d.id]: ev.target.checked }))} />
                  <span className="truncate">{d.name}</span>
                </label>
              ))}
            </div>
          </div>
        )}
        <div className="flex flex-wrap gap-3 text-xs text-fg-2">
          {exportSource.rules.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeRules} onChange={(e) => setExpIncludeRules(e.target.checked)} />{t("settingsPage.bundle.rulesCount", { count: exportSource.rules.length })}</label>}
          {exportSource.snippets.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeSnippets} onChange={(e) => setExpIncludeSnippets(e.target.checked)} />{t("settingsPage.bundle.snippetsCount", { count: exportSource.snippets.length })}</label>}
          {exportSource.themes.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeThemes} onChange={(e) => setExpIncludeThemes(e.target.checked)} />{t("settingsPage.bundle.themesCount", { count: exportSource.themes.length })}</label>}
          {exportSource.plugins.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludePlugins} onChange={(e) => setExpIncludePlugins(e.target.checked)} />{t("settingsPage.bundle.pluginsCount", { count: exportSource.plugins.length })}</label>}
          {Object.keys(exportSource.tagColors).length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeColors} onChange={(e) => setExpIncludeColors(e.target.checked)} />{t("settingsPage.bundle.colorsCount", { count: Object.keys(exportSource.tagColors).length })}</label>}
        </div>
        <div className="flex justify-end gap-2">
          <Button size="sm" disabled={busy} onClick={() => setExportSource(null)}>{t("common.cancel")}</Button>
          <Button size="sm" disabled={busy} onClick={() => void exportBundle("clipboard", true)}><Icon name="copy" />{t("settingsPage.bundle.copyJson")}</Button>
          <Button size="sm" variant="primary" disabled={busy} onClick={() => void exportBundle("file", true)}><Icon name="external" />{t("settingsPage.bundle.export")}</Button>
        </div>
      </div>
    )}

    {pasteOpen && (
      <div className={cx(panelBody, "grid gap-2 border-t border-line bg-surface-2")}>
        <strong className="text-xs text-fg-2">{t("settingsPage.bundle.pasteTitle")}</strong>
        <textarea
          rows={5}
          className="text-xs mono px-2 py-1.5 rounded-sm border border-line bg-surface text-fg resize-y"
          value={pasteText}
          onChange={(e) => setPasteText(e.target.value)}
          placeholder='{"version": 1, "environments": [...]}'
        />
        <div className="flex justify-end gap-2">
          <Button size="sm" onClick={() => { setPasteOpen(false); setPasteText(""); }}>{t("common.cancel")}</Button>
          <Button size="sm" variant="primary" disabled={!pasteText.trim()} onClick={() => void loadPreviewText(pasteText)}>{t("settingsPage.bundle.previewPaste")}</Button>
        </div>
      </div>
    )}

    {preview && <div className={cx(panelBody, "grid gap-2.5 border-t border-line bg-surface-2 min-w-0")}>
      <strong className="text-sm text-fg">{t("settingsPage.bundle.previewTitle")}</strong>
      <div className="flex flex-wrap gap-3 text-xs text-fg-2">
        {preview.views.length > 0 && !preview.dashboards?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickViews} onChange={(e) => setPickViews(e.target.checked)} />
              <span>{t("settingsPage.bundle.viewsCount", { count: preview.views.length })}</span>
            </label>
            {previewStats && previewStats.existingViewsCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newViewsCount, existing: previewStats.existingViewsCount })})</span>
            )}
          </span>
        )}
        {!!preview.dashboards?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickDashboards} onChange={(e) => setPickDashboards(e.target.checked)} />
              <span>{t("settingsPage.bundle.dashboardsCount", { count: preview.dashboards.length })}</span>
            </label>
            {previewStats && previewStats.existingDashboardsCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newDashboardsCount, existing: previewStats.existingDashboardsCount })})</span>
            )}
          </span>
        )}
        {preview.snippets.length > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickSnippets} onChange={(e) => setPickSnippets(e.target.checked)} />
              <span>{t("settingsPage.bundle.snippetsCount", { count: preview.snippets.length })}</span>
            </label>
            {previewStats && previewStats.existingSnippetsCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newSnippetsCount, existing: previewStats.existingSnippetsCount })})</span>
            )}
          </span>
        )}
        {preview.global_rules.length > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickRules} onChange={(e) => setPickRules(e.target.checked)} />
              <span>{t("settingsPage.bundle.rulesCount", { count: preview.global_rules.length })}</span>
            </label>
            {previewStats && previewStats.existingRulesCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newRulesCount, existing: previewStats.existingRulesCount })})</span>
            )}
          </span>
        )}
        {!!preview.themes?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickThemes} onChange={(e) => setPickThemes(e.target.checked)} />
              <span>{t("settingsPage.bundle.themesCount", { count: preview.themes.length })}</span>
            </label>
            {previewStats && previewStats.newThemesCount < preview.themes.length && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newThemesCount, existing: preview.themes.length - previewStats.newThemesCount })})</span>
            )}
          </span>
        )}
        {!!preview.plugins?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickPlugins} onChange={(e) => setPickPlugins(e.target.checked)} />
              <span>{t("settingsPage.bundle.pluginsCount", { count: preview.plugins.length })}</span>
            </label>
            {previewStats && previewStats.newPluginsCount < preview.plugins.length && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newPluginsCount, existing: preview.plugins.length - previewStats.newPluginsCount })})</span>
            )}
          </span>
        )}
        {Object.keys(preview.tag_colors).length > 0 && (
          <label className="inline-flex items-center gap-1.5 cursor-pointer">
            <input type="checkbox" checked={pickColors} onChange={(e) => setPickColors(e.target.checked)} />
            {t("settingsPage.bundle.colorsCount", { count: Object.keys(preview.tag_colors).length })}
          </label>
        )}
        {!!preview.proxies?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickProxies} onChange={(e) => setPickProxies(e.target.checked)} />
              <span>{t("settingsPage.bundle.proxiesCount", { count: preview.proxies.length })}</span>
            </label>
            {previewStats && previewStats.existingProxiesCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newProxiesCount, existing: previewStats.existingProxiesCount })})</span>
            )}
          </span>
        )}
        {preview.environments.length > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickEnvs} disabled={(previewStats?.newEnvs.length ?? 0) === 0} onChange={(e) => setPickEnvs(e.target.checked)} />
              <span>{t("settingsPage.bundle.envsCount", { count: preview.environments.length })}</span>
            </label>
            {previewStats && (
              <span className="text-2xs text-fg-3">
                ({t("settingsPage.bundle.newVsExisting", { added: selectedImportEnvCount, existing: previewStats.existingEnvsCount })})
              </span>
            )}
            {pickEnvs && (previewStats?.newEnvs.length ?? 0) > 1 && (
              <button type="button" className="text-2xs text-accent bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setShowImportEnvPicker((v) => !v)}>
                {showImportEnvPicker ? t("settingsPage.bundle.hideEnvList") : t("settingsPage.bundle.chooseEnvs")}
              </button>
            )}
          </span>
        )}
      </div>
      {pickEnvs && showImportEnvPicker && previewStats && previewStats.newEnvs.length > 0 && (
        <div className="max-h-40 overflow-y-auto grid grid-cols-2 max-sm:grid-cols-1 gap-1 p-1.5 rounded-sm border border-line bg-surface">
          {previewStats.newEnvs.map((e) => {
            const k = envKey(e);
            return (
              <label key={k} className="flex items-center gap-1.5 text-xs text-fg-2 cursor-pointer min-w-0">
                <input type="checkbox" checked={selectedImportEnvs[k] ?? true} onChange={(ev) => setSelectedImportEnvs((cur) => ({ ...cur, [k]: ev.target.checked }))} />
                <StageBadge stage={e.stage} compact />
                <span className="truncate">{e.name}</span>
              </label>
            );
          })}
        </div>
      )}
      {artifactCount > 0 && <Banner tone="warn" compact role="alert"><Icon name="alert" />{t("settingsPage.bundle.dashboardsArtifacts", { count: artifactCount })}</Banner>}
      <div className="flex justify-end gap-2">
        <Button size="sm" disabled={busy} onClick={() => { setPreview(null); setPreviewStats(null); }}>{t("common.cancel")}</Button>
        <Button size="sm" variant="primary" disabled={busy} onClick={() => void applyImport()}>{t("settingsPage.bundle.importAction")}</Button>
      </div>
    </div>}

    {pendingEnvs.length > 0 && <div className={cx(panelBody, "grid gap-2.5 border-t border-line min-w-0")}>
      <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
        <div className="min-w-0">
          <strong className="text-xs text-fg-2">{t("settingsPage.bundle.pendingEnvsTitle")} ({pendingEnvs.length})</strong>
          <p className="text-2xs text-fg-3 mt-0.5">{t("settingsPage.bundle.pendingSavedHint")}</p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5 shrink-0">
          <Button size="sm" variant={quickFillOpen ? "primary" : "ghost"} disabled={busy} aria-expanded={quickFillOpen} onClick={() => setQuickFillOpen((v) => !v)}>
            <Icon name="pencil" />{t("settingsPage.bundle.quickFill")}
          </Button>
          {readyEnvs.length > 0 && (
            <Button size="sm" variant="primary" disabled={busy} onClick={() => void saveAllConfigured()}>
              <Icon name="check" />{t("settingsPage.bundle.saveConfigured", { count: readyEnvs.length })}
            </Button>
          )}
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => {
            updatePendingEnvs(() => []);
            setCreds({});
            setRowProxies({});
            setRowErrors({});
            setRowChecks({});
            setEnvSearch("");
            setStageFilter("all");
            setQuickFillOpen(false);
          }}>{t("settingsPage.bundle.clearPending")}</Button>
        </div>
      </div>

      {quickFillOpen && (
        <div className="flex flex-wrap items-center gap-2 p-2 rounded-md border border-line bg-surface-2 min-w-0">
          <div className="flex items-center gap-1.5 flex-1 min-w-[220px]">
            <input
              type="email"
              className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0 flex-1"
              value={bulkEmail}
              onChange={(e) => setBulkEmail(e.target.value)}
              placeholder={t("settingsPage.bundle.bulkEmailPlaceholder")}
              aria-label={t("settingsPage.bundle.bulkEmailPlaceholder")}
            />
            <Button size="sm" className="h-7" disabled={!bulkEmail.trim()} onClick={applyBulkEmail}>
              {t("settingsPage.bundle.applyEmailAll")}
            </Button>
          </div>
          {proxyProfiles.length > 0 && (
            <div className="flex items-center gap-1.5 min-w-[200px]">
              <select
                className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0 flex-1"
                value={bulkProxy}
                onChange={(e) => setBulkProxy(e.target.value)}
                aria-label={t("settingsPage.bundle.bulkProxyLabel")}
              >
                <option value="inherit">
                  {defaultProxyId
                    ? t("settingsPage.bundle.proxyDefaultNamed", { name: proxyProfiles.find((p) => p.id === defaultProxyId)?.name ?? "" })
                    : t("settingsPage.bundle.proxyDefault")}
                </option>
                <option value="direct">{t("settingsPage.bundle.proxyDirect")}</option>
                {proxyProfiles.map((p) => (
                  <option key={p.id} value={`profile:${p.id}`}>{p.name}</option>
                ))}
              </select>
              <Button size="sm" className="h-7" onClick={applyBulkProxy}>
                {t("settingsPage.bundle.applyProxyAll")}
              </Button>
            </div>
          )}
        </div>
      )}

      {(pendingEnvs.length > 5 || availableStages.length > 1) && (
        <div className="flex flex-wrap items-center gap-2 min-w-0">
          {pendingEnvs.length > 5 && (
            <input
              type="search"
              className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-[160px] flex-1"
              value={envSearch}
              onChange={(e) => setEnvSearch(e.target.value)}
              placeholder={t("settingsPage.bundle.filterPendingPlaceholder")}
              aria-label={t("settingsPage.bundle.filterPendingPlaceholder")}
            />
          )}
          {availableStages.length > 1 && (
            <div className="flex flex-wrap items-center gap-1">
              <button
                type="button"
                className={cx(
                  "text-2xs px-2 py-0.5 rounded-full border cursor-pointer",
                  stageFilter === "all" ? "bg-accent-soft border-accent/40 text-accent font-medium" : "bg-surface border-line text-fg-3 hover:text-fg",
                )}
                onClick={() => setStageFilter("all")}
              >
                {t("settingsPage.bundle.stageAll")} ({pendingEnvs.length})
              </button>
              {availableStages.map((s) => {
                const count = pendingEnvs.filter((e) => e.stage === s).length;
                return (
                  <button
                    key={s}
                    type="button"
                    className={cx(
                      "text-2xs px-2 py-0.5 rounded-full border cursor-pointer uppercase",
                      stageFilter === s ? "bg-accent-soft border-accent/40 text-accent font-medium" : "bg-surface border-line text-fg-3 hover:text-fg",
                    )}
                    onClick={() => setStageFilter(stageFilter === s ? "all" : s)}
                  >
                    {s} ({count})
                  </button>
                );
              })}
            </div>
          )}
        </div>
      )}

      <ul className="grid gap-2 min-w-0 m-0 p-0 list-none">
        {visiblePendingEnvs.map((env) => {
          const key = envKey(env);
          const cred = creds[key] ?? { login: "", secret: "" };
          const saving = Boolean(savingKeys[key]);
          const checking = Boolean(checkingKeys[key]);
          const rowError = rowErrors[key];
          const rowCheck = rowChecks[key];
          const hasCreds = Boolean(cred.login.trim() && cred.secret.trim());
          const canSave = hasCreds && !saving && !checking && !busy;
          return (
            <li key={key} className="grid gap-2 px-2.5 py-2 rounded-md border border-line bg-surface-2 min-w-0">
              <div className="flex items-center justify-between gap-2 min-w-0">
                <span className="flex items-center gap-1.5 min-w-0 flex-1 text-xs">
                  <StageBadge stage={env.stage} compact />
                  <strong className="text-fg truncate shrink-0 max-w-[40%]">{env.name}</strong>
                  <code className="text-fg-3 truncate min-w-0" title={`${env.url} · ${env.database}`}>{env.url} · {env.database}</code>
                </span>
                <span className="inline-flex items-center gap-1 shrink-0">
                  {onConfigureEnvironment && (
                    <IconButton
                      size="sm"
                      disabled={saving || busy}
                      title={t("settingsPage.bundle.configureEnv")}
                      aria-label={t("settingsPage.bundle.configureEnv")}
                      onClick={() => onConfigureEnvironment({
                        values: { name: env.name, url: env.url, database: env.database, login: cred.login, secret: cred.secret, protocol: env.protocol },
                        tags: env.tags,
                        project: env.project ?? "",
                        stage: env.stage ?? null,
                      })}
                    >
                      <Icon name="external" />
                    </IconButton>
                  )}
                  <IconButton
                    size="sm"
                    disabled={saving || busy}
                    title={t("settingsPage.bundle.dismissPending")}
                    aria-label={t("settingsPage.bundle.dismissPending")}
                    onClick={() => {
                      updatePendingEnvs((cur) => cur.filter((e) => envKey(e) !== key));
                      setCreds((cur) => { const next = { ...cur }; delete next[key]; return next; });
                      setRowProxies((cur) => { const next = { ...cur }; delete next[key]; return next; });
                      setRowErrors((cur) => { const next = { ...cur }; delete next[key]; return next; });
                      setRowChecks((cur) => { const next = { ...cur }; delete next[key]; return next; });
                    }}
                  >
                    <Icon name="x" />
                  </IconButton>
                </span>
              </div>
              <div className={cx(
                "grid max-sm:grid-cols-1 gap-1.5 items-center min-w-0",
                proxyProfiles.length > 0
                  ? "grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(110px,0.75fr)_auto_auto]"
                  : "grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto_auto]",
              )}>
                <input
                  type="text"
                  autoComplete="off"
                  className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0"
                  value={cred.login}
                  disabled={saving || busy}
                  onChange={(e) => setEnvCred(key, "login", e.target.value)}
                  placeholder={t("settingsPage.bundle.envLoginPlaceholder")}
                  aria-label={`${env.name} — ${t("settingsPage.bundle.envLoginPlaceholder")}`}
                />
                <input
                  type="password"
                  autoComplete="new-password"
                  className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0"
                  value={cred.secret}
                  disabled={saving || busy}
                  onChange={(e) => setEnvCred(key, "secret", e.target.value)}
                  placeholder={t("settingsPage.bundle.envSecretPlaceholder")}
                  aria-label={`${env.name} — ${t("settingsPage.bundle.envSecretPlaceholder")}`}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && canSave) {
                      e.preventDefault();
                      void saveOnePending(env);
                    }
                  }}
                />
                {proxyProfiles.length > 0 && (
                  <select
                    className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0"
                    value={rowProxies[key] ?? "inherit"}
                    disabled={saving || busy}
                    onChange={(e) => {
                      const val = e.target.value;
                      setRowProxies((cur) => ({ ...cur, [key]: val }));
                      setRowChecks((cur) => { const next = { ...cur }; delete next[key]; return next; });
                    }}
                    aria-label={`${env.name} — ${t("settingsPage.bundle.proxyLabel")}`}
                  >
                    <option value="inherit">
                      {defaultProxyId
                        ? t("settingsPage.bundle.proxyDefaultNamed", { name: proxyProfiles.find((p) => p.id === defaultProxyId)?.name ?? "" })
                        : t("settingsPage.bundle.proxyDefault")}
                    </option>
                    <option value="direct">{t("settingsPage.bundle.proxyDirect")}</option>
                    {proxyProfiles.map((p) => (
                      <option key={p.id} value={`profile:${p.id}`}>{p.name}</option>
                    ))}
                  </select>
                )}
                <IconButton
                  className="h-7 w-7"
                  disabled={!canSave}
                  onClick={() => void checkOnePending(env)}
                  title={t("settingsPage.bundle.testConnection")}
                  aria-label={t("settingsPage.bundle.testConnection")}
                >
                  {checking ? <Icon name="spinner" className="animate-spin" /> : <Icon name="plug" />}
                </IconButton>
                <Button size="sm" className="h-7" variant="primary" disabled={!canSave} onClick={() => void saveOnePending(env)}>
                  {saving ? <Icon name="spinner" className="animate-spin" /> : <Icon name="check" />}
                  {t("common.save")}
                </Button>
              </div>
              {rowCheck && (
                <Banner tone={rowCheck.ok ? "ok" : "danger"} compact role="status">
                  <Icon name={rowCheck.ok ? "check" : "alert"} />
                  {rowCheck.text}
                </Banner>
              )}
              {rowError && (
                <Banner tone="danger" compact role="alert">
                  <Icon name="alert" />
                  {typeof rowError === "string" ? rowError : formatAppError(rowError)}
                </Banner>
              )}
            </li>
          );
        })}
      </ul>
    </div>}
  </section>;
}
