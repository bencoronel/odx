import type { DashboardWidget, Environment, Plugin, PluginDraft, PluginPermission, PluginPlacement } from "./ipc";

/** A plugin as shared in a file. `ref`: its id where it was exported, so imported widgets that name it point at the local
 * copy. Every `environments` list holds names, since ids belong to one vault; one on the plugin itself, even empty, says
 * the file carries scopes at all (versions before that dropped them without a word). */
export type BundlePlugin = Omit<PluginDraft, "id"> & { ref: string };
type Scoped = { environments?: string[] };

/** Names of this vault's environments by id. */
export const environmentNames = (envs: Pick<Environment, "id" | "name">[]): ReadonlyMap<string, string> => new Map(envs.map((env) => [env.id, env.name]));

export function bundlePlugin(plugin: Plugin, names: ReadonlyMap<string, string>): BundlePlugin {
  // An id with no environment left stays as it is: dropping it would leave an empty list, which means "all".
  const named = (ids: string[]) => ids.map((id) => names.get(id) ?? id);
  const scoped = <T extends Scoped>(items: T[]): T[] => items.map(({ environments, ...rest }) =>
    ({ ...rest, ...(environments?.length ? { environments: named(environments) } : {}) }) as T);
  return {
    ref: plugin.id, name: plugin.name, description: plugin.description, icon: plugin.icon, html: plugin.html,
    permissions: plugin.permissions, models: plugin.models, placements: plugin.placements,
    environments: named(plugin.environments ?? []),
    ...(plugin.table_views?.length ? { table_views: plugin.table_views } : {}), actions: plugin.actions, hosts: plugin.hosts, tools: plugin.tools ?? [],
    ...(plugin.credential_flows?.length ? { credential_flows: plugin.credential_flows } : {}),
    ...(plugin.rule_packs?.length ? { rule_packs: plugin.rule_packs } : {}),
    ...(plugin.health_checks?.length ? { health_checks: plugin.health_checks } : {}),
    ...(plugin.environment_sources?.length ? { environment_sources: plugin.environment_sources } : {}),
    ...(plugin.resources?.length ? { resources: scoped(plugin.resources) } : {}),
    ...(plugin.prompts?.length ? { prompts: scoped(plugin.prompts) } : {}),
    ...(plugin.environment_facts?.length ? { environment_facts: plugin.environment_facts } : {}),
    ...(plugin.context_rules?.length ? { context_rules: scoped(plugin.context_rules) } : {}),
    ...(plugin.links?.length ? { links: plugin.links } : {}),
    ...(plugin.events?.length ? { events: plugin.events } : {}),
  };
}

export const objects = (raw: unknown): Record<string, unknown>[] =>
  Array.isArray(raw) ? raw.filter((item): item is Record<string, unknown> => !!item && typeof item === "object" && !Array.isArray(item)) : [];
const strings = (raw: unknown): string[] => Array.isArray(raw) ? raw.filter((item): item is string => typeof item === "string") : [];
const asText = (raw: unknown): string => typeof raw === "string" ? raw : "";
/** A scope as written, whatever its shape: dropping an entry that is not text could leave an empty list, which means "all". */
const scopeNames = (raw: unknown): string[] | undefined => raw === undefined || raw === null ? undefined
  : (Array.isArray(raw) ? raw : [raw]).map((name) => typeof name === "string" ? name : JSON.stringify(name));
const scopedItems = (raw: unknown) => objects(raw).map(({ environments, ...rest }) => { const names = scopeNames(environments); return names?.length ? { ...rest, environments: names } : rest; });

// Records over the generated unions: a value Rust adds and these lack does not compile, instead of being dropped on import.
const PERMISSIONS: Record<PluginPermission, true> = { "odoo:read": true, "odoo:write": true, storage: true, net: true, credentials: true, rules: true, environment_sources: true, mcp_context: true, context_rules: true };
const PLACEMENTS: Record<PluginPlacement, true> = { page: true, environment: true, environment_tab: true, widget: true, approval: true, status: true, table_view: true };
const members = <T extends string>(raw: unknown, union: Record<T, true>) => strings(raw).filter((item): item is T => Object.hasOwn(union, item));

/** Shape only: the core validates everything again on save. */
export function parsePlugins(raw: unknown): BundlePlugin[] {
  return objects(raw).filter((p) => asText(p.name).trim() && (asText(p.html).trim() || members(p.placements, PLACEMENTS).length === 0)).map((p) => ({
    ref: asText(p.ref),
    name: asText(p.name).trim(),
    description: asText(p.description),
    icon: asText(p.icon),
    html: asText(p.html),
    permissions: members(p.permissions, PERMISSIONS),
    models: strings(p.models),
    placements: members(p.placements, PLACEMENTS),
    ...(scopeNames(p.environments) ? { environments: scopeNames(p.environments) } : {}),
    ...(Array.isArray(p.table_views) ? { table_views: p.table_views as BundlePlugin["table_views"] } : {}),
    actions: objects(p.actions).filter((a) => asText(a.id) && asText(a.label))
      .map((a) => ({ id: asText(a.id), label: asText(a.label), ...(asText(a.model) ? { model: asText(a.model) } : {}) })),
    hosts: strings(p.hosts),
    tools: objects(p.tools).filter((tool) => asText(tool.name)).map((tool) => ({ name: asText(tool.name), description: asText(tool.description) })),
    ...(Array.isArray(p.credential_flows) ? { credential_flows: p.credential_flows as BundlePlugin["credential_flows"] } : {}),
    ...(Array.isArray(p.rule_packs) ? { rule_packs: p.rule_packs as BundlePlugin["rule_packs"] } : {}),
    ...(Array.isArray(p.health_checks) ? { health_checks: p.health_checks as BundlePlugin["health_checks"] } : {}),
    ...(Array.isArray(p.environment_sources) ? { environment_sources: p.environment_sources as BundlePlugin["environment_sources"] } : {}),
    ...(Array.isArray(p.resources) ? { resources: scopedItems(p.resources) as BundlePlugin["resources"] } : {}),
    ...(Array.isArray(p.prompts) ? { prompts: scopedItems(p.prompts) as BundlePlugin["prompts"] } : {}),
    ...(Array.isArray(p.environment_facts) ? { environment_facts: p.environment_facts as BundlePlugin["environment_facts"] } : {}),
    ...(Array.isArray(p.context_rules) ? { context_rules: scopedItems(p.context_rules) as BundlePlugin["context_rules"] } : {}),
    ...(Array.isArray(p.links) ? { links: p.links as BundlePlugin["links"] } : {}),
    ...(Array.isArray(p.events) ? { events: p.events as BundlePlugin["events"] } : {}),
  }));
}

/** Something an import did not bring in, or brought in without knowing where it should apply. */
export type ScopeWarning = { plugin: string; kind: "plugin" | "resource" | "prompt" | "context_rule"; item: string; names: string[] } | { plugin: string; kind: "unscoped_rules" };

/** A shared plugin with its scopes pointing at this vault's environments, matched by name. Whatever is limited to an
 * environment that does not exist here is left out, never widened; `plugin` is null when that leaves nothing. */
export function resolvePluginScopes(plugin: BundlePlugin, envs: Pick<Environment, "id" | "name">[]): { plugin: BundlePlugin | null; warnings: ScopeWarning[] } {
  const ids = new Map<string, string>();
  for (const env of envs) ids.set(env.name.trim().toLowerCase(), env.id);
  for (const env of envs) ids.set(env.id.toLowerCase(), env.id);
  const find = (name: string) => ids.get(name.trim().toLowerCase());
  const warnings: ScopeWarning[] = [];
  const known = (names: string[] | undefined, kind: "plugin" | "resource" | "prompt" | "context_rule", item: string) => {
    const missing = (names ?? []).filter((name) => !find(name));
    if (missing.length) warnings.push({ plugin: plugin.name, kind, item: String(item), names: missing });
    return missing.length === 0;
  };
  const local = (names: string[] | undefined) => [...new Set((names ?? []).flatMap((name) => find(name) ?? []))];
  if (!known(plugin.environments, "plugin", plugin.name)) return { plugin: null, warnings };
  const scoped = <T extends Scoped>(items: T[] | undefined, kind: "resource" | "prompt" | "context_rule", label: (item: T) => string): T[] | undefined => items
    ?.filter((item) => known(item.environments, kind, label(item)))
    .map(({ environments, ...rest }) => ({ ...rest, ...(environments?.length ? { environments: local(environments) } : {}) }) as T);
  const resources = scoped(plugin.resources, "resource", (item) => item.name || item.slug);
  const prompts = scoped(plugin.prompts, "prompt", (item) => item.name);
  const contextRules = scoped(plugin.context_rules, "context_rule", (item) => item.id);
  // The core refuses a permission with nothing behind it, so one whose items were all left out goes with them.
  const permissions = plugin.permissions.filter((permission) =>
    !(permission === "mcp_context" && (plugin.resources?.length || plugin.prompts?.length) && !resources?.length && !prompts?.length)
    && !(permission === "context_rules" && plugin.context_rules?.length && !contextRules?.length));
  if (plugin.environments === undefined && contextRules?.some((rule) => !rule.environments?.length)) warnings.push({ plugin: plugin.name, kind: "unscoped_rules" });
  const { environments: _names, resources: _r, prompts: _p, context_rules: _c, ...rest } = plugin;
  const next: BundlePlugin = {
    ...rest, permissions,
    ...(plugin.environments !== undefined ? { environments: local(plugin.environments) } : {}),
    ...(resources?.length ? { resources } : {}), ...(prompts?.length ? { prompts } : {}), ...(contextRules?.length ? { context_rules: contextRules } : {}),
  };
  const something = next.html.trim() || [next.credential_flows, next.rule_packs, next.health_checks, next.environment_sources, next.environment_facts, next.links, next.resources, next.prompts, next.context_rules].some((items) => items?.length);
  return { plugin: something ? next : null, warnings };
}

/** JSON with sorted keys, so two spellings of the same manifest compare equal. */
const canonical = (value: unknown) => JSON.stringify(value, (_key, item: unknown) => item && typeof item === "object" && !Array.isArray(item)
  ? Object.fromEntries(Object.entries(item).sort(([x], [y]) => x < y ? -1 : 1)) : item);

/** Identity of what a plugin does: its page and its whole manifest, not its name. `scopes` also compares where it may run. */
export function pluginKey(plugin: Omit<PluginDraft, "id">, scopes = true): string {
  const sorted = (items?: string[]) => [...(items ?? [])].sort();
  const scoped = <T extends Scoped>(items?: T[]) => items?.map((item) => ({ ...item, environments: scopes ? sorted(item.environments) : undefined }));
  const parts = {
    html: plugin.html.trim(), permissions: sorted(plugin.permissions), models: sorted(plugin.models), placements: sorted(plugin.placements), hosts: sorted(plugin.hosts),
    environments: scopes ? sorted(plugin.environments) : undefined,
    table_views: plugin.table_views, actions: plugin.actions, tools: plugin.tools, credential_flows: plugin.credential_flows, rule_packs: plugin.rule_packs,
    health_checks: plugin.health_checks, environment_sources: plugin.environment_sources, environment_facts: plugin.environment_facts, links: plugin.links, events: plugin.events,
    resources: scoped(plugin.resources), prompts: scoped(plugin.prompts), context_rules: scoped(plugin.context_rules),
  };
  // A contribution the file leaves out and an empty one are the same.
  return canonical(Object.fromEntries(Object.entries(parts).filter(([, part]) => part?.length)));
}

/** The local plugin that does the same as a shared one (its scopes already resolved). A file without scopes compares without
 * them, so importing it again never adds a second, wider copy of a plugin limited here. */
export const samePlugin = (local: Plugin[], shared: BundlePlugin): Plugin | undefined => {
  const scopes = shared.environments !== undefined;
  const key = pluginKey(shared, scopes);
  return local.find((plugin) => pluginKey(plugin, scopes) === key);
};

/** Widgets naming a plugin by its exported id point at the local plugin it became (by name, or the new copy). */
export function relinkPluginWidgets(widgets: DashboardWidget[], pluginIds: ReadonlyMap<string, string>): DashboardWidget[] {
  return widgets.map((w) => {
    if (w.spec.kind !== "artifact" || !w.spec.plugin) return w;
    const id = pluginIds.get(w.spec.plugin);
    return id ? { ...w, spec: { ...w.spec, plugin: id } } : w;
  });
}
