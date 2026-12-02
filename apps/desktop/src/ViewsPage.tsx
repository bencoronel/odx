import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { listen } from "@tauri-apps/api/event";
import { DndContext, KeyboardSensor, PointerSensor, closestCenter, useSensor, useSensors, type DragEndEvent } from "@dnd-kit/core";
import { SortableContext, arrayMove, rectSortingStrategy, sortableKeyboardCoordinates } from "@dnd-kit/sortable";
import { useTranslation } from "react-i18next";
import {
  ipc,
  type Dashboard,
  type DashboardDraft,
  type DashboardWidget,
  type Environment,
  type SavedViewDraft,
  type WidgetAction,
  type WidgetRunResult,
} from "./ipc";
import { Icon } from "./Icon";
import SearchField from "./SearchField";
import { ListResizer, useListWidth } from "./ListResizer";
import { ConfirmDialog } from "./ConfirmDialog";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { useOnShow } from "./pageVisibility";
import { WidgetCard, type WidgetLayout } from "./dashboards/WidgetCard";
import { WidgetEditorDialog } from "./dashboards/WidgetEditorDialog";
import { DashboardSettingsDialog } from "./dashboards/DashboardSettingsDialog";
import { HistoryDialog } from "./dashboards/HistoryDialog";
import { FilterBar, type ParamValues } from "./dashboards/FilterBar";
import {
  Banner,
  Button,
  Chip,
  IconButton,
  StatusDot,
  cx,
  detail,
  detailHeader,
  detailPane,
  empty,
  emptyIcon,
  envList,
  envListText,
  listEmpty,
  listEmptyIcon,
  listPane,
  listToolbar,
  split,
} from "./ui";

type DashboardTemplate = {
  id: string;
  nameKey: "dashboards.templates.health" | "dashboards.templates.invoicing";
  descKey: "dashboards.templates.healthDesc" | "dashboards.templates.invoicingDesc";
  tags: string[];
  widgets: DashboardWidget[];
};

const DASHBOARD_TEMPLATES: DashboardTemplate[] = [
  {
    id: "instance-health",
    nameKey: "dashboards.templates.health",
    descKey: "dashboards.templates.healthDesc",
    tags: ["ops"],
    widgets: [
      {
        id: "kpi-failed-mail",
        title: "Failed emails (7d)",
        description: "mail.mail in exception",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "mail.mail",
          domain: [["state", "=", "exception"], ["date", ">=", "{{days_ago:7}}"]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
          warn_above: 0,
          err_above: 10,
        },
      },
      {
        id: "kpi-overdue-crons",
        title: "Overdue crons",
        description: "Active crons behind schedule",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "ir.cron",
          domain: [["active", "=", true], ["nextcall", "<", "{{hours_ago:1}}"]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
          warn_above: 0,
          err_above: 3,
        },
      },
      {
        id: "kpi-pending-modules",
        title: "Pending modules",
        description: "Modules waiting upgrade/install",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "ir.module.module",
          domain: [["state", "in", ["to upgrade", "to install", "to remove"]]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
          warn_above: 0,
        },
      },
      {
        id: "tbl-failed-mail",
        title: "Recent failed emails",
        description: "Last 50 outgoing emails with errors",
        col_span: 12,
        environment_ids: [],
        spec: {
          kind: "table",
          model: "mail.mail",
          domain: [["state", "=", "exception"], ["date", ">=", "{{days_ago:7}}"]],
          fields: ["id", "subject", "email_to", "state", "date"],
          order: "date desc",
          limit: 50,
        },
      },
    ],
  },
  {
    id: "invoicing-overview",
    nameKey: "dashboards.templates.invoicing",
    descKey: "dashboards.templates.invoicingDesc",
    tags: ["finance"],
    widgets: [
      {
        id: "kpi-draft-inv",
        title: "Draft invoices",
        description: "Customer invoices in draft",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "account.move",
          domain: [["state", "=", "draft"], ["move_type", "in", ["out_invoice", "out_refund"]]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
        },
      },
      {
        id: "kpi-posted-30d",
        title: "Invoiced (30d)",
        description: "Posted customer invoices",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["invoice_date", ">=", "{{days_ago:30}}"]],
          aggregate: { kind: "sum", field: "amount_total" },
          format: "currency",
          suffix: "",
        },
      },
      {
        id: "kpi-unpaid",
        title: "Unpaid invoices",
        description: "Posted invoices not paid",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["payment_state", "in", ["not_paid", "partial"]]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
        },
      },
      {
        id: "chart-monthly",
        title: "Invoicing by month",
        description: "Sum of amount_total grouped by invoice_date:month",
        col_span: 6,
        environment_ids: [],
        spec: {
          kind: "chart",
          chart_type: "bar",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["invoice_date", ">=", "{{days_ago:365}}"]],
          groupby: "invoice_date:month",
          measure: { kind: "sum", field: "amount_total" },
          limit: 12,
        },
      },
      {
        id: "chart-payment-state",
        title: "Invoices by payment state",
        description: "Distribution of posted customer invoices",
        col_span: 6,
        environment_ids: [],
        spec: {
          kind: "chart",
          chart_type: "donut",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["invoice_date", ">=", "{{days_ago:90}}"]],
          groupby: "payment_state",
          measure: { kind: "count" },
          limit: 12,
        },
      },
      {
        id: "tbl-draft-old",
        title: "Old draft invoices (>7d)",
        description: "Draft invoices created more than 7 days ago",
        col_span: 12,
        environment_ids: [],
        spec: {
          kind: "table",
          model: "account.move",
          domain: [["state", "=", "draft"], ["move_type", "in", ["out_invoice", "out_refund"]], ["create_date", "<=", "{{days_ago:7}}"]],
          fields: ["id", "name", "partner_id", "amount_total", "create_date"],
          order: "create_date asc",
          limit: 50,
        },
      },
    ],
  },
];

// Dashboards use the whole width; other detail panes keep their reading width.
const dashboardDetail = detail.replace("max-w-[760px]", "max-w-none");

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

function ViewsPage({
  envs,
  openInShell,
  initialDraft,
  onDraftConsumed,
}: {
  envs: Environment[];
  openInShell?: (env: string, command: string) => void;
  initialDraft?: SavedViewDraft | null;
  onDraftConsumed?: () => void;
}) {
  const { t } = useTranslation();
  const [listWidth, setListWidth] = useListWidth("odx.views.listWidth");
  const [dashboards, setDashboards] = useState<Dashboard[] | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [activeTag, setActiveTag] = useState<string | null>(null);
  const [error, setError] = useState<ErrorState>("");

  const [widgetResults, setWidgetResults] = useState<Record<string, WidgetRunResult>>({});
  const [runningWidgets, setRunningWidgets] = useState<Record<string, boolean>>({});

  const [editingDashboard, setEditingDashboard] = useState<Dashboard | null | "new">(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [editingWidget, setEditingWidget] = useState<DashboardWidget | null | "new">(null);
  const [deletingDashboard, setDeletingDashboard] = useState<Dashboard | null>(null);
  const [deletingWidget, setDeletingWidget] = useState<DashboardWidget | null>(null);
  const [busyDelete, setBusyDelete] = useState(false);

  const searchRef = useRef<HTMLInputElement>(null);
  // Widget ids repeat across dashboards (migrated views all use "main"): drop results of a dashboard no longer shown.
  const selectedIdRef = useRef(selectedId);
  selectedIdRef.current = selectedId;
  // Filter values and the open page of the dashboard on screen.
  const [paramValues, setParamValues] = useState<ParamValues>({});
  const paramValuesRef = useRef(paramValues);
  paramValuesRef.current = paramValues;
  const [activePage, setActivePage] = useState<string | null>(null);
  // Dashboards open to read; Edit shows the controls that change them.
  const [editMode, setEditMode] = useState(false);
  // The filter values each widget last ran with, so a page shows fresh data without rerunning the rest.
  const ranWith = useRef<Record<string, string>>({});
  // An opened dashboard takes the whole width; the list comes back with "Back".
  const [open, setOpen] = useState(false);

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );

  const load = useCallback(() => {
    return ipc.dashboards().then(
      (all) => {
        const sorted = [...all].sort((a, b) => a.name.localeCompare(b.name));
        setDashboards(sorted);
        setSelectedId((prev) => (prev && sorted.some((d) => d.id === prev) ? prev : (sorted[0]?.id ?? null)));
      },
      (reason) => setError(normalizeAppError(reason)),
    );
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useOnShow(() => {
    void load();
  });

  useEffect(() => {
    const unlisten = listen("views-changed", () => void load());
    return () => {
      void unlisten.then((fn) => fn(), () => undefined);
    };
  }, [load]);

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
    void ipc.saveDashboard(draft).then(
      (saved) => {
        setSelectedId(saved.id);
        setOpen(true);
        void load();
      },
      (reason) => setError(normalizeAppError(reason)),
    );
  }, [initialDraft, onDraftConsumed, load]);

  const selected = useMemo(
    () => (dashboards ?? []).find((d) => d.id === selectedId) ?? null,
    [dashboards, selectedId],
  );

  useEffect(() => {
    setWidgetResults({});
    setRunningWidgets({});
    setParamValues({});
    setActivePage(null);
    setEditMode(false);
    ranWith.current = {};
  }, [selected?.id]);

  const pages = selected?.pages ?? [];
  const page = pages.find((p) => p.id === activePage)?.id ?? pages[0]?.id ?? null;
  // A widget without a page sits on the first one.
  const visibleWidgets = useMemo(
    () => (selected?.widgets ?? []).filter((w) => !page || (w.page ?? pages[0]?.id) === page),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [selected, page],
  );

  const allTags = useMemo(() => {
    const set = new Set<string>();
    for (const d of dashboards ?? []) {
      for (const tag of d.tags) set.add(tag);
    }
    return [...set].sort((a, b) => a.localeCompare(b));
  }, [dashboards]);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return (dashboards ?? []).filter((d) => {
      if (activeTag && !d.tags.some((t) => t.toLowerCase() === activeTag.toLowerCase())) return false;
      if (!q) return true;
      return (
        d.name.toLowerCase().includes(q) ||
        d.description.toLowerCase().includes(q) ||
        d.tags.some((t) => t.toLowerCase().includes(q))
      );
    });
  }, [dashboards, filter, activeTag]);

  // Each widget reads its own environments; the dashboard has none.
  const runWidget = useCallback(async (dash: Dashboard, widget: DashboardWidget) => {
    if (widget.spec.kind === "markdown") return;
    const params = paramValuesRef.current;
    ranWith.current[widget.id] = JSON.stringify(params);
    setRunningWidgets((prev) => ({ ...prev, [widget.id]: true }));
    try {
      const res = await ipc.runDashboardWidget(dash.id, widget.id, params);
      if (selectedIdRef.current !== dash.id) return;
      setWidgetResults((prev) => ({ ...prev, [widget.id]: res }));
    } catch (reason) {
      if (selectedIdRef.current !== dash.id) return;
      setWidgetResults((prev) => ({
        ...prev,
        [widget.id]: {
          widget_id: widget.id,
          environments: [],
          error: formatAppError(normalizeAppError(reason)),
          duration_ms: 0,
          at: new Date().toISOString(),
        },
      }));
    } finally {
      setRunningWidgets((prev) => ({ ...prev, [widget.id]: false }));
    }
  }, []);

  const runAllWidgets = useCallback(
    async (dash: Dashboard, widgets = dash.widgets) => {
      const runnable = widgets.filter((w) => w.spec.kind !== "markdown");
      await Promise.all(runnable.map((w) => runWidget(dash, w)));
    },
    [runWidget],
  );

  // Opening a dashboard, a page or new filter values loads the widgets on screen that have not run with them.
  const paramsKey = JSON.stringify(paramValues);
  useEffect(() => {
    if (!open || !selected) return;
    const stale = visibleWidgets.filter((w) => ranWith.current[w.id] !== paramsKey);
    if (stale.length > 0) void runAllWidgets(selected, stale);
    // A restore clears ranWith, so updated_at then reruns the widgets on screen.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, selected?.id, selected?.updated_at, page, paramsKey]);

  const applyAction = useCallback((action: WidgetAction, value: unknown) => {
    if (action.kind === "set_param") {
      setParamValues((prev) => ({ ...prev, [action.param]: value }));
      if (action.page) setActivePage(action.page);
    } else if (action.kind === "open_page") {
      setActivePage(action.page);
    }
  }, []);

  const persistDashboard = async (draft: DashboardDraft) => {
    try {
      const saved = await ipc.saveDashboard(draft);
      setSelectedId(saved.id);
        setOpen(true);
      await load();
    } catch (reason) {
      setError(normalizeAppError(reason));
      throw reason;
    }
  };

  const handleSaveWidget = async (widget: DashboardWidget) => {
    if (!selected) return;
    const exists = selected.widgets.some((w) => w.id === widget.id);
    const nextWidgets = exists
      ? selected.widgets.map((w) => (w.id === widget.id ? widget : w))
      : [...selected.widgets, widget];
    await persistDashboard(dashboardToDraft(selected, nextWidgets));
    setEditingWidget(null);
    if (widget.spec.kind !== "markdown") {
      const updated: Dashboard = { ...selected, widgets: nextWidgets };
      void runWidget(updated, widget);
    }
  };

  const handleLayoutWidget = async (widgetId: string, layout: WidgetLayout) => {
    if (!selected) return;
    const nextWidgets = selected.widgets.map((w) => (w.id === widgetId ? { ...w, ...layout } : w));
    await persistDashboard(dashboardToDraft(selected, nextWidgets));
  };

  const handleDragEnd = async (event: DragEndEvent) => {
    if (!selected || !event.over || event.active.id === event.over.id) return;
    const oldIdx = selected.widgets.findIndex((w) => w.id === event.active.id);
    const newIdx = selected.widgets.findIndex((w) => w.id === event.over?.id);
    if (oldIdx === -1 || newIdx === -1) return;
    const reordered = arrayMove(selected.widgets, oldIdx, newIdx);
    setDashboards((prev) =>
      prev ? prev.map((d) => (d.id === selected.id ? { ...d, widgets: reordered } : d)) : prev,
    );
    await persistDashboard(dashboardToDraft(selected, reordered));
  };

  const handleDeleteDashboard = async () => {
    if (!deletingDashboard) return;
    setBusyDelete(true);
    try {
      await ipc.deleteDashboard(deletingDashboard.id);
      setDeletingDashboard(null);
      setOpen(false);
      await load();
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally {
      setBusyDelete(false);
    }
  };

  const handleDeleteWidget = async () => {
    if (!selected || !deletingWidget) return;
    setBusyDelete(true);
    try {
      const nextWidgets = selected.widgets.filter((w) => w.id !== deletingWidget.id);
      await persistDashboard(dashboardToDraft(selected, nextWidgets));
      setDeletingWidget(null);
    } finally {
      setBusyDelete(false);
    }
  };

  const createFromTemplate = async (tpl: DashboardTemplate) => {
    await persistDashboard({
      id: null,
      name: t(tpl.nameKey),
      description: t(tpl.descKey),
      tags: tpl.tags,
      // Templates read the first environment; their widgets can be edited to read more.
      widgets: tpl.widgets.map((w) => ({ ...w, environment_ids: envs[0] ? [envs[0].id] : [] })),
      pages: [],
      params: [],
      schedule: null,
      monitor_widget_id: tpl.widgets[0]?.id ?? null,
    });
  };

  const anyRunning = Object.values(runningWidgets).some(Boolean);
  const focused = open && selected !== null;

  return (
    <div className={focused ? "flex-1 min-h-0 grid grid-cols-1" : split} style={{ "--list-w": `${listWidth}px` } as CSSProperties}>
      {!focused && (<>
      <section className={listPane}>
        <div className={listToolbar}>
          <SearchField
            inputRef={searchRef}
            label={t("dashboards.searchPlaceholder")}
            value={filter}
            onChange={setFilter}
            placeholder={t("dashboards.searchPlaceholder")}
          />
          <Button
            variant="primary"
            size="sm"
            iconOnly
            aria-label={t("dashboards.newDashboard")}
            onClick={() => setEditingDashboard("new")}
          >
            <Icon name="plus" />
          </Button>
        </div>

        {allTags.length > 0 && (
          <div className="flex flex-wrap gap-1 px-2.5 pb-2 border-b border-line">
            <button
              type="button"
              className={cx(
                "text-2xs px-2 py-0.5 rounded-full border cursor-pointer",
                activeTag === null
                  ? "bg-accent-soft border-accent/40 text-accent font-medium"
                  : "bg-surface border-line text-fg-3 hover:text-fg",
              )}
              onClick={() => setActiveTag(null)}
            >
              {t("dashboards.all")}
            </button>
            {allTags.map((tag) => (
              <button
                key={tag}
                type="button"
                className={cx(
                  "text-2xs px-2 py-0.5 rounded-full border cursor-pointer",
                  activeTag === tag
                    ? "bg-accent-soft border-accent/40 text-accent font-medium"
                    : "bg-surface border-line text-fg-3 hover:text-fg",
                )}
                onClick={() => setActiveTag((prev) => (prev === tag ? null : tag))}
              >
                {tag}
              </button>
            ))}
          </div>
        )}

        <div className={envList}>
          {dashboards === null ? (
            <div className={listEmpty}>
              <Icon name="spinner" className="animate-spin" />
            </div>
          ) : filtered.length === 0 ? (
            <div className={listEmpty}>
              <div className={listEmptyIcon}><Icon name="table" /></div>
              <p className="m-0 text-sm font-medium text-fg-2">{t("dashboards.emptyTitle")}</p>
              <p className="m-0 text-xs text-fg-3">{t("dashboards.emptyHint")}</p>
              <div className="flex flex-col gap-1.5 mt-3 w-full">
                {DASHBOARD_TEMPLATES.map((tpl) => (
                  <Button key={tpl.id} size="sm" onClick={() => void createFromTemplate(tpl)}>
                    <Icon name="plus" /> {t(tpl.nameKey)}
                  </Button>
                ))}
              </div>
            </div>
          ) : (
            filtered.map((dash) => {
              const hasAlert = Boolean(dash.schedule?.enabled && dash.schedule.last_runs.some((r) => r.triggered || r.error));
              const active = dash.id === selectedId;
              return (
                <button
                  key={dash.id}
                  type="button"
                  aria-current={active ? "true" : undefined}
                  className={cx(
                    "w-full text-left px-2.5 py-2 rounded-md border flex flex-col gap-1 cursor-pointer transition-colors",
                    active
                      ? "bg-accent-soft/70 border-accent/40 text-fg"
                      : "bg-transparent border-transparent hover:bg-surface-2 text-fg",
                  )}
                  onClick={() => {
                    setSelectedId(dash.id);
                    setOpen(true);
                  }}
                >
                  <div className="flex items-center gap-1.5 min-w-0">
                    {hasAlert && <StatusDot tone="warn" />}
                    <span className={cx(envListText, "font-medium truncate flex-1")}>{dash.name}</span>
                    <span className="text-2xs mono text-fg-3 shrink-0">{dash.widgets.length}</span>
                  </div>
                  {(dash.tags.length > 0 || dash.description) && (
                    <div className="flex items-center gap-1 flex-wrap">
                      {dash.tags.slice(0, 3).map((tag) => (
                        <Chip key={tag}>{tag}</Chip>
                      ))}
                      {dash.tags.length === 0 && dash.description && (
                        <span className="text-2xs text-fg-3 truncate">{dash.description}</span>
                      )}
                    </div>
                  )}
                </button>
              );
            })
          )}
        </div>
      </section>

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

        {!focused || !selected ? (
          <div className={empty}>
            <div className={emptyIcon()}><Icon name="table" /></div>
            <h2 className="m-0 text-base font-semibold text-fg">{t("dashboards.selectOrCreate")}</h2>
            <p className="m-0 text-sm text-fg-3 max-w-md text-center">{t("dashboards.selectHint")}</p>
            <div className="flex flex-wrap gap-2 justify-center mt-2">
              <Button variant="primary" onClick={() => setEditingDashboard("new")}>
                <Icon name="plus" /> {t("dashboards.newDashboard")}
              </Button>
              {DASHBOARD_TEMPLATES.map((tpl) => (
                <Button key={tpl.id} onClick={() => void createFromTemplate(tpl)}>
                  {t(tpl.nameKey)}
                </Button>
              ))}
            </div>
          </div>
        ) : (
          <div className={dashboardDetail}>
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
                <Button
                  variant="primary"
                  disabled={anyRunning || selected.widgets.length === 0}
                  onClick={() => void runAllWidgets(selected, visibleWidgets)}
                >
                  <Icon name={anyRunning ? "spinner" : "refresh"} className={anyRunning ? "animate-spin" : undefined} />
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
                <Button variant={editMode ? "primary" : undefined} aria-pressed={editMode} onClick={() => setEditMode((on) => !on)}>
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
                        onClick={() => setActivePage(p.id)}
                      >
                        {p.title}
                      </button>
                    ))}
                  </div>
                )}
                {selected.params.length > 0 && (
                  <FilterBar dashboardId={selected.id} params={selected.params} values={paramValues} onChange={setParamValues} />
                )}
              </div>
            )}

            {selected.widgets.length === 0 ? (
              <div className="flex flex-col items-center justify-center gap-2 py-16 border border-dashed border-line rounded-md bg-surface-2/30">
                <p className="m-0 text-sm font-medium text-fg-2">{t("dashboards.noWidgets")}</p>
                <p className="m-0 text-xs text-fg-3 text-center max-w-md">{t("dashboards.noWidgetsHint")}</p>
                <Button variant="primary" className="mt-2" onClick={() => { setEditMode(true); setEditingWidget("new"); }}>
                  <Icon name="plus" /> {t("dashboards.addWidget")}
                </Button>
              </div>
            ) : (
              <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={(e) => void handleDragEnd(e)}>
                <SortableContext items={visibleWidgets.map((w) => w.id)} strategy={rectSortingStrategy}>
                  <div className="grid grid-cols-12 gap-3 pb-6">
                    {visibleWidgets.map((widget) => (
                      <WidgetCard
                        key={widget.id}
                        dashboardId={selected.id}
                        widget={widget}
                        result={widgetResults[widget.id]}
                        running={Boolean(runningWidgets[widget.id])}
                        envs={envs}
                        onRefresh={() => void runWidget(selected, widget)}
                        onEdit={() => setEditingWidget(widget)}
                        onDelete={() => setDeletingWidget(widget)}
                        onLayout={(layout) => void handleLayoutWidget(widget.id, layout)}
                        openInShell={openInShell}
                        onAction={applyAction}
                        editable={editMode}
                      />
                    ))}
                  </div>
                </SortableContext>
              </DndContext>
            )}
          </div>
        )}
      </section>

      {historyOpen && selected && (
        <HistoryDialog
          dashboard={selected}
          onRestored={() => {
            ranWith.current = {};
            setHistoryOpen(false);
            void load();
          }}
          onClose={() => setHistoryOpen(false)}
        />
      )}

      {editingDashboard !== null && (
        <DashboardSettingsDialog
          initial={editingDashboard === "new" ? null : editingDashboard}
          envs={envs}
          onSave={persistDashboard}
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
          onSave={(w) => void handleSaveWidget(w)}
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

export default ViewsPage;
