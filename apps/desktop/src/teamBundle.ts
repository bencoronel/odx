// Team bundles: the shared file's codec, what goes into one, and applying it to this vault. TeamBundlePanel is its UI.
import { ipc, type Dashboard, type DashboardDraft, type DashboardWidget, type Environment, type Plugin, type ProxyView, type Rule, type RuleDraft, type SavedViewDraft, type Stage, type Theme } from "./ipc";
import type { Protocol } from "./EnvironmentForm";
import { isHexColor, setTagColor, TAG_COLORS, type TagColor } from "./tagColors";
import { readPendingBundleRelinksRaw, readSnippets, writePendingBundleEnvsRaw, writePendingBundleRelinksRaw, writeSnippets } from "./prefs";
import { bundlePlugin, environmentNames, objects, parsePlugins, relinkPluginWidgets, resolvePluginScopes, samePlugin, type BundlePlugin, type ScopeWarning } from "./pluginBundle";
import { bundleTheme, parseTheme, type BundleTheme } from "./themes";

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
  notes?: string;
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
  monitor_widget_id?: string;
};

export type BundleRule = Omit<RuleDraft, "id" | "environment_id" | "expires_at">;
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

export type PreviewStats = {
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

export type ExportSource = {
  envs: Environment[];
  envProxyNames: Record<string, string>;
  proxies: ProxyView[];
  views: Awaited<ReturnType<typeof ipc.views>>;
  dashboards: Dashboard[];
  rules: Rule[];
  /** Global rules left out because they only make sense here. */
  privateRules: number;
  tagColors: Record<string, string>;
  snippets: { name: string; command: string }[];
  themes: Theme[];
  plugins: Plugin[];
};

export type BundlePicks = Record<"views" | "dashboards" | "snippets" | "rules" | "colors" | "proxies" | "themes" | "plugins", boolean>;

export type ImportResult = Record<"viewsAdded" | "snippetsAdded" | "rulesAdded" | "themesAdded" | "pluginsAdded" | "pendingAdded", number> & {
  /** Everything now waiting for credentials; null when no environments were picked. */
  pendingEnvs: BundleEnvironment[] | null;
  failed: { name: string; reason: unknown }[];
};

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

/** A rule that means the same to everyone: a temporary approval would last forever elsewhere, one tied to a context would
 * lose it, and a plugin's own rules travel with the plugin. */
const shareable = (r: Rule) => !r.plugin_id && !r.expires_at && (r.action === "block" || Object.keys(r.context as object).length === 0);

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

// Records, not arrays, so a new protocol or stage fails to compile here instead of being dropped on import.
const PROTOCOLS: Record<Protocol, true> = { auto: true, legacy_jsonrpc: true, xmlrpc: true, json2: true };
const STAGES: Record<Stage, true> = { dev: true, test: true, pre: true, pro: true };
const oneOf = <T extends string>(raw: unknown, union: Record<T, true>) => Object.hasOwn(union, String(raw)) ? String(raw) as T : null;

export function parseBundleEnvironments(raw: unknown): BundleEnvironment[] {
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
      protocol: oneOf(e.protocol, PROTOCOLS) ?? "auto",
      project: typeof e.project === "string" && e.project.trim() ? e.project.trim() : null,
      stage: oneOf(e.stage, STAGES),
      tags: Array.isArray(e.tags) ? e.tags.filter((t): t is string => typeof t === "string" && !!t.trim()) : [],
      ...(typeof e.notes === "string" && e.notes.trim() ? { notes: e.notes.trim() } : {}),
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
  if (d.monitor_widget_id) out.monitor_widget_id = d.monitor_widget_id;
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
  // Importing keeps widget ids, so the monitored widget is the same one; an id naming no widget is dropped.
  if (typeof d.monitor_widget_id === "string" && out.widgets.some((w) => w?.id === d.monitor_widget_id)) {
    out.monitor_widget_id = d.monitor_widget_id;
  }
  return out;
}

export function parseBundle(text: string): TeamBundle | null {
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
    const themes = objects(raw.themes).map(parseTheme).filter((th) => th.name);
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

export async function loadExportSource(): Promise<ExportSource> {
  const [envs, views, dashboards, rules, tagColors, proxyView, themes, plugins] = await Promise.all([
    ipc.environments(),
    // A failure here stops the export: a bundle that silently misses a part looks complete.
    ipc.views(),
    ipc.dashboards(),
    ipc.rules(),
    ipc.tagColors(),
    ipc.proxies(),
    ipc.themes(),
    ipc.plugins(),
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
    rules: rules.filter((r) => r.scope?.kind === "global" && shareable(r)),
    privateRules: rules.filter((r) => r.scope?.kind === "global" && !r.plugin_id && !shareable(r)).length,
    tagColors,
    snippets: readSnippets().map(({ name, command }) => ({ name, command })),
    themes: Array.isArray(themes) ? themes : [],
    plugins: Array.isArray(plugins) ? plugins : [],
  };
}

export function buildBundle(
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
      protocol: oneOf(e.protocol, PROTOCOLS) ?? "auto",
      project: e.project ?? null,
      stage: e.stage ?? null,
      tags: e.tags,
      ...(e.notes ? { notes: e.notes } : {}),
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
    ...(filter?.plugins !== false && source.plugins.length ? { plugins: source.plugins.map((plugin) => bundlePlugin(plugin, environmentNames(source.envs))) } : {}),
  };
}

/** What a bundle would add here, next to what is already there. */
export async function previewBundle(parsed: TeamBundle): Promise<PreviewStats> {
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
  const newPluginsCount = (parsed.plugins ?? []).filter((p) => { const { plugin } = resolvePluginScopes(p, existingEnvs); return !plugin || !samePlugin(existingPlugins ?? [], plugin); }).length;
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
  return {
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
  };
}

/** Points dashboards imported before their environment existed at it, now that it was saved. */
export async function relinkDashboardsForEnvironment(created: Environment) {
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

/** Saves the picked parts of a bundle. `incoming`: the environments to leave waiting for their credentials, next to the `pending`
 * ones; null when none were picked. One item the core refuses does not keep the rest out. */
export async function applyBundle(
  bundle: TeamBundle,
  pick: BundlePicks,
  incoming: BundleEnvironment[] | null,
  pending: BundleEnvironment[],
  onWarnings: (warnings: ScopeWarning[]) => void,
): Promise<ImportResult> {
  const failed: ImportResult["failed"] = [];
  const add = async <T,>(name: string, save: () => Promise<T>): Promise<T | null> => {
    try { return await save(); } catch (reason) {
      failed.push({ name, reason });
      return null;
    }
  };
  let viewsAdded = 0;
  let snippetsAdded = 0;
  let rulesAdded = 0;
  const existingEnvs = await ipc.environments().catch(() => []);
  const localEnvIdByKey = new Map(existingEnvs.map((e) => [envKey(e), e.id]));
  const unresolvedRelinks: PendingRelink[] = [];

  // Plugins first, so imported widgets can point at them. A local plugin with the same code is reused;
  // other code under a taken name is saved as a copy, so a widget never runs code the bundle did not ship.
  let themesAdded = 0;
  let pluginsAdded = 0;
  const pluginIds = new Map<string, string>();
  if (bundle.plugins?.length) {
    const existing = [...await Promise.resolve().then(() => ipc.plugins()).catch(() => [] as Plugin[])];
    const warnings: ScopeWarning[] = [];
    const names = new Set(existing.map((p) => p.name.toLowerCase()));
    for (const shared of bundle.plugins) {
      const resolved = resolvePluginScopes(shared, existingEnvs);
      if (pick.plugins) warnings.push(...resolved.warnings);
      if (!resolved.plugin) continue;
      const { ref, ...draft } = resolved.plugin;
      let id = samePlugin(existing, resolved.plugin)?.id;
      if (!id && pick.plugins) {
        let name = draft.name;
        for (let n = 2; names.has(name.toLowerCase()); n++) name = `${draft.name} (${n})`;
        const saved = await add(name, () => ipc.savePlugin({ ...draft, name, id: null }));
        if (saved) {
          id = saved.id;
          existing.push({ ...draft, ...saved });
          names.add(name.toLowerCase());
          pluginsAdded++;
        }
      }
      if (id && ref) pluginIds.set(ref, id);
    }
    onWarnings(warnings);
  }
  if (pick.themes && bundle.themes?.length) {
    const existing = await Promise.resolve().then(() => ipc.themes()).catch(() => [] as Theme[]);
    const names = new Set(existing.map((th) => th.name.toLowerCase()));
    for (const theme of bundle.themes) {
      if (names.has(theme.name.toLowerCase())) continue;
      names.add(theme.name.toLowerCase());
      if (await add(theme.name, () => ipc.saveTheme({ ...theme, id: null }))) themesAdded++;
    }
  }

  const bundleDashboards = bundle.dashboards ?? [];
  // A bundle with dashboards carries its views inside them; older bundles only have views.
  if (bundleDashboards.length ? pick.dashboards : pick.views && bundle.views.length) {
    if (bundleDashboards.length) {
      const existing = await ipc.dashboards().catch(() => []);
      const existingNames = new Set(existing.map((d) => d.name.toLowerCase()));
      for (const d of bundleDashboards) {
        if (existingNames.has(d.name.toLowerCase())) continue;
        const relinked = relinkBundleDashboard(d, localEnvIdByKey);
        const draft: DashboardDraft = {
          id: null,
          name: d.name,
          description: d.description,
          tags: d.tags,
          widgets: relinkPluginWidgets(relinked.widgets, pluginIds),
          pages: d.pages ?? [],
          params: relinked.params,
          schedule: null,
          monitor_widget_id: d.monitor_widget_id ?? null,
        };
        if (!await add(d.name, () => ipc.saveDashboard(draft))) continue;
        unresolvedRelinks.push(...relinked.unresolved);
        viewsAdded++;
      }
    } else {
      const existing = await ipc.views().catch(() => []);
      const existingNames = new Set(existing.map((v) => v.name.toLowerCase()));
      for (const v of bundle.views) {
        if (existingNames.has(v.name.toLowerCase())) continue;
        const draft: SavedViewDraft = { ...v, schedule: null };
        if (await add(v.name, () => ipc.saveView(draft))) viewsAdded++;
      }
    }
  }
  if (unresolvedRelinks.length > 0) {
    const prevRelinks = parsePendingRelinks(readPendingBundleRelinksRaw());
    writePendingBundleRelinksRaw([...prevRelinks, ...unresolvedRelinks]);
  }
  if (pick.snippets && bundle.snippets.length) {
    const current = readSnippets();
    const existingCmds = new Set(current.map((s) => s.command));
    const next = [...current];
    for (const s of bundle.snippets) {
      if (existingCmds.has(s.command)) continue;
      next.unshift({ id: `u-${Date.now()}-${snippetsAdded}`, name: s.name, command: s.command });
      snippetsAdded++;
    }
    writeSnippets(next);
  }
  if (pick.rules && bundle.global_rules.length) {
    const existingRules = await ipc.rules().catch(() => []);
    const existingSigs = new Set(existingRules.filter((r) => r.scope?.kind === "global").map((r) => ruleSignature(r)));
    for (const r of bundle.global_rules) {
      const sig = ruleSignature(r);
      if (existingSigs.has(sig)) continue;
      existingSigs.add(sig);
      if (await add(r.name || r.model || r.method, () => ipc.saveRule({ ...r, scope: { kind: "global" }, environment_id: "", expires_at: null }))) rulesAdded++;
    }
  }
  if (pick.colors) {
    for (const [tag, color] of Object.entries(bundle.tag_colors)) {
      if ((TAG_COLORS as readonly string[]).includes(color) || isHexColor(color)) {
        setTagColor(tag, color as TagColor);
      }
    }
  }
  if (pick.proxies && bundle.proxies?.length && ipc.saveProxy) {
    const existingProxyView = ipc.proxies ? await ipc.proxies().catch(() => ({ proxies: [], default: null })) : { proxies: [], default: null };
    const existingNames = new Set((existingProxyView?.proxies ?? []).map((p) => p.name.toLowerCase()));
    for (const p of bundle.proxies) {
      if (existingNames.has(p.name.toLowerCase())) continue;
      existingNames.add(p.name.toLowerCase());
      await ipc.saveProxy(null, { name: p.name, url: p.url, username: "", password: "" }).catch((reason) => failed.push({ name: p.name, reason }));
    }
  }
  let pendingEnvs: BundleEnvironment[] | null = null;
  let pendingAdded = 0;
  if (incoming) {
    const kept = pending.filter((e) => !localEnvIdByKey.has(envKey(e)));
    const seen = new Set(kept.map((e) => envKey(e)));
    const additions = incoming.filter((e) => !localEnvIdByKey.has(envKey(e)) && !seen.has(envKey(e)));
    pendingAdded = additions.length;
    pendingEnvs = [...kept, ...additions];
    writePendingBundleEnvsRaw(pendingEnvs);
  }
  return { viewsAdded, snippetsAdded, rulesAdded, themesAdded, pluginsAdded, pendingAdded, pendingEnvs, failed };
}
