import { memo, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import {
  ipc,
  type Dashboard,
  type DashboardDraft,
  type DashboardWidget,
  type Environment,
  type SavedViewDraft,
  type WidgetAction,
} from "./ipc";
import { Icon } from "./Icon";
import { ListResizer, useListWidth } from "./ListResizer";
import { ConfirmDialog } from "./ConfirmDialog";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { PageVisibleProvider, usePageVisible } from "./pageVisibility";
import Select from "./Select";
import { readPref, writePref } from "./prefs";
import type { WidgetLayout } from "./dashboards/WidgetCard";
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
const AUTO_REFRESH_MINUTES = [0, 1, 5, 15] as const;
const autoRefreshKey = (id: string) => `odx.dashboards.autoRefresh.${id}`;
const storedAutoRefresh = (id: string) => readPref(autoRefreshKey(id), (raw) => Number(raw) || undefined, 0);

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

/** Filter values, open page and edit mode of one dashboard. */
type DashboardView = { dashboardId: string | null; params: ParamValues; page: string | null; editing: boolean };
const freshView = (dashboardId: string | null): DashboardView => ({ dashboardId, params: {}, page: null, editing: false });

function ViewsPage({
  envs,
  openInShell,
  initialDraft,
  onDraftConsumed,
  listed,
}: {
  envs: Environment[];
  openInShell?: (env: string, command: string) => void;
  initialDraft?: SavedViewDraft | null;
  onDraftConsumed?: () => void;
  /** The list App loads on every views-changed (for the sidebar's alert count), shared so it is fetched once. */
  listed?: Dashboard[] | null;
}) {
  const { t } = useTranslation();
  const [listWidth, setListWidth] = useListWidth("odx.views.listWidth");
  const [dashboards, setDashboards] = useState<Dashboard[] | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [activeTag, setActiveTag] = useState<string | null>(null);
  const [error, setError] = useState<ErrorState>("");
  const showError = useCallback((reason: unknown) => setError(normalizeAppError(reason)), []);

  const [editingDashboard, setEditingDashboard] = useState<Dashboard | null | "new">(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [deletedOpen, setDeletedOpen] = useState(false);
  const [editingWidget, setEditingWidget] = useState<DashboardWidget | null | "new">(null);
  const [deletingDashboard, setDeletingDashboard] = useState<Dashboard | null>(null);
  const [deletingWidget, setDeletingWidget] = useState<DashboardWidget | null>(null);
  const [busyDelete, setBusyDelete] = useState(false);

  const selectedIdRef = useRef(selectedId);
  selectedIdRef.current = selectedId;
  // Switching dashboards shows the new one's defaults in the same render, so its widgets never run with the old filters.
  const [viewState, setViewState] = useState<DashboardView>(() => freshView(selectedId));
  const view = viewState.dashboardId === selectedId ? viewState : freshView(selectedId);
  const updateView = useCallback((patch: (v: DashboardView) => Partial<DashboardView>) => setViewState((prev) => {
    const base = prev.dashboardId === selectedIdRef.current ? prev : freshView(selectedIdRef.current);
    return { ...base, ...patch(base) };
  }), []);
  const paramValues = view.params;
  const paramValuesRef = useRef(paramValues);
  paramValuesRef.current = paramValues;
  const editMode = view.editing;
  // An opened dashboard takes the whole width; the list comes back with "Back".
  const [open, setOpen] = useState(false);
  const pageVisible = usePageVisible();

  // The last version the store confirmed for each dashboard: saves build on it and send its updated_at.
  const confirmed = useRef<Record<string, Dashboard>>({});
  const saveQueue = useRef<Promise<unknown>>(Promise.resolve());
  const savesPending = useRef(0);
  const savesDone = useRef(0);

  const apply = useCallback((all: Dashboard[]) => {
    const merged = mergeDashboards(confirmed.current, all);
    setDashboards((prev) => (prev && prev.length === merged.length && merged.every((d, i) => d === prev[i]) ? prev : merged));
    setSelectedId((prev) => (prev && merged.some((d) => d.id === prev) ? prev : (merged[0]?.id ?? null)));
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
          environment_ids: [],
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
    editBase.current = selectedRef.current?.updated_at;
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

  // Auto-refresh, per dashboard on this device; it pauses while the page or the window is hidden.
  const [autoRefresh, setAutoRefresh] = useState<Record<string, number>>({});
  const autoMinutes = selected ? (autoRefresh[selected.id] ?? storedAutoRefresh(selected.id)) : 0;
  const changeAutoRefresh = (minutes: number) => {
    if (!selected) return;
    setAutoRefresh((prev) => ({ ...prev, [selected.id]: minutes }));
    writePref(autoRefreshKey(selected.id), String(minutes));
  };
  useEffect(() => {
    if (!autoMinutes || !focused || !pageVisible) return;
    const timer = window.setInterval(() => { if (!document.hidden) refreshPageRef.current(); }, autoMinutes * 60_000);
    return () => window.clearInterval(timer);
  }, [autoMinutes, focused, pageVisible, selected?.id]);

  const [clickedLabels, setClickedLabels] = useState<Record<string, string>>({});
  const applyAction = useCallback((action: WidgetAction, value: unknown, label?: string) => {
    if (label !== undefined && value !== null && value !== undefined) setClickedLabels((prev) => ({ ...prev, [String(value)]: label }));
    if (action.kind === "set_param") {
      updateView((v) => ({ params: { ...v.params, [action.param]: value }, page: action.page ?? v.page }));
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

  /** Shows a widget change at once and saves it; a failed save is taken back by the reload. */
  const changeWidgets = useCallback((change: (widgets: DashboardWidget[]) => DashboardWidget[]) => {
    const dash = selectedRef.current;
    if (!dash) return;
    setDashboards((prev) => prev?.map((d) => (d.id === dash.id ? { ...d, widgets: change(d.widgets) } : d)) ?? prev);
    save(dash.id, (base) => dashboardToDraft(base, change(base.widgets))).catch(showError);
  }, [save, showError]);

  const layoutWidget = useCallback((widgetId: string, layout: WidgetLayout) => {
    changeWidgets((widgets) => widgets.map((w) => (w.id === widgetId ? { ...w, ...layout } : w)));
  }, [changeWidgets]);

  const moveWidget = useCallback((activeId: string, overId: string) => {
    changeWidgets((widgets) => {
      const from = widgets.findIndex((w) => w.id === activeId);
      const to = widgets.findIndex((w) => w.id === overId);
      if (from === -1 || to === -1) return widgets;
      const next = [...widgets];
      next.splice(to, 0, ...next.splice(from, 1));
      return next;
    });
  }, [changeWidgets]);

  // The copy goes right after the original and runs once the save lands (its updated_at reruns new widgets).
  const duplicateWidget = useCallback((widget: DashboardWidget) => {
    const copy = { ...widget, id: `w-${crypto.randomUUID().slice(0, 8)}`, title: t("dashboards.copyName", { name: widget.title }), col_start: undefined };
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
    return [{ key, dashboard: d, widgets: d.widgets.filter((w) => !pageId || (w.page ?? first) === pageId) }];
  }), [shownPages, dashboards]);

  return (
    <div className={focused ? "flex-1 min-h-0 grid grid-cols-1" : split} style={{ "--list-w": `${listWidth}px` } as CSSProperties}>
      {!focused && (<>
        <DashboardList
          dashboards={dashboards}
          selectedId={selectedId}
          onOpen={(id) => { setSelectedId(id); setOpen(true); }}
          onNew={() => setEditingDashboard("new")}
          onTemplate={createFromTemplate}
          onRecentlyDeleted={() => setDeletedOpen(true)}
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

        {(!focused || !selected) && (
          <div className={empty}>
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
          <div className={detailWide} hidden={!focused || !selected}>
            {focused && selected && (<>
            <div className={detailHeader}>
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2 flex-wrap">
                  <IconButton size="sm" aria-label={t("common.back")} onClick={() => setOpen(false)}>
                    <Icon name="arrow" className="rotate-180" />
                  </IconButton>
                  <h2 className="m-0 text-lg font-semibold text-fg truncate">{selected.name}</h2>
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
                <Select<string>
                  className="w-[150px]"
                  label={t("dashboards.autoRefresh")}
                  value={String(autoMinutes)}
                  options={AUTO_REFRESH_MINUTES.map((m) => ({ value: String(m), label: m ? t("dashboards.autoRefreshEvery", { count: m }) : t("dashboards.autoRefreshOff") }))}
                  onChange={(value) => changeAutoRefresh(Number(value))}
                />
                <Button
                  variant="primary"
                  disabled={pageRunning || visibleWidgets.length === 0}
                  onClick={refreshPage}
                >
                  <Icon name={pageRunning ? "spinner" : "refresh"} className={pageRunning ? "animate-spin" : undefined} />
                  {t("dashboards.refreshAll")}
                </Button>
                {editMode && (
                  <>
                    <Button onClick={() => setEditingWidget("new")}>
                      <Icon name="plus" /> {t("dashboards.addWidget")}
                    </Button>
                    <IconButton aria-label={t("dashboards.history")} onClick={() => setHistoryOpen(true)}>
                      <Icon name="clock" />
                    </IconButton>
                    <IconButton aria-label={t("dashboards.duplicateDashboard")} title={t("dashboards.duplicateDashboard")} onClick={() => duplicateDashboard(selected)}>
                      <Icon name="copy" />
                    </IconButton>
                    <IconButton
                      aria-label={t("dashboards.editDashboard")}
                      onClick={() => setEditingDashboard(selected)}
                    >
                      <Icon name="settings" />
                    </IconButton>
                    <IconButton
                      aria-label={t("common.delete")}
                      onClick={() => setDeletingDashboard(selected)}
                    >
                      <Icon name="trash" />
                    </IconButton>
                  </>
                )}
                <Button variant={editMode ? "primary" : undefined} aria-pressed={editMode} onClick={() => updateView((v) => ({ editing: !v.editing }))}>
                  <Icon name={editMode ? "check" : "pencil"} /> {editMode ? t("dashboards.doneEditing") : t("dashboards.edit")}
                </Button>
              </div>
            </div>

            {(selected.params.length > 0 || pages.length > 1) && (
              <div className="flex flex-col gap-2 mb-3">
                {pages.length > 1 && (
                  <div className="flex items-center gap-1 flex-wrap border-b border-line" role="tablist" aria-label={t("dashboards.pages")}>
                    {pages.map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        role="tab"
                        aria-selected={p.id === page}
                        className={cx(
                          "px-3 py-1.5 text-xs border-0 border-b-2 -mb-px bg-transparent cursor-pointer",
                          p.id === page ? "border-accent text-fg font-semibold" : "border-transparent text-fg-3 hover:text-fg",
                        )}
                        onClick={() => updateView(() => ({ page: p.id }))}
                      >
                        {p.title}
                      </button>
                    ))}
                  </div>
                )}
                {selected.params.length > 0 && (
                  <FilterBar dashboardId={selected.id} params={selected.params} values={paramValues} clickedLabels={clickedLabels} onChange={(params) => updateView(() => ({ params }))} />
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
            {gridPages.map(({ key, dashboard, widgets }) => {
              const onScreen = key === currentKey;
              const of = runs.of(dashboard.id);
              return (
                <div key={key} hidden={!onScreen}>
                  <PageVisibleProvider value={onScreen && pageVisible}>
                    <DashboardGrid
                      dashboardId={dashboard.id}
                      widgets={widgets}
                      results={of.results}
                      running={of.running}
                      envs={envs}
                      onRefresh={refreshWidget}
                      onEdit={setEditingWidget}
                      onDelete={setDeletingWidget}
                      onDuplicate={duplicateWidget}
                      onLayout={layoutWidget}
                      onMove={moveWidget}
                      openInShell={openInShell}
                      onAction={applyAction}
                      onLoadMore={loadMoreRows}
                      editable={onScreen && editMode}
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
            runs.forget();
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
