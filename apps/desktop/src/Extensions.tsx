import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "./ConfirmDialog";
import { Icon, isIconName } from "./Icon";
import { ipc, type Plugin, type PluginDraft, type Theme as SavedTheme } from "./ipc";
import { formatAppError, normalizeAppError } from "./appError";
import { formatDateTime, formatNumber } from "./i18n/format";
import { bundlePlugin, parsePlugins } from "./TeamBundlePanel";
import { BUILTIN_THEMES, fromSaved, swatch, themeFile, themeFromFile, type ThemeDef } from "./themes";
import { Banner, Button, Chip, IconButton, PanelHeader, cx, panel, panelBody } from "./ui";

type Message = { text: string; error?: boolean } | null;
const slug = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 60) || "export";

/** A JSON file the user picked, parsed; null when it is not JSON. */
async function readJsonFile(file: File | undefined): Promise<unknown> {
  if (!file) return null;
  try { return JSON.parse(await file.text()); } catch { return null; }
}

function ThemeCard({ theme, label, pressed, onSelect, actions }: { theme: ThemeDef | "system"; label: string; pressed: boolean; onSelect: () => void; actions?: ReactNode }) {
  const look = theme === "system" ? null : swatch(theme);
  const picture = theme !== "system" && theme.background?.image ? { backgroundImage: theme.background.image, backgroundSize: "cover", backgroundPosition: "center" } : undefined;
  return <div className="group relative min-w-0">
    <button type="button" aria-pressed={pressed} onClick={onSelect}
      className="w-full grid gap-1.5 p-1.5 rounded-md border border-line bg-surface-2 text-left text-sm cursor-pointer hover:border-line-strong aria-pressed:border-accent aria-pressed:ring-2 aria-pressed:ring-accent-soft">
      <span aria-hidden="true" className="relative flex h-11 rounded-sm border border-line overflow-hidden"
        style={look ? { background: look.bg, ...picture } : { background: "linear-gradient(135deg, #0e1014 50%, #f7f8fa 50%)" }}>
        {look && <>
          <span className="w-[38%] h-full border-r border-black/10" style={{ background: look.surface }} />
          <span className="flex-1 grid content-center gap-1 px-2">
            <span className="h-1 w-3/4 rounded-full opacity-70" style={{ background: look.text }} />
            <span className="h-1 w-1/2 rounded-full opacity-40" style={{ background: look.text }} />
          </span>
          <span className="absolute right-1.5 bottom-1.5 size-2.5 rounded-full" style={{ background: look.accent }} />
        </>}
      </span>
      <span className="truncate px-0.5">{label}</span>
    </button>
    {actions && <span className="absolute top-2.5 right-2.5 hidden gap-0.5 group-hover:flex group-focus-within:flex">{actions}</span>}
  </div>;
}

/** System, the built-in themes and the saved ones (from the user or an MCP agent), as cards; saved ones can be shared as files. */
export function ThemePicker({ theme, change, saved, reload }: { theme: string; change: (theme: string) => void; saved: SavedTheme[] | null; reload: () => void }) {
  const { t } = useTranslation();
  const [message, setMessage] = useState<Message>(null);
  const [removing, setRemoving] = useState<SavedTheme | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const fail = (reason: unknown) => setMessage({ text: formatAppError(normalizeAppError(reason)), error: true });
  const importFile = async (file: File | undefined) => {
    const draft = themeFromFile(await readJsonFile(file));
    if (!draft) return setMessage({ text: t("settingsPage.themes.invalidFile"), error: true });
    try { const theme = await ipc.saveTheme(draft); reload(); change(theme.id); setMessage({ text: t("settingsPage.themes.imported", { name: theme.name }) }); } catch (reason) { fail(reason); }
  };
  const exportTheme = (theme: SavedTheme) => ipc.shellExport(`odx-theme-${slug(theme.name)}.json`, themeFile(theme))
    .then((path) => setMessage({ text: t("settingsPage.themes.exported", { path }) }), fail);
  return <div className="grid gap-2.5 px-3.5 py-3 border-t border-line">
    <div className="flex items-center gap-2">
      <strong className="flex-1 text-base font-medium">{t("settingsPage.theme")}</strong>
      <input ref={fileInput} type="file" accept=".json,application/json" className="hidden" aria-hidden="true" tabIndex={-1}
        onChange={(event) => { void importFile(event.target.files?.[0]); event.target.value = ""; }} />
      <Button size="sm" variant="ghost" onClick={() => fileInput.current?.click()}><Icon name="plus" />{t("settingsPage.themes.import")}</Button>
    </div>
    <div role="group" aria-label={t("settingsPage.themeLabel")} className="grid grid-cols-[repeat(auto-fill,minmax(132px,1fr))] gap-2">
      <ThemeCard theme="system" label={t("settingsPage.system")} pressed={theme === "system"} onSelect={() => change("system")} />
      {BUILTIN_THEMES.map((def) => <ThemeCard key={def.id} theme={def} label={t(def.name as "settingsPage.dark")} pressed={theme === def.id} onSelect={() => change(def.id)} />)}
      {(saved ?? []).map((item) => <ThemeCard key={item.id} theme={fromSaved(item)} label={item.name} pressed={theme === item.id} onSelect={() => change(item.id)}
        actions={<>
          <IconButton size="sm" className="bg-surface" aria-label={t("settingsPage.themes.export", { name: item.name })} onClick={() => void exportTheme(item)}><Icon name="external" /></IconButton>
          <IconButton size="sm" className="bg-surface" aria-label={t("settingsPage.themes.delete", { name: item.name })} onClick={() => setRemoving(item)}><Icon name="trash" /></IconButton>
        </>} />)}
    </div>
    {(saved ?? []).length === 0 && <p className="text-fg-3 text-sm">{t("settingsPage.themes.hint")}</p>}
    {message && <p className={cx("flex items-center gap-1.5 text-sm", message.error ? "text-danger" : "text-ok")} role={message.error ? "alert" : "status"}><Icon name={message.error ? "alert" : "check"} />{message.text}</p>}
    <ConfirmDialog open={removing !== null} busy={false} destructive
      title={t("settingsPage.themes.deleteTitle", { name: removing?.name ?? "" })}
      description={t("settingsPage.themes.deleteDescription")}
      confirmLabel={t("common.delete")}
      onOpenChange={(open) => { if (!open) setRemoving(null); }}
      onConfirm={async () => {
        if (!removing) return;
        try { await ipc.deleteTheme(removing.id); if (theme === removing.id) change("system"); reload(); } catch (reason) { fail(reason); }
        setRemoving(null);
      }} />
  </div>;
}

const pluginFile = (plugin: Plugin) => {
  const { ref: _ref, ...rest } = bundlePlugin(plugin);
  return JSON.stringify({ odx: "plugin", version: 1, ...rest }, null, 2);
};
function pluginFromFile(data: unknown): PluginDraft | null {
  const [found] = (data as { odx?: unknown } | null)?.odx === "plugin" ? parsePlugins([data]) : [];
  if (!found) return null;
  const { ref: _ref, ...draft } = found;
  return { ...draft, id: null };
}

const PERMISSION_ICON = { "odoo:read": "eye", "odoo:write": "pencil", storage: "database", net: "globe", credentials: "key", rules: "shield", environment_sources: "server", mcp_context: "message", context_rules: "settings" } as const;
const PERMISSION_TEXT = { "odoo:read": "read", "odoo:write": "write", storage: "storage", net: "net", credentials: "credentials", rules: "rules", environment_sources: "environmentSources", mcp_context: "mcpContext", context_rules: "contextRules" } as const;
/** Reads Odoo and talks to other hosts: what it reads could leave through them. */
const readsAndSends = (plugin: Plugin) => plugin.permissions.includes("net") && plugin.permissions.some((p) => p === "odoo:read" || p === "odoo:write");

const metaPill = "inline-flex items-center px-1.5 py-px rounded-sm border border-line bg-surface-2 font-mono text-xs text-fg";

function PermissionList({ plugin, envNames = {} }: { plugin: Plugin; envNames?: Record<string, string> }) {
  const { t } = useTranslation();
  const scope = <p className="text-fg-3 text-sm">{t("plugins.environments")}: <span className="text-fg-2">{plugin.environments?.length ? plugin.environments.map((id) => envNames[id] ?? id).join(", ") : t("plugins.allEnvironments")}</span></p>;
  const declarative = [
    plugin.credential_flows?.length ? t("plugins.declarative.credentialFlows") : null,
    plugin.rule_packs?.length ? t("plugins.declarative.rulePacks") : null,
    plugin.health_checks?.length ? t("plugins.declarative.healthChecks") : null,
    plugin.environment_sources?.length ? t("plugins.declarative.environmentSources") : null,
    plugin.environment_facts?.length ? t("plugins.declarative.environmentFacts") : null,
    plugin.links?.length ? t("plugins.declarative.externalLinks") : null,
    plugin.resources?.length || plugin.prompts?.length ? t("plugins.declarative.mcpContext") : null,
    plugin.context_rules?.length ? t("plugins.declarative.contextRules") : null,
  ].filter((item): item is string => !!item);
  const placements = <>
    {plugin.placements.length > 0
      ? <p className="text-fg-3 text-sm">{t("plugins.shows")}: <span className="text-fg-2">{plugin.placements.map((place) => t(`plugins.placement.${place}`)).join(", ")}</span></p>
      : <p className="text-fg-3 text-sm">{t("plugins.noPage", { items: declarative.join(", ") })}</p>}
    {scope}
  </>;
  // Run hidden on request: by a Terminal command, or by an agent through plugin_run.
  const tools = plugin.tools?.length ? <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.tools")}:</span>{plugin.tools.map((tool) => <code key={tool.name} className={metaPill}>{tool.name}</code>)}</li> : null;
  if (!plugin.permissions.length) return <>{placements}<p className="text-fg-3 text-sm">{t("plugins.noPermissions")}</p>{tools && <ul className="grid gap-1.5 text-sm">{tools}</ul>}</>;
  return <>{placements}<ul className="grid gap-1.5 text-sm">
    {plugin.permissions.map((permission) => <li key={permission} className="flex items-start gap-1.5">
      <Icon name={PERMISSION_ICON[permission]} className="mt-0.5 text-fg-3" />
      <span><code className={metaPill}>{permission}</code> <span className="text-fg-2">· {t(`plugins.permission.${PERMISSION_TEXT[permission]}`)}</span></span>
    </li>)}
    {plugin.models.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.models")}:</span>{plugin.models.map((model) => <code key={model} className={metaPill}>{model}</code>)}</li>}
    {plugin.hosts.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.hosts")}:</span>{plugin.hosts.map((host) => <code key={host} className={metaPill}>{host}</code>)}</li>}
    {plugin.credential_flows && plugin.credential_flows.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.credentialFlows")}:</span>{plugin.credential_flows.map((flow) => <code key={flow.id} className={metaPill}>{flow.label} ({flow.steps.map((step) => step.kind).join(" → ")}{flow.browser_profile === "persistent" ? ` · ${t("plugins.persistentProfile")}` : ""})</code>)}</li>}
    {plugin.rule_packs && plugin.rule_packs.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.rulePacks")}:</span>{plugin.rule_packs.map((pack) => <code key={pack.id} className={metaPill}>{pack.name} ({t("rules.count", { count: pack.rules.length })})</code>)}</li>}
    {plugin.health_checks && plugin.health_checks.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.healthChecks")}:</span>{plugin.health_checks.map((check) => <code key={check.id} className={metaPill}>{check.label} ({check.kind})</code>)}</li>}
    {plugin.environment_sources && plugin.environment_sources.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.environmentSources")}:</span>{plugin.environment_sources.map((src) => <code key={src.id} className={metaPill}>{src.label} ({src.kind})</code>)}</li>}
    {plugin.resources && plugin.resources.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.resources")} ({plugin.resources.length}):</span>{plugin.resources.map((resource) => <code key={resource.slug} className={metaPill}>{resource.slug}</code>)}</li>}
    {plugin.prompts && plugin.prompts.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.prompts")} ({plugin.prompts.length}):</span>{plugin.prompts.map((prompt) => <code key={prompt.name} className={metaPill}>{prompt.name}</code>)}</li>}
    {plugin.environment_facts && plugin.environment_facts.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.environmentFacts")}:</span>{plugin.environment_facts.map((fact) => <code key={fact.key} className={metaPill}>{fact.label} ({fact.kind})</code>)}</li>}
    {plugin.context_rules && plugin.context_rules.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.contextRules")}:</span>{plugin.context_rules.map((rule) => <code key={rule.id} className={metaPill}>{rule.id}</code>)}</li>}
    {plugin.table_views && plugin.table_views.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.tableViews")}:</span>{plugin.table_views.map((view) => <code key={view.model} className={metaPill}>{view.label} ({view.model})</code>)}</li>}
    {plugin.links && plugin.links.length > 0 && <li className="flex flex-wrap items-center gap-1.5 text-fg-3"><span>{t("plugins.links")}:</span>{plugin.links.map((link) => <code key={link.id} className={metaPill}>{link.label}{link.model ? ` (${link.model})` : ""}</code>)}</li>}
    {plugin.actions.length > 0 && <li className="text-fg-3">{t("plugins.actions")}: <span className="text-fg-2">{plugin.actions.map((action) => action.model ? `${action.label} (${action.model})` : `${action.label} (Ctrl+K)`).join(", ")}</span></li>}
    {tools}
  </ul></>;
}

/** Plugins saved by agents or imported: off until the user reviews what they may do and turns them on. */
export function PluginsPanel({ plugins, reload }: { plugins: Plugin[] | null; reload: () => void }) {
  const { t } = useTranslation();
  const [message, setMessage] = useState<Message>(null);
  const [enabling, setEnabling] = useState<Plugin | null>(null);
  const [removing, setRemoving] = useState<Plugin | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const [envNames, setEnvNames] = useState<Record<string, string>>({});
  const [history, setHistory] = useState<string | null>(null);
  useEffect(() => {
    void Promise.resolve().then(() => ipc.environments()).then((list) => { if (Array.isArray(list)) setEnvNames(Object.fromEntries(list.map((env) => [env.id, env.name]))); }, () => undefined);
  }, []);
  const fail = (reason: unknown) => setMessage({ text: formatAppError(normalizeAppError(reason)), error: true });
  const run = (action: () => Promise<unknown>) => action().then(reload, fail);
  const importFile = async (file: File | undefined) => {
    const draft = pluginFromFile(await readJsonFile(file));
    if (!draft) return setMessage({ text: t("plugins.invalidFile"), error: true });
    try { const plugin = await ipc.savePlugin(draft); reload(); setMessage({ text: t("plugins.imported", { name: plugin.name }) }); } catch (reason) { fail(reason); }
  };
  return <section className={panel} aria-labelledby="plugins-title">
    <PanelHeader>
      <div className="flex-auto min-w-0"><h3 id="plugins-title">{t("plugins.title")}</h3><p className="text-fg-3 text-sm normal-case tracking-normal font-normal mt-px">{t("plugins.subtitle")}</p></div>
      <input ref={fileInput} type="file" accept=".json,application/json" className="hidden" aria-hidden="true" tabIndex={-1}
        onChange={(event) => { void importFile(event.target.files?.[0]); event.target.value = ""; }} />
      <Button size="sm" onClick={() => fileInput.current?.click()}><Icon name="plus" />{t("plugins.import")}</Button>
    </PanelHeader>
    {message && <div className={panelBody}><p className={cx("flex items-center gap-1.5 text-sm", message.error ? "text-danger" : "text-ok")} role={message.error ? "alert" : "status"}><Icon name={message.error ? "alert" : "check"} />{message.text}</p></div>}
    {plugins !== null && plugins.length === 0 && <div className={panelBody}><p className="text-fg-3 text-sm">{t("plugins.empty")}</p></div>}
    <ul>
      {(plugins ?? []).map((plugin) => <li key={plugin.id} className="grid gap-2 px-3.5 py-3 border-t border-line first:border-t-0">
        <div className="flex items-center gap-2 min-w-0">
          <Icon name={isIconName(plugin.icon) ? plugin.icon : "code"} className="text-fg-2" />
          <strong className="truncate text-base font-medium">{plugin.name}</strong>
          <Chip tone={plugin.enabled ? "ok" : "warn"}>{plugin.enabled ? t("plugins.on") : t("plugins.off")}</Chip>
          <span className="truncate text-fg-3 text-xs">{t("plugins.by", { author: plugin.author })}</span>
          <span className="ml-auto flex flex-none items-center gap-1">
            {plugin.enabled
              ? <Button size="sm" onClick={() => void run(() => ipc.enablePlugin(plugin.id, false))}>{t("plugins.turnOff")}</Button>
              : <Button size="sm" variant="primary" onClick={() => setEnabling(plugin)}>{t("plugins.review")}</Button>}
            <IconButton size="sm" aria-label={t("plugins.history", { name: plugin.name })} data-tip={t("plugins.historyTip")} aria-expanded={history === plugin.id}
              onClick={() => setHistory(history === plugin.id ? null : plugin.id)}><Icon name="clock" /></IconButton>
            <IconButton size="sm" aria-label={t("plugins.export", { name: plugin.name })}
              onClick={() => void ipc.shellExport(`odx-plugin-${slug(plugin.name)}.json`, pluginFile(plugin)).then((path) => setMessage({ text: t("plugins.exported", { path }) }), fail)}><Icon name="external" /></IconButton>
            <IconButton size="sm" aria-label={t("plugins.delete", { name: plugin.name })} onClick={() => setRemoving(plugin)}><Icon name="trash" /></IconButton>
          </span>
        </div>
        {plugin.description && <p className="text-fg-2 text-sm">{plugin.description}</p>}
        <PermissionList plugin={plugin} envNames={envNames} />
        <label className="flex items-center gap-2 text-sm text-fg-2 cursor-pointer" data-tip={t("plugins.codeUpdatesTip")}>
          <input type="checkbox" className="accent-[var(--accent)]" checked={plugin.code_updates} onChange={(event) => void run(() => ipc.pluginCodeUpdates(plugin.id, event.target.checked))} />
          {t("plugins.codeUpdates")}
        </label>
        {history === plugin.id && <PluginHistory plugin={plugin} onRestored={(restored) => { reload(); setMessage({ text: t(restored.enabled ? "plugins.restored" : "plugins.restoredOff", { name: restored.name }) }); }} onError={fail} />}
        {plugin.credential_flows?.some((flow) => flow.browser_profile === "persistent") && <div className="flex flex-wrap items-center gap-2 text-sm">
          <span className="text-fg-3">{t("plugins.persistentProfileHint")}</span>
          {plugin.credential_flows.filter((flow) => flow.browser_profile === "persistent").map((flow) => <Button key={flow.id} size="sm"
            onClick={() => void ipc.clearPluginCredentialProfile(plugin.id, flow.id).then((removed) => setMessage({ text: t(removed ? "plugins.profileCleared" : "plugins.profileEmpty", { flow: flow.label }) }), fail)}>
            <Icon name="trash" />{t("plugins.clearProfile", { flow: flow.label })}
          </Button>)}
        </div>}
        {(plugin.permissions.includes("net") || plugin.permissions.includes("credentials") || plugin.permissions.includes("environment_sources")) && <PluginSecrets plugin={plugin} />}
      </li>)}
    </ul>
    <ConfirmDialog open={enabling !== null} busy={false} tone={enabling && (enabling.permissions.includes("odoo:write") || readsAndSends(enabling)) ? "danger" : "warn"} wide
      title={t("plugins.enableTitle", { name: enabling?.name ?? "" })}
      description={t("plugins.enableDescription", { author: enabling?.author ?? "" })}
      confirmLabel={t("plugins.turnOn")}
      onOpenChange={(open) => { if (!open) setEnabling(null); }}
      onConfirm={async () => { if (enabling) await run(() => ipc.enablePlugin(enabling.id, true, enabling.updated_at)); setEnabling(null); }}>
      {enabling && <>
        {enabling.description && <p className="text-sm">{enabling.description}</p>}
        <PermissionList plugin={enabling} envNames={envNames} />
        {readsAndSends(enabling) && <Banner tone="danger" compact><Icon name="alert" />{t("plugins.readsAndSends", { hosts: enabling.hosts.join(", ") })}</Banner>}
        {enabling.permissions.includes("credentials") && <Banner tone="info" compact><Icon name="key" />{t("plugins.credentialsSandbox")}</Banner>}
        {enabling.credential_flows?.some((flow) => flow.browser_profile === "persistent") && <Banner tone="warn" compact><Icon name="alert" />{t("plugins.persistentProfileWarning")}</Banner>}
        <Banner tone="info" compact><Icon name="shield" />{t(enabling.permissions.includes("net") ? "plugins.sandboxNet" : "plugins.sandbox")}</Banner>
      </>}
    </ConfirmDialog>
    <ConfirmDialog open={removing !== null} busy={false} destructive
      title={t("plugins.deleteTitle", { name: removing?.name ?? "" })}
      description={t("plugins.deleteDescription")}
      confirmLabel={t("common.delete")}
      onOpenChange={(open) => { if (!open) setRemoving(null); }}
      onConfirm={async () => { if (removing) await run(() => ipc.deletePlugin(removing.id)); setRemoving(null); }} />
  </section>;
}

/** Earlier versions of a plugin, newest first; restoring one saves it as a new version. */
function PluginHistory({ plugin, onRestored, onError }: { plugin: Plugin; onRestored: (plugin: Plugin) => void; onError: (reason: unknown) => void }) {
  const { t } = useTranslation();
  const [versions, setVersions] = useState<Plugin[] | null>(null);
  useEffect(() => {
    let live = true;
    void Promise.resolve().then(() => ipc.pluginRevisions(plugin.id)).then((list) => { if (live && Array.isArray(list)) setVersions(list); }, onError);
    return () => { live = false; };
  }, [plugin.id, plugin.updated_at]);
  if (versions === null) return null;
  if (!versions.length) return <p className="text-fg-3 text-sm">{t("plugins.noHistory")}</p>;
  return <ul className="grid gap-1 text-sm" aria-label={t("plugins.history", { name: plugin.name })}>
    {versions.map((version) => <li key={version.updated_at} className="flex items-center gap-2 min-w-0">
      <time className="mono text-fg-2" dateTime={version.updated_at}>{formatDateTime(new Date(version.updated_at), { dateStyle: "short", timeStyle: "short" })}</time>
      <span className="truncate text-fg-3">{t("plugins.by", { author: version.author })} · {formatNumber(version.html.length)} B</span>
      <Button size="sm" className="ml-auto flex-none" onClick={() => void ipc.pluginRestore(plugin.id, version.updated_at).then(onRestored, onError)}>{t("plugins.restore")}</Button>
    </li>)}
  </ul>;
}

/** Secrets for a plugin's calls: Odx puts them in the headers that name them ({{secret:NAME}}); the page never sees them. */
function PluginSecrets({ plugin }: { plugin: Plugin }) {
  const { t } = useTranslation();
  const [names, setNames] = useState<string[] | null>(null);
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [error, setError] = useState("");
  useEffect(() => {
    let live = true;
    void Promise.resolve().then(() => ipc.pluginSecretNames(plugin.id)).then((list) => { if (live && Array.isArray(list)) setNames(list); }, () => undefined);
    return () => { live = false; };
  }, [plugin.id]);
  const change = (secrets: Record<string, string | null>) => ipc.setPluginSecrets(plugin.id, secrets)
    .then((list) => { setNames(list); setError(""); return true; }, (reason) => { setError(formatAppError(normalizeAppError(reason))); return false; });
  return <div className="grid gap-1.5 text-sm">
    <div className="flex flex-wrap items-center gap-1.5">
      <span className="text-fg-2">{t("plugins.secrets")}:</span>
      {names?.length ? names.map((secret) => <Chip key={secret} className="mono">{secret}
        <button type="button" className="ml-1 cursor-pointer text-fg-3 hover:text-danger" aria-label={t("plugins.removeSecret", { name: secret })} onClick={() => void change({ [secret]: null })}><Icon name="x" /></button>
      </Chip>) : <span className="text-fg-3">{t("plugins.noSecrets")}</span>}
    </div>
    <form className="flex flex-wrap items-center gap-1.5" onSubmit={(event) => {
      event.preventDefault();
      if (name.trim() && value) void change({ [name.trim()]: value }).then((ok) => { if (ok) { setName(""); setValue(""); } });
    }}>
      <input className="mono h-7 w-40" value={name} placeholder="TOKEN" aria-label={t("plugins.secretName")} onChange={(event) => setName(event.target.value)} />
      <input className="h-7 flex-1 min-w-40" type="password" autoComplete="off" value={value} aria-label={t("plugins.secretValue")} placeholder={t("plugins.secretValue")} onChange={(event) => setValue(event.target.value)} />
      <Button size="sm" type="submit" disabled={!name.trim() || !value}>{t("plugins.saveSecret")}</Button>
    </form>
    <p className="text-fg-3 text-xs">{t("plugins.secretsHint", { example: "{{secret:NAME}}" })}</p>
    {error && <p className="text-danger text-xs" role="alert">{error}</p>}
  </div>;
}
