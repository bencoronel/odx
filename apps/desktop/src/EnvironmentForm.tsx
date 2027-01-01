import { useEffect, useRef, useState, type ChangeEvent, type ReactNode } from "react";
import { useChanged, useUnsaved } from "./unsaved";
import { ipc, type CredentialFlow, type CredentialProvider, type Environment, type EnvironmentDraft, type EnvironmentProxyInput, type EnvironmentProxyView, type Health, type Plugin, type ProxiesView, type Stage } from "./ipc";
import { i18n } from "./i18n";
import HeaderInput from "./HeaderInput";
import TagEditor from "./TagEditor";
import { StagePicker } from "./StageBadge";
import { Icon } from "./Icon";
import Select from "./Select";
import { useTranslation } from "react-i18next";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { covers } from "./pluginHost";
import { Banner, Button, PanelHeader, cx, detail, detailHeader, field, panel, panelBody, tile } from "./ui";
import { MAX_PROJECT_CHARS } from "./bindings/limits";

export type Protocol = EnvironmentDraft["protocol"];
export type ConnectionValues = { name: string; url: string; database: string; login: string; secret: string; protocol: Protocol; credential_provider?: CredentialProvider | null };

/** Build a saved environment draft; an empty credential preserves it. Context is edited separately and ignored on update. */
export function draftFrom(env: Environment, changes: Partial<EnvironmentDraft>): EnvironmentDraft {
  return { name: env.name, url: env.url, database: env.database, login: env.login, secret: "", protocol: env.protocol as EnvironmentDraft["protocol"], context: env.context, credential_provider: env.credential_provider ?? null, ...changes };
}

export function encodeCredentialProvider(provider: CredentialProvider | null | undefined): string {
  return provider ? `flow:${provider.plugin_id}:${provider.flow_id}` : "";
}

export function decodeCredentialProvider(value: string): CredentialProvider | null {
  if (!value.startsWith("flow:")) return null;
  const rest = value.slice(5);
  const sep = rest.indexOf(":");
  if (sep <= 0 || sep === rest.length - 1) return null;
  return { plugin_id: rest.slice(0, sep), flow_id: rest.slice(sep + 1) };
}

/** Ways to sign in that every one of these environments may use; with none (a new one), a plugin limited to some is left out. */
export function credentialFlowOptions(plugins: Plugin[], envIds: string[] = []): { value: string; label: string }[] {
  const flows: { value: string; label: string }[] = [
    { value: "", label: i18n.t("environmentForm.authPassword") },
  ];
  for (const plugin of plugins) {
    if (!plugin.enabled || !plugin.permissions.includes("credentials")) continue;
    if (plugin.environments?.length && !(envIds.length && envIds.every((id) => covers(plugin, id)))) continue;
    for (const flow of plugin.credential_flows ?? []) {
      flows.push({ value: encodeCredentialProvider({ plugin_id: plugin.id, flow_id: flow.id }), label: `${plugin.name} · ${flow.label}` });
    }
  }
  return flows;
}

export function resolveCredentialFlow(plugins: Plugin[], provider: CredentialProvider | null | undefined): { plugin: Plugin; flow: CredentialFlow } | null {
  if (!provider) return null;
  const plugin = plugins.find((p) => p.id === provider.plugin_id && p.enabled && p.permissions.includes("credentials"));
  const flow = plugin?.credential_flows?.find((f) => f.id === provider.flow_id);
  return plugin && flow ? { plugin, flow } : null;
}

/** Stable URL validation error, or null if valid. */
export function urlError(url: string): ErrorState | null {
  try {
    const parsed = new URL(url.trim());
    if (["http:", "https:"].includes(parsed.protocol) && !parsed.username && !parsed.password && !parsed.search && !parsed.hash) return null;
  } catch { /* Se informa abajo. */ }
  return { code: "validation.environment.url_invalid" };
}

/** Name used while the field is blank: the database, else the URL's host. */
export function suggestedName(values: Pick<ConnectionValues, "url" | "database">) {
  return values.database.trim() || (urlError(values.url) ? "" : new URL(values.url.trim()).host);
}

export function connectionComplete(values: ConnectionValues, secretRequired: boolean) {
  return !!(values.name.trim() && values.url.trim() && values.database.trim() && values.login.trim() && (!secretRequired || values.credential_provider || values.secret));
}

const protocolLabelKeys = { auto: "environmentForm.protocols.auto", legacy_jsonrpc: "environmentForm.protocols.legacy_jsonrpc", xmlrpc: "environmentForm.protocols.xmlrpc", json2: "environmentForm.protocols.json2" } as const;
export const protocolLabels: Record<string, string> = protocolLabelKeys;
const protocolOptions = (Object.keys(protocolLabelKeys) as Protocol[]).map((protocol) => ({ value: protocol, label: protocolLabelKeys[protocol] }));

/** Changing the protocol invalidates authentication and pending approvals. */
export function ProtocolSelect({ id, className, value, onChange }: { id?: string; className?: string; value: Protocol; onChange: (protocol: Protocol) => void }) {
  const { t } = useTranslation();
  return <Select id={id} className={className} label={t("environmentForm.protocol")} value={value} options={protocolOptions.map((option) => ({ ...option, label: t(option.label) }))} onChange={onChange} />;
}

function ConnectionFields({ idPrefix, values, change, autoFocus, databases, loadingDatabases, loadDatabases, advancedOpen, setAdvancedOpen, advancedSummary, proxyControl, advancedExtra, authOptions, children }: {
  idPrefix: string;
  values: ConnectionValues;
  change: (values: ConnectionValues) => void;
  autoFocus?: boolean;
  /** Databases the server lists; `null` once it refused to list them. */
  databases: string[] | null;
  loadingDatabases: boolean;
  loadDatabases: () => void;
  advancedOpen: boolean;
  setAdvancedOpen: (open: boolean) => void;
  advancedSummary: string;
  proxyControl: ReactNode;
  advancedExtra?: ReactNode;
  authOptions?: { value: string; label: string }[];
  /** Extra fields inside the Identity section (Project, Stage). */
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  const set = (key: keyof ConnectionValues) => (event: ChangeEvent<HTMLInputElement>) => change({ ...values, [key]: event.target.value });
  const section = (title: string, body: ReactNode) => <section className={panel}>
    <PanelHeader><h3>{title}</h3></PanelHeader>
    <div className={cx(panelBody, "grid grid-cols-2 gap-x-3.5 gap-y-3 max-sm:grid-cols-1 pt-3.5 pb-3.5")}>{body}</div>
  </section>;
  const hasFlows = (authOptions?.length ?? 0) > 1;
  // Connection first: the name is proposed from it and used while left blank.
  return <>
    {section(t("environmentForm.connection"), <>
      <label className={cx(field, "col-span-2 max-sm:col-auto")}><span>{t("environmentForm.odooUrl")}</span><input id={`${idPrefix}-url`} autoFocus={autoFocus} type="url" required value={values.url} placeholder="https://odoo.example.com" onChange={set("url")} /></label>
      <div className={cx(field, "col-span-2 max-sm:col-auto")}><span id={`${idPrefix}-database-label`}>{t("common.database")}</span>
        <span className="flex items-center gap-2">
          <span className="grow min-w-0"><HeaderInput id={`${idPrefix}-database`} aria-labelledby={`${idPrefix}-database-label`} required value={values.database} suggestions={databases ?? []} showAll dropdown caseSensitive
            placeholder={databases && databases.length > 0 ? t("environmentForm.databasesSelectPlaceholder") : undefined}
            onChange={(database) => change({ ...values, database })} onBlur={() => undefined} /></span>
          <Button variant={databases === null ? "danger" : "default"} disabled={loadingDatabases || !!urlError(values.url)} onClick={loadDatabases}
            aria-label={t("environmentForm.loadDatabases")}
            data-tip={databases === null ? t("environmentForm.databasesHidden") : databases.length > 0 ? t("environmentForm.databasesFound", { count: databases.length }) : t("environmentForm.loadDatabases")}>
            <Icon name={databases === null ? "alert" : "refresh"} className={loadingDatabases ? "animate-spin" : undefined} />
            {t("environmentForm.detectDatabases")}
          </Button>
        </span>
      </div>
      {hasFlows && authOptions && <div className={cx(field, "col-span-2 max-sm:col-auto")}><span>{t("environmentForm.authentication")}</span>
        <Select id={`${idPrefix}-auth`} label={t("environmentForm.authentication")} value={encodeCredentialProvider(values.credential_provider)} options={authOptions}
          onChange={(next) => {
            const provider = decodeCredentialProvider(next);
            change({ ...values, credential_provider: provider, ...(provider ? { secret: "" } : {}) });
          }} />
      </div>}
      <label className={field}><span>{t("environmentForm.user")}</span><input id={`${idPrefix}-login`} required autoComplete="off" value={values.login} onChange={set("login")} /></label>
      {values.credential_provider
        ? <div className={field}><span>{t("environmentForm.credential")}</span><span className="text-xs text-fg-3 py-1.5">{t("environmentForm.signInAfterCreate")}</span></div>
        : <label className={field}><span>{t("environmentForm.apiKey")}</span><input id={`${idPrefix}-secret`} type="password" required autoComplete="new-password" value={values.secret} onChange={set("secret")} /></label>}
    </>)}
    {section(t("environmentForm.identityTitle"), <>
      <label className={cx(field, "col-span-2 max-sm:col-auto")}><span>{t("environmentForm.name")}</span><input id={`${idPrefix}-name`} maxLength={200} value={values.name} placeholder={suggestedName(values) || t("environmentForm.namePlaceholder")} onChange={set("name")} /></label>
      {children}
    </>)}
    <section className={panel}>
      <button type="button" className="w-full flex items-center justify-between gap-3 px-4 h-9 bg-transparent border-0 text-left cursor-pointer hover:bg-hover/60 transition-colors"
        aria-expanded={advancedOpen} onClick={() => setAdvancedOpen(!advancedOpen)}>
        <span className="flex items-center gap-2">
          <Icon name="chevron" className={cx("size-3.5 text-fg-3 transition-transform duration-150", advancedOpen && "rotate-90")} />
          <h3 className="m-0 text-base font-semibold text-fg normal-case tracking-normal">{t("environmentForm.advancedOptions")}</h3>
        </span>
        <span className="text-xs text-fg-3 truncate">{advancedSummary}</span>
      </button>
      {advancedOpen && <div className={cx(panelBody, "grid grid-cols-2 gap-x-3.5 gap-y-3 max-sm:grid-cols-1 border-t border-line pt-3.5 pb-3.5")}>
        {proxyControl}
        <label className={field}><span>{t("environmentForm.protocol")}</span><ProtocolSelect id={`${idPrefix}-protocol`} value={values.protocol} onChange={(protocol) => change({ ...values, protocol })} /></label>
        {advancedExtra}
      </div>}
    </section>
  </>;
}

/** Prefilled login and database for new environments, saved per device. */
export type EnvironmentDefaults = { login: string; database: string };
const DEFAULTS_KEY = "odx.environmentDefaults";
export function loadEnvironmentDefaults(): EnvironmentDefaults {
  try {
    const stored = JSON.parse(localStorage.getItem(DEFAULTS_KEY) ?? "{}");
    return { login: typeof stored.login === "string" ? stored.login : "", database: typeof stored.database === "string" ? stored.database : "" };
  } catch { return { login: "", database: "" }; }
}
export function saveEnvironmentDefaults(defaults: EnvironmentDefaults) {
  try { localStorage.setItem(DEFAULTS_KEY, JSON.stringify(defaults)); } catch { /* Optional preference. */ }
}

/** Select value for an environment's proxy: "inherit", "direct" or "p:" + the id of a named proxy. */
export function proxyChoice(value: string): EnvironmentProxyInput {
  return value.startsWith("p:") ? { mode: "profile", id: value.slice(2) } : { mode: value === "direct" ? "direct" : "inherit" };
}
export const proxyValue = (view: EnvironmentProxyView) => view.mode === "profile" && view.id ? `p:${view.id}` : view.mode === "direct" ? "direct" : "inherit";
export function proxyOptions(list: ProxiesView) {
  const fallback = list.proxies.find((p) => p.id === list.default)?.name;
  return [
    { value: "inherit", label: i18n.t("environments.inheritProxy", { proxy: fallback ?? i18n.t("environments.noDefaultProxy") }) },
    ...list.proxies.map((p) => ({ value: `p:${p.id}`, label: p.name })),
    { value: "direct", label: i18n.t("environments.directProxy") },
  ];
}

export type EnvironmentOrganization = { project: string | null; stage: Stage | null; notes?: string };
/** Create an environment, then its tags, proxy, organization and notes. Once it exists, a part that fails goes to `partFailed` and the rest still runs. */
export async function createEnvironment(draft: EnvironmentDraft, tags: string[], proxy: EnvironmentProxyInput, org: EnvironmentOrganization | undefined, partFailed: (reason: unknown) => void): Promise<Environment> {
  const created = await ipc.saveEnvironment(draft);
  if (tags.length) await ipc.setTags(created.id, tags).catch(partFailed);
  if (proxy.mode !== "inherit") await ipc.saveEnvironmentProxy(created.id, proxy).catch(partFailed);
  if (org && (org.project || org.stage)) await ipc.setOrganization(created.id, org.project, org.stage).catch(partFailed);
  if (org?.notes) await ipc.setNotes(created.id, org.notes).catch(partFailed);
  return created;
}
export type FormDraft = { values: ConnectionValues; tags: string[]; proxy?: string; project?: string; stage?: Stage | null; notes?: string };

export default function EnvironmentForm({ busy, save, cancel, tagSuggestions, projectSuggestions = [], credentialPlugins = [], draftRef }: {
  busy: boolean;
  save: (draft: EnvironmentDraft, tags: string[], proxy: EnvironmentProxyInput, org?: EnvironmentOrganization) => Promise<void>;
  cancel: () => void;
  tagSuggestions: string[];
  projectSuggestions?: string[];
  credentialPlugins?: Plugin[];
  /** Keeps what was typed while the form is unmounted, e.g. when switching pages. */
  draftRef?: { current: FormDraft | null };
}) {
  const { t } = useTranslation();
  const [values, setValues] = useState<ConnectionValues>(() => draftRef?.current?.values ?? { name: "", url: "", secret: "", protocol: "auto", credential_provider: null, ...loadEnvironmentDefaults() });
  const [tags, setTags] = useState<string[]>(() => draftRef?.current?.tags ?? []);
  const [proxy, setProxy] = useState(() => draftRef?.current?.proxy ?? "inherit");
  const [project, setProject] = useState(() => draftRef?.current?.project ?? "");
  const [stage, setStage] = useState<Stage | null>(() => draftRef?.current?.stage ?? null);
  /** From a team bundle; edited in the environment once created. */
  const [notes] = useState(() => draftRef?.current?.notes);
  const [proxies, setProxies] = useState<ProxiesView | null>(null);
  useEffect(() => { ipc.proxies().then(setProxies, () => setProxies({ proxies: [], default: null })); }, []);
  useEffect(() => { if (draftRef) draftRef.current = { values, tags, proxy, project, stage, notes }; }, [draftRef, values, tags, proxy, project, stage, notes]);
  useUnsaved(useChanged({ values, tags, proxy, project, stage })());
  const [error, setError] = useState<ErrorState>("");
  const [testing, setTesting] = useState(false);
  const [test, setTest] = useState<Health | null>(null);
  const [databases, setDatabases] = useState<string[] | null>([]);
  const [loadingDatabases, setLoadingDatabases] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const latestUrl = useRef("");
  latestUrl.current = values.url.trim();
  const draft = (): EnvironmentDraft => ({
    name: values.name.trim() || suggestedName(values),
    url: values.url.trim(),
    database: values.database.trim(),
    login: values.login.trim(),
    secret: values.credential_provider ? "" : values.secret,
    protocol: values.protocol,
    context: {},
    ...(values.credential_provider ? { credential_provider: values.credential_provider } : {}),
  });
  const authOptions = credentialFlowOptions(credentialPlugins);
  const change = (next: ConnectionValues) => {
    setValues(next);
    setTest(null);
    // A list still loading is for the old URL; its answer is dropped and would leave the button waiting.
    if (next.url.trim() !== values.url.trim()) { setDatabases([]); setLoadingDatabases(false); }
  };
  // Only on request: it sends the global headers to the typed URL. Late answers for an older URL are dropped.
  function loadDatabases() {
    const url = values.url.trim();
    setLoadingDatabases(true);
    ipc.databases(url).then((names) => {
      if (latestUrl.current !== url) return;
      setDatabases(names);
      if (names.length === 1 && !values.database.trim()) setValues((current) => current.database.trim() ? current : { ...current, database: names[0] });
    }, () => {
      if (latestUrl.current === url) setDatabases(null);
    }).finally(() => {
      if (latestUrl.current === url) setLoadingDatabases(false);
    });
  }
  const canCreate = !!(values.url.trim() && values.database.trim() && values.login.trim() && (values.credential_provider || values.secret));
  const canTest = !!(values.url.trim() && values.database.trim() && values.login.trim() && !values.credential_provider && values.secret);
  // What a test result is about: one that ends after an edit describes values no longer in the form and is dropped.
  const tested = JSON.stringify([{ ...draft(), name: "" }, proxyChoice(proxy)]);
  const latestTested = useRef(tested);
  latestTested.current = tested;
  async function testConnection() {
    setError("");
    setTest(null);
    const invalidUrl = urlError(values.url);
    if (invalidUrl) { setError(invalidUrl); return; }
    setTesting(true);
    const asked = tested;
    try {
      const report = await ipc.checkDraft(draft(), proxyChoice(proxy));
      if (latestTested.current !== asked) return;
      setTest(report);
      if (report.status === "ok") loadDatabases();
    }
    catch (reason) { if (latestTested.current === asked) setError(normalizeAppError(reason)); }
    finally { setTesting(false); }
  }

  const proxyList = proxies ? proxyOptions(proxies) : [];
  const activeProxyLabel = proxyList.find((o) => o.value === proxy)?.label ?? t("environments.directProxy");
  const advancedSummary = [activeProxyLabel, t(protocolLabelKeys[values.protocol]), tags.length ? `${tags.length} ${t("environments.tags").toLowerCase()}` : ""].filter(Boolean).join(" · ");

  return <form className={detail} aria-labelledby="create-environment-title" autoComplete="off" onSubmit={async (event) => {
    event.preventDefault();
    if (busy) return;
    setError("");
    const invalidUrl = urlError(values.url);
    if (invalidUrl) { setError(invalidUrl); return; }
    try {
      const org: EnvironmentOrganization | undefined = project.trim() || stage || notes ? { project: project.trim() || null, stage, ...(notes ? { notes } : {}) } : undefined;
      if (org) await save(draft(), tags, proxyChoice(proxy), org);
      else await save(draft(), tags, proxyChoice(proxy));
      setValues((current) => ({ ...current, secret: "" }));
    } catch (reason) { setError(normalizeAppError(reason)); }
  }}>
    <header className={detailHeader}>
      <span className={tile()}><Icon name="plus" /></span>
      <h2 id="create-environment-title" className="grow">{t("environmentForm.createTitle")}</h2>
    </header>
    <fieldset disabled={busy} className="grid gap-3 min-w-0 m-0 p-0 border-0">
      <ConnectionFields idPrefix="environment" values={values} change={change} autoFocus databases={databases} loadingDatabases={loadingDatabases} loadDatabases={loadDatabases}
        advancedOpen={advancedOpen} setAdvancedOpen={setAdvancedOpen} advancedSummary={advancedSummary} authOptions={authOptions}
        proxyControl={<div className={field}><span id="environment-proxy-label">{t("proxy.title")}</span>
          {proxies ? <Select label={t("environments.environmentProxy")} value={proxy} options={proxyList} onChange={(next) => { setProxy(next); setTest(null); }} /> : <span>…</span>}</div>}
        advancedExtra={<div className={cx(field, "col-span-2 max-sm:col-auto")}><span>{t("environments.tags")}</span><TagEditor tags={tags} suggestions={tagSuggestions} disabled={busy} onChange={setTags} /></div>}>
        <div className={field}><span id="environment-project-label">{t("environments.project")}</span>
          <HeaderInput id="environment-project" aria-labelledby="environment-project-label" maxLength={MAX_PROJECT_CHARS} placeholder={t("environments.projectPlaceholder")} value={project} suggestions={projectSuggestions} showAll onChange={setProject} onBlur={() => undefined} /></div>
        <div className={field}><span>{t("environments.stage")}</span><StagePicker value={stage} disabled={busy} onChange={setStage} /></div>
      </ConnectionFields>
    </fieldset>
    {error && <Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(error)}</Banner>}
    {test && (test.status === "ok"
      ? <Banner tone="ok" role="status"><Icon name="check" />{t("environmentForm.testOk", { latency: test.latency_ms, version: test.server_version ?? "?" })}</Banner>
      : <Banner tone="danger" role="alert"><Icon name="alert" />{test.error_code ? formatAppError({ code: test.error_code, params: test.error_params ?? undefined, detail: test.error ?? undefined }) : t("health.offline")}</Banner>)}
    <footer className="flex items-center gap-2 justify-end">
      <Button disabled={busy || testing || !canTest} onClick={() => void testConnection()} data-tip={canTest ? undefined : t("environmentForm.testNeeds")}>{testing ? <Icon name="refresh" className="animate-spin" /> : <Icon name="plug" />}{t("environmentForm.testConnection")}</Button>
      <span className="grow" />
      <Button disabled={busy} onClick={cancel}>{t("common.cancel")}</Button>
      <Button type="submit" variant="primary" disabled={busy || !canCreate} data-tip={canCreate ? undefined : t("environmentForm.createNeeds")}>{busy ? t("common.saving") : t("environmentForm.createAction")}</Button>
    </footer>
  </form>;
}
