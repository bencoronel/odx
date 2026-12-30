import { memo, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import {
  ipc,
  type Dashboard,
  type DashboardDraft,
  type DashboardWidget,
  type Environment,
  type Plugin,
  type TerminalViewDraft,
  type WidgetAction,
} from "./ipc";
import { Icon } from "./Icon";
import { MoreMenu } from "./Menu";
import { ListResizer, useListWidth } from "./ListResizer";
import { ConfirmDialog } from "./ConfirmDialog";
import { bundlePlugin, environmentNames, parsePlugins, relinkPluginWidgets } from "./pluginBundle";
import { bundleDashboard, envKey, parseBundleDashboard, relinkBundleDashboard } from "./TeamBundlePanel";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { PageVisibleProvider, usePageVisible } from "./pageVisibility";
import { modalOpen } from "./modal";
import Select from "./Select";
import { readPref, writePref } from "./prefs";
import { relativeTime, useNow } from "./time";
import { formatDateTime } from "./i18n/format";
import type { WidgetLayout } from "./dashboards/WidgetCard";
import { compactGrid, placeWidget, resolveGrid, rowsForHeight, sortVisualOrder } from "./dashboards/gridLayout";
import { DashboardGrid } from "./dashboards/DashboardGrid";
import { WidgetEditorDialog } from "./dashboards/WidgetEditorDialog";
import { DashboardSettingsDialog, keepReferences } from "./dashboards/DashboardSettingsDialog";
import { HistoryDialog } from "./dashboards/HistoryDialog";
import { FilterBar, type ParamValues } from "./dashboards/FilterBar";
import { DashboardList } from "./dashboards/DashboardList";
import { DASHBOARD_TEMPLATES, templateDraft, type DashboardTemplate } from "./dashboards/templates";
import { useWidgetRuns } from "./dashboards/useWidgetRuns";
import {
  Banner,
  Button,
  Chip,
  IconButton,
  cx,
  detailHeader,
  detailPane,
  detailWide,
  empty,
  emptyIcon,
  split,
} from "./ui";

const CONFLICT = "validation.dashboard.conflict";
/** Dashboard pages kept mounted (hidden) after leaving them, so coming back redraws nothing. */
const KEEP_PAGES = 3;
const AUTO_REFRESH_MINUTES = [0, 1, 5, 15, 30, 60] as const;
const MAX_AUTO_REFRESH_MINUTES = 60;
const clampAutoRefresh = (n: number) => Number.isFinite(n) && n >= 1 ? Math.min(MAX_AUTO_REFRESH_MINUTES, Math.round(n)) : 0;
const autoRefreshKey = (id: string) => `odx.dashboards.autoRefresh.${id}`;
const storedAutoRefresh = (id: string) => readPref(autoRefreshKey(id), (raw) => clampAutoRefresh(Number(raw)) || undefined, 0);

/** The list as loaded, reusing the version already held of each dashboard when it is the same or newer: unchanged
 * dashboards keep their identity (their widgets re-render nothing), and a list fetched before a save landed never undoes it. */
export function mergeDashboards(held: Record<string, Dashboard>, all: Dashboard[]): Dashboard[] {
  return all.map((d) => {
    const h = held[d.id];
    const use = h && (h.updated_at === d.updated_at || Date.parse(h.updated_at) > Date.parse(d.updated_at)) ? h : d;
    held[d.id] = use;
    return use;
  }).sort((a, b) => a.name.localeCompare(b.name));
}

function dashboardToDraft(d: Dashboard, widgets = d.widgets): DashboardDraft {
  return {
    id: d.id,
    name: d.name,
    description: d.description,
    tags: d.tags,
    widgets,
    pages: d.pages,
    params: d.params,
    schedule: d.schedule
      ? {
          enabled: d.schedule.enabled,
          environment_ids: d.schedule.environment_ids,
          interval_minutes: d.schedule.interval_minutes,
          alert_on: d.schedule.alert_on,
        }
      : null,
    monitor_widget_id: d.monitor_widget_id ?? null,
  };
}

/** Portable single-dashboard JSON: the team-bundle dashboard shape (machine-local environment ids stripped, `url|database`
 * refs kept for relinking) plus the plugins its widgets run, so an import can point them at the same local plugin. */
export function portableDashboard(d: Dashboard, envs: Environment[], plugins: Plugin[]) {
  const used = new Set(d.widgets.map((w) => (w.spec.kind === "artifact" ? w.spec.plugin : undefined)));
  return {
    version: 1,
    ...bundleDashboard(d, new Map(envs.map((e) => [e.id, envKey(e)]))),
    monitor_widget_id: d.monitor_widget_id ?? null,
    plugins: plugins.filter((p) => used.has(p.id)).map((p) => bundlePlugin(p, environmentNames(envs))),
  };
}

/** Parses an exported dashboard JSON file into a new draft, keeping only environments and plugins present on this device. */
export function parseImportedDashboard(text: string, envs: Environment[], plugins: Plugin[]): DashboardDraft | null {
  try {
    const raw: unknown = JSON.parse(text);
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
    const obj = raw as Record<string, unknown>;
    const d = parseBundleDashboard(obj);
    if (!d.name || !Array.isArray(obj.widgets)) return null;
    const validEnvIds = new Set(envs.map((e) => e.id));
    const relinked = relinkBundleDashboard(d, new Map(envs.map((e) => [envKey(e), e.id])));
    // Only reuse a local plugin with the same code; never install code from a dashboard file.
    const byHtml = new Map(plugins.map((p) => [p.html, p.id]));
    const pluginIds = new Map(parsePlugins(obj.plugins).flatMap((p) => { const id = byHtml.get(p.html); return id ? [[p.ref, id] as const] : []; }));
    const widgets = relinkPluginWidgets(relinked.widgets, pluginIds).map((w) => ({
      ...w,
      environment_ids: Array.isArray(w.environment_ids) ? w.environment_ids.filter((id) => validEnvIds.has(id)) : [],
    }));
    const params = relinked.params.map((p) => (p.kind === "record" && !validEnvIds.has(p.environment_id) ? { ...p, environment_id: "" } : p));
    const monitor_widget_id = typeof obj.monitor_widget_id === "string" ? obj.monitor_widget_id : null;
    return { id: null, name: d.name, description: d.description, tags: d.tags, pages: d.pages ?? [], params, widgets, schedule: null, monitor_widget_id };
  } catch {
    return null;
  }
}

/** Filter values, open page, edit mode and clicked record labels of one dashboard. */
type DashboardViewState = {
  params: ParamValues;
  page: string | null;
  editing: boolean;
  clickedLabels: Record<string, string>;
};
const freshView = (): DashboardViewState => ({ params: {}, page: null, editing: false, clickedLabels: {} });

function ViewsPage({
  envs,
  openInShell,
  initialDraft,
  onDraftConsumed,
  listed,
  focusId,
  onFocusConsumed,
}: {
  envs: Environment[];
  openInShell?: (env: string, command: string) => void;
  initialDraft?: TerminalViewDraft | null;
  onDraftConsumed?: () => void;
  /** The list App loads on every views-changed (for the sidebar's alert count), shared so it is fetched once. */
  listed?: Dashboard[] | null;
  /** Dashboard id to open when jumped to from the command palette. */
  focusId?: string | null;
  onFocusConsumed?: () => void;
}) {
  const { t } = useTranslation();
  const [listWidth, setListWidth] = useListWidth("odx.views.listWidth");
  const [dashboards, setDashboards] = useState<Dashboard[] | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [activeTag, setActiveTag] = useState<string | null>(null);
  const [error, setError] = useState<ErrorState>("");
  const [exportNote, setExportNote] = useState("");
  const showError = useCallback((reason: unknown) => setError(normalizeAppError(reason)), []);

  const [editingDashboard, setEditingDashboard] = useState<Dashboard | null | "new">(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [deletedOpen, setDeletedOpen] = useState(false);
  const [editingWidget, setEditingWidget] = useState<DashboardWidget | null | "new">(null);
  const [deletingDashboard, setDeletingDashboard] = useState<Dashboard | null>(null);
  const [deletingWidget, setDeletingWidget] = useState<DashboardWidget | null>(null);
  const [busyDelete, setBusyDelete] = useState(false);
  const importInputRef = useRef<HTMLInputElement>(null);

  const selectedIdRef = useRef(selectedId);
  selectedIdRef.current = selectedId;
  // View state is keyed per dashboard (bounded to kept dashboards) so switching A -> B -> A preserves filters and page.
  const [viewStates, setViewStates] = useState<Record<string, DashboardViewState>>({});
  const view = (selectedId && viewStates[selectedId]) || freshView();
  const updateView = useCallback((patch: (v: DashboardViewState) => Partial<DashboardViewState>) => {
    const id = selectedIdRef.current;
    if (!id) return;
    setViewStates((prev) => {
      const base = prev[id] ?? freshView();
      return { ...prev, [id]: { ...base, ...patch(base) } };
    });
  }, []);
  const paramValues = view.params;
  const paramValuesRef = useRef(paramValues);
  paramValuesRef.current = paramValues;
  const editMode = view.editing;
  const clickedLabels = view.clickedLabels;
  // An opened dashboard takes the whole width; the list comes back with "Back".
  const [open, setOpen] = useState(false);
  const [presentation, setPresentation] = useState(false);
  const wasNativeFullscreen = useRef(false);
  const pageVisible = usePageVisible();

  // The last version the store confirmed for each dashboard: saves build on it and send its updated_at.
  const confirmed = useRef<Record<string, Dashboard>>({});
  const saveQueue = useRef<Promise<unknown>>(Promise.resolve());
  const savesPending = useRef(0);
  const savesDone = useRef(0);

  const apply = useCallback((all: Dashboard[]) => {
    const merged = mergeDashboards(confirmed.current, all);
    setDashboards((prev) => (prev && prev.length === merged.length && merged.every((d, i) => d === prev[i]) ? prev : merged));
    setSelectedId((prev) => (prev && merged.some((d) => d.id === prev) ? prev : null));
  }, []);

  const load = useCallback(async () => {
    // While saves run, the last one reloads; an earlier list would show their edits undone.
    if (savesPending.current > 0) return;
    const done = savesDone.current;
    try {
      const all = await ipc.dashboards();
      if (done !== savesDone.current || savesPending.current > 0) return;
      apply(all);
    } catch (reason) {
      showError(reason);
    }
  }, [showError, apply]);

  /** Saves an existing dashboard. Saves run one at a time, each on top of the version the previous one stored, so quick
   * edits never undo one another; `basedOn` pins the version a dialog's edit started from, and the store rejects the
   * save if the dashboard changed since. Once the queue drains the list reloads, which also takes back failed edits. */
  const save = useCallback((id: string, edit: (base: Dashboard) => DashboardDraft, basedOn?: string) => {
    savesPending.current++;
    const run = saveQueue.current.then(async () => {
      const base = confirmed.current[id];
      const saved = await ipc.saveDashboard({ ...edit(base), expected_updated_at: basedOn ?? base.updated_at });
      confirmed.current[saved.id] = saved;
      return saved;
    });
    const drain = () => {
      savesDone.current++;
      if (--savesPending.current === 0) void load();
    };
    saveQueue.current = run.then(drain, drain);
    return run;
  }, [load]);

  const createDashboard = useCallback(async (draft: DashboardDraft) => {
    const saved = await ipc.saveDashboard(draft);
    confirmed.current[saved.id] = saved;
    setSelectedId(saved.id);
    setOpen(true);
    await load();
    return saved;
  }, [load]);

  // The version an open dialog's edit started from.
  const editBase = useRef<string | undefined>(undefined);
  const saveFromDialog = (id: string, edit: (base: Dashboard) => DashboardDraft) =>
    save(id, edit, editBase.current).catch((reason: unknown) => {
      // The list reloads; saving again then knowingly replaces the newer version.
      if (normalizeAppError(reason).code === CONFLICT) editBase.current = undefined;
      throw reason;
    });

  useEffect(() => {
    void load();
  }, [load]);

  // Agents' edits and schedule alerts arrive through App's list.
  useEffect(() => {
    if (listed && savesPending.current === 0) apply(listed);
  }, [listed, apply]);

  // Open a dashboard jumped to via the command palette.
  useEffect(() => {
    if (!focusId) return;
    setSelectedId(focusId);
    setOpen(true);
    setExportNote("");
    onFocusConsumed?.();
  }, [focusId, onFocusConsumed]);

  // A lone dashboard opens on the first load; after "Back" the list stays.
  const autoOpened = useRef(false);
  useEffect(() => {
    if (!dashboards || autoOpened.current) return;
    autoOpened.current = true;
    if (dashboards.length === 1 && !selectedIdRef.current) { setSelectedId(dashboards[0].id); setOpen(true); }
  }, [dashboards]);

  // Convert legacy SavedViewDraft from Terminal ("Save as view") into a 1-widget Table dashboard.
  useEffect(() => {
    if (!initialDraft) return;
    const draft: DashboardDraft = {
      id: initialDraft.id ?? null,
      name: initialDraft.name || initialDraft.model,
      description: initialDraft.description,
      tags: [],
      pages: [],
      params: [],
      widgets: [
        {
          id: "main",
          title: initialDraft.name || initialDraft.model,
          description: initialDraft.description,
          col_span: 12,
          environment_ids: initialDraft.environment_id ? [initialDraft.environment_id] : [],
          spec: {
            kind: "table",
            model: initialDraft.model,
            domain: initialDraft.domain ?? [],
            fields: initialDraft.fields,
            order: initialDraft.order ?? undefined,
            limit: initialDraft.limit,
          },
        },
      ],
      schedule: initialDraft.schedule ?? null,
      monitor_widget_id: "main",
    };
    onDraftConsumed?.();
    createDashboard(draft).catch(showError);
  }, [initialDraft, onDraftConsumed, createDashboard, showError]);

  const selected = useMemo(
    () => (dashboards ?? []).find((d) => d.id === selectedId) ?? null,
    [dashboards, selectedId],
  );
  const selectedRef = useRef(selected);
  selectedRef.current = selected;

  useEffect(() => {
    // Settings opened from the list edit that dashboard, not the (absent) selected one.
    editBase.current = (editingDashboard && editingDashboard !== "new" ? editingDashboard : selectedRef.current)?.updated_at;
  }, [editingWidget, editingDashboard]);

  const pages = selected?.pages ?? [];
  const page = pages.find((p) => p.id === view.page)?.id ?? pages[0]?.id ?? null;
  // A widget without a page sits on the first one.
  const visibleWidgets = useMemo(
    () => (selected?.widgets ?? []).filter((w) => !page || (w.page ?? pages[0]?.id) === page),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [selected, page],
  );

  const focused = open && selected !== null;
  // The pages kept mounted, the one on screen first; rendered in a fixed order, since moving an iframe reloads it.
  const [keptPages, setKeptPages] = useState<string[]>([]);
  const currentKey = focused && selected ? `${selected.id}\n${page ?? ""}` : null;
  const shownPages = useMemo(
    () => (currentKey ? [currentKey, ...keptPages.filter((k) => k !== currentKey)] : keptPages)
      .filter((k) => (dashboards ?? []).some((d) => d.id === k.split("\n")[0])).slice(0, KEEP_PAGES),
    [currentKey, keptPages, dashboards],
  );
  useEffect(() => { if (currentKey) setKeptPages((prev) => [currentKey, ...prev.filter((k) => k !== currentKey)].slice(0, KEEP_PAGES)); }, [currentKey]);
  const keptIds = useMemo(() => [...new Set(shownPages.map((k) => k.split("\n")[0]))], [shownPages]);
  const keptIdsKey = keptIds.join("\n");
  useEffect(() => {
    const keep = new Set(keptIds);
    setViewStates((prev) => {
      const keys = Object.keys(prev);
      if (keys.every((id) => keep.has(id))) return prev;
      return Object.fromEntries(Object.entries(prev).filter(([id]) => keep.has(id)));
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [keptIdsKey]);
  const runs = useWidgetRuns(keptIds);
  const current = runs.of(selected?.id ?? null);

  // Opening a dashboard, a page or new filter values runs the widgets that have not run with them (or whose definition
  // an agent changed): those on screen first, then the dashboard's other pages behind them.
  const paramsKey = JSON.stringify(paramValues);
  useEffect(() => {
    if (!open || !selected) return;
    const onScreen = new Set(visibleWidgets.map((w) => w.id));
    for (const w of visibleWidgets) {
      if (runs.isStale(selected.id, w, paramValues)) void runs.run(selected.id, w, paramValues, 0);
    }
    for (const w of selected.widgets) {
      if (!onScreen.has(w.id) && runs.isStale(selected.id, w, paramValues)) void runs.run(selected.id, w, paramValues, 1);
    }
    // A restore forgets the runs, so updated_at then reruns the widgets.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, selected?.id, selected?.updated_at, page, paramsKey]);

  const refreshPage = () => {
    if (!selected) return;
    for (const w of visibleWidgets) if (!current.running[w.id]) void runs.run(selected.id, w, paramValues, 0);
  };
  const refreshPageRef = useRef(refreshPage);
  refreshPageRef.current = refreshPage;

  const enterPresentation = useCallback(() => {
    if (!selectedRef.current) return;
    setViewStates((prev) => {
      const id = selectedIdRef.current;
      if (!id || !prev[id]?.editing) return prev;
      return { ...prev, [id]: { ...prev[id], editing: false } };
    });
    setPresentation(true);
    try {
      void Promise.resolve(document.documentElement.requestFullscreen?.()).catch(() => undefined);
    } catch {
      // Ignore fullscreen errors when unsupported or denied.
    }
  }, []);

  const exitPresentation = useCallback(() => {
    wasNativeFullscreen.current = false;
    setPresentation(false);
    try {
      void Promise.resolve(document.exitFullscreen?.()).catch(() => undefined);
    } catch {
      // Ignore fullscreen exit errors.
    }
  }, []);

  useEffect(() => {
    if ((!focused || !pageVisible) && presentation) exitPresentation();
  }, [focused, pageVisible, presentation, exitPresentation]);

  useEffect(() => {
    if (!presentation) return;
    const onFullscreenChange = () => {
      if (document.fullscreenElement) {
        wasNativeFullscreen.current = true;
      } else if (wasNativeFullscreen.current) {
        wasNativeFullscreen.current = false;
        setPresentation(false);
      }
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    return () => document.removeEventListener("fullscreenchange", onFullscreenChange);
  }, [presentation]);

  // Dashboard shortcuts when visible and no input/modal/popover is focused.
  useEffect(() => {
    if (!pageVisible) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.altKey || event.defaultPrevented || modalOpen()) return;
      const inPopup = event.target instanceof Element && !!event.target.closest('[role="dialog"], [role="alertdialog"], [role="listbox"], [role="menu"]');
      if (inPopup || document.querySelector(".select-menu")) return;
      const typing = event.target instanceof Element && !!event.target.closest("input, textarea, select, [contenteditable]");
      if (typing) return;
      const command = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();
      if (focused) {
        if ((command && !event.shiftKey && key === "r") || (!command && !event.shiftKey && event.key === "F5")) {
          event.preventDefault();
          refreshPageRef.current();
          return;
        }
        if (!command && !event.shiftKey && event.key === "Escape") {
          event.preventDefault();
          if (presentation) exitPresentation();
          else if (editMode) updateView(() => ({ editing: false }));
          else { setOpen(false); setSelectedId(null); setExportNote(""); }
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pageVisible, focused, presentation, editMode, exitPresentation, updateView]);

  // Auto-refresh, per dashboard on this device; it pauses while the page or the window is hidden.
  const [autoRefresh, setAutoRefresh] = useState<Record<string, number>>({});
  const [customRefresh, setCustomRefresh] = useState<string | null>(null);
  useEffect(() => { setCustomRefresh(null); }, [selected?.id]);
  const autoMinutes = selected ? (autoRefresh[selected.id] ?? storedAutoRefresh(selected.id)) : 0;
  const selectedRuns = runs.of(selected?.id ?? null);
  const lastUpdatedIso = useMemo(() => {
    let latestMs = 0;
    let latestIso: string | null = null;
    for (const w of visibleWidgets) {
      const at = selectedRuns.results[w.id]?.at;
      if (!at) continue;
      const ms = Date.parse(at);
      if (Number.isFinite(ms) && ms > latestMs) {
        latestMs = ms;
        latestIso = at;
      }
    }
    return latestIso;
  }, [visibleWidgets, selectedRuns.results]);
  const now = useNow(Boolean(lastUpdatedIso && focused && pageVisible && !editMode), 30_000);
  const changeAutoRefresh = (minutes: number) => {
    if (!selected) return;
    const clamped = clampAutoRefresh(minutes);
    setAutoRefresh((prev) => ({ ...prev, [selected.id]: clamped }));
    writePref(autoRefreshKey(selected.id), String(clamped));
  };
  const autoRefreshOptions = useMemo(() => {
    const presets: number[] = [...AUTO_REFRESH_MINUTES];
    if (autoMinutes > 0 && !presets.includes(autoMinutes)) {
      presets.push(autoMinutes);
      presets.sort((a, b) => a - b);
    }
    return [
      ...presets.map((m) => ({ value: String(m), label: m ? t("dashboards.autoRefreshEvery", { count: m }) : t("dashboards.autoRefreshOff") })),
      { value: "custom", label: t("dashboards.autoRefreshCustom") },
    ];
  }, [autoMinutes, t]);
  const runWidgetsRef = useRef((ids: string[]) => {
    if (!selected) return;
    const byId = new Map(visibleWidgets.map((w) => [w.id, w]));
    for (const id of ids) {
      const w = byId.get(id);
      if (w) void runs.run(selected.id, w, paramValues);
    }
  });
  runWidgetsRef.current = (ids: string[]) => {
    if (!selected) return;
    const byId = new Map(visibleWidgets.map((w) => [w.id, w]));
    for (const id of ids) {
      const w = byId.get(id);
      if (w) void runs.run(selected.id, w, paramValues);
    }
  };
  const refreshSchedule = useMemo(() => {
    const groups = new Map<number, string[]>();
    for (const w of visibleWidgets) {
      if (w.spec.kind === "markdown") continue;
      const mins = w.refresh_minutes !== undefined ? w.refresh_minutes : autoMinutes;
      if (mins > 0) {
        const list = groups.get(mins) ?? [];
        list.push(w.id);
        groups.set(mins, list);
      }
    }
    return [...groups.entries()].sort((a, b) => a[0] - b[0]);
  }, [visibleWidgets, autoMinutes]);
  const refreshScheduleKey = refreshSchedule.map(([m, ids]) => `${m}:${ids.join(",")}`).join("|");
  useEffect(() => {
    if (!focused || !pageVisible || refreshSchedule.length === 0) return;
    const timers = refreshSchedule.map(([mins, ids]) =>
      window.setInterval(() => { if (!document.hidden) runWidgetsRef.current(ids); }, mins * 60_000),
    );
    return () => { for (const timer of timers) window.clearInterval(timer); };
    // refreshScheduleKey captures every (minutes, widget ids) bucket without resetting timers on unrelated renders.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [refreshScheduleKey, focused, pageVisible, selected?.id]);

  const applyAction = useCallback((action: WidgetAction, value: unknown, label?: string) => {
    if (action.kind === "set_param") {
      updateView((v) => {
        const nextParams = { ...v.params };
        if (value === null || value === undefined) delete nextParams[action.param];
        else nextParams[action.param] = value;
        return {
          params: nextParams,
          page: action.page ?? v.page,
          clickedLabels: label !== undefined && value !== null && value !== undefined
            ? { ...v.clickedLabels, [String(value)]: label }
            : v.clickedLabels,
        };
      });
    } else if (action.kind === "open_page") {
      updateView(() => ({ page: action.page }));
    }
  }, [updateView]);

  // Stable, so a card rerenders only when its own widget or result changes.
  const { run: runWidget } = runs;
  const refreshWidget = useCallback((widget: DashboardWidget) => {
    const dash = selectedRef.current;
    if (dash) void runWidget(dash.id, widget, paramValuesRef.current);
  }, [runWidget]);

  const { loadMore } = runs;
  const loadMoreRows = useCallback((widget: DashboardWidget, offset: number) => {
    const dash = selectedRef.current;
    return dash ? loadMore(dash.id, widget, paramValuesRef.current, offset) : Promise.resolve();
  }, [loadMore]);

  // Snapshot of a dashboard when entering edit mode, so Cancel can restore its pre-edit layout/widgets.
  const editSnapshot = useRef<Record<string, Dashboard>>({});
  const enterEdit = useCallback(() => {
    const dash = selectedRef.current;
    if (!dash) return;
    editSnapshot.current[dash.id] = dash;
    updateView(() => ({ editing: true }));
  }, [updateView]);
  const finishEdit = useCallback(() => {
    const dash = selectedRef.current;
    if (dash) delete editSnapshot.current[dash.id];
    updateView(() => ({ editing: false }));
  }, [updateView]);
  const cancelEdit = useCallback(() => {
    const dash = selectedRef.current;
    if (!dash) return;
    const before = editSnapshot.current[dash.id];
    delete editSnapshot.current[dash.id];
    updateView(() => ({ editing: false }));
    if (before && JSON.stringify(before.widgets) !== JSON.stringify(dash.widgets)) {
      setDashboards((prev) => prev?.map((d) => (d.id === dash.id ? { ...d, widgets: before.widgets } : d)) ?? prev);
      save(dash.id, (base) => dashboardToDraft(base, before.widgets)).catch(showError);
    }
  }, [save, showError, updateView]);

  /** Shows a widget change at once and saves it; a failed save is taken back by the reload. */
  const changeWidgets = useCallback((change: (widgets: DashboardWidget[]) => DashboardWidget[]) => {
    const dash = selectedRef.current;
    if (!dash) return;
    setDashboards((prev) => prev?.map((d) => (d.id === dash.id ? { ...d, widgets: change(d.widgets) } : d)) ?? prev);
    save(dash.id, (base) => dashboardToDraft(base, change(base.widgets))).catch(showError);
  }, [save, showError]);

  const layoutWidget = useCallback((widgetId: string, layout: WidgetLayout) => {
    changeWidgets((widgets) => {
      const updated = widgets.map((w) => (w.id === widgetId ? { ...w, ...layout } : w));
      const target = updated.find((w) => w.id === widgetId);
      if (!target) return updated;
      const firstPage = selectedRef.current?.pages[0]?.id;
      const targetPage = target.page ?? firstPage;
      const pageWidgets = updated.filter((w) => (w.page ?? firstPage) === targetPage);
      if (!pageWidgets.some((w) => w.row_start != null)) return updated;
      const rects = resolveGrid(pageWidgets);
      const rect = rects.find((r) => r.id === widgetId);
      if (!rect) return updated;
      const settled = sortVisualOrder(placeWidget(rects, widgetId, rect.colStart, rect.rowStart));
      const byId = new Map(settled.map((r, idx) => [r.id, { col_start: r.colStart, row_start: r.rowStart, order: idx }]));
      const pageIds = new Set(byId.keys());
      const resolved = updated.map((w) => {
        const pos = byId.get(w.id);
        return pos ? { ...w, col_start: pos.col_start, row_start: pos.row_start } : w;
      });
      const sortedPage = resolved.filter((w) => pageIds.has(w.id)).sort((a, b) => byId.get(a.id)!.order - byId.get(b.id)!.order);
      let cursor = 0;
      return resolved.map((w) => (pageIds.has(w.id) ? sortedPage[cursor++] : w));
    });
  }, [changeWidgets]);

  const placeWidgets = useCallback((positions: Array<{ id: string; col_start: number; row_start: number }>) => {
    if (!positions.length) return;
    changeWidgets((widgets) => {
      const byId = new Map(positions.map((p, idx) => [p.id, { ...p, order: idx }]));
      const pageIds = new Set(byId.keys());
      const updated = widgets.map((w) => {
        const pos = byId.get(w.id);
        return pos ? { ...w, col_start: pos.col_start, row_start: pos.row_start } : w;
      });
      // Reorder the affected page's widgets into visual reading order while keeping other pages untouched.
      const sortedPage = updated.filter((w) => pageIds.has(w.id)).sort((a, b) => (byId.get(a.id)!.order - byId.get(b.id)!.order));
      let cursor = 0;
      return updated.map((w) => (pageIds.has(w.id) ? sortedPage[cursor++] : w));
    });
  }, [changeWidgets]);

  const compactPage = useCallback(() => {
    const dash = selectedRef.current;
    if (!dash) return;
    const firstPage = dash.pages[0]?.id;
    const currentPage = (dash.id && viewStates[dash.id]?.page) || firstPage;
    const pageWidgets = dash.widgets.filter((w) => (w.page ?? firstPage) === currentPage);
    if (!pageWidgets.length) return;
    // Reset manual heights on content-sized widgets (never charts/artifacts) so stretched cards shrink back to their content.
    const autoHeightKinds = new Set(["markdown", "text", "kpi", "table", "pivot"]);
    const normalized = pageWidgets.map((w) => (autoHeightKinds.has(w.spec.kind) ? { ...w, height: undefined } : w));
    const measured: Record<string, number> = {};
    for (const w of normalized) {
      const el = document.querySelector<HTMLElement>(`[data-odx-widget="${CSS.escape(w.id)}"]`);
      if (!el) continue;
      if (autoHeightKinds.has(w.spec.kind)) {
        const header = el.querySelector<HTMLElement>("[data-part='header']");
        const body = el.querySelector<HTMLElement>("[data-part='body']");
        const naturalH = (header?.offsetHeight ?? 0) + (body?.scrollHeight ?? 0);
        if (naturalH > 0) measured[w.id] = rowsForHeight(naturalH);
      } else {
        const h = el.getBoundingClientRect().height;
        if (h > 0) measured[w.id] = rowsForHeight(h);
      }
    }
    const compacted = sortVisualOrder(compactGrid(resolveGrid(normalized, measured)));
    const byId = new Map(compacted.map((r, idx) => [r.id, { col_start: r.colStart, col_span: r.colSpan, row_start: r.rowStart, order: idx }]));
    const pageIds = new Set(byId.keys());
    changeWidgets((widgets) => {
      const updated = widgets.map((w) => {
        const pos = byId.get(w.id);
        if (!pos) return w;
        return {
          ...w,
          col_start: pos.col_start,
          col_span: pos.col_span,
          row_start: pos.row_start,
          height: autoHeightKinds.has(w.spec.kind) ? undefined : w.height,
        };
      });
      const sortedPage = updated.filter((w) => pageIds.has(w.id)).sort((a, b) => byId.get(a.id)!.order - byId.get(b.id)!.order);
      let cursor = 0;
      return updated.map((w) => (pageIds.has(w.id) ? sortedPage[cursor++] : w));
    });
  }, [changeWidgets, viewStates]);

  // The copy goes right after the original and runs once the save lands (its updated_at reruns new widgets).
  const duplicateWidget = useCallback((widget: DashboardWidget) => {
    const copy = { ...widget, id: `w-${crypto.randomUUID().slice(0, 8)}`, title: t("dashboards.copyName", { name: widget.title }), col_start: undefined, row_start: undefined };
    changeWidgets((widgets) => {
      const at = widgets.findIndex((w) => w.id === widget.id);
      return at === -1 ? [...widgets, copy] : [...widgets.slice(0, at + 1), copy, ...widgets.slice(at + 1)];
    });
  }, [changeWidgets, t]);

  const duplicateDashboard = (d: Dashboard) => {
    const draft = dashboardToDraft(d);
    // A copied schedule would send every alert twice: the copy starts with it off.
    createDashboard({ ...draft, id: null, name: t("dashboards.copyName", { name: d.name }), schedule: draft.schedule && { ...draft.schedule, enabled: false } })
      .catch(showError);
  };

  const localPlugins = () => Promise.resolve().then(() => ipc.plugins()).catch(() => [] as Plugin[]);
  const exportDashboard = async (d: Dashboard) => {
    setError("");
    setExportNote("");
    try {
      const slug = d.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "dashboard";
      const path = await ipc.shellExport(`odx-dashboard-${slug}.json`, JSON.stringify(portableDashboard(d, envs, await localPlugins()), null, 2));
      setExportNote(t("views.exported", { path }));
    } catch (reason) {
      showError(reason);
    }
  };

  const handleImportFile = async (file: File | undefined) => {
    if (!file) return;
    setError("");
    setExportNote("");
    try {
      const text = await file.text();
      const draft = parseImportedDashboard(text, envs, await localPlugins());
      if (!draft) {
        setError(t("views.importInvalid", "Invalid dashboard JSON file."));
        return;
      }
      await createDashboard(draft);
    } catch (reason) {
      showError(reason);
    } finally {
      if (importInputRef.current) importInputRef.current.value = "";
    }
  };

  const handleSaveWidget = async (widget: DashboardWidget) => {
    const dash = selectedRef.current;
    if (!dash) return;
    await saveFromDialog(dash.id, (base) => dashboardToDraft(
      base,
      base.widgets.some((w) => w.id === widget.id) ? base.widgets.map((w) => (w.id === widget.id ? widget : w)) : [...base.widgets, widget],
    ));
    setEditingWidget(null);
    void runWidget(dash.id, widget, paramValuesRef.current);
  };

  const handleSaveSettings = async (draft: DashboardDraft) => {
    if (!draft.id) {
      await createDashboard(draft);
      return;
    }
    // Widgets as stored now (an agent may have changed them meanwhile), keeping only pages and filters that remain.
    await saveFromDialog(draft.id, (base) => ({ ...draft, widgets: keepReferences(base.widgets, draft.pages, draft.params) }));
  };

  // Errors surface in the confirm dialog, which stays open.
  const handleDeleteDashboard = async () => {
    if (!deletingDashboard) return;
    setBusyDelete(true);
    try {
      await ipc.deleteDashboard(deletingDashboard.id);
      setDeletingDashboard(null);
      setOpen(false);
      setSelectedId(null);
      setExportNote("");
      await load();
    } finally {
      setBusyDelete(false);
    }
  };

  const handleDeleteWidget = async () => {
    const dash = selectedRef.current;
    if (!dash || !deletingWidget) return;
    setBusyDelete(true);
    try {
      await save(dash.id, (base) => dashboardToDraft(base, base.widgets.filter((w) => w.id !== deletingWidget.id)));
      setDeletingWidget(null);
    } finally {
      setBusyDelete(false);
    }
  };

  const createFromTemplate = (tpl: DashboardTemplate) => {
    // Templates read the first environment; their widgets can be edited to read more.
    createDashboard(templateDraft(tpl, t, envs[0]?.id)).catch(showError);
  };

  // Only this page's widgets: a slow one elsewhere must not hold the button.
  const pageRunning = visibleWidgets.some((w) => current.running[w.id]);
  const gridPages = useMemo(() => [...shownPages].sort().flatMap((key) => {
    const [dashId, pageId] = key.split("\n");
    const d = dashboards?.find((x) => x.id === dashId);
    if (!d) return [];
    const first = d.pages[0]?.id;
    const resolvedPageId = pageId || first || "";
    return [{ key, pageId: resolvedPageId, dashboard: d, widgets: d.widgets.filter((w) => !pageId || (w.page ?? first) === pageId) }];
  }), [shownPages, dashboards]);

  return (
    <div className={focused ? "flex-1 min-h-0 grid grid-cols-1" : split} style={{ "--list-w": `${listWidth}px` } as CSSProperties}>
      <input
        ref={importInputRef}
        type="file"
        accept=".json,application/json"
        className="hidden"
        aria-label={t("views.importDashboard", "Import JSON")}
        onChange={(e) => void handleImportFile(e.target.files?.[0])}
      />
      {!focused && (<>
        <DashboardList
          dashboards={dashboards}
          selectedId={null}
          onOpen={(id) => { setSelectedId(id); setOpen(true); setExportNote(""); }}
          onNew={() => setEditingDashboard("new")}
          onTemplate={createFromTemplate}
          onRecentlyDeleted={() => setDeletedOpen(true)}
          onImport={() => importInputRef.current?.click()}
          onDuplicate={duplicateDashboard}
          onSettings={(d) => setEditingDashboard(d)}
          onDelete={(d) => setDeletingDashboard(d)}
          filter={filter}
          setFilter={setFilter}
          activeTag={activeTag}
          setActiveTag={setActiveTag}
        />
        <ListResizer width={listWidth} setWidth={setListWidth} label={t("navigation.views.title")} />
      </>)}

      <section className={detailPane}>
        {error && (
          <Banner tone="danger">
            <Icon name="alert" />
            <span className="grow">{formatAppError(error)}</span>
            <IconButton size="sm" aria-label={t("common.dismissError")} onClick={() => setError("")}><Icon name="x" /></IconButton>
          </Banner>
        )}
        {exportNote && (
          <Banner tone="ok" role="status">
            <Icon name="check" />
            <span className="grow">{exportNote}</span>
            <IconButton size="sm" aria-label={t("common.close")} onClick={() => setExportNote("")}><Icon name="x" /></IconButton>
          </Banner>
        )}

        {(!focused || !selected) && (
          <div className={cx(empty, "min-h-full")}>
            <div className={emptyIcon()}><Icon name="table" /></div>
            <h2 className="m-0 text-base font-semibold text-fg">{t("dashboards.selectOrCreate")}</h2>
            <p className="m-0 text-sm text-fg-3 max-w-[448px] text-center">{t("dashboards.selectHint")}</p>
            <div className="flex flex-wrap gap-2 justify-center mt-2">
              <Button variant="primary" onClick={() => setEditingDashboard("new")}>
                <Icon name="plus" /> {t("dashboards.newDashboard")}
              </Button>
              {DASHBOARD_TEMPLATES.map((tpl) => (
                <Button key={tpl.id} onClick={() => createFromTemplate(tpl)}>
                  {t(tpl.nameKey)}
                </Button>
              ))}
            </div>
          </div>
        )}
        {(focused || gridPages.length > 0) && (
          <div
            className={presentation && focused && selected
              ? "detail @container grid grid-cols-[minmax(0,1fr)] gap-3 content-start min-w-0 fixed inset-0 z-50 bg-bg overflow-auto p-6"
              : detailWide}
            hidden={!focused || !selected}
            role={presentation && focused && selected ? "region" : undefined}
            aria-label={presentation && focused && selected ? t("views.presentationMode", "Presentation mode") : undefined}
            data-testid={presentation && focused && selected ? "presentation-overlay" : undefined}
          >
            {focused && selected && (<>
            {presentation ? (
              <div className="flex items-center justify-between gap-3 pb-1 opacity-20 hover:opacity-100 focus-within:opacity-100 transition-opacity">
                <div className="min-w-0 flex items-center gap-2.5 flex-wrap">
                  <h2 className="m-0 text-lg font-semibold text-fg truncate">{selected.name}</h2>
                  {autoMinutes > 0 && (
                    <Chip>
                      <Icon name="clock" /> {t("dashboards.autoRefreshEvery", { count: autoMinutes })}
                    </Chip>
                  )}
                </div>
                <div className="flex items-center gap-1.5 shrink-0">
                  <Button
                    size="sm"
                    disabled={pageRunning || visibleWidgets.length === 0}
                    onClick={refreshPage}
                  >
                    <Icon name={pageRunning ? "spinner" : "refresh"} className={pageRunning ? "animate-spin" : undefined} />
                    {t("dashboards.refreshAll")}
                  </Button>
                  <Button size="sm" onClick={exitPresentation}>
                    <Icon name="x" /> {t("views.exitPresentation", "Exit presentation")}
                  </Button>
                </div>
              </div>
            ) : (
            <div className={detailHeader}>
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2 flex-wrap">
                  <IconButton size="sm" aria-label={t("common.back")} onClick={() => { setOpen(false); setSelectedId(null); setExportNote(""); }}>
                    <Icon name="arrow" className="rotate-180" />
                  </IconButton>
                  <h2 className="m-0 text-lg font-semibold text-fg truncate">{selected.name}</h2>
                  {editMode && <Chip tone="info"><Icon name="pencil" /> {t("dashboards.editingChip")}</Chip>}
                  {selected.tags.map((tag) => <Chip key={tag}>{tag}</Chip>)}
                  {selected.schedule?.enabled && (
                    <Chip tone={selected.schedule.last_runs.some((r) => r.triggered || r.error) ? "warn" : "ok"}>
                      <Icon name="clock" /> {t("views.scheduleActive")}
                    </Chip>
                  )}
                </div>
                {selected.description && (
                  <p className="m-0 mt-0.5 text-xs text-fg-3">{selected.description}</p>
                )}
              </div>

              <div className="flex items-center gap-1.5 flex-wrap shrink-0">
                {!editMode && lastUpdatedIso && (
                  <span
                    className="text-xs text-fg-3 tabular-nums mr-1"
                    data-tip={formatDateTime(new Date(lastUpdatedIso), { dateStyle: "short", timeStyle: "medium" })}
                  >
                    {t("dashboards.updatedAgo", { time: relativeTime(lastUpdatedIso, now) })}
                  </span>
                )}
                {!editMode && (
                  customRefresh !== null ? (
                    <form
                      className="inline-flex items-center gap-1"
                      onSubmit={(e) => {
                        e.preventDefault();
                        const parsed = Number.parseInt(customRefresh, 10);
                        if (Number.isFinite(parsed) && parsed >= 1) changeAutoRefresh(parsed);
                        setCustomRefresh(null);
                      }}
                    >
                      <input
                        type="number"
                        min={1}
                        max={MAX_AUTO_REFRESH_MINUTES}
                        step={1}
                        autoFocus
                        aria-label={t("dashboards.autoRefresh")}
                        className="w-16 h-7 px-2 border border-line-strong rounded-md bg-surface-2 text-fg text-sm tabular-nums focus:border-accent focus:outline-none"
                        value={customRefresh}
                        onChange={(e) => setCustomRefresh(e.target.value)}
                        onKeyDown={(e) => { if (e.key === "Escape") setCustomRefresh(null); }}
                      />
                      <span className="text-xs text-fg-3">min</span>
                      <Button size="sm" variant="primary" type="submit">{t("common.save")}</Button>
                      <Button size="sm" type="button" onClick={() => setCustomRefresh(null)}>{t("common.cancel")}</Button>
                    </form>
                  ) : (
                    <Select<string>
                      className="w-auto"
                      label={t("dashboards.autoRefresh")}
                      value={String(autoMinutes)}
                      options={autoRefreshOptions}
                      onChange={(value) => {
                        if (value === "custom") setCustomRefresh(String(autoMinutes || 10));
                        else changeAutoRefresh(Number(value));
                      }}
                    />
                  )
                )}
                <Button
                  variant={editMode ? undefined : "primary"}
                  disabled={pageRunning || visibleWidgets.length === 0}
                  onClick={refreshPage}
                >
                  <Icon name={pageRunning ? "spinner" : "refresh"} className={pageRunning ? "animate-spin" : undefined} />
                  {t("dashboards.refreshAll")}
                </Button>
                {editMode && (
                  <Button onClick={() => setEditingWidget("new")}>
                    <Icon name="plus" /> {t("dashboards.addWidget")}
                  </Button>
                )}
                {editMode && visibleWidgets.length > 1 && (
                  <Button variant="ghost" onClick={compactPage}>
                    <Icon name="rows" /> {t("dashboards.compact")}
                  </Button>
                )}
                {editMode && (
                  <Button variant="ghost" onClick={cancelEdit}>
                    <Icon name="x" /> {t("common.cancel")}
                  </Button>
                )}
                <Button variant={editMode ? "primary" : undefined} onClick={editMode ? finishEdit : enterEdit}>
                  <Icon name={editMode ? "tick" : "pencil"} /> {editMode ? t("dashboards.doneEditing") : t("dashboards.edit")}
                </Button>
                <MoreMenu
                  label={t("views.dashboardActions")}
                  items={[
                    { label: t("dashboards.editDashboard"), icon: "settings", run: () => setEditingDashboard(selected) },
                    { label: t("dashboards.history"), icon: "clock", run: () => setHistoryOpen(true) },
                    { label: t("dashboards.duplicateDashboard"), icon: "copy", run: () => duplicateDashboard(selected) },
                    null,
                    { label: t("views.presentationMode", "Presentation mode"), icon: "monitor", run: enterPresentation },
                    { label: t("views.exportDashboard"), icon: "external", run: () => void exportDashboard(selected) },
                    { label: t("views.printDashboard"), icon: "monitor", run: () => window.print() },
                    null,
                    { label: t("common.delete"), icon: "trash", danger: true, run: () => setDeletingDashboard(selected) },
                  ]}
                />
              </div>
            </div>
            )}

            {(selected.params.length > 0 || pages.length > 1) && (
              <div className="flex flex-col gap-2 mb-3">
                {pages.length > 1 && (
                  <div className="flex items-center gap-1 flex-wrap border-b border-line" role="tablist" aria-label={t("dashboards.pages")}>
                    {pages.map((p, idx) => {
                      const activeTab = p.id === page;
                      return (
                        <button
                          key={p.id}
                          id={`tab-${selected.id}-${p.id}`}
                          type="button"
                          role="tab"
                          aria-selected={activeTab}
                          aria-controls={`tabpanel-${selected.id}-${p.id}`}
                          tabIndex={activeTab ? 0 : -1}
                          className={cx(
                            "px-3 py-1.5 text-xs border-0 border-b-2 -mb-px bg-transparent cursor-pointer",
                            activeTab ? "border-accent text-fg font-semibold" : "border-transparent text-fg-3 hover:text-fg",
                          )}
                          onClick={() => updateView(() => ({ page: p.id }))}
                          onKeyDown={(e) => {
                            let nextIndex = -1;
                            if (e.key === "ArrowRight") nextIndex = (idx + 1) % pages.length;
                            else if (e.key === "ArrowLeft") nextIndex = (idx - 1 + pages.length) % pages.length;
                            else if (e.key === "Home") nextIndex = 0;
                            else if (e.key === "End") nextIndex = pages.length - 1;
                            if (nextIndex < 0) return;
                            e.preventDefault();
                            const target = pages[nextIndex];
                            updateView(() => ({ page: target.id }));
                            const tabs = e.currentTarget.parentElement?.querySelectorAll<HTMLElement>('[role="tab"]');
                            tabs?.[nextIndex]?.focus();
                          }}
                        >
                          {p.title}
                        </button>
                      );
                    })}
                  </div>
                )}
                {selected.params.length > 0 && (
                  <FilterBar key={selected.id} dashboardId={selected.id} params={selected.params} values={paramValues} clickedLabels={clickedLabels} onChange={(params) => updateView(() => ({ params }))} />
                )}
              </div>
            )}

            {selected.widgets.length === 0 && (
              <div className="flex flex-col items-center justify-center gap-2 py-16 border border-dashed border-line rounded-md bg-surface-2/30">
                <p className="m-0 text-sm font-medium text-fg-2">{t("dashboards.noWidgets")}</p>
                <p className="m-0 text-xs text-fg-3 text-center max-w-[448px]">{t("dashboards.noWidgetsHint")}</p>
                <Button variant="primary" className="mt-2" onClick={() => { updateView(() => ({ editing: true })); setEditingWidget("new"); }}>
                  <Icon name="plus" /> {t("dashboards.addWidget")}
                </Button>
              </div>
            )}
            </>)}
            {gridPages.map(({ key, pageId, dashboard, widgets }) => {
              const onScreen = key === currentKey;
              const of = runs.of(dashboard.id);
              const hasTabs = dashboard.pages.length > 1 && pageId;
              return (
                <div
                  key={key}
                  hidden={!onScreen}
                  role={hasTabs ? "tabpanel" : undefined}
                  id={hasTabs ? `tabpanel-${dashboard.id}-${pageId}` : undefined}
                >
                  <PageVisibleProvider value={onScreen && pageVisible}>
                    <DashboardGrid
                      dashboardId={dashboard.id}
                      widgets={widgets}
                      results={of.results}
                      running={of.running}
                      envs={envs}
                      params={dashboard.params}
                      paramValues={viewStates[dashboard.id]?.params}
                      onRefresh={refreshWidget}
                      onEdit={setEditingWidget}
                      onDelete={setDeletingWidget}
                      onDuplicate={duplicateWidget}
                      onLayout={layoutWidget}
                      onPlace={placeWidgets}
                      openInShell={openInShell}
                      onAction={applyAction}
                      onLoadMore={loadMoreRows}
                      editable={onScreen && editMode && !presentation}
                    />
                  </PageVisibleProvider>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {historyOpen && selected && (
        <HistoryDialog
          dashboard={selected}
          onRestored={() => {
            runs.forget(selected.id);
            setHistoryOpen(false);
            void load();
          }}
          onClose={() => setHistoryOpen(false)}
        />
      )}

      {deletedOpen && (
        <HistoryDialog
          deleted
          onRestored={(id) => {
            setDeletedOpen(false);
            setSelectedId(id);
            setOpen(true);
            void load();
          }}
          onClose={() => setDeletedOpen(false)}
        />
      )}

      {editingDashboard !== null && (
        <DashboardSettingsDialog
          initial={editingDashboard === "new" ? null : editingDashboard}
          envs={envs}
          onSave={handleSaveSettings}
          onClose={() => setEditingDashboard(null)}
        />
      )}

      {editingWidget !== null && selected && (
        <WidgetEditorDialog
          initial={editingWidget === "new" ? null : editingWidget}
          envs={envs}
          pages={selected.pages}
          params={selected.params}
          defaultPage={page ?? undefined}
          onSave={handleSaveWidget}
          onClose={() => setEditingWidget(null)}
        />
      )}

      {deletingDashboard && (
        <ConfirmDialog
          open
          title={t("dashboards.deleteTitle")}
          description={t("dashboards.deleteBody", { name: deletingDashboard.name })}
          confirmLabel={t("common.delete")}
          destructive
          busy={busyDelete}
          onConfirm={handleDeleteDashboard}
          onOpenChange={(open) => { if (!open) setDeletingDashboard(null); }}
        />
      )}

      {deletingWidget && (
        <ConfirmDialog
          open
          title={t("dashboards.deleteWidgetTitle")}
          description={t("dashboards.deleteWidgetBody", { name: deletingWidget.title })}
          confirmLabel={t("common.delete")}
          destructive
          busy={busyDelete}
          onConfirm={handleDeleteWidget}
          onOpenChange={(open) => { if (!open) setDeletingWidget(null); }}
        />
      )}
    </div>
  );
}

export default memo(ViewsPage);
