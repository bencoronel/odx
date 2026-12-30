import { Suspense, lazy, memo, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useTranslation } from "react-i18next";
import { ipc, type DashboardParam, type DashboardWidget, type Environment, type PivotRow, type WidgetAction, type WidgetEnvironment, type WidgetRunResult } from "../ipc";
import { DataTable, KpiDelta, KpiProgress, KpiSparkline, MarkdownBlock, PivotTable, TextBlock, clickValue, formatCell, pivotRowsTable, scroller } from "./NativeWidgets";
import { defaultRowSpan } from "./gridLayout";
import { Icon, isIconName } from "../Icon";
import { MoreMenu } from "../Menu";
import { ArtifactFrame, artifactExportHtml, type ArtifactToastTone } from "./ArtifactFrame";
import { useTheme } from "./theme";
import { scopeCss } from "./scopedCss";
import { PluginRecordActions, covers } from "../pluginHost";
import { rowsTable, saveTable, type ExportFormat } from "../table";
import { shellCommand } from "../shell/commands";
import { formatDateTime, formatNumber } from "../i18n/format";
import { Banner, Button, Chip, IconButton, banner, cx } from "../ui";
import CopyButton from "../CopyButton";
import { useStable } from "../pageVisibility";
import { readPref, writePref } from "../prefs";
import { ConfirmDialog, dialogContent, dialogOverlay } from "../ConfirmDialog";

// echarts is most of the dashboards' code: it loads with the first chart.
const ChartWidget = lazy(() => import("./ChartWidget"));

// The grid follows the width of the dashboard pane (a container query), not the window's: narrow, widgets stack; medium,
// they take at least half a row (--gc-md); wide, --gc places them on the 12 columns.
const NO_COLUMNS: never[] = [];
const MIN_SPAN = 3;
const MIN_SPAN_KPI = 2;
// Heights snap to grid rows like widths snap to columns: each card spans whole rows, so a taller card never stretches
// its neighbours and shorter cards pack into the rows beside it. Keep in sync with DashboardGrid's GRID classes.
export const ROW_PX = 40;
export const GAP_PX = 12;
const ROW_STEP = ROW_PX + GAP_PX;
export const rowsFor = (height: number) => Math.max(1, Math.round((height + GAP_PX) / ROW_STEP));
export const heightFor = (rows: number) => rows * ROW_STEP - GAP_PX;
const MIN_HEIGHT = heightFor(3);
const MIN_HEIGHT_KPI = heightFor(3);
const MAX_HEIGHT = heightFor(30);
type Edge = "left" | "right" | "top" | "bottom" | "corner";
type Layout = { col_start?: number; row_start?: number; col_span: number; height?: number };
const EDGES: Exclude<Edge, "corner">[] = ["left", "right", "top", "bottom"];
const EDGE_CLASSES: Record<Exclude<Edge, "corner">, string> = {
  left: "top-0 left-0 h-full w-2 cursor-ew-resize",
  right: "top-0 right-0 h-full w-2 cursor-ew-resize",
  top: "top-0 left-0 w-full h-1.5 cursor-ns-resize",
  bottom: "bottom-0 left-0 w-full h-2 cursor-ns-resize",
};

const WIDTH_CYCLE = [4, 6, 8, 12] as const;
// Arrow keys preview the new size and save once the keys rest.
const KEY_RESIZE_SAVE_MS = 400;

function nextSpan(current: number): number {
  const idx = WIDTH_CYCLE.findIndex((w) => w >= current);
  if (idx === -1 || idx === WIDTH_CYCLE.length - 1) return WIDTH_CYCLE[0];
  return WIDTH_CYCLE[idx + 1];
}

function formatKpiValue(value: number, format: "number" | "currency" | "percent", suffix: string): string {
  if (format === "percent") {
    return `${formatNumber(value, { maximumFractionDigits: 2 })}%${suffix ? ` ${suffix}` : ""}`;
  }
  const formatted = formatNumber(value, { maximumFractionDigits: 2, minimumFractionDigits: format === "currency" ? 2 : 0 });
  return suffix ? `${formatted} ${suffix}` : formatted;
}

function urlHost(url: string): string {
  try { return new URL(url).host; } catch { return url; }
}

export type WidgetLayout = Layout;
/** Edit mode's drag wiring, from SortableGrid (kept out of this module so dnd-kit loads only when editing). */
export type SortableHandle = {
  setNodeRef: (node: HTMLElement | null) => void;
  /** The header grip: keyboard dragging and its labels. */
  handle: Record<string, unknown>;
  /** The whole card drags, except its buttons and edges. */
  onPointerDown: (event: ReactPointerEvent) => void;
  /** This card is being dragged: it shows where it will land. */
  dragging: boolean;
  style: CSSProperties;
};

function safeFileStem(title: string, fallback: string): string {
  return title.normalize("NFKD").replace(/[^A-Za-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 80) || fallback;
}

/** A data URL's bytes as a Blob. */
function dataUrlBlob(url: string): Blob {
  const [head, data] = url.split(",");
  const bytes = Uint8Array.from(atob(data ?? ""), (c) => c.charCodeAt(0));
  return new Blob([bytes], { type: /^data:([^;,]+)/.exec(head)?.[1] ?? "application/octet-stream" });
}

/** A run's error: the message, its technical detail folded away on a line of its own, and a retry. */
function WidgetError({ error, onRetry, running }: { error: string; onRetry: () => void; running: boolean }) {
  const { t } = useTranslation();
  const at = error.indexOf("\n");
  const message = at === -1 ? error : error.slice(0, at);
  const detail = at === -1 ? "" : error.slice(at + 1);
  return (
    <div className={banner({ tone: "danger" })} role="alert">
      <Icon name="alert" />
      <div className="grow min-w-0 grid gap-1">
        <span>{message}</span>
        {detail && (
          <details className="text-xs">
            <summary className="cursor-pointer opacity-80">{t("errors.technicalDetail")}</summary>
            <pre className="m-0 mt-1 whitespace-pre-wrap wrap-anywhere text-2xs">{detail}</pre>
          </details>
        )}
      </div>
      <Button size="sm" onClick={onRetry} disabled={running}>{t("common.retry")}</Button>
    </div>
  );
}

export const WidgetCard = memo(function WidgetCard({
  dashboardId,
  widget,
  result,
  running,
  envs,
  onRefresh,
  onEdit,
  onDelete,
  onDuplicate,
  onLayout,
  openInShell,
  onAction,
  onLoadMore,
  editable = false,
  sortable,
  params,
  paramValues,
}: {
  dashboardId: string;
  widget: DashboardWidget;
  result?: WidgetRunResult;
  running: boolean;
  envs: Environment[];
  /** Callbacks take the widget, so the page can pass the same functions to every card. */
  onRefresh: (widget: DashboardWidget) => void;
  onEdit: (widget: DashboardWidget) => void;
  onDelete: (widget: DashboardWidget) => void;
  onDuplicate?: (widget: DashboardWidget) => void;
  /** Saves a new width, start column or height (height undefined: fit the content). */
  onLayout: (widgetId: string, layout: Layout) => void;
  openInShell?: (envName: string, command: string) => void;
  /** Applies a set_param or open_page action with the clicked value (and the label a filter chip shows for it). */
  onAction?: (action: WidgetAction, value: unknown, label?: string) => void;
  /** Appends a table's next page, from `offset`. */
  onLoadMore?: (widget: DashboardWidget, offset: number) => Promise<void>;
  /** Edit mode: drag, width, edit and delete. */
  editable?: boolean;
  sortable?: SortableHandle;
  /** Dashboard parameters (used to label KPI comparison periods accurately). */
  params?: DashboardParam[];
  /** Active parameter values (used to sync chart selection with FilterBar). */
  paramValues?: Record<string, unknown>;
}) {
  const { t } = useTranslation();
  const tr = t as unknown as (key: string, defaultValue: string, options?: Record<string, unknown>) => string;
  const [exportNote, setExportNote] = useState<{ text: string; tip?: string; tone?: ArtifactToastTone } | null>(null);
  const theme = useTheme();
  const [full, setFull] = useState(false);
  const refresh = () => onRefresh(widget);
  const setLayout = (layout: Layout) => onLayout(widget.id, layout);
  // Timers and window listeners of this card, cleared when it unmounts.
  const noteTimer = useRef<number | undefined>(undefined);
  const keyTimer = useRef<number | undefined>(undefined);
  const endPointerResize = useRef<(() => void) | null>(null);
  useEffect(() => () => {
    window.clearTimeout(noteTimer.current);
    window.clearTimeout(keyTimer.current);
    endPointerResize.current?.();
  }, []);

  // A dashboard has no environment: each widget reads its own, in its order.
  const widgetEnvs = useMemo(
    () => widget.environment_ids.flatMap((id) => envs.filter((e) => e.id === id)),
    [widget.environment_ids, envs],
  );
  const targetEnv = widgetEnvs[0];
  const pluginActions = useContext(PluginRecordActions);
  const envByRef = (ref?: string) =>
    ref ? widgetEnvs.find((e) => e.id === ref || e.name.toLowerCase() === ref.toLowerCase()) : targetEnv;

  // Each edge drags: left/right move the grid columns, top/bottom set a fixed height the content fills.
  const sectionRef = useRef<HTMLElement | null>(null);
  const [drag, setDrag] = useState<Layout | null>(null);
  const minSpan = widget.spec.kind === "kpi" ? MIN_SPAN_KPI : MIN_SPAN;
  const minHeight = widget.spec.kind === "kpi" ? MIN_HEIGHT_KPI : MIN_HEIGHT;
  const current: Layout = { col_start: widget.col_start, row_start: widget.row_start, col_span: widget.col_span, height: widget.height };
  const gridMetrics = (base: Layout) => {
    const el = sectionRef.current;
    const grid = el?.parentElement;
    if (!el || !grid) return null;
    const gap = parseFloat(getComputedStyle(grid).columnGap) || 0;
    const step = (grid.clientWidth - gap * 11) / 12 + gap;
    if (!(step > 0)) return null;
    const gridLeft = grid.getBoundingClientRect().left;
    const box = el.getBoundingClientRect();
    // Where the widget sits now, also when it flows without a set start.
    const start = base.col_start ?? Math.max(1, Math.min(13 - base.col_span, Math.round((box.left - gridLeft) / step) + 1));
    return { step, gridLeft, start, height: box.height };
  };
  type Metrics = NonNullable<ReturnType<typeof gridMetrics>>;
  const layoutFor = (edge: Edge, { start, height, gridLeft, step }: Metrics, base: Layout, pointerX: number, dy: number): Layout => {
    const end = start + base.col_span - 1;
    if (edge === "left") {
      const s = Math.max(1, Math.min(end - minSpan + 1, Math.round((pointerX - gridLeft) / step) + 1));
      return { col_start: s, row_start: base.row_start, col_span: end - s + 1, height: base.height };
    }
    if (edge === "right") {
      const e = Math.max(start + minSpan - 1, Math.min(12, Math.round((pointerX - gridLeft) / step)));
      return { col_start: base.col_start, row_start: base.row_start, col_span: e - start + 1, height: base.height };
    }
    if (edge === "corner") {
      const e = Math.max(start + minSpan - 1, Math.min(12, Math.round((pointerX - gridLeft) / step)));
      const h = heightFor(rowsFor(Math.max(minHeight, Math.min(MAX_HEIGHT, height + dy))));
      return { col_start: base.col_start, row_start: base.row_start, col_span: e - start + 1, height: h };
    }
    const targetRows = rowsFor(Math.max(minHeight, Math.min(MAX_HEIGHT, height + (edge === "bottom" ? dy : -dy))));
    if (edge === "top" && base.row_start != null) {
      const oldRows = rowsFor(height);
      const bottomRow = base.row_start + oldRows - 1;
      const nextRowStart = Math.max(1, bottomRow - targetRows + 1);
      const clampedRows = Math.max(rowsFor(minHeight), bottomRow - nextRowStart + 1);
      return { col_start: base.col_start, row_start: nextRowStart, col_span: base.col_span, height: heightFor(clampedRows) };
    }
    return { col_start: base.col_start, row_start: base.row_start, col_span: base.col_span, height: heightFor(targetRows) };
  };
  const changed = (next: Layout) => next.col_span !== widget.col_span || next.col_start !== widget.col_start || next.row_start !== widget.row_start || next.height !== widget.height;
  const startResize = (edge: Edge) => (event: ReactPointerEvent) => {
    const m = gridMetrics(current);
    if (!m) return;
    event.preventDefault();
    event.stopPropagation();
    const y0 = event.clientY;
    let next: Layout | null = null;
    const move = (e: PointerEvent) => {
      next = layoutFor(edge, m, current, e.clientX, e.clientY - y0);
      setDrag(next);
    };
    const stop = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      endPointerResize.current = null;
    };
    const up = () => {
      stop();
      setDrag(null);
      if (next && changed(next)) setLayout(next);
    };
    const cancel = () => { stop(); setDrag(null); };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    endPointerResize.current = stop;
  };
  const resizeByKey = (edge: Edge) => (event: ReactKeyboardEvent) => {
    const horizontal = edge === "left" || edge === "right";
    const delta = horizontal
      ? (event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0)
      : (event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0);
    if (!delta) return;
    // Each press builds on the size still waiting to be saved.
    const base = drag ?? current;
    const m = gridMetrics(base);
    if (!m) return;
    event.preventDefault();
    const end = m.start + base.col_span - 1;
    // Keyboard moves the edge one column or one row; reuse the pointer math with a synthetic position.
    const x = m.gridLeft + (edge === "left" ? m.start - 1 + delta : end + delta) * m.step;
    const next = layoutFor(edge, m, base, x, delta * ROW_STEP);
    setDrag(next);
    window.clearTimeout(keyTimer.current);
    keyTimer.current = window.setTimeout(() => {
      setDrag(null);
      if (changed(next)) setLayout(next);
    }, KEY_RESIZE_SAVE_MS);
  };
  // Double-clicking a top or bottom edge gives the height back to the content.
  const autoHeight = () => { if (widget.height !== undefined) setLayout({ col_start: widget.col_start, row_start: widget.row_start, col_span: widget.col_span, height: undefined }); };

  // Ids are plain, but quote-safe anyway: the scope selector is built from one.
  const widgetCss = useMemo(() => widget.css ? scopeCss(widget.css, `[data-odx-widget="${widget.id.replace(/[^\w-]/g, "")}"]`, `odx-w${widget.id.replace(/[^\w-]/g, "")}-`) : "", [widget.css, widget.id]);
  const shown: Layout = drag ?? current;
  const fill = shown.height !== undefined && !full;
  // A card without a set height spans as many rows as its content needs, measured on the unstretched content box.
  const contentRef = useRef<HTMLDivElement | null>(null);
  const [autoRows, setAutoRows] = useState<number>();
  const isSection = widget.spec.kind === "markdown" && Boolean(widget.spec.section) && !editable;
  useLayoutEffect(() => {
    const el = contentRef.current;
    if ((fill && !isSection) || full || !el) return;
    const measure = () => setAutoRows(Math.max(1, Math.ceil((el.offsetHeight + GAP_PX) / ROW_STEP)));
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [fill, full, isSection]);
  const rows = fill ? rowsFor(shown.height!) : autoRows;
  const gridColumn = shown.col_start ? `${shown.col_start} / span ${shown.col_span}` : `span ${shown.col_span} / span ${shown.col_span}`;
  const wideGridRow = shown.row_start != null
    ? `${shown.row_start} / span ${rows ?? defaultRowSpan(widget)}`
    : rows ? `span ${rows}` : "auto";
  const style = {
    ...sortable?.style,
    "--gc": gridColumn,
    "--gc-md": `span ${Math.max(6, shown.col_span)}`,
    "--gr": wideGridRow,
    ...(rows ? { gridRow: `span ${rows}` } : {}),
  } as CSSProperties;

  const doExport = (rows: Record<string, unknown>[], format: ExportFormat) =>
    saveTable(rowsTable(rows), format).then((saved) => { if (saved) showExported(saved); }, () => flashNote(t("dashboards.exportFailed")));

  const doExportPivot = (data: { columns: string[]; rows: PivotRow[]; column_totals: number[]; total: number }, format: ExportFormat) =>
    saveTable(
      pivotRowsTable({
        columns: data.columns,
        rows: data.rows,
        columnTotals: data.column_totals,
        total: data.total,
        rowHeader: t("dashboards.pivotRows"),
        totalLabel: t("dashboards.total"),
        model: spec.kind === "pivot" ? spec.model : undefined,
      }),
      format,
    ).then((saved) => { if (saved) showExported(saved); }, () => flashNote(t("dashboards.exportFailed")));

  const flashNote = (text: string, tip?: string, tone: ArtifactToastTone = "ok") => {
    setExportNote({ text, tip, tone });
    window.clearTimeout(noteTimer.current);
    noteTimer.current = window.setTimeout(() => setExportNote(null), 3500);
  };
  const showExported = (path: string) => {
    const file = path.split(/[/\\]/).pop() || path;
    flashNote(t("views.exported", { path: file }), path);
  };

  const exportArtifact = async (html: string, datasets: Record<string, unknown>, environments: WidgetEnvironment[]) => {
    const stem = safeFileStem(widget.title, "artifact");
    showExported(await ipc.shellExport(`${stem}.html`, artifactExportHtml({ title: widget.title, html, datasets, environments, theme })));
  };

  const artifactQuery = (query: unknown) => ipc.artifactQuery(dashboardId, widget.id, query);
  const artifactRequest = async (kind: string, payload: unknown): Promise<unknown> => {
    const storageKey = `odx.widgetStorage.${dashboardId}.${widget.id}`;
    if (kind === "storage.get") {
      return readPref<unknown>(storageKey, (raw) => {
        try { return JSON.parse(raw); } catch { return undefined; }
      }, null);
    }
    if (kind === "storage.set") {
      const json = JSON.stringify(payload ?? null);
      if (json.length > 65_536) throw new Error("storage limit is 64 KB per widget");
      writePref(storageKey, json);
      return true;
    }
    if (kind === "save_file") {
      const p = payload && typeof payload === "object" ? payload as { name?: unknown; content?: unknown } : null;
      if (!p || typeof p.name !== "string" || typeof p.content !== "string") throw new Error("saveFile requires name and content");
      const name = p.name.replace(/[/\\]/g, "_").trim() || `${safeFileStem(widget.title, "artifact")}.txt`;
      const saved = await ipc.shellExport(name, p.content);
      showExported(saved);
      return saved;
    }
    if (kind === "terminal") {
      if (!openInShell) throw new Error("terminal is unavailable here");
      const p = payload && typeof payload === "object" ? payload as { environment?: unknown; command?: unknown } : null;
      if (!p || typeof p.command !== "string" || !p.command.trim()) throw new Error("openTerminal requires a command");
      const env = envByRef(typeof p.environment === "string" ? p.environment : undefined);
      if (!env) throw new Error("environment not available for this widget");
      openInShell(env.name, p.command);
      return true;
    }
    throw new Error("not allowed in a dashboard widget");
  };
  // A visible note, so an artifact cannot fill the clipboard unnoticed.
  const artifactCopy = (text: string) =>
    navigator.clipboard.writeText(text).then(() => flashNote(t("dashboards.copiedFromArtifact")));
  // An artifact's code could put dashboard data in a URL: the user sees the whole address and confirms.
  // While one waits, later requests are dropped, so the address cannot change under the user's click.
  const [pendingUrl, setPendingUrl] = useState<string | null>(null);

  const openRecord = (model: string, id: number, environment?: string) => {
    const env = envByRef(environment);
    if (!env) return;
    void ipc.openUrl(env.id, { model, id });
  };

  const spec = widget.spec;
  const chartPng = useRef<(() => string) | null>(null);
  const copyPng = () => {
    const url = chartPng.current?.();
    if (!url) return;
    navigator.clipboard.write([new ClipboardItem({ "image/png": dataUrlBlob(url) })])
      .then(() => flashNote(t("dashboards.pngCopied")), () => flashNote(t("dashboards.exportFailed")));
  };
  const savePng = () => {
    const url = chartPng.current?.();
    if (!url) return;
    try {
      const blobUrl = URL.createObjectURL(dataUrlBlob(url));
      const a = document.createElement("a");
      a.href = blobUrl;
      a.download = `${safeFileStem(widget.title, "chart")}.png`;
      document.body.appendChild(a);
      a.click();
      a.remove();
      window.setTimeout(() => URL.revokeObjectURL(blobUrl), 1000);
      flashNote(tr("views.pngSaved", "PNG saved"));
    } catch {
      flashNote(t("dashboards.exportFailed"));
    }
  };
  // Errors the artifact's code threw, and the raw datasets it got, to debug an artifact without guessing.
  const [artifactErrors, setArtifactErrors] = useState<string[]>([]);
  const [showDatasets, setShowDatasets] = useState(false);
  const artifactHtml = spec.kind === "artifact" ? spec.html : "";
  // Most replies bring no new errors: keep the same empty list so the card does not re-render for it.
  useEffect(() => setArtifactErrors((prev) => (prev.length ? [] : prev)), [artifactHtml, result?.at]);
  const onArtifactError = (message: string) =>
    setArtifactErrors((prev) => (prev.includes(message) ? prev : [...prev, message].slice(-5)));
  // What clicking a row, bar or pivot row does.
  const act = (value: unknown, row?: Record<string, unknown>, label?: string) => {
    const action = widget.action;
    if (!action) return;
    if (action.kind === "open_record") {
      if (row && typeof row.id === "number" && "model" in spec) {
        openRecord(spec.model, row.id, typeof row._environment === "string" ? row._environment : undefined);
      }
      return;
    }
    // A many2one value shows its name, not its id.
    onAction?.(action, clickValue(value), label ?? (Array.isArray(value) ? formatCell(value) : undefined));
  };
  // Stable props, so the memoised table skips the renders a run's spinner causes.
  const tableColumns = (spec.kind === "table" && spec.columns) || NO_COLUMNS;
  const tableRows = result?.data?.kind === "table" ? result.data.rows : null;
  const specFields = spec.kind === "table" ? spec.fields : null;
  const tableFields = useMemo(() => {
    if (!specFields || !tableRows) return null;
    if (specFields.length > 0) return specFields;
    return tableRows[0] ? Object.keys(tableRows[0]).filter((k) => !k.startsWith("_") && !tableColumns.some((c) => c.name === k)) : ["id"];
  }, [specFields, tableRows, tableColumns]);
  const tableLoadMore = useStable(() => onLoadMore?.(widget, tableRows?.length ?? 0) ?? Promise.resolve());
  const tableRowClick = useStable((row: Record<string, unknown>) =>
    act(widget.action?.kind === "set_param" ? row[widget.action.field ?? "id"] : undefined, row));
  const tableOpenRecord = useStable((row: Record<string, unknown>) => {
    if (typeof row.id === "number" && "model" in spec) openRecord(spec.model, row.id, typeof row._environment === "string" ? row._environment : undefined);
  });
  const kindIcon = spec.kind === "kpi"
    ? "activity"
    : spec.kind === "chart"
      ? "monitor"
      : spec.kind === "markdown"
        ? "pencil"
        : spec.kind === "artifact"
          ? "code"
          : spec.kind === "text"
            ? "copy"
            : spec.kind === "pivot"
              ? "rows"
              : "table";

  const bodyFill = full || fill;

  const kpiCompareInfo = (() => {
    if (spec.kind !== "kpi" || !spec.compare_param) return { label: undefined, isRange: false };
    const def = params?.find((p) => p.id === spec.compare_param);
    if (!def) return { label: undefined, isRange: false };
    if (def.kind === "month") return { label: tr("views.vsPreviousMonthLabel", "vs previous month"), isRange: false };
    if (def.kind === "date_range") {
      const raw = paramValues?.[def.id];
      const active = typeof raw === "string" ? raw : raw === undefined ? def.default_preset : undefined;
      if (active === "today") return { label: tr("views.vsPreviousDay", "vs previous day"), isRange: true };
      if (active === "this_week") return { label: tr("views.vsPreviousWeek", "vs previous week"), isRange: true };
      if (active === "this_month" || active === "previous_month") return { label: tr("views.vsPreviousMonthLabel", "vs previous month"), isRange: true };
      if (active === "this_quarter" || active === "previous_quarter") return { label: tr("views.vsPreviousQuarter", "vs previous quarter"), isRange: true };
      if (active === "previous_year" || active === "ytd") return { label: tr("views.vsPreviousYear", "vs previous year"), isRange: true };
      return { label: t("dashboards.vsPreviousMonth"), isRange: true };
    }
    return { label: t("dashboards.vsPreviousMonth"), isRange: false };
  })();

  const chartSelectedValue = widget.action?.kind === "set_param" && paramValues
    ? (() => {
        const v = paramValues[widget.action.param];
        return typeof v === "string" || typeof v === "number" ? v : null;
      })()
    : undefined;

  const renderBody = () => {
    if (spec.kind === "markdown") {
      return (
        <div className={cx("prose-odx text-sm text-fg leading-relaxed", scroller(bodyFill))}>
          <MarkdownBlock content={spec.content || ""} />
        </div>
      );
    }

    if (running && !result) {
      return (
        <div className="flex items-center justify-center gap-2 py-10 text-sm text-fg-3">
          <Icon name="spinner" className="animate-spin" />
          <span>{t("dashboards.running")}</span>
        </div>
      );
    }

    if (result?.error) {
      return <WidgetError error={result.error} onRetry={refresh} running={running} />;
    }

    const warnings = result?.warnings?.length ? (
      <Banner tone="warn">{result.warnings.join(" · ")}</Banner>
    ) : null;
    const body = renderData();
    return warnings ? <div className="flex flex-col gap-2 flex-1 min-h-0">{warnings}{body}</div> : body;
  };

  const renderData = () => {

    if (!result?.data) {
      return (
        <div className="flex flex-col items-center justify-center gap-2 py-8 text-xs text-fg-3">
          <span>{t("dashboards.notRunYet")}</span>
          <Button size="sm" onClick={refresh} disabled={running}>
            <Icon name="refresh" /> {t("dashboards.runWidget")}
          </Button>
        </div>
      );
    }

    if (spec.kind === "kpi" && result.data.kind === "kpi") {
      const values = result.data.values;
      const toneOf = (val: number) => spec.err_above !== undefined && val > spec.err_above
        ? "text-danger"
        : spec.warn_above !== undefined && val > spec.warn_above
          ? "text-warn"
          : "text-fg";
      const compare = values.length > 1;
      return (
        <div className="flex flex-col gap-1" title={`${spec.model}${!compare && spec.aggregate.kind !== "count" && values[0] ? ` · ${t("dashboards.kpiRecords", { count: values[0].count })}` : ""}`}>
          <div className={compare ? "grid grid-cols-[repeat(auto-fit,minmax(120px,1fr))] gap-3" : undefined}>
            {values.map((v) => (
              <div key={v.environment} className="flex flex-col gap-0.5 min-w-0">
                {compare && <span className="text-2xs text-fg-3 truncate">{v.environment}</span>}
                <div className={cx(compare ? "text-[22px]" : "text-[28px]", "font-semibold tracking-tight mono wrap-anywhere", toneOf(v.value))}>
                  {formatKpiValue(v.value, spec.format, spec.suffix)}
                </div>
                {v.previous !== undefined && v.previous !== null && (
                  <KpiDelta
                    value={v.value}
                    previous={v.previous}
                    lowerIsBetter={spec.lower_is_better}
                    periodLabel={kpiCompareInfo.label}
                    previousTitle={kpiCompareInfo.isRange
                      ? tr("views.previousPeriodValue", "Previous period: {{value}}", { value: formatNumber(v.previous, { maximumFractionDigits: 2 }) })
                      : undefined}
                  />
                )}
                {v.progress !== undefined && v.progress !== null && <KpiProgress progress={v.progress} target={v.target ?? undefined} lowerIsBetter={spec.lower_is_better} />}
                {v.sparkline && v.sparkline.length > 1 && <KpiSparkline points={v.sparkline} />}
                {compare && spec.aggregate.kind !== "count" && (
                  <span className="text-2xs text-fg-3">{t("dashboards.kpiRecords", { count: v.count })}</span>
                )}
              </div>
            ))}
          </div>
        </div>
      );
    }

    if (spec.kind === "chart" && result.data.kind === "chart") {
      if (result.data.points.length === 0) {
        return <div className="py-10 text-center text-xs text-fg-3">{t("views.noRows")}</div>;
      }
      const action = widget.action && widget.action.kind !== "open_record" ? widget.action : undefined;
      return (
        <Suspense fallback={<div className={bodyFill ? "flex-1 min-h-[120px]" : "h-[240px]"} />}>
          <ChartWidget
            chartType={spec.chart_type}
            points={result.data.points}
            height={240}
            title={widget.title}
            fill={bodyFill}
            pngRef={chartPng}
            selectedValue={chartSelectedValue}
            onPointClick={action ? (point) => act(point.key ?? point.label, undefined, point.label) : undefined}
            onClearSelection={action?.kind === "set_param" ? () => onAction?.(action, null) : undefined}
          />
        </Suspense>
      );
    }

    if (spec.kind === "table" && result.data.kind === "table" && tableFields) {
      const rows = result.data.rows;
      return (
        <div className="flex flex-col gap-2 flex-1 min-h-0">
          <div className="flex items-center justify-between gap-2 text-xs text-fg-3 flex-wrap">
            <span>
              {t("dashboards.rowsShown", { shown: formatNumber(rows.length), total: formatNumber(result.data.total_count) })}
              {" · "}
              <span className="mono">{spec.model}</span>
            </span>
            <div className="flex items-center gap-1.5">
              {openInShell && targetEnv && widgetEnvs.length === 1 && (
                <Button
                  size="sm"
                  onClick={() => openInShell(targetEnv.name, shellCommand({ model: spec.model, method: "search_read", args: [spec.domain], kwargs: { fields: spec.fields, order: spec.order, limit: spec.limit } }))}
                >
                  <Icon name="terminal" /> {t("dashboards.openInTerminal")}
                </Button>
              )}
              {rows.length > 0 && widgetEnvs.length === 1 && pluginActions.filter((action) => action.model === spec.model && covers(action, targetEnv.id)).map((action) => (
                <Button key={action.key} size="sm" data-tip={action.label}
                  onClick={() => action.run({ environment: { id: targetEnv.id, name: targetEnv.name }, model: spec.model, ids: rows.map((row) => row.id).filter((id): id is number => Number.isInteger(id)) })}>
                  <Icon name={isIconName(action.icon) ? action.icon : "code"} /> {action.label}
                </Button>
              ))}
              {rows.length > 0 && (
                <>
                  <Button size="sm" onClick={() => void doExport(rows, "csv")}>CSV</Button>
                  <Button size="sm" onClick={() => void doExport(rows, "json")}>JSON</Button>
                </>
              )}
            </div>
          </div>
          {rows.length === 0 ? (
            <div className="py-6 text-center text-xs text-fg-3">{t("views.noRows")}</div>
          ) : (
            <DataTable
              rows={rows}
              fields={tableFields}
              columns={tableColumns}
              fieldInfo={result.data.columns}
              totals={result.data.totals}
              totalCount={result.data.total_count}
              onLoadMore={onLoadMore && !rows.some((r) => typeof r._environment === "string") ? tableLoadMore : undefined}
              environmentLabel={t("dashboards.environment")}
              fill={bodyFill}
              onRowClick={widget.action ? tableRowClick : undefined}
              onOpenRecord={targetEnv ? tableOpenRecord : undefined}
            />
          )}
        </div>
      );
    }

    if (spec.kind === "pivot" && result.data.kind === "pivot") {
      if (result.data.rows.length === 0) {
        return <div className="py-10 text-center text-xs text-fg-3">{t("views.noRows")}</div>;
      }
      return (
        <PivotTable
          columns={result.data.columns}
          rows={result.data.rows}
          columnTotals={result.data.column_totals}
          total={result.data.total}
          fill={bodyFill}
          onRowClick={widget.action && widget.action.kind !== "open_record" ? (row) => act(row.key, undefined, row.label) : undefined}
        />
      );
    }

    if (spec.kind === "text" && result.data.kind === "text") {
      return <TextBlock content={result.data.content} fill={bodyFill} />;
    }

    if (spec.kind === "artifact" && result.data.kind === "artifact") {
      const { html, datasets } = result.data;
      const environments = result.environments;
      const datasetsJson = showDatasets ? JSON.stringify(datasets, null, 2) : "";
      return (
        <div className={cx("flex flex-col gap-2", full && "h-full", fill && "flex-1 min-h-0")}>
          {artifactErrors.length > 0 && (
            <Banner tone="danger" className="mx-3 mt-3 flex items-start gap-2" role="alert">
              <span className="flex-1 min-w-0">
                <strong className="block">{t("dashboards.artifactErrors")}</strong>
                {artifactErrors.map((e) => <span key={e} className="block mono text-2xs break-words">{e}</span>)}
              </span>
              <CopyButton text={artifactErrors.join("\n")} label={t("dashboards.copyErrors")} />
            </Banner>
          )}
          {showDatasets && (
            <div className="relative mx-3 mt-3">
              <div className="absolute top-1 right-1"><CopyButton text={datasetsJson} label={t("dashboards.copyJson")} /></div>
              <pre className="m-0 p-2 pr-20 max-h-[320px] overflow-auto mono text-2xs bg-surface-2 border border-line rounded-sm" data-testid="artifact-datasets">{datasetsJson}</pre>
            </div>
          )}
          <div className={full || fill ? "flex-1 min-h-0" : undefined}>
            <ArtifactFrame
              html={html}
              datasets={datasets}
              height={spec.height}
              environments={environments}
              title={widget.title}
              fill={full || fill}
              onOpenRecord={openRecord}
              onOpenUrl={(url) => setPendingUrl((prev) => prev ?? url)}
              onQuery={artifactQuery}
              onCopy={artifactCopy}
              onError={(message) => { onArtifactError(message); if (spec.plugin) void ipc.pluginLog(spec.plugin, "error", message).catch(() => undefined); }}
              onLog={spec.plugin ? (level, message) => void ipc.pluginLog(spec.plugin!, level, message).catch(() => undefined) : undefined}
              onRequest={artifactRequest}
              onSetParam={(param, value, label) => onAction?.({ kind: "set_param", param }, value, label)}
              onOpenPage={(pageId) => onAction?.({ kind: "open_page", page: pageId }, undefined)}
              onToast={(text, tone) => flashNote(text, undefined, tone)}
              onRefresh={refresh}
              params={paramValues}
              loadDocument={ipc.artifactDocumentUrl}
            />
          </div>
        </div>
      );
    }

    return null;
  };

  // A section header outside edit mode: a full-width heading without a card.
  if (spec.kind === "markdown" && spec.section && !editable && !full) {
    return (
      <section className="col-span-12" style={autoRows ? { gridRow: `span ${autoRows}` } : undefined} data-testid={`widget-card-${widget.id}`}>
        <div ref={contentRef} className="prose-odx text-sm text-fg pt-2 [&_h1]:mt-0 [&_h2]:mt-0 [&_h3]:mt-0">
          <MarkdownBlock content={spec.content || ""} />
        </div>
      </section>
    );
  }

  // Without a header the title and buttons float on hover instead; keep hide_header cards constant height across edit toggles.
  const headerHidden = Boolean(widget.hide_header) && !full;
  const canFullScreen = spec.kind === "chart" || spec.kind === "table" || spec.kind === "pivot" || spec.kind === "artifact";
  const viewTools = (
    <>
      {spec.kind === "chart" && result?.data?.kind === "chart" && result.data.points.length > 0 && (
        <MoreMenu
          label={tr("views.widgetExport", "Export")}
          items={[
            { label: t("dashboards.copyPng"), icon: "copy", run: copyPng },
            { label: tr("views.savePng", "Save chart as PNG"), icon: "external", run: savePng },
          ]}
        />
      )}
      {spec.kind === "pivot" && result?.data?.kind === "pivot" && result.data.rows.length > 0 && (() => {
        const pivotData = result.data;
        return (
          <MoreMenu
            label={tr("views.widgetExport", "Export")}
            items={[
              { label: "CSV", icon: "external", run: () => void doExportPivot(pivotData, "csv") },
              { label: "JSON", icon: "code", run: () => void doExportPivot(pivotData, "json") },
            ]}
          />
        );
      })()}
      {spec.kind === "artifact" && result?.data?.kind === "artifact" && (() => {
        const { html, datasets } = result.data;
        const environments = result.environments;
        return (
          <MoreMenu
            label={tr("views.widgetExport", "Export")}
            items={[
              { label: t("dashboards.exportHtml"), icon: "external", run: () => void exportArtifact(html, datasets, environments).catch(() => flashNote(t("dashboards.exportFailed"))) },
              { label: t("dashboards.datasetsJson"), icon: "code", run: () => setShowDatasets((v) => !v) },
            ]}
          />
        );
      })()}
      {canFullScreen && (
        <IconButton
          aria-label={full ? t("dashboards.exitFullScreen") : t("dashboards.fullScreen")}
          title={full ? t("dashboards.exitFullScreen") : t("dashboards.fullScreen")}
          onClick={() => setFull((v) => !v)}
        >
          <Icon name={full ? "x" : "external"} />
        </IconButton>
      )}
      {spec.kind !== "markdown" && (() => {
        const refreshedTip = result?.at && !Number.isNaN(Date.parse(result.at))
          ? t("dashboards.refreshedAt", { time: formatDateTime(new Date(result.at), { dateStyle: "short", timeStyle: "short" }) })
          : t("dashboards.runWidget");
        const ownRefresh = widget.refresh_minutes !== undefined
          ? (widget.refresh_minutes > 0 ? t("dashboards.autoRefreshEvery", { count: widget.refresh_minutes }) : t("dashboards.autoRefreshOff"))
          : null;
        return (
          <IconButton
            aria-label={t("dashboards.runWidget")}
            title={ownRefresh ? `${refreshedTip} · ${ownRefresh}` : refreshedTip}
            onClick={refresh}
            disabled={running}
          >
            <Icon name={running ? "spinner" : "refresh"} className={running ? "animate-spin" : undefined} />
          </IconButton>
        );
      })()}
    </>
  );
  const dragHandle = (
    <button
      type="button"
      className="cursor-grab active:cursor-grabbing text-accent-text hover:text-fg bg-transparent border-0 p-0.5 flex items-center"
      title={t("dashboards.dragWidget")}
      aria-label={t("dashboards.dragWidget")}
      data-drag-handle
      {...sortable?.handle}
    >
      <Icon name={kindIcon} />
    </button>
  );
  const editTools = (
    <>
      {(widget.col_start != null || widget.row_start != null) && (
        <button
          type="button"
          className="text-2xs mono px-1.5 py-0.5 rounded-sm border border-line bg-surface text-fg-3 hover:text-fg cursor-pointer"
          title={tr("views.resetColumnStart", "Reset position (auto-flow)")}
          aria-label={tr("views.resetColumnStart", "Reset position (auto-flow)")}
          onClick={() => setLayout({ col_span: widget.col_span, height: widget.height, col_start: undefined, row_start: undefined })}
        >
          @{widget.col_start ?? 1}{widget.row_start != null ? `,${widget.row_start}` : ""} ×
        </button>
      )}
      {widget.height != null && (
        <button
          type="button"
          className="text-2xs mono px-1.5 py-0.5 rounded-sm border border-line bg-surface text-fg-3 hover:text-fg cursor-pointer"
          title={tr("views.resetHeight", "Reset height (auto)")}
          aria-label={tr("views.resetHeight", "Reset height (auto)")}
          onClick={autoHeight}
        >
          {widget.height}px ×
        </button>
      )}
      <button
        type="button"
        className="text-2xs mono px-1.5 py-0.5 rounded-sm border border-line bg-surface text-fg-3 hover:text-fg cursor-pointer"
        title={t("dashboards.cycleWidth")}
        onClick={() => {
          const span = nextSpan(widget.col_span);
          const start = widget.col_start && widget.col_start + span > 13 ? 13 - span : widget.col_start;
          setLayout({ col_start: start, row_start: widget.row_start, col_span: span, height: widget.height });
        }}
      >
        {widget.col_span}/12
      </button>
      <IconButton aria-label={t("common.edit")} onClick={() => onEdit(widget)}><Icon name="pencil" /></IconButton>
      {onDuplicate && <IconButton aria-label={t("dashboards.duplicateWidget")} title={t("dashboards.duplicateWidget")} onClick={() => onDuplicate(widget)}><Icon name="copy" /></IconButton>}
      <IconButton aria-label={t("common.delete")} onClick={() => onDelete(widget)}><Icon name="trash" /></IconButton>
    </>
  );

  const card = (
    <section
      ref={full ? undefined : (node) => { sortable?.setNodeRef(node); sectionRef.current = node; }}
      style={full ? undefined : style}
      onPointerDown={full ? undefined : sortable?.onPointerDown}
      className={cx(
        full ? "h-full min-h-0" : "col-span-12 @min-[640px]:[grid-column:var(--gc-md)] @min-[960px]:[grid-column:var(--gc)] @min-[960px]:[grid-row:var(--gr)]",
        "group relative flex flex-col border overflow-hidden [border-color:var(--widget-border)] [border-radius:var(--widget-radius)] [background:var(--widget-bg)] [box-shadow:var(--widget-shadow)]",
        drag !== null && "ring-2 ring-accent",
        editable && !full && "outline-1 outline-dashed outline-offset-2 outline-accent/60",
        sortable && !full && "cursor-grab",
        sortable?.dragging && "[&>*]:opacity-25 after:content-[''] after:absolute after:inset-0 after:rounded-md after:border-2 after:border-dashed after:border-accent after:bg-accent-soft",
      )}
      data-testid={`widget-card-${widget.id}`}
      data-odx-widget={widget.id}
      data-kind={spec.kind}
    >
      {widgetCss && <style>{widgetCss}</style>}
      <div ref={full ? undefined : contentRef} className={cx("flex flex-col min-w-0", (full || fill) && "flex-1 min-h-0")}>
      {!headerHidden && (<>
      {/* In a narrow card the buttons wrap below the title instead of being cut off. */}
      <header data-part="header" className="flex flex-wrap items-center gap-2 px-3 py-2 border-b [border-color:var(--widget-border)] [background:var(--widget-header)]">
        {editable ? dragHandle : (
          <span className="text-fg-3 p-0.5 flex items-center" aria-hidden="true"><Icon name={kindIcon} /></span>
        )}
        <div className="min-w-[80px] flex-1">
          {/* A long title takes the line and is cut (the tooltip has it whole); the chips then wrap below it. */}
          <div className="flex flex-wrap items-center gap-x-1.5 gap-y-1 min-w-0">
            <h3 data-part="title" className="m-0 min-w-0 max-w-full text-sm font-semibold [color:var(--widget-title)] normal-case tracking-normal truncate" title={widget.title}>{widget.title}</h3>
            {/* Markdown reads no data, so no environment. */}
            {spec.kind !== "markdown" && widgetEnvs.map((env) => (
              <Chip key={env.id} className="max-w-[140px]" title={env.name}><span className="truncate">{env.name}</span></Chip>
            ))}
          </div>
          {widget.description && (
            <p className="m-0 text-2xs text-fg-3 truncate" title={widget.description}>{widget.description}</p>
          )}
        </div>
        <div className="flex items-center gap-0.5 shrink-0 ml-auto">
          {editable && !full ? editTools : viewTools}
        </div>
      </header>
      </>)}
      {/* While editing the card moves as a whole: its content takes no pointer, frames and charts included. */}
      <div data-part="body" className={cx(spec.kind === "artifact" ? "p-0" : "p-3", "flex-1 min-w-0", (full || fill) && "min-h-0 flex flex-col", fill && "overflow-auto", editable && !full && "pointer-events-none select-none")}>
        {renderBody()}
      </div>
      </div>
      {headerHidden && (
        // Without a header the buttons float: on hover to view, always while editing.
        <div className={cx("absolute top-1.5 right-1.5 z-20 flex items-center gap-0.5 p-0.5 rounded-md border border-line bg-surface shadow-sm transition-opacity", !editable && "opacity-0 group-hover:opacity-100 focus-within:opacity-100")}>
          {editable ? <>{dragHandle}{editTools}</> : viewTools}
        </div>
      )}
      {exportNote && (
        <div
          role="status"
          data-tip={exportNote.tip}
          className="absolute bottom-2.5 right-3 z-20 flex items-center gap-1.5 max-w-[min(340px,calc(100%-24px))] px-2.5 py-1 rounded-md border border-line-strong bg-surface/95 backdrop-blur-sm shadow-pop text-xs text-fg"
        >
          <Icon
            name={exportNote.tone === "danger" || exportNote.tone === "warn" ? "alert" : "check"}
            className={cx("shrink-0", exportNote.tone === "danger" ? "text-danger" : exportNote.tone === "warn" ? "text-warn" : exportNote.tone === "info" ? "text-info" : "text-ok")}
          />
          <span className="truncate">{exportNote.text}</span>
        </div>
      )}
      {editable && !full && EDGES.map((edge) => {
        const horizontal = edge === "left" || edge === "right";
        const currentHeight = shown.height ?? (autoRows ? heightFor(autoRows) : minHeight);
        return (
          <div
            key={edge}
            role="separator"
            aria-orientation={horizontal ? "vertical" : "horizontal"}
            aria-label={t(`dashboards.resizeEdge.${edge}`)}
            aria-valuemin={horizontal ? minSpan : minHeight}
            aria-valuemax={horizontal ? 12 : MAX_HEIGHT}
            aria-valuenow={horizontal ? shown.col_span : Math.round(currentHeight)}
            tabIndex={0}
            className={cx("absolute z-10 hover:bg-accent/40 focus-visible:bg-accent/40 focus-visible:outline-none touch-none", EDGE_CLASSES[edge])}
            onPointerDown={startResize(edge)}
            onKeyDown={resizeByKey(edge)}
            onDoubleClick={horizontal ? undefined : autoHeight}
          />
        );
      })}
      {editable && !full && (
        <div
          aria-hidden="true"
          data-resize-corner
          className="absolute right-0.5 bottom-0.5 z-20 size-3.5 cursor-nwse-resize touch-none flex items-end justify-end p-0.5 text-fg-3/60 hover:text-accent transition-colors"
          onPointerDown={startResize("corner")}
          onDoubleClick={autoHeight}
        >
          <svg className="size-2.5" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
            <path d="M9 4L4 9M9 8L8 9" />
          </svg>
        </div>
      )}
      {drag !== null && (
        <span className="absolute bottom-2 right-3 z-20 text-2xs mono px-1.5 py-0.5 rounded-sm bg-accent text-accent-fg pointer-events-none">
          {drag.col_span}/12{drag.height !== undefined ? ` · ${drag.height}px` : ""}
        </span>
      )}
    </section>
  );

  return (
    <>
      {full ? (
        <Dialog.Root open onOpenChange={(open) => { if (!open) setFull(false); }}>
          <Dialog.Portal>
            <Dialog.Overlay className={dialogOverlay} />
            <Dialog.Content className={`${dialogContent} w-[calc(100vw-32px)] h-[calc(100dvh-32px)] p-0 [contain:paint]`} aria-describedby={undefined}
              onInteractOutside={(e) => { if ((e.target as Element | null)?.closest?.("[role=menu]")) e.preventDefault(); }}>
              <Dialog.Title className="sr-only">{widget.title}</Dialog.Title>
              {card}
            </Dialog.Content>
          </Dialog.Portal>
        </Dialog.Root>
      ) : card}
      {pendingUrl && (
        <ConfirmDialog
          open
          busy={false}
          tone="warn"
          title={t("dashboards.openUrlTitle")}
          description={t("dashboards.openUrlBody", { host: urlHost(pendingUrl), url: pendingUrl })}
          confirmLabel={t("dashboards.openUrlConfirm")}
          onConfirm={() => ipc.openExternal(pendingUrl)}
          onOpenChange={(open) => { if (!open) setPendingUrl(null); }}
        />
      )}
    </>
  );
});
