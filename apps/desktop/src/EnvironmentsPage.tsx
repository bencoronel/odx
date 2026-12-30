import PanelTitle, { chevron, panelToggle, useCollapsed } from "./PanelTitle";
import SettingsTable from "./SettingsTable";
import RulesPanel from "./RulesPanel";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { ipc, type Environment, type EnvironmentDraft, type EnvironmentFactValue, type EnvironmentProxyInput, type EnvironmentProxyView, type Pending, type Plugin, type ProxiesView, type ResolvedPluginLink, type Stage, type WriteMode } from "./ipc";
import EnvironmentForm, { ProtocolSelect, type EnvironmentOrganization, type FormDraft, connectionComplete, credentialFlowOptions, decodeCredentialProvider, encodeCredentialProvider, loadEnvironmentDefaults, protocolLabels, proxyChoice, proxyOptions, resolveCredentialFlow, urlError, type ConnectionValues, type Protocol } from "./EnvironmentForm";
import { ConfirmDialog } from "./ConfirmDialog";
import { Icon, isIconName } from "./Icon";
import { ListResizer, useListWidth } from "./ListResizer";
import { EnvIcon } from "./EnvIcon";
import SearchField from "./SearchField";
import HeaderInput from "./HeaderInput";
import { ModeSelect, modeIcons, modeLabels, modeShortLabels, modeTone } from "./ModeSelect";
import { StageBadge, StagePicker, stageShortLabel, stageTone } from "./StageBadge";
import Select from "./Select";
import EnvironmentActivity, { ROOM_FOR_ACTIVITY, useWiderThan } from "./EnvironmentActivity";
import { HealthChip, HealthDot, checkHealth, hasConnectionProblem, forgetHealth, useHealthChanges } from "./HealthChip";
import { formatRemaining, useNow } from "./time";
import { usePageVisible } from "./pageVisibility";
import { useTranslation } from "react-i18next";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { formatDateTime } from "./i18n/format";
import { loadTagColors, tagChipStyle, tagDotProps, tagTone, useTagColors } from "./tagColors";
import { useWindowState, usePreventUnload } from "./windowState";
import TagEditor, { MAX_TAGS, sameTag, uniqueTags } from "./TagEditor";
import EnvironmentFilters from "./EnvironmentFilters";
import { groupEnvironments, hostOf, type GroupBy } from "./hosts";
import { FloatingMenu, MenuItems, MoreMenu } from "./Menu";
import { modalOpen } from "./modal";
import { Banner, Button, Chip, IconButton, PanelHeader, Props, type Tone, chip, count as countPill, countdown, cx, detail, detailHeader, detailPane, empty, emptyIcon, envAvatar, envList, envListText, field, filterBadge, inlineInput, listEmpty, listEmptyIcon, listPane, listToolbar, moreMenu, panel, panelBody, panelSummary, secretMask, split, tile, titleWarn, tones } from "./ui";

const GROUP_BY_KEY = "odx.environments.groupBy";
const PINNED_KEY = "odx.environments.pinned";
function readStoredGroupBy(): GroupBy | null {
  try {
    const v = localStorage.getItem(GROUP_BY_KEY);
    return v === "project" || v === "host" || v === "mode" || v === "flat" ? v : null;
  } catch { return null; }
}
function readPinned(): string[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(PINNED_KEY) ?? "[]");
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === "string") : [];
  } catch { return []; }
}

const NO_PLUGINS: Plugin[] = [];
const NO_FACTS: EnvironmentFactValue[] = [];

function EnvironmentsPage({ envs, pending = [], focusId, openWritesSignal = 0, refresh, busy, creating, setCreating, save, update, remove, clone, openShell, closeOpenWrites, openActivity, changeMode, draftRef, plugins = NO_PLUGINS, openPlugin, tabPlugins = NO_PLUGINS, renderPlugin, credentialPlugins = NO_PLUGINS, sourcePlugins = NO_PLUGINS, factPlugins = NO_PLUGINS, linkPlugins = NO_PLUGINS, onSyncSource, onBatchSignIn }: {
  envs: Environment[];
  /** Confirm before saving context or headers, which revokes pending approvals. */
  pending?: Pending[];
  /** Environment to select on open, e.g. when coming from an approval. */
  focusId?: string | null;
  /** Bumped when the status bar's "open writes" indicator is clicked. */
  openWritesSignal?: number;
  refresh: () => Promise<void>;
  busy: boolean;
  creating: boolean;
  setCreating: (creating: boolean) => void;
  save: (draft: EnvironmentDraft, tags: string[], proxy: EnvironmentProxyInput, org?: EnvironmentOrganization) => Promise<Environment>;
  update: (id: string, draft: EnvironmentDraft) => Promise<Environment>;
  remove: (id: string) => Promise<boolean>;
  clone: (id: string, name: string) => Promise<Environment>;
  openShell: (env: Environment) => void;
  closeOpenWrites?: () => Promise<void>;
  /** Activity page filtered to the environment. */
  openActivity?: (env: Environment) => void;
  changeMode: (env: Environment, mode: WriteMode) => void;
  draftRef?: { current: FormDraft | null };
  /** Turned-on plugins placed on environments: one button each on the detail. */
  plugins?: Plugin[];
  openPlugin?: (id: string, env: Environment) => void;
  /** Turned-on plugins with a tab on each environment, drawn by `renderPlugin`. */
  tabPlugins?: Plugin[];
  renderPlugin?: (plugin: Plugin, env: Environment) => ReactNode;
  /** Turned-on plugins declaring credential flows. */
  credentialPlugins?: Plugin[];
  /** Turned-on plugins declaring environment sources. */
  sourcePlugins?: Plugin[];
  /** Turned-on plugins declaring environment facts (computed metadata). */
  factPlugins?: Plugin[];
  /** Turned-on plugins declaring external links. */
  linkPlugins?: Plugin[];
  /** Trigger a declarative HTTP environment source sync and diff review. */
  onSyncSource?: (pluginId: string, sourceId: string) => void;
  /** Chain credential flows for a list of environment ids. */
  onBatchSignIn?: (ids: string[]) => void;
}) {
  const { t } = useTranslation();
  const tr = t as unknown as (key: string, defaultValue: string, options?: Record<string, unknown>) => string;
  const [listWidth, setListWidth] = useListWidth("odx.environments.listWidth");
  const tagColors = useTagColors();
  useEffect(() => { loadTagColors().catch(() => undefined); }, []);
  const [listMenu, setListMenu] = useState<{ env: Environment; x: number; y: number } | null>(null);
  const closeListMenu = useCallback(() => setListMenu(null), []);
  const [detailAction, setDetailAction] = useState<DetailAction | null>(null);
  const [selectedId, setSelectedId] = useWindowState<string | null>("environments.selected", focusId ?? null);
  // Requests from elsewhere (an approval, the command palette) select even when the page is already open.
  // Closing the create form would drop its draft, so a request arriving meanwhile only selects behind it and says so.
  const [focusHint, setFocusHint] = useState<string | null>(null);
  useEffect(() => setFocusHint(null), [creating]);
  useEffect(() => { if (focusId) { setSelectedId(focusId); setFocusHint(focusId); } }, [focusId, setSelectedId]);
  const [filter, setFilter] = useWindowState("environments.filter", "");
  const [tagFilter, setTagFilter] = useWindowState<string[]>("environments.tags", []);
  const [modeFilter, setModeFilter] = useWindowState<WriteMode[]>("environments.modes", []);
  const [stageFilter, setStageFilter] = useWindowState<Stage[]>("environments.stages", []);
  const [problemFilter, setProblemFilter] = useWindowState<boolean>("environments.problems", false);
  const [factFilter, setFactFilter] = useWindowState<string[]>("environments.facts", []);
  const [factsByEnv, setFactsByEnv] = useState<Record<string, EnvironmentFactValue[]>>({});
  const setEnvFacts = useCallback((id: string, list: EnvironmentFactValue[]) => {
    setFactsByEnv((current) => ({ ...current, [id]: list }));
  }, []);
  const declaredFactPlugins = useMemo(() => {
    const seen = new Set<string>();
    return [...plugins, ...tabPlugins, ...credentialPlugins, ...sourcePlugins, ...factPlugins].filter((plugin) => {
      if (seen.has(plugin.id) || plugin.enabled === false || !plugin.environment_facts?.length) return false;
      seen.add(plugin.id);
      return true;
    });
  }, [plugins, tabPlugins, credentialPlugins, sourcePlugins, factPlugins]);
  const declaredLinkPlugins = useMemo(() => {
    const seen = new Set<string>();
    return [...plugins, ...tabPlugins, ...credentialPlugins, ...sourcePlugins, ...factPlugins, ...linkPlugins].filter((plugin) => {
      if (seen.has(plugin.id) || plugin.enabled === false || !plugin.links?.length) return false;
      seen.add(plugin.id);
      return true;
    });
  }, [plugins, tabPlugins, credentialPlugins, sourcePlugins, factPlugins, linkPlugins]);
  const factsSignature = useMemo(
    () => [...new Set([...plugins, ...tabPlugins, ...credentialPlugins, ...sourcePlugins, ...factPlugins].map((plugin) => `${plugin.id}:${plugin.updated_at}:${plugin.enabled}`))].join(","),
    [plugins, tabPlugins, credentialPlugins, sourcePlugins, factPlugins],
  );
  useEffect(() => {
    let live = true;
    void Promise.resolve().then(() => ipc.environmentFactsCached()).then((map) => {
      if (live && map && typeof map === "object") setFactsByEnv(map);
    }, () => undefined);
    return () => { live = false; };
  }, [factsSignature]);
  const healthVersion = useHealthChanges();
  // Recent activity only where the details keep their full width beside it, typically full screen.
  const detailRef = useRef<HTMLElement>(null);
  const wide = useWiderThan(detailRef, ROOM_FOR_ACTIVITY);
  const [groupByChoice, setGroupByChoice] = useState<GroupBy | null>(readStoredGroupBy);
  const hasProjects = useMemo(() => envs.some((env) => !!env.project?.trim()), [envs]);
  const groupBy: GroupBy = groupByChoice ?? (hasProjects ? "project" : "host");
  const changeGroupBy = (next: GroupBy) => {
    setGroupByChoice(next);
    try { localStorage.setItem(GROUP_BY_KEY, next); } catch { /* Optional preference. */ }
  };
  const [pinnedIds, setPinnedIds] = useState<string[]>(readPinned);
  const togglePin = (id: string) => {
    setPinnedIds((current) => {
      const next = current.includes(id) ? current.filter((x) => x !== id) : [id, ...current];
      try { localStorage.setItem(PINNED_KEY, JSON.stringify(next)); } catch { /* Optional preference. */ }
      return next;
    });
  };
  const lastSignal = useRef(openWritesSignal);
  useEffect(() => {
    if (openWritesSignal !== lastSignal.current) {
      lastSignal.current = openWritesSignal;
      setFilter("");
      setTagFilter([]);
      setStageFilter([]);
      setProblemFilter(false);
      setFactFilter([]);
      setModeFilter(["temporary", "permanent"]);
      setCreating(false);
      // With a single one, go straight to it.
      const open = envs.filter((e) => e.write_mode === "temporary" || e.write_mode === "permanent");
      if (open.length === 1) setSelectedId(open[0].id);
    }
  }, [openWritesSignal, setFilter, setTagFilter, setStageFilter, setProblemFilter, setFactFilter, setModeFilter, setCreating, setSelectedId, envs]);
  // Tags differing only in case are one tag, shown with the first spelling.
  const allTags = useMemo(() => uniqueTags(envs.flatMap((env) => env.tags)).sort((a, b) => a.localeCompare(b)), [envs]);
  const allProjects = useMemo(() => uniqueTags(envs.map((env) => env.project?.trim() ?? "").filter(Boolean)).sort((a, b) => a.localeCompare(b)), [envs]);
  // Drop selected tags that no environment uses anymore.
  const activeTags = useMemo(() => tagFilter.filter((tag) => allTags.some((other) => sameTag(other, tag))), [tagFilter, allTags]);
  const [rechecking, setRechecking] = useState(false);
  async function recheckAll() {
    setRechecking(true);
    try { await Promise.all(envs.map((env) => checkHealth(env))); } finally { setRechecking(false); }
  }
  // "#text" searches tags to add as filters instead of filtering the list.
  const tagQuery = filter.startsWith("#") ? filter.slice(1).trim().toLowerCase() : null;
  const tagMatches = tagQuery === null ? [] : allTags.filter((tag) => !activeTags.some((active) => sameTag(active, tag)) && tag.toLowerCase().includes(tagQuery));
  const [tagIndex, setTagIndex] = useState(0);
  const addTagFilter = (tag: string) => { setTagFilter([...activeTags, tag]); setFilter(""); setTagIndex(0); search.current?.focus(); };
  const visible = useMemo(() => {
    const q = filter.startsWith("#") ? "" : filter.trim().toLowerCase();
    return envs
      .filter((env) => !modeFilter.length || modeFilter.includes(env.write_mode))
      .filter((env) => !stageFilter.length || (!!env.stage && stageFilter.includes(env.stage)))
      .filter((env) => activeTags.every((tag) => env.tags.some((other) => sameTag(other, tag))))
      .filter((env) => !problemFilter || hasConnectionProblem(env))
      .filter((env) => !factFilter.length || factFilter.every((token) => (factsByEnv[env.id] ?? []).some((fact) => `${fact.key}=${fact.value}` === token)))
      .filter((env) => {
        if (!q) return true;
        const factText = (factsByEnv[env.id] ?? []).flatMap((fact) => [fact.key, fact.value, fact.label, fact.plugin_name]);
        return [env.name, env.url, env.database, env.login, env.project ?? "", env.stage ?? "", ...env.tags, ...factText].some((v) => v.toLowerCase().includes(q));
      })
      .sort((a, b) => a.name.localeCompare(b.name));
    // healthVersion: results arriving re-filter the list.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [envs, filter, modeFilter, stageFilter, activeTags, problemFilter, factFilter, factsByEnv, healthVersion]);
  const filtered = (!!filter.trim() && !filter.startsWith("#")) || activeTags.length > 0 || modeFilter.length > 0 || stageFilter.length > 0 || problemFilter || factFilter.length > 0;
  function clearFilters() { setFilter(""); setTagFilter([]); setModeFilter([]); setStageFilter([]); setProblemFilter(false); setFactFilter([]); }
  // Filtering never replaces the chosen environment, which would discard its unsaved edits.
  const selected = envs.find((env) => env.id === selectedId) ?? visible[0];
  useEffect(() => { if (selected && selected.id !== selectedId) setSelectedId(selected.id); }, [selected, selectedId, setSelectedId]);
  function select(id: string) { setCreating(false); setSelectedId(id); }
  const search = useRef<HTMLInputElement>(null);
  const [bulkMode, setBulkMode] = useState(false);
  const [bulkIds, setBulkIds] = useState<ReadonlySet<string>>(new Set());
  const activeBulkMode = bulkMode && envs.length > 1 && !creating;
  const exitBulk = useCallback(() => { setBulkMode(false); setBulkIds(new Set()); }, []);
  const toggleBulkMode = () => { if (activeBulkMode) exitBulk(); else { setCreating(false); setBulkMode(true); } };
  const toggleBulkId = (id: string) => setBulkIds((prev) => { const next = new Set(prev); if (!next.delete(id)) next.add(id); return next; });
  const bulkEnvs = useMemo(() => envs.filter((env) => bulkIds.has(env.id)), [envs, bulkIds]);
  const allVisibleSelected = visible.length > 0 && visible.every((env) => bulkIds.has(env.id));
  const selectAllVisible = () => setBulkIds((prev) => {
    const next = new Set(prev);
    if (allVisibleSelected) { for (const env of visible) next.delete(env.id); }
    else { for (const env of visible) next.add(env.id); }
    return next;
  });

  const pinnedEnvs = useMemo(() => filtered ? [] : pinnedIds.map((id) => visible.find((env) => env.id === id)).filter((env): env is Environment => !!env), [filtered, pinnedIds, visible]);
  const unpinnedEnvs = useMemo(() => pinnedEnvs.length ? visible.filter((env) => !pinnedIds.includes(env.id)) : visible, [pinnedEnvs.length, visible, pinnedIds]);
  const groups = useMemo(() => groupEnvironments(unpinnedEnvs, groupBy, {
    noProject: t("environments.noProject"),
    mode: (m) => t(modeLabels[m] as "mode.readOnly"),
  }), [unpinnedEnvs, groupBy, t]);
  const [collapsed, setCollapsed] = useWindowState<string[]>("environments.collapsed", []);
  // Filtering shows every match, also inside collapsed groups.
  const shown = [
    ...pinnedEnvs,
    ...groups.flatMap((group) => group.kind !== "plain" && !filtered && collapsed.includes(group.key) ? [] : group.items),
  ];
  // Another database on the same server: URL, protocol and proxy carry over. The login is usually the same but stays editable;
  // the API key belongs to the database, so it is never copied. Tags often differ per database (client, test), so they start empty.
  async function addDatabase(env: Environment) {
    if (creating) return;
    const proxy = await ipc.environmentProxy(env.id).then(proxyValue, () => "inherit");
    if (draftRef) draftRef.current = {
      values: { name: "", url: env.url, database: "", login: env.login, secret: "", protocol: env.protocol as Protocol },
      tags: [], proxy,
      ...(env.project ? { project: env.project } : {}),
      ...(env.stage ? { stage: env.stage } : {}),
    };
    setCreating(true);
  }
  const [confirmCloseWrites, setConfirmCloseWrites] = useState(false);
  const openWriteEnvs = useMemo(() => envs.filter((e) => e.write_mode === "temporary" || e.write_mode === "permanent"), [envs]);
  const openWritesCount = openWriteEnvs.length;
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const problemEnvs = useMemo(() => envs.filter(hasConnectionProblem), [envs, healthVersion]);
  const signInTargets = useMemo(() => {
    const linked = envs.filter((env) => !!resolveCredentialFlow(credentialPlugins, env.credential_provider));
    const needing = linked.filter((env) => env.needs_sign_in);
    return needing.length > 0
      ? { ids: needing.map((e) => e.id), needsOnly: true }
      : { ids: linked.map((e) => e.id), needsOnly: false };
  }, [envs, credentialPlugins]);
  function addToProject(project: string) {
    if (creating) return;
    if (draftRef) draftRef.current = {
      values: { name: "", url: "", secret: "", protocol: "auto", ...loadEnvironmentDefaults() },
      tags: [], proxy: "inherit", project, stage: null,
    };
    setCreating(true);
  }
  // Another user on the exact same database: URL, database, protocol, proxy, project and stage carry over.
  async function addUser(env: Environment) {
    if (creating) return;
    const proxy = await ipc.environmentProxy(env.id).then(proxyValue, () => "inherit");
    if (draftRef) draftRef.current = {
      values: { name: "", url: env.url, database: env.database, login: "", secret: "", protocol: env.protocol as Protocol },
      tags: [...env.tags], proxy,
      ...(env.project ? { project: env.project } : {}),
      ...(env.stage ? { stage: env.stage } : {}),
    };
    setCreating(true);
  }
  const row = (env: Environment, groupedByHost: boolean) => <li key={env.id} role="option" data-id={env.id} aria-selected={activeBulkMode ? bulkIds.has(env.id) : (!creating && env.id === selected?.id)}
    // One tab stop; arrows move within the list.
    tabIndex={env.id === selected?.id || (env.id === shown[0]?.id && !shown.some((v) => v.id === selected?.id)) ? 0 : -1}
    onClick={() => activeBulkMode ? toggleBulkId(env.id) : select(env.id)}
    onKeyDown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); activeBulkMode ? toggleBulkId(env.id) : select(env.id); } }}
    // Our own menu instead of the app-wide text menu.
    onContextMenu={(e) => { if (activeBulkMode) return; e.preventDefault(); e.stopPropagation(); select(env.id); setListMenu({ env, x: e.clientX, y: e.clientY }); }}
  >
    {activeBulkMode && <input type="checkbox" tabIndex={-1} checked={bulkIds.has(env.id)} aria-label={env.name}
      onClick={(e) => e.stopPropagation()} onChange={() => toggleBulkId(env.id)} />}
    {/* Read-only is the norm: only modes that can write get a badge, with the write mode's own icon so color is not the only cue. */}
    <span className={envAvatar()}><EnvIcon env={env} />{env.write_mode !== "read_only" && <span className={cx(tones[modeTone[env.write_mode]], "status-dot absolute -right-1 -bottom-1 grid place-items-center size-3.5 rounded-full bg-tone text-bg shadow-[0_0_0_2px_var(--bg)] [&>.icon]:size-2.25!")}
      role="img" aria-label={t(modeLabels[env.write_mode] as "mode.readOnly")} data-tip={t(modeLabels[env.write_mode] as "mode.readOnly")}><Icon name={modeIcons[env.write_mode]} /></span>}</span>
    {/* Stage badge and tags share the name's line so every row has the same height; the name keeps its room, tags get what is left. */}
    <span className={envListText}><span className="flex items-center gap-1.5 min-w-0">
      <StageBadge stage={env.stage} compact />
      <strong className="flex-initial min-w-0">{env.name}</strong>
      {env.tags.length > 0 && <RowTags tags={env.tags} chip={(tag) => <span key={tag} className={listChip(tagTone(tagColors, tag), activeTags.some((active) => sameTag(active, tag)))} style={tagChipStyle(tagColors, tag)}>{tag}</span>} />}</span>
      {/* In a host group the header names the host; the login tells apart two users of one database. */}
      <small>{groupedByHost ? `${env.database} · ${env.login}` : `${hostOf(env.url)} · ${env.database}`}</small>
    </span>
    <HealthDot env={env} />
  </li>;

  // Ctrl+F or / focuses the search; Ctrl+N starts a new environment.
  const pageVisible = usePageVisible();
  useEffect(() => {
    if (!pageVisible) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.altKey || modalOpen()) return;
      // Shift is allowed alone: "/" needs it on layouts such as Spanish (Shift+7).
      const command = event.ctrlKey || event.metaKey;
      if (command && event.shiftKey) return;
      const key = event.key.toLowerCase();
      const typing = event.target instanceof Element && event.target.closest("input, textarea, select, [contenteditable]");
      if ((command && key === "f") || (!command && key === "/" && !typing)) {
        if (!search.current) return;
        event.preventDefault();
        search.current.focus();
        search.current.select();
      } else if (command && key === "n") {
        event.preventDefault();
        if (!busy && !creating) setCreating(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pageVisible, busy, creating, setCreating]);

  const httpSources = useMemo(
    () => sourcePlugins.flatMap((plugin) => (plugin.environment_sources ?? [])
      .filter((src) => src.kind === "http")
      .map((src) => ({ plugin, src }))),
    [sourcePlugins],
  );
  if (envs.length === 0 && !creating) return <div className={empty}>
    <span className={emptyIcon()}><Icon name="server" /></span>
    <h2>{t("environments.emptyTitle")}</h2>
    <div className="flex flex-wrap items-center justify-center gap-2 mt-2">
      <Button variant="primary" disabled={busy} onClick={() => setCreating(true)}><Icon name="plus" />{t("environmentForm.createAction")}</Button>
      {onSyncSource && httpSources.map(({ plugin, src }) => (
        <Button key={`${plugin.id}:${src.id}`} disabled={busy} onClick={() => onSyncSource(plugin.id, src.id)}>
          <Icon name="refresh" />{t("environments.sources.syncMenu", { plugin: plugin.name, source: src.label })}
        </Button>
      ))}
    </div>
  </div>;

  return <div className={split} style={{ "--list-w": `${listWidth}px` } as CSSProperties}>
    <aside className={listPane} aria-label={t("environments.listLabel")}>
      <ListResizer width={listWidth} setWidth={setListWidth} label={t("environments.resizeList")} />
      <div className={listToolbar}>
        {/* The buttons wrap below the search as one group when the column is too narrow for both. */}
        <div className="flex flex-wrap items-center gap-2">
          {/* Active filters are chips inside the field, so filtering never adds rows above the list. */}
          <SearchField className="grow basis-[120px] min-w-0" inputRef={search} value={filter} label={t("environments.filterLabel")} shortcut
            placeholder={activeTags.length || modeFilter.length || stageFilter.length || problemFilter || factFilter.length ? "" : t("environments.filterPlaceholder")}
            filtered={filtered} onClear={clearFilters} clearLabel={t("environments.clearFilters")} onChange={(value) => { setFilter(value); setTagIndex(0); }}
            count={{ shown: visible.length, total: envs.length, text: t("environments.filterCount", { shown: visible.length, total: envs.length }) }}
            chips={activeTags.length > 0 || modeFilter.length > 0 || stageFilter.length > 0 || problemFilter || factFilter.length > 0 ? <>
              {problemFilter && <span className={chip({ token: true, tone: "danger" })}>{t("environments.connectionProblems")}
                <button type="button" aria-label={t("environments.removeProblemFilter")} onClick={() => setProblemFilter(false)}><Icon name="x" /></button></span>}
              {activeTags.map((tag) => <span key={tag} className={chip({ token: true, tone: tagTone(tagColors, tag) })} style={tagChipStyle(tagColors, tag)}>{tag}
                <button type="button" aria-label={t("environments.removeTagFilter", { tag })} onClick={() => setTagFilter(activeTags.filter((x) => x !== tag))}><Icon name="x" /></button></span>)}
              {stageFilter.map((stage) => <span key={stage} className={chip({ token: true, tone: stageTone[stage] })}>{stageShortLabel[stage]}
                <button type="button" aria-label={t("environments.removeStageFilter", { stage: stageShortLabel[stage] })} onClick={() => setStageFilter(stageFilter.filter((s) => s !== stage))}><Icon name="x" /></button></span>)}
              {modeFilter.map((mode) => <span key={mode} className={chip({ token: true, tone: modeTone[mode] })}><Icon name={modeIcons[mode]} />{t(modeShortLabels[mode] as "mode.readOnlyShort")}
                <button type="button" aria-label={t("environments.removeModeFilter", { mode: t(modeLabels[mode] as "mode.readOnly") })} onClick={() => setModeFilter(modeFilter.filter((m) => m !== mode))}><Icon name="x" /></button></span>)}
              {factFilter.map((token) => <span key={token} className={chip({ token: true, tone: "info" })}><span className="font-mono">{token}</span>
                <button type="button" aria-label={t("environments.removeFactFilter", { fact: token })} onClick={() => setFactFilter(factFilter.filter((f) => f !== token))}><Icon name="x" /></button></span>)}
            </> : undefined}
            inputProps={{ "aria-keyshortcuts": "Control+F /", role: "combobox", "aria-expanded": tagMatches.length > 0, "aria-controls": "tag-suggestions", "aria-autocomplete": "list", onKeyDown: (e) => {
              if (tagMatches.length && (e.key === "ArrowDown" || e.key === "ArrowUp")) { e.preventDefault(); setTagIndex((i) => (i + (e.key === "ArrowDown" ? 1 : tagMatches.length - 1)) % tagMatches.length); }
              else if (tagMatches.length && e.key === "Enter") { e.preventDefault(); addTagFilter(tagMatches[Math.min(tagIndex, tagMatches.length - 1)]); }
              else if (e.key === "Backspace" && !filter && (modeFilter.length || stageFilter.length || activeTags.length || factFilter.length)) { if (modeFilter.length) setModeFilter(modeFilter.slice(0, -1)); else if (stageFilter.length) setStageFilter(stageFilter.slice(0, -1)); else if (factFilter.length) setFactFilter(factFilter.slice(0, -1)); else setTagFilter(activeTags.slice(0, -1)); }
            } }} />
          <div className="flex items-center gap-2 flex-none ml-auto">
          <EnvironmentFilters envs={envs} tags={activeTags} setTags={setTagFilter} modes={modeFilter} setModes={setModeFilter} stages={stageFilter} setStages={setStageFilter}
            problems={problemFilter} setProblems={setProblemFilter} problemCount={problemEnvs.length}
            facts={factsByEnv} factFilter={factFilter} setFactFilter={setFactFilter} />
          {envs.length > 1 && <GroupByButton value={groupBy} onChange={changeGroupBy} />}
          {problemEnvs.length > 0 && <ProblemsButton envs={problemEnvs} select={select} retry={() => void Promise.all(problemEnvs.map((e) => checkHealth(e)))} />}
          {openWritesCount > 0 && <OpenWritesButton envs={openWriteEnvs} select={select} close={closeOpenWrites && !busy ? () => setConfirmCloseWrites(true) : undefined} />}
          <MoreMenu label={t("environments.listActions")} items={[
            ...envs.length > 1 ? [{ label: t(activeBulkMode ? "environments.exitSelection" : "environments.selectMultiple"), icon: "check" as const, run: toggleBulkMode }] : [],
            ...onBatchSignIn && signInTargets.ids.length > 0 ? [{
              label: t(signInTargets.needsOnly ? "environments.signInAllNeeds" : "environments.signInAll", { count: signInTargets.ids.length }),
              icon: "key" as const,
              run: () => onBatchSignIn(signInTargets.ids),
            }] : [],
            ...onSyncSource ? httpSources.map(({ plugin, src }) => ({
              label: t("environments.sources.syncMenu", { plugin: plugin.name, source: src.label }),
              icon: "server" as const,
              disabled: busy,
              run: () => onSyncSource(plugin.id, src.id),
            })) : [],
            ...(() => {
              const keys = !filtered ? groups.filter((g) => g.kind !== "plain").map((g) => g.key) : [];
              if (!keys.length) return [];
              const allCollapsed = keys.every((k) => collapsed.includes(k));
              return [{ label: t(allCollapsed ? "environments.expandAll" : "environments.collapseAll"), icon: (allCollapsed ? "caretDown" : "caretUp") as "caretDown" | "caretUp", run: () => setCollapsed(allCollapsed ? [] : keys) }];
            })(),
            { label: t("environments.checkAll"), icon: "refresh", disabled: rechecking, run: () => void recheckAll() },
          ]} />
          <Button variant="primary" size="sm" iconOnly className="flex-none" disabled={busy || creating} onClick={() => setCreating(true)} aria-label={t("environments.newEnvironment")} aria-keyshortcuts="Control+N" data-tip={`${t("environments.newEnvironment")} · Ctrl+N`}><Icon name="plus" /></Button>
          </div>
        </div>
        {activeBulkMode && <div className="flex items-center gap-2 pt-1.5 border-t border-line">
          <Button size="sm" onClick={selectAllVisible}>
            {allVisibleSelected
              ? tr("environments.clearSelection", "Clear")
              : tr("environments.selectAllCount", "Select all ({{count}})", { count: visible.length })}
          </Button>
          {bulkEnvs.length > 0 && <span className={countPill()}>{bulkEnvs.length}</span>}
          <Button size="sm" variant="ghost" className="ml-auto" onClick={exitBulk}>{t("common.cancel")}</Button>
        </div>}
        {tagQuery !== null && <ul id="tag-suggestions" className="absolute z-20 top-[calc(100%-4px)] inset-x-2 max-h-[220px] overflow-auto p-0.75 border border-line-strong rounded-md bg-surface shadow-pop" role="listbox" aria-label={t("environments.tagFilter")}>
          {tagMatches.map((tag, i) => { const dot = tagDotProps(tagColors, tag); return <li key={tag} role="option" className={`${SUGGESTION} cursor-pointer hover:bg-accent-soft hover:text-fg aria-selected:bg-accent-soft aria-selected:text-fg`} aria-selected={i === Math.min(tagIndex, tagMatches.length - 1)} onMouseDown={(e) => { e.preventDefault(); addTagFilter(tag); }}>
            <span className={dot.className} style={dot.style} aria-hidden="true" />{tag}</li>; })}
          {tagMatches.length === 0 && <li className={`${SUGGESTION} cursor-default`}>{allTags.length ? t("environments.noMatches") : t("environments.noTagsYet")}</li>}
        </ul>}
      </div>
      <ul className={cx(envList, "scroll-list")} role="listbox" aria-multiselectable={activeBulkMode || undefined} aria-label={t("environments.environments")} aria-keyshortcuts="Delete F2 Control+D" onKeyDown={(e) => {
        // Desktop list keys act on the focused environment: Delete, F2 to rename, Ctrl+D to duplicate.
        const command = e.ctrlKey || e.metaKey;
        const onOption = (e.target as HTMLElement).getAttribute("role") === "option";
        const action: DetailAction | null = activeBulkMode || !onOption || e.altKey || e.shiftKey || creating ? null
          : e.key === "Delete" && !command ? "delete" : e.key === "F2" && !command ? "rename" : command && e.key.toLowerCase() === "d" ? "clone" : null;
        if (action) { e.preventDefault(); setDetailAction(action); return; }
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        const options = [...e.currentTarget.querySelectorAll<HTMLElement>("[role=option]")];
        const next = options[options.indexOf(document.activeElement as HTMLElement) + (e.key === "ArrowDown" ? 1 : -1)];
        if (!next) return;
        e.preventDefault();
        next.focus();
        if (!activeBulkMode) select(next.dataset.id!);
      }}>
        {pinnedEnvs.length > 0 && <li key="__pinned__" role="group" aria-label={t("environments.pinnedSection")} className="block p-0 cursor-default hover:bg-transparent mb-1 pb-1 border-b border-line">
          <div className="flex items-center gap-1.5 pt-1 pr-1 pb-0.5 pl-2 text-fg-3 text-2xs font-semibold uppercase tracking-[.05em]">
            <Icon name="pin" className="size-3" /><span>{t("environments.pinnedSection")}</span>
            <span className="ml-auto px-1.25 rounded-[7px] bg-neutral-soft tabular-nums font-normal">{pinnedEnvs.length}</span>
          </div>
          <ul role="none">{pinnedEnvs.map((env) => row(env, false))}</ul>
        </li>}
        {groups.map((group) => group.kind === "plain" ? group.items.map((env) => row(env, false)) : <li key={group.key} role="group" aria-label={group.label} className="block p-0 cursor-default hover:bg-transparent [li+&]:mt-1 [&+li]:mt-1">
          <div className="flex items-center gap-1 pt-1 pr-1 pb-0.5 pl-2 text-fg-3 text-xs [&_.favicon]:size-3.5">
            <button type="button" className={`${panelToggle} flex-1 min-w-0 ${group.kind === "host" ? "font-mono" : "font-medium"} hover:text-fg`} aria-expanded={filtered || !collapsed.includes(group.key)} disabled={filtered}
              onClick={() => setCollapsed(collapsed.includes(group.key) ? collapsed.filter((h) => h !== group.key) : [...collapsed, group.key])}>
              <Icon name="chevron" className={chevron} />{group.kind === "host" && <EnvIcon env={group.items[0]} />}<span className="truncate">{group.label}</span>
            </button>
            <span className="px-1.25 rounded-[7px] bg-neutral-soft tabular-nums">{group.items.length}</span>
            {group.kind === "host" && <IconButton size="sm" disabled={busy || creating} onClick={() => void addDatabase(group.items[0])}
              aria-label={t("environments.addDatabase")} data-tip={t("environments.addDatabase")}><Icon name="plus" /></IconButton>}
            {group.kind === "project" && group.key !== "project:__none__" && <IconButton size="sm" disabled={busy || creating} onClick={() => addToProject(group.label)}
              aria-label={t("environments.addToProject", { project: group.label })} data-tip={t("environments.addToProject", { project: group.label })}><Icon name="plus" /></IconButton>}
          </div>
          {(filtered || !collapsed.includes(group.key)) && <ul role="none" className="pl-2.5">{group.items.map((env) => row(env, group.kind === "host"))}</ul>}
        </li>)}
        {visible.length === 0 && envs.length > 0 && <li className={listEmpty}>
          <span className={listEmptyIcon}><Icon name="search" /></span>
          <strong>{t("environments.noEnvironmentMatches")}</strong>
          {filtered && <Button size="sm" className="mt-2" onClick={clearFilters}><Icon name="x" />{t("environments.clearFilters")}</Button>}</li>}
      </ul>
    </aside>
    {listMenu && <FloatingMenu at={{ left: listMenu.x, top: listMenu.y }} label={listMenu.env.name} className={moreMenu} close={closeListMenu}><MenuItems close={closeListMenu} items={[
      { label: t("environments.openShell"), icon: "terminal", run: () => openShell(listMenu.env) },
      { label: t(pinnedIds.includes(listMenu.env.id) ? "environments.unpinEnvironment" : "environments.pinEnvironment"), icon: "pin", run: () => togglePin(listMenu.env.id) },
      { label: t("environments.cloneEnvironment"), icon: "copy", run: () => setDetailAction("clone") },
      ...creating ? [] : [
        { label: t("environments.addDatabase"), icon: "database" as const, run: () => void addDatabase(listMenu.env) },
        { label: t("environments.addUser"), icon: "user" as const, run: () => void addUser(listMenu.env) },
      ],
      { label: t("environments.deleteEnvironment"), icon: "trash", danger: true, run: () => setDetailAction("delete") },
    ]} /></FloatingMenu>}
    <section className={detailPane} ref={detailRef}>
      {creating && focusHint && <Banner tone="info" compact role="status"><Icon name="alert" />{t("environments.focusWhileCreating", { name: envs.find((env) => env.id === focusHint)?.name ?? "" })}</Banner>}
      {creating ? <EnvironmentForm busy={busy} tagSuggestions={allTags} projectSuggestions={allProjects} credentialPlugins={credentialPlugins} draftRef={draftRef} cancel={() => setCreating(false)} save={async (draft, tags, proxy, org) => { setSelectedId((await save(draft, tags, proxy, org)).id); }} />
        : activeBulkMode ? (bulkEnvs.length > 0
            ? <BulkActionsPanel envs={bulkEnvs} pendingCount={pending.filter((p) => bulkIds.has(p.environment_id)).length} allTags={allTags} credentialPlugins={credentialPlugins} onBatchSignIn={onBatchSignIn} refresh={refresh} clear={() => setBulkIds(new Set())} cancel={exitBulk} />
            : <div className={empty}>
                <span className={emptyIcon()}><Icon name="check" /></span>
                <h2>{tr("environments.bulk.emptyTitle", "Select environments")}</h2>
                <p>{tr("environments.bulk.emptyHint", "Check one or more environments in the list to update their proxy, tags, or credentials together.")}</p>
              </div>)
        : selected && <>{filtered && !visible.some((env) => env.id === selected.id) && <Banner tone="info" compact className="mx-5 mt-3"><Icon name="filter" />
            <span className="flex-1">{t("environments.hiddenByFilters", { name: selected.name })}</span><Button size="sm" onClick={clearFilters}>{t("environments.clearFilters")}</Button></Banner>}
          <div className={wide ? "grid grid-cols-[minmax(0,760px)_minmax(360px,1fr)] items-start gap-1 min-w-0" : "contents"}><EnvironmentDetail key={selected.id} env={selected} pinned={pinnedIds.includes(selected.id)} togglePin={() => togglePin(selected.id)} addUser={() => void addUser(selected)} action={detailAction} actionHandled={() => setDetailAction(null)} busy={busy} pendingCount={pending.filter((p) => p.environment_id === selected.id).length} envNames={envs.map((e) => e.name)} allTags={allTags} allProjects={allProjects}
          refresh={refresh}
          openShell={() => openShell(selected)}
          plugins={plugins} openPlugin={openPlugin && ((id) => openPlugin(id, selected))}
          tabPlugins={renderPlugin ? tabPlugins : NO_PLUGINS} renderPlugin={renderPlugin && ((plugin) => renderPlugin(plugin, selected))}
          credentialPlugins={credentialPlugins}
          factPlugins={declaredFactPlugins}
          linkPlugins={declaredLinkPlugins}
          cachedFacts={factsByEnv[selected.id] ?? NO_FACTS}
          onFactsChange={setEnvFacts}
          clone={async (name) => { setSelectedId((await clone(selected.id, name)).id); }}
          update={async (draft) => { await update(selected.id, draft); forgetHealth(selected.id); }}
          remove={() => remove(selected.id).then((ok) => { if (ok) forgetHealth(selected.id); return ok; })}
          changeMode={(mode) => changeMode(selected, mode)} />
          {wide && <div className="pt-4 pr-5"><EnvironmentActivity key={selected.id} env={selected} openActivity={openActivity && (() => openActivity(selected))} /></div>}
        </div></>}
    </section>
    {closeOpenWrites && <ConfirmDialog
      open={confirmCloseWrites}
      busy={busy}
      tone="warn"
      title={t("environments.closeOpenWritesTitle")}
      description={t("environments.closeOpenWritesDescription", { count: openWritesCount })}
      confirmLabel={t("environments.closeOpenWritesConfirm")}
      onOpenChange={(open) => { if (!open && !busy) setConfirmCloseWrites(false); }}
      onConfirm={async () => { await closeOpenWrites(); setConfirmCloseWrites(false); }}
    />}
  </div>;
}

/** Whole tags that fit the row's leftover width, then "+N" for the rest. */
function RowTags({ tags, chip }: { tags: string[]; chip: (tag: string) => ReactNode }) {
  const box = useRef<HTMLSpanElement>(null);
  const [fit, setFit] = useState(tags.length);
  useLayoutEffect(() => {
    const el = box.current!;
    // Chips wrap onto hidden lines when they do not fit; count those still on the first line and inside the box.
    const measure = () => {
      // Batch DOM reads before style writes to avoid forced synchronous layout thrashing.
      const rect = el.getBoundingClientRect();
      const children = [...el.children] as HTMLElement[];
      const fits = children.map((c) => {
        const r = c.getBoundingClientRect();
        return r.top < rect.bottom && r.right <= rect.right + 0.5;
      });
      for (let i = 0; i < children.length; i++) {
        const nextVis = fits[i] ? "" : "hidden";
        if (children[i].style.visibility !== nextVis) children[i].style.visibility = nextVis;
      }
      setFit(fits.filter(Boolean).length);
    };
    measure();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(el);
    return () => observer?.disconnect();
  }, [tags]);
  const hidden = tags.slice(fit);
  return <>
    <span ref={box} className="flex flex-[1_1_0] flex-wrap gap-0.75 h-4 min-w-0 overflow-hidden">{tags.map(chip)}</span>
    {hidden.length > 0 && <span className={listChip()} data-tip={hidden.join(", ")}>+{hidden.length}</span>}
  </>;
}
/** Smaller than chip(): its height, padding, size and colors all differ. */
const listChip = (tone?: Tone, selected?: boolean) => cx("inline-flex items-center gap-[5px] h-4 px-1.25 max-w-[110px] overflow-hidden text-ellipsis whitespace-nowrap flex-none border rounded-sm text-2xs font-medium",
  tone ? cx(tones[tone], "text-tone bg-tone-soft") : "text-fg-3 bg-surface-2", selected ? "border-accent" : tone ? "border-transparent" : "border-line");
const SUGGESTION = "flex items-center gap-2 px-1.5 py-1.25 rounded-sm text-sm text-fg-2";

/** Build a saved environment draft; an empty credential preserves it. Context is edited separately and ignored on update. */
function draftFrom(env: Environment, changes: Partial<EnvironmentDraft>): EnvironmentDraft {
  return { name: env.name, url: env.url, database: env.database, login: env.login, secret: "", protocol: env.protocol as EnvironmentDraft["protocol"], context: env.context, credential_provider: env.credential_provider ?? null, ...changes };
}

type DetailTab = "general" | "contextHeaders" | "rules" | `plugin:${string}`;

function EnvironmentDetail({ env, pinned, togglePin, addUser, action, actionHandled, pendingCount, refresh, busy, envNames, allTags, allProjects, update, remove, clone, openShell, changeMode, plugins = NO_PLUGINS, openPlugin, tabPlugins = NO_PLUGINS, renderPlugin, credentialPlugins = NO_PLUGINS, factPlugins = NO_PLUGINS, linkPlugins = NO_PLUGINS, cachedFacts = NO_FACTS, onFactsChange }: {
  env: Environment;
  pinned: boolean;
  togglePin: () => void;
  addUser: () => void;
  /** Requested from the list's context menu or keys. */
  action?: DetailAction | null;
  actionHandled?: () => void;
  pendingCount: number;
  refresh: () => Promise<void>;
  busy: boolean;
  envNames: string[];
  allTags: string[];
  allProjects: string[];
  clone: (name: string) => Promise<void>;
  openShell: () => void;
  plugins?: Plugin[];
  openPlugin?: (id: string) => void;
  tabPlugins?: Plugin[];
  renderPlugin?: (plugin: Plugin) => ReactNode;
  credentialPlugins?: Plugin[];
  factPlugins?: Plugin[];
  linkPlugins?: Plugin[];
  cachedFacts?: EnvironmentFactValue[];
  onFactsChange?: (envId: string, facts: EnvironmentFactValue[]) => void;
  update: (draft: EnvironmentDraft) => Promise<void>;
  remove: () => Promise<boolean>;
  changeMode: (mode: WriteMode) => void;
}) {
  const { t } = useTranslation();
  const [tab, setTab] = useState<DetailTab>("general");
  const [openedTabs, setOpenedTabs] = useState<string[]>([]);
  const [facts, setFacts] = useState<EnvironmentFactValue[]>(cachedFacts);
  const [factsLoading, setFactsLoading] = useState(false);
  const [links, setLinks] = useState<ResolvedPluginLink[]>([]);
  useEffect(() => { setFacts(cachedFacts); }, [cachedFacts]);
  const linksSignature = linkPlugins.map((plugin) => `${plugin.id}:${plugin.updated_at}:${plugin.enabled}`).join(",");
  useEffect(() => {
    let live = true;
    void Promise.resolve().then(() => ipc.pluginLinksResolve(env.id)).then((list) => {
      if (live && Array.isArray(list)) setLinks(list);
    }, () => undefined);
    return () => { live = false; };
  }, [env.id, env.name, env.database, env.url, env.tags.join(","), env.stage, facts, linksSignature]);
  const envLinks = useMemo(() => links.filter((link) => !link.model), [links]);
  const declaredFactPlugins = useMemo(
    () => factPlugins.filter((plugin) => (plugin.environment_facts?.length ?? 0) > 0 && (!plugin.environments?.length || plugin.environments.includes(env.id))),
    [factPlugins, env.id],
  );
  useEffect(() => {
    let live = true;
    setFactsLoading(true);
    void Promise.resolve().then(() => ipc.environmentFactsGet(env.id, false)).then((list) => {
      if (!live || !Array.isArray(list)) return;
      setFacts(list);
      onFactsChange?.(env.id, list);
    }, () => undefined).finally(() => { if (live) setFactsLoading(false); });
    return () => { live = false; };
  }, [env.id, onFactsChange]);
  const refreshFacts = () => {
    if (factsLoading) return;
    setFactsLoading(true);
    void Promise.resolve().then(() => ipc.environmentFactsGet(env.id, true)).then((list) => {
      if (!Array.isArray(list)) return;
      setFacts(list);
      onFactsChange?.(env.id, list);
    }, () => undefined).finally(() => setFactsLoading(false));
  };
  const showMetadata = facts.length > 0 || declaredFactPlugins.length > 0;
  useEffect(() => { if (tab.startsWith("plugin:")) setOpenedTabs((list) => list.includes(tab.slice(7)) ? list : [...list, tab.slice(7)]); }, [tab]);
  // A plugin turned off takes its tab with it.
  useEffect(() => { if (tab.startsWith("plugin:") && !tabPlugins.some((plugin) => `plugin:${plugin.id}` === tab)) setTab("general"); }, [tab, tabPlugins]);
  const [contextCount, setContextCount] = useState(0);
  const [headersCount, setHeadersCount] = useState(0);
  const [rulesCount, setRulesCount] = useState(0);
  const contextHeadersCount = contextCount + headersCount;
  const until = env.write_mode === "temporary" && env.write_until ? Date.parse(env.write_until) : NaN;
  const expiresMs = env.credential_expires_at ? Date.parse(env.credential_expires_at) : NaN;
  const now = useNow(Number.isFinite(until) || Number.isFinite(expiresMs));
  const [signingIn, setSigningIn] = useState(false);
  const [signInError, setSignInError] = useState<ErrorState>("");
  const resolvedFlow = resolveCredentialFlow(credentialPlugins, env.credential_provider);
  const credentialExpired = Number.isFinite(expiresMs) && expiresMs <= now;
  const credentialExpiringSoon = Number.isFinite(expiresMs) && expiresMs > now && expiresMs - now <= 15 * 60_000;
  async function signIn() {
    if (signingIn || busy) return;
    setSignInError("");
    setSigningIn(true);
    try {
      const outcome = await ipc.signInEnvironment(env.id);
      forgetHealth(env.id);
      await refresh();
      void checkHealth(outcome.environment);
    } catch (reason) {
      setSignInError(normalizeAppError(reason));
    } finally {
      setSigningIn(false);
    }
  }
  const [deleting, setDeleting] = useState(false);
  const [cloneName, setCloneName] = useState<string | null>(null);
  const [renaming, setRenaming] = useState(0);
  const [tagError, setTagError] = useState<ErrorState>("");
  // Edits build on the latest local tags, not on props that update only after the save round trip.
  const [tags, setTags] = useState(env.tags);
  useEffect(() => setTags(env.tags), [env.tags]);
  // One tag save at a time, in order: an earlier save landing last would undo a later edit. Only the latest reports.
  const tagSaves = useRef(Promise.resolve());
  const tagVersion = useRef(0);
  const saveTags = (next: string[]) => {
    setTags(next);
    setTagError("");
    const version = ++tagVersion.current;
    const latest = () => version === tagVersion.current;
    tagSaves.current = tagSaves.current.then(() => ipc.setTags(env.id, next)).then(
      () => { if (latest()) void refresh(); },
      (reason) => { if (latest()) { setTags(env.tags); setTagError(normalizeAppError(reason)); } });
  };
  useEffect(() => {
    if (!action) return;
    if (action === "clone") setCloneName(suggestedName());
    else if (action === "rename") { setTab("general"); setRenaming((n) => n + 1); }
    else setDeleting(true);
    actionHandled?.();
  });
  const suggestedName = () => {
    let name = t("environments.copyName", { name: env.name });
    for (let i = 2; envNames.includes(name); i++) name = t("environments.copyNameNumbered", { name: env.name, index: i });
    return name;
  };

  return <div className={detail}>
    <header className={detailHeader}>
      <span className={tile()}><EnvIcon env={env} /></span>
      {/* Two rows: name with connection state and Terminal, then tags with the rarer actions. */}
      <div className="min-w-0 flex-[1_1_220px] grid gap-1">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2 min-w-0">
          <h2 className="flex items-center gap-2 min-w-0 flex-[1_1_160px]">
            <StageBadge stage={env.stage} />
            <span className="truncate">{env.name}</span>
            <IconButton size="sm" className="flex-none hover:text-accent-text!" onClick={() => void ipc.openUrl(env.id).catch(() => undefined)} data-tip={t("environments.openBrowserTip", { url: env.url })} aria-label={t("environments.openBrowser")}><Icon name="external" /></IconButton>
          </h2>
          <HealthChip env={env} />
          {env.credential_provider && <Button size="sm" variant={env.needs_sign_in || credentialExpired ? "primary" : "default"} disabled={busy || signingIn || !resolvedFlow} onClick={() => void signIn()}
            data-tip={resolvedFlow ? `${resolvedFlow.plugin.name} · ${resolvedFlow.flow.label}` : t("environments.credentialProviderUnavailable")}>
            <Icon name={signingIn ? "refresh" : "key"} className={signingIn ? "animate-spin" : undefined} />
            {t(env.needs_sign_in || env.has_secret ? "environments.signInAgain" : "environments.signIn")}
          </Button>}
          <Button size="sm" disabled={busy} onClick={openShell}><Icon name="terminal" />{t("environments.openShell")}</Button>
          {openPlugin && plugins.map((plugin) => <Button key={plugin.id} size="sm" disabled={busy} onClick={() => openPlugin(plugin.id)}
            data-tip={plugin.description || undefined}><Icon name={isIconName(plugin.icon) ? plugin.icon : "code"} />{plugin.name}</Button>)}
        </div>
        <div className="flex items-start gap-3 min-w-0">
          <div className="min-w-0 flex-1">
            <TagEditor tags={tags} suggestions={allTags} disabled={busy} collapsed onChange={saveTags} />
            {tagError && <small className="text-danger text-xs mt-px" role="alert">{formatAppError(tagError)}</small>}
          </div>
          <MoreMenu label={t("environments.moreActions")} disabled={busy} items={[
            { label: t(pinned ? "environments.unpinEnvironment" : "environments.pinEnvironment"), icon: "pin", run: togglePin },
            { label: t("environments.addUser"), icon: "user", run: addUser },
            { label: t("environments.cloneEnvironment"), icon: "copy", run: () => setCloneName(suggestedName()) },
            { label: t("environments.deleteEnvironment"), icon: "trash", danger: true, run: () => setDeleting(true) },
          ]} />
        </div>
      </div>
    </header>

    <nav className="flex items-center gap-1 border-b border-line pb-2" aria-label={env.name}>
      {([
        ["general", "plug", 0],
        ["contextHeaders", "settings", contextHeadersCount],
        ["rules", "shield", rulesCount],
      ] as const).map(([id, icon, badge]) =>
        <button key={id} type="button"
          className="inline-flex items-center gap-1.5 h-7 px-2.5 rounded-md text-fg-2 text-sm whitespace-nowrap cursor-pointer hover:bg-hover hover:text-fg aria-[current=page]:bg-active aria-[current=page]:text-fg aria-[current=page]:font-medium aria-[current=page]:[&_.icon]:text-accent-text"
          aria-current={tab === id ? "page" : undefined} onClick={() => setTab(id)}>
          <Icon name={icon} className="size-3.5" /><span>{t(`environments.tabs.${id}`)}</span>
          {badge > 0 && <span className={countPill()} aria-hidden="true">{badge}</span>}
        </button>)}
      {tabPlugins.map((plugin) => <button key={plugin.id} type="button"
        className="inline-flex items-center gap-1.5 h-7 px-2.5 rounded-md text-fg-2 text-sm whitespace-nowrap cursor-pointer hover:bg-hover hover:text-fg aria-[current=page]:bg-active aria-[current=page]:text-fg aria-[current=page]:font-medium aria-[current=page]:[&_.icon]:text-accent-text"
        aria-current={tab === `plugin:${plugin.id}` ? "page" : undefined} onClick={() => setTab(`plugin:${plugin.id}`)}>
        <Icon name={isIconName(plugin.icon) ? plugin.icon : "code"} className="size-3.5" /><span>{plugin.name}</span>
      </button>)}
    </nav>

    <div className="grid gap-3" hidden={tab !== "general"}>
      {env.credential_provider && (env.needs_sign_in || credentialExpired || credentialExpiringSoon) && <Banner tone={env.needs_sign_in || credentialExpired ? "warn" : "info"} role="status">
        <Icon name="key" />
        <span className="flex-1">
          {env.needs_sign_in
            ? t("environments.needsSignInBanner")
            : credentialExpired
              ? t("environments.credentialExpiredBanner")
              : t("environments.credentialExpiringSoonBanner", { remaining: formatRemaining(expiresMs - now, { hour: t("common.hourShort"), minute: t("common.minuteShort") }) })}
        </span>
        <Button size="sm" variant="primary" disabled={busy || signingIn || !resolvedFlow} onClick={() => void signIn()}>
          {t("environments.signInAgain")}
        </Button>
      </Banner>}
      {signInError && <Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(signInError)}</Banner>}
      <section className={panel}>
        <PanelHeader><h3>{t("environments.writeMode")}</h3>
          {Number.isFinite(until) && <span className="flex items-center gap-2 flex-none"><span className={countdown("warn")} data-tip={t("environments.readOnlyAt", { time: formatDateTime(new Date(until), { hour: "2-digit", minute: "2-digit" }) })}><Icon name="clock" /><time dateTime={env.write_until!}>{formatRemaining(until - now, { hour: t("common.hourShort"), minute: t("common.minuteShort") })}</time></span><Button size="sm" disabled={busy} onClick={() => changeMode("temporary")}>{t("environments.changeDeadline")}</Button></span>}
        </PanelHeader>
        <div className={panelBody}>
          <ModeSelect id={`mode-${env.id}`} value={env.write_mode} disabled={busy} onValueChange={changeMode} />
        </div>
      </section>
      <OrganizationPanel env={env} allProjects={allProjects} refresh={refresh} busy={busy} update={update} renaming={renaming} />
      <ConnectionPanel env={env} busy={busy} pendingCount={pendingCount} update={update} credentialPlugins={credentialPlugins} signingIn={signingIn} onSignIn={() => void signIn()} />
      {envLinks.length > 0 && <ExternalLinksPanel links={envLinks} />}
      {showMetadata && <MetadataPanel facts={facts} loading={factsLoading} onRefresh={refreshFacts} />}
    </div>
    <div className="grid gap-3" hidden={tab !== "contextHeaders"}>
      <SettingsTable kind="context" environmentId={env.id} pendingCount={pendingCount} onSaved={refresh} onCount={setContextCount} />
      <SettingsTable kind="headers" environmentId={env.id} pendingCount={pendingCount} onSaved={() => forgetHealth(env.id)} onCount={setHeadersCount} />
    </div>
    <div className="grid gap-3" hidden={tab !== "rules"}>
      <RulesPanel env={env} onCount={setRulesCount} />
    </div>
    {/* Drawn once opened, then kept: switching tabs does not restart the plugin. */}
    {renderPlugin && tabPlugins.filter((plugin) => tab === `plugin:${plugin.id}` || openedTabs.includes(plugin.id)).map((plugin) =>
      <div key={plugin.id} className="grid gap-3" hidden={tab !== `plugin:${plugin.id}`}>{renderPlugin(plugin)}</div>)}

    <ConfirmDialog
      open={cloneName !== null}
      busy={busy}
      title={t("environments.cloneTitle", { name: env.name })}
      description={t("environments.cloneDescription")}
      confirmLabel={t("environments.cloneEnvironment")}
      confirmDisabled={!cloneName?.trim() || envNames.includes(cloneName.trim())}
      onOpenChange={(open) => { if (!open && !busy) setCloneName(null); }}
      onConfirm={async () => { if (cloneName) await clone(cloneName.trim()); setCloneName(null); }}
    >
      <label className={field}><span>{t("environments.copyNameLabel")}</span>
        <input autoFocus value={cloneName ?? ""} maxLength={200} onChange={(e) => setCloneName(e.target.value)} />
        {cloneName && envNames.includes(cloneName.trim()) && <small className="text-danger text-xs">{t("environments.nameExists")}</small>}
      </label>
    </ConfirmDialog>
    <ConfirmDialog
      open={deleting}
      busy={busy}
      destructive
      title={t("environments.deleteTitle", { name: env.name })}
      description={t("environments.deleteDescription")}
      confirmLabel={t("environments.deleteEnvironment")}
      onOpenChange={(open) => { if (!open && !busy) setDeleting(false); }}
      onConfirm={async () => { if (!(await remove())) throw { code: "app.environment_delete_failed" }; }}
    >
      <Props compact>
        <div><dt>{t("common.database")}</dt><dd className="mono">{env.database}</dd></div>
        <div><dt>URL</dt><dd className="mono">{env.url}</dd></div>
      </Props>
    </ConfirmDialog>
  </div>;
}

type DetailAction = "clone" | "delete" | "rename";
/** Show the editing notice beside the title without shifting content. */
function RevokeNotice() {
  const { t } = useTranslation();
  return <span className={titleWarn} tabIndex={0} aria-label={t("environments.saveWarning")}>
    <Icon name="alert" />
    <span className="tooltip start" role="tooltip"><strong>{t("settingsTable.onSave")}</strong>{t("environments.revokePending")}</span>
  </span>;
}

function PanelActions({ busy, editing, start, cancel, canSave }: { busy: boolean; editing: boolean; start: () => void; cancel: () => void; canSave: boolean }) {
  const { t } = useTranslation();
  return editing ? <span className="flex items-center gap-2 flex-none">
    <Button size="sm" disabled={busy} onClick={cancel}>{t("common.cancel")}</Button>
    <Button type="submit" size="sm" variant="primary" disabled={busy || !canSave}>{busy ? t("common.saving") : t("common.save")}</Button>
  </span> : <Button size="sm" disabled={busy} onClick={start}><Icon name="pencil" />{t("common.edit")}</Button>;
}

/** Select value: "inherit", "direct" or the id of a named proxy prefixed with "p:". */
const proxyValue = (view: EnvironmentProxyView) => view.mode === "profile" && view.id ? `p:${view.id}` : view.mode === "direct" ? "direct" : "inherit";
const GROUP_BY_OPTIONS: GroupBy[] = ["project", "host", "mode", "flat"];
/** Shown only while some environment writes without approval: which ones, a way to each, and closing them all. */
function ProblemsButton({ envs, select, retry }: { envs: Environment[]; select: (id: string) => void; retry: () => void }) {
  const { t } = useTranslation();
  const [at, setAt] = useState<{ left: number; top: number } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const dismiss = useCallback(() => setAt(null), []);
  const label = `${t("environments.connectionProblems")} (${envs.length})`;
  return <>
    <Button ref={button} size="sm" iconOnly className="relative flex-none text-danger!" aria-haspopup="menu" aria-expanded={!!at} aria-label={label} data-tip={at ? undefined : label}
      onClick={() => { const rect = button.current!.getBoundingClientRect(); setAt(at ? null : { left: rect.right, top: rect.bottom + 4 }); }}>
      <Icon name="alert" /><span className={cx(filterBadge, "bg-danger! text-bg!")} aria-hidden="true">{envs.length}</span>
    </Button>
    {at && <FloatingMenu at={at} alignEnd label={label} className={moreMenu} close={dismiss}><MenuItems close={dismiss} items={[
      ...envs.map((env) => ({ label: env.name, icon: "alert" as const, run: () => select(env.id) })),
      null,
      { label: t("health.retry"), icon: "refresh" as const, run: retry },
    ]} /></FloatingMenu>}
  </>;
}

function OpenWritesButton({ envs, select, close }: { envs: Environment[]; select: (id: string) => void; close?: () => void }) {
  const { t } = useTranslation();
  const [at, setAt] = useState<{ left: number; top: number } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const dismiss = useCallback(() => setAt(null), []);
  const label = t("service.openWrites", { count: envs.length });
  return <>
    <Button ref={button} size="sm" iconOnly className="relative flex-none text-warn!" aria-haspopup="menu" aria-expanded={!!at} aria-label={label} data-tip={at ? undefined : label}
      onClick={() => { const rect = button.current!.getBoundingClientRect(); setAt(at ? null : { left: rect.right, top: rect.bottom + 4 }); }}>
      <Icon name="pencil" /><span className={cx(filterBadge, "bg-warn! text-bg!")} aria-hidden="true">{envs.length}</span>
    </Button>
    {at && <FloatingMenu at={at} alignEnd label={label} className={moreMenu} close={dismiss}><MenuItems close={dismiss} items={[
      ...envs.map((env) => ({ label: `${env.name} · ${t(modeLabels[env.write_mode] as "mode.readOnly")}`, icon: modeIcons[env.write_mode], run: () => select(env.id) })),
      ...(close ? [null, { label: t("environments.closeOpenWrites"), icon: "lock" as const, danger: true, run: close }] : []),
    ]} /></FloatingMenu>}
  </>;
}

function GroupByButton({ value, onChange }: { value: GroupBy; onChange: (next: GroupBy) => void }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState<{ left: number; top: number } | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => setOpen(null), []);
  return <>
    <Button ref={trigger} size="sm" iconOnly className="flex-none" aria-haspopup="menu" aria-expanded={!!open}
      aria-label={t("environments.groupBy")}
      data-tip={open ? undefined : `${t("environments.groupBy")}: ${t(`environments.groupByOptions.${value}`)}`}
      onClick={() => {
        if (open) return setOpen(null);
        const rect = trigger.current!.getBoundingClientRect();
        setOpen({ left: rect.right, top: rect.bottom + 4 });
      }}>
      <Icon name="rows" />
    </Button>
    {open && <FloatingMenu at={open} alignEnd label={t("environments.groupBy")} className={moreMenu} close={close}>
      {GROUP_BY_OPTIONS.map((option) => <button key={option} type="button" role="menuitemradio" aria-checked={value === option}
        className={value === option ? "text-fg! font-medium" : undefined}
        onClick={() => { close(); onChange(option); }}>
        <Icon name="check" className={value === option ? "text-accent-text" : "opacity-0"} />
        <span>{t(`environments.groupByOptions.${option}`)}</span>
      </button>)}
    </FloatingMenu>}
  </>;
}

/** `renaming` changes to start editing with the name focused (F2 in the list). */
function OrganizationPanel({ env, allProjects, refresh, busy, update, renaming = 0 }: { env: Environment; allProjects: string[]; refresh: () => Promise<void>; busy: boolean; update: (draft: EnvironmentDraft) => Promise<void>; renaming?: number }) {
  const { t } = useTranslation();
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(env.name);
  const [project, setProject] = useState(env.project ?? "");
  const [stage, setStage] = useState<Stage | null>(env.stage ?? null);
  const [collapsed, setCollapsed] = useCollapsed("organization");
  const [error, setError] = useState<ErrorState>("");
  usePreventUnload(editing || busy);
  const cancel = () => { setEditing(false); setName(env.name); setProject(env.project ?? ""); setStage(env.stage ?? null); setError(""); };
  const start = () => { setName(env.name); setProject(env.project ?? ""); setStage(env.stage ?? null); setEditing(true); };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => { if (renaming && !busy) start(); }, [renaming]);
  const nameChanged = editing && name.trim() !== env.name;
  const orgChanged = editing && ((project.trim() || null) !== (env.project ?? null) || stage !== (env.stage ?? null));
  const changed = nameChanged || orgChanged;
  const summary = collapsed && !editing;

  async function save() {
    if (!editing || !changed || !name.trim() || busy) return;
    setError("");
    try {
      if (nameChanged) {
        await update(draftFrom(env, { name: name.trim(), url: env.url, database: env.database, login: env.login, secret: "", protocol: env.protocol as Protocol }));
      }
      if (orgChanged) {
        await ipc.setOrganization(env.id, project.trim() || null, stage);
        await refresh();
      }
      setEditing(false);
    } catch (reason) { setError(normalizeAppError(reason)); }
  }

  return <form className={panel} autoComplete="off" aria-label={t("environmentForm.identityTitle")} onSubmit={(event) => {
    event.preventDefault();
    void save();
  }}>
    <PanelHeader className={summary ? "flex-wrap gap-y-1" : undefined}>
      <div className={cx("flex-auto min-w-0", summary && "basis-[220px]")}><PanelTitle title={t("environmentForm.identityTitle")} collapsed={collapsed && !editing} toggle={() => setCollapsed(!collapsed)} /></div>
      {summary && <span className={panelSummary}>{[env.stage ? stageShortLabel[env.stage] : null, env.project].filter(Boolean).join(" · ") || env.name}</span>}
      {(!collapsed || editing) && <PanelActions busy={busy} editing={editing} start={start} cancel={cancel} canSave={changed && !!name.trim()} />}
    </PanelHeader>
    {(!collapsed || editing) && <fieldset disabled={busy}>
      <Props editing={editing}>
        <div><dt><Icon name="pencil" />{t("environmentForm.name")}</dt><dd>{editing
          ? <input className={inlineInput()} aria-label={t("environmentForm.name")} autoFocus required maxLength={200} value={name} onChange={(e) => setName(e.target.value)} />
          : <span>{env.name}</span>}</dd></div>
        <div><dt><Icon name="server" />{t("environments.project")}</dt><dd>{editing
          ? <HeaderInput className={inlineInput()} aria-label={t("environments.project")} maxLength={80} placeholder={t("environments.projectPlaceholder")} value={project} suggestions={allProjects} showAll onChange={setProject} onBlur={() => undefined} />
          : env.project ? <span>{env.project}</span> : <span className="text-fg-3">—</span>}</dd></div>
        <div><dt><Icon name="alert" />{t("environments.stage")}</dt><dd>{editing
          ? <div className="-ml-[9px]"><StagePicker value={stage} disabled={busy} onChange={setStage} /></div>
          : env.stage ? <StageBadge stage={env.stage} /> : <span className="text-fg-3">—</span>}</dd></div>
      </Props>
      {editing && error && <div className={cx(panelBody, "border-t")}><Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(error)}</Banner></div>}
    </fieldset>}
  </form>;
}

function ConnectionPanel({ env, busy, pendingCount, update, credentialPlugins = NO_PLUGINS, signingIn = false, onSignIn }: { env: Environment; busy: boolean; pendingCount: number; update: (draft: EnvironmentDraft) => Promise<void>; credentialPlugins?: Plugin[]; signingIn?: boolean; onSignIn?: () => void }) {
  const { t } = useTranslation();
  const initial = (): ConnectionValues => ({ name: env.name, url: env.url, database: env.database, login: env.login, secret: "", protocol: env.protocol as Protocol, credential_provider: env.credential_provider ?? null });
  const [values, setValues] = useState<ConnectionValues | null>(null);
  const [proxyView, setProxyView] = useState<EnvironmentProxyView | null>(null);
  const [proxies, setProxies] = useState<ProxiesView | null>(null);
  const [proxy, setProxy] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [collapsed, setCollapsed] = useCollapsed("connection");
  const [error, setError] = useState<ErrorState>("");
  usePreventUnload(values !== null || busy);
  useEffect(() => {
    let active = true;
    Promise.all([ipc.environmentProxy(env.id), ipc.proxies()]).then(([view, list]) => { if (active) { setProxyView(view); setProxies(list); } }).catch((reason) => { if (active) setError(normalizeAppError(reason)); });
    return () => { active = false; };
  }, [env.id]);
  // Apply proxy settings when they arrive, even if editing started earlier.
  useEffect(() => { if (values && !proxy && proxyView) setProxy(proxyValue(proxyView)); }, [values, proxy, proxyView]);
  const cancel = () => { setValues(null); setProxy(null); setError(""); };
  const start = () => { setValues(initial()); if (proxyView) setProxy(proxyValue(proxyView)); ipc.proxies().then(setProxies, () => undefined); };
  const authOptions = useMemo(() => {
    const list = credentialFlowOptions(credentialPlugins, env.id);
    const current = encodeCredentialProvider(env.credential_provider);
    if (current && !list.some((opt) => opt.value === current)) {
      list.push({ value: current, label: t("environments.credentialProviderUnavailable") });
    }
    return list;
  }, [credentialPlugins, env.id, env.credential_provider, t]);
  const resolvedFlow = resolveCredentialFlow(credentialPlugins, env.credential_provider);
  const providerChanged = values !== null && encodeCredentialProvider(values.credential_provider) !== encodeCredentialProvider(env.credential_provider);
  const connectionChanged = values !== null && (
    (["url", "database", "login"] as const).some((field) => values[field].trim() !== env[field])
    || values.protocol !== env.protocol || values.secret !== "" || providerChanged
  );
  // The backend refuses to send the saved key to a different server, database or user.
  const retarget = values !== null && (["url", "database", "login"] as const).some((field) => values[field].trim() !== env[field]);
  const secretRequired = values !== null && !values.credential_provider && (retarget || (providerChanged && !env.has_secret));
  const proxyChanged = proxy !== null && proxyView !== null && proxy !== proxyValue(proxyView);
  const changed = connectionChanged || proxyChanged;
  const protocolName = (p: string) => protocolLabels[p] ? t(protocolLabels[p] as "environmentForm.protocols.legacy_jsonrpc") : p;
  const protocolText = env.protocol === "auto" && env.detected_protocol && protocolLabels[env.detected_protocol]
    ? `${protocolName(env.protocol)} · ${protocolName(env.detected_protocol)}` : protocolName(env.protocol);
  const summary = collapsed && !values;
  const proxyLabel = proxyView && proxies ? proxyOptions(proxies).find((o) => o.value === proxyValue(proxyView))?.label ?? t("environments.missingProxy") : "";

  async function save() {
    if (!values || !changed || busy) return;
    setError("");
    try {
      await update(draftFrom(env, {
        name: env.name,
        url: values.url.trim(),
        database: values.database.trim(),
        login: values.login.trim(),
        secret: values.credential_provider ? "" : values.secret,
        protocol: values.protocol,
        credential_provider: values.credential_provider ?? null,
      }));
      if (proxy && proxyChanged) {
        await ipc.saveEnvironmentProxy(env.id, proxyChoice(proxy));
        setProxyView(await ipc.environmentProxy(env.id));
      }
      cancel();
    } catch (reason) { setError(normalizeAppError(reason)); throw reason; }
  }

  return <form className={panel} autoComplete="off" aria-label={t("environmentForm.connection")} onSubmit={(event) => {
    event.preventDefault();
    if (!values || busy || !changed) return;
    const invalidUrl = urlError(values.url);
    if (invalidUrl) { setError(invalidUrl); return; }
    setError("");
    if (pendingCount > 0) setConfirming(true); else void save().catch(() => undefined);
  }}>
    <PanelHeader className={summary ? "flex-wrap gap-y-1" : undefined}><div className={cx("flex-auto min-w-0", summary && "basis-[260px]")}><PanelTitle title={t("environmentForm.connection")} collapsed={collapsed && !values} toggle={() => setCollapsed(!collapsed)}>{values && <RevokeNotice />}</PanelTitle>
</div>
      {summary && <span className={panelSummary}>{protocolText}{proxyView && proxies && <> · {t("environments.proxySummary", { proxy: proxyLabel })}</>}</span>}
      {(!collapsed || values !== null) && <PanelActions busy={busy} editing={values !== null} start={start} cancel={cancel} canSave={changed && values !== null && connectionComplete(values, secretRequired)} />}
    </PanelHeader>
    <ConfirmDialog open={confirming} busy={busy} tone="warn"
      title={t("environments.saveConnection")}
      description={t("environments.saveConnectionWarning", { count: pendingCount })}
      confirmLabel={t("settingsTable.saveAndRevoke")}
      onOpenChange={(open) => { if (!open) setConfirming(false); }}
      onConfirm={save} />
    {/* Keep rows stable; editing changes only the value control. */}
    {(!collapsed || values) && <fieldset disabled={busy}>
      <Props editing={!!values}>
        <div><dt><Icon name="globe" />{t("common.url")}</dt><dd className="mono">{values
          ? <input className={inlineInput(true)} aria-label={t("environmentForm.odooUrl")} autoFocus type="url" required value={values.url} onChange={(e) => setValues({ ...values, url: e.target.value })} />
          : <button type="button" className="inline-flex items-center gap-1.5 text-left text-accent-text hover:underline cursor-pointer bg-transparent border-0 p-0 font-mono text-sm max-w-full" onClick={() => void ipc.openUrl(env.id).catch(() => undefined)} data-tip={t("environments.openBrowserTip", { url: env.url })}>
              <span className="truncate">{env.url}</span><Icon name="external" className="size-3 shrink-0 opacity-75" />
            </button>}</dd></div>
        <div><dt><Icon name="database" />{t("common.database")}</dt><dd className="mono">{values
          ? <input className={inlineInput(true)} aria-label={t("common.database")} required value={values.database} onChange={(e) => setValues({ ...values, database: e.target.value })} />
          : env.database}</dd></div>
        <div><dt><Icon name="user" />{t("environmentForm.user")}</dt><dd>{values
          ? <input className={inlineInput()} aria-label={t("environmentForm.user")} required autoComplete="off" value={values.login} onChange={(e) => setValues({ ...values, login: e.target.value })} />
          : env.login}</dd></div>
        <div><dt><Icon name="plug" />{t("environmentForm.protocol")}</dt><dd>{values
          ? <ProtocolSelect className={inlineInput()} value={values.protocol} onChange={(protocol) => setValues({ ...values, protocol })} />
          : protocolText}</dd></div>
        {(authOptions.length > 1 || env.credential_provider) && <div><dt><Icon name="key" />{t("environmentForm.authentication")}</dt><dd>{values
          ? <Select className={inlineInput()} label={t("environmentForm.authentication")} value={encodeCredentialProvider(values.credential_provider)} options={authOptions}
              onChange={(next) => {
                const provider = decodeCredentialProvider(next);
                setValues({ ...values, credential_provider: provider, ...(provider ? { secret: "" } : {}) });
              }} />
          : env.credential_provider
            ? <span className="inline-flex flex-wrap items-center gap-2">
                <span>{resolvedFlow ? `${resolvedFlow.plugin.name} · ${resolvedFlow.flow.label}` : t("environments.credentialProviderUnavailable")}</span>
                {env.credential_expires_at && <span className="text-xs text-fg-3">{t("environments.credentialExpiresAt", { time: formatDateTime(new Date(env.credential_expires_at), { dateStyle: "short", timeStyle: "short" }) })}</span>}
                {onSignIn && <Button size="sm" disabled={busy || signingIn || !resolvedFlow} onClick={onSignIn}>{t(env.needs_sign_in || env.has_secret ? "environments.signInAgain" : "environments.signIn")}</Button>}
              </span>
            : t("environmentForm.authPassword")}</dd></div>}
        {!(values ? values.credential_provider : env.credential_provider) && <div><dt><Icon name="key" />{t("environmentForm.credential")}</dt><dd>{values
          ? <input className={inlineInput()} aria-label={t("environmentForm.apiKey")} type="password" autoComplete="new-password" required={secretRequired} placeholder={t(secretRequired ? "environmentForm.newTargetSecretPlaceholder" : "environmentForm.keepSecretPlaceholder")} value={values.secret} onChange={(e) => setValues({ ...values, secret: e.target.value })} />
          : env.has_secret ? <span className={secretMask} aria-label={t("environmentForm.savedCredential")} data-tip={t("environmentForm.savedCredentialHint")}>••••••••••••</span> : <span className="text-warn">{t("environmentForm.noCredential")}</span>}</dd></div>}
        <div><dt><Icon name="shield" />{t("proxy.title")}</dt><dd>{values && proxy && proxyView && proxies
          ? <Select className={inlineInput()} label={t("environments.environmentProxy")} value={proxy} options={proxyOptions(proxies)} onChange={setProxy} />
          : proxyView && proxies ? <span>{proxyLabel}</span> : "…"}</dd></div>
      </Props>
      {values && error && <div className={cx(panelBody, "border-t")}><Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(error)}</Banner></div>}
    </fieldset>}
  </form>;
}

function ExternalLinksPanel({ links }: { links: ResolvedPluginLink[] }) {
  const { t } = useTranslation();
  return <section className={panel} aria-label={t("environments.externalLinks.title")}>
    <PanelHeader><h3>{t("environments.externalLinks.title")}</h3></PanelHeader>
    <div className={cx(panelBody, "flex flex-wrap items-center gap-1.5")}>
      {links.map((link) => <Button key={`${link.plugin_id}:${link.link_id}`} size="sm" data-tip={link.plugin_name}
        onClick={() => void ipc.openExternal(link.url).catch(() => undefined)}>
        <Icon name={isIconName(link.icon) ? link.icon : "external"} />{link.label}
      </Button>)}
    </div>
  </section>;
}

function MetadataPanel({ facts, loading, onRefresh }: { facts: EnvironmentFactValue[]; loading: boolean; onRefresh: () => void }) {
  const { t } = useTranslation();
  return <section className={panel} aria-label={t("environments.metadata.title")}>
    <PanelHeader>
      <h3>{t("environments.metadata.title")}</h3>
      <Button size="sm" disabled={loading} onClick={onRefresh}><Icon name="refresh" className={loading ? "animate-spin" : undefined} />{t("common.refresh")}</Button>
    </PanelHeader>
    <div className={panelBody}>
      {facts.length === 0 ? <p className="text-fg-3 text-sm">{t("environments.metadata.empty")}</p>
        : <ul className="grid gap-2 text-sm">
          {facts.map((fact) => <li key={`${fact.plugin_id}:${fact.key}`} className="flex flex-wrap items-center gap-x-2 gap-y-1 min-w-0">
            <code className={cx(chip({ token: true }), "font-mono")}>{fact.key}</code>
            <span className="text-fg-3">{fact.label}</span>
            <span className="ml-auto flex items-center gap-1.5 min-w-0">
              <strong className="font-mono font-medium truncate" title={fact.value}>{fact.value || "—"}</strong>
              <Chip>{fact.plugin_name}</Chip>
            </span>
          </li>)}
        </ul>}
    </div>
  </section>;
}

function BulkActionsPanel({ envs, pendingCount, allTags, credentialPlugins = NO_PLUGINS, onBatchSignIn, refresh, clear, cancel }: {
  envs: Environment[];
  /** Pending approvals in the selected environments; credential changes revoke them. */
  pendingCount: number;
  allTags: string[];
  credentialPlugins?: Plugin[];
  onBatchSignIn?: (ids: string[]) => void;
  refresh: () => Promise<void>;
  clear: () => void;
  cancel: () => void;
}) {
  const { t } = useTranslation();
  const tr = t as unknown as (key: string, defaultValue: string, options?: Record<string, unknown>) => string;
  const tagColors = useTagColors();
  const [proxies, setProxies] = useState<ProxiesView | null>(null);
  const [proxy, setProxy] = useState("inherit");
  const [tagInput, setTagInput] = useState("");
  const [login, setLogin] = useState("");
  const [secret, setSecret] = useState("");
  const [running, setRunning] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [result, setResult] = useState<{ tone: "ok" | "warn" | "danger" | "info"; message: string } | null>(null);

  useEffect(() => {
    let active = true;
    ipc.proxies().then((list) => { if (active) setProxies(list); }, () => { if (active) setProxies({ proxies: [], default: null }); });
    return () => { active = false; };
  }, []);

  const selectedTags = useMemo(
    () => uniqueTags(envs.flatMap((e) => e.tags)).sort((a, b) => a.localeCompare(b)),
    [envs],
  );
  const signInIds = useMemo(
    () => envs.filter((env) => !!resolveCredentialFlow(credentialPlugins, env.credential_provider)).map((env) => env.id),
    [envs, credentialPlugins],
  );

  async function runBulk(fn: (env: Environment) => Promise<boolean>) {
    if (running || envs.length === 0) return;
    setRunning(true);
    setResult(null);
    let updated = 0;
    let failed = 0;
    let firstError: ErrorState = "";
    try {
      for (const env of envs) {
        try {
          if (await fn(env)) {
            updated += 1;
            forgetHealth(env.id);
          }
        } catch (reason) {
          failed += 1;
          if (!firstError) firstError = normalizeAppError(reason);
        }
      }
      if (updated > 0) await refresh();
      if (failed > 0 && updated === 0) {
        setResult({ tone: "danger", message: formatAppError(firstError) });
      } else if (failed > 0) {
        setResult({
          tone: "warn",
          message: tr("environments.bulk.partial", "Updated {{updated}} environments; {{failed}} failed ({{error}}).", {
            updated, failed, error: formatAppError(firstError),
          }),
        });
      } else if (updated === 0) {
        setResult({ tone: "info", message: tr("environments.bulk.noChanges", "No environments needed changes.") });
      } else {
        setResult({
          tone: "ok",
          message: updated === 1
            ? tr("environments.bulk.updatedOne", "Updated 1 environment")
            : tr("environments.bulk.updatedMany", "Updated {{count}} environments", { count: updated }),
        });
      }
    } finally {
      setRunning(false);
    }
  }

  const applyProxy = () => runBulk(async (env) => {
    await ipc.saveEnvironmentProxy(env.id, proxyChoice(proxy));
    return true;
  });

  const addTag = async () => {
    const tag = tagInput.trim();
    if (!tag) return;
    await runBulk(async (env) => {
      if (env.tags.some((existing) => sameTag(existing, tag)) || env.tags.length >= MAX_TAGS) return false;
      await ipc.setTags(env.id, [...env.tags, tag]);
      return true;
    });
    setTagInput("");
  };

  const removeTag = (tag: string) => runBulk(async (env) => {
    if (!env.tags.some((existing) => sameTag(existing, tag))) return false;
    await ipc.setTags(env.id, env.tags.filter((existing) => !sameTag(existing, tag)));
    return true;
  });

  const applyCredentials = async () => {
    const nextLogin = login.trim();
    if (!nextLogin && !secret) return;
    await runBulk(async (env) => {
      const effectiveLogin = nextLogin || env.login;
      if (effectiveLogin === env.login && !secret) return false;
      await ipc.updateEnvironment(env.id, draftFrom(env, { login: effectiveLogin, secret }));
      return true;
    });
    setSecret("");
  };

  return <div className={detail} aria-label={tr("environments.bulk.title", "Bulk actions")}>
    <header className={detailHeader}>
      <span className={tile("accent")}><Icon name="rows" /></span>
      <div className="min-w-0 flex-1 grid gap-1">
        <div className="flex flex-wrap items-center gap-2">
          <h2>{tr("environments.bulk.selectedCount", envs.length === 1 ? "{{count}} environment selected" : "{{count}} environments selected", { count: envs.length })}</h2>
          <span className="flex items-center gap-2 ml-auto">
            <Button size="sm" variant="ghost" disabled={running} onClick={clear}>{tr("environments.clearSelection", "Clear")}</Button>
            <Button size="sm" disabled={running} onClick={cancel}>{t("common.cancel")}</Button>
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-1">
          {envs.slice(0, 8).map((env) => <span key={env.id} className={chip()}>{env.name}</span>)}
          {envs.length > 8 && <span className={chip()}>+{envs.length - 8}</span>}
        </div>
      </div>
    </header>

    {running && <Banner tone="info" role="status"><Icon name="refresh" className="animate-spin" />{tr("environments.bulk.applying", "Updating {{count}} environments…", { count: envs.length })}</Banner>}
    {result && !running && <Banner tone={result.tone} role={result.tone === "danger" ? "alert" : "status"}><Icon name={result.tone === "ok" ? "check" : "alert"} />{result.message}</Banner>}

    {onBatchSignIn && signInIds.length > 0 && (
      <section className={panel} aria-label={t("environments.batchSignIn.title")}>
        <PanelHeader><h3>{t("environments.batchSignIn.title")}</h3></PanelHeader>
        <div className={cx(panelBody, "flex flex-wrap items-center justify-between gap-3")}>
          <p className="text-xs text-fg-3">
            {t("environments.batchSignIn.bulkHint", { count: signInIds.length })}
          </p>
          <Button variant="primary" disabled={running} onClick={() => onBatchSignIn(signInIds)}>
            <Icon name="key" />
            {t("environments.signInAll", { count: signInIds.length })}
          </Button>
        </div>
      </section>
    )}

    <section className={panel} aria-label={t("proxy.title")}>
      <PanelHeader><h3>{t("proxy.title")}</h3></PanelHeader>
      <div className={cx(panelBody, "flex flex-wrap items-end gap-3")}>
        <label className={cx(field, "grow min-w-[200px]")}>
          <span>{t("environments.environmentProxy")}</span>
          {proxies
            ? <Select label={t("environments.environmentProxy")} value={proxy} options={proxyOptions(proxies)} onChange={setProxy} disabled={running} />
            : <span className="text-fg-3 text-sm">{t("common.loading")}</span>}
        </label>
        <Button variant="primary" disabled={running || !proxies} onClick={() => void applyProxy()}>{tr("environments.bulk.applyProxy", "Apply proxy")}</Button>
      </div>
    </section>

    <form className={panel} aria-label={t("environments.tags")} onSubmit={(e) => { e.preventDefault(); void addTag(); }}>
      <PanelHeader><h3>{t("environments.tags")}</h3></PanelHeader>
      <div className={cx(panelBody, "grid gap-3")}>
        <div className="flex flex-wrap items-end gap-3">
          <label className={cx(field, "grow min-w-[200px]")}>
            <span>{t("environments.addTag")}</span>
            <HeaderInput aria-label={t("environments.addTag")} maxLength={32} disabled={running} placeholder={t("environments.addTag")}
              value={tagInput} suggestions={allTags} showAll onChange={setTagInput} onBlur={() => undefined} />
          </label>
          <Button type="submit" variant="primary" disabled={running || !tagInput.trim()}>{tr("environments.bulk.addTag", "Add tag")}</Button>
        </div>
        {selectedTags.length > 0 && <div className="flex flex-wrap items-center gap-1.5 pt-2 border-t border-line">
          <span className="text-xs text-fg-3 mr-1">{tr("environments.bulk.removeTagHint", "Remove from selected:")}</span>
          {selectedTags.map((tag) => <span key={tag} className={chip({ token: true, tone: tagTone(tagColors, tag) })} style={tagChipStyle(tagColors, tag)}>
            {tag}
            <button type="button" disabled={running} aria-label={tr("environments.bulk.removeTag", "Remove tag {{tag}} from selected", { tag })} onClick={() => void removeTag(tag)}>
              <Icon name="x" />
            </button>
          </span>)}
        </div>}
      </div>
    </form>

    <form className={panel} autoComplete="off" aria-label={t("environmentForm.credential")} onSubmit={(e) => { e.preventDefault(); if (pendingCount > 0 && (login.trim() || secret)) setConfirming(true); else void applyCredentials(); }}>
      <PanelHeader><h3>{t("environmentForm.credential")}</h3></PanelHeader>
      <ConfirmDialog open={confirming} busy={running} tone="warn"
        title={t("environments.bulk.updateCredentials")}
        description={t("environments.bulk.credentialsWarning", { count: pendingCount })}
        confirmLabel={t("settingsTable.saveAndRevoke")}
        onOpenChange={(open) => { if (!open) setConfirming(false); }}
        onConfirm={applyCredentials} />
      <div className={cx(panelBody, "grid gap-3")}>
        <p className="text-xs text-fg-3">{tr("environments.bulk.credentialsHint", "Leave a field blank to keep each environment's current value.")}</p>
        <div className="grid grid-cols-2 gap-3 max-sm:grid-cols-1">
          <label className={field}>
            <span>{t("environmentForm.user")}</span>
            <input type="text" aria-label={t("environmentForm.user")} autoComplete="off" disabled={running}
              placeholder={tr("environments.bulk.keepCurrent", "Keep current")} value={login} onChange={(e) => setLogin(e.target.value)} />
          </label>
          <label className={field}>
            <span>{t("environmentForm.apiKey")}</span>
            <input type="password" aria-label={t("environmentForm.apiKey")} autoComplete="new-password" disabled={running}
              placeholder={tr("environments.bulk.keepCurrent", "Keep current")} value={secret} onChange={(e) => setSecret(e.target.value)} />
          </label>
        </div>
        <div className="flex justify-end">
          <Button type="submit" variant="primary" disabled={running || (!login.trim() && !secret)}>{tr("environments.bulk.updateCredentials", "Update credentials")}</Button>
        </div>
      </div>
    </form>
  </div>;
}

export default memo(EnvironmentsPage);
