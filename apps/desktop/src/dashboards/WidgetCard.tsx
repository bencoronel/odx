import { memo, useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { useTranslation } from "react-i18next";
import { ipc, type DashboardWidget, type Environment, type WidgetAction, type WidgetEnvironment, type WidgetRunResult } from "../ipc";
import { DataTable, KpiDelta, PivotTable, TextBlock, clickValue, scroller } from "./NativeWidgets";
import { Icon } from "../Icon";
import { ChartWidget } from "./ChartWidget";
import { ArtifactFrame, artifactExportHtml } from "./ArtifactFrame";
import { useTheme } from "./theme";
import { rowsTable, saveTable, type ExportFormat } from "../table";
import { shellCommand } from "../shell/commands";
import { formatNumber } from "../i18n/format";
import { Banner, Button, Chip, IconButton, cx } from "../ui";
import CopyButton from "../CopyButton";

// Widgets stack full width on narrow screens; from md up --gc places them on the 12-column grid.
const MIN_SPAN = 3;
const MIN_SPAN_KPI = 2;
const MIN_HEIGHT = 180;
const MIN_HEIGHT_KPI = 120;
const MAX_HEIGHT = 1600;
type Edge = "left" | "right" | "top" | "bottom";
type Layout = { col_start?: number; col_span: number; height?: number };
const EDGES: Edge[] = ["left", "right", "top", "bottom"];
const EDGE_CLASSES: Record<Edge, string> = {
  left: "top-0 left-0 h-full w-2 cursor-ew-resize",
  right: "top-0 right-0 h-full w-2 cursor-ew-resize",
  top: "top-0 left-0 w-full h-1.5 cursor-ns-resize",
  bottom: "bottom-0 left-0 w-full h-2 cursor-ns-resize",
};

// Links open in the system browser; a plain <a> would navigate the app's own webview away.
const markdownComponents: Components = {
  a: ({ href, children }) => (
    <a
      href={href}
      onClick={(event) => {
        event.preventDefault();
        if (href && /^https?:\/\//i.test(href)) void ipc.openExternal(href);
      }}
    >
      {children}
    </a>
  ),
};

const WIDTH_CYCLE = [4, 6, 8, 12] as const;

function nextSpan(current: number): number {
  const idx = WIDTH_CYCLE.findIndex((w) => w >= current);
  if (idx === -1 || idx === WIDTH_CYCLE.length - 1) return WIDTH_CYCLE[0];
  return WIDTH_CYCLE[idx + 1];
}

function formatKpiValue(value: number, format: "number" | "currency" | "percent", suffix: string): string {
  if (format === "percent") {
    return `${value.toLocaleString(undefined, { maximumFractionDigits: 2 })}%${suffix ? ` ${suffix}` : ""}`;
  }
  const formatted = value.toLocaleString(undefined, {
    maximumFractionDigits: format === "currency" ? 2 : 2,
    minimumFractionDigits: format === "currency" ? 2 : 0,
  });
  return suffix ? `${formatted} ${suffix}` : formatted;
}

export type WidgetLayout = Layout;

export const WidgetCard = memo(function WidgetCard({
  dashboardId,
  widget,
  result,
  running,
  envs,
  onRefresh,
  onEdit,
  onDelete,
  onLayout,
  openInShell,
  onAction,
  editable = false,
}: {
  dashboardId: string;
  widget: DashboardWidget;
  result?: WidgetRunResult;
  running: boolean;
  envs: Environment[];
  onRefresh: () => void;
  onEdit: () => void;
  onDelete: () => void;
  /** Saves a new width, start column or height (height undefined: fit the content). */
  onLayout: (layout: Layout) => void;
  openInShell?: (envName: string, command: string) => void;
  /** Applies a set_param or open_page action with the clicked value. */
  onAction?: (action: WidgetAction, value: unknown) => void;
  /** Edit mode: drag, width, edit and delete. */
  editable?: boolean;
}) {
  const { t } = useTranslation();
  const [exportNote, setExportNote] = useState("");
  const theme = useTheme();
  const [full, setFull] = useState(false);
  useEffect(() => {
    if (!full) return;
    const onKey = (event: KeyboardEvent) => { if (event.key === "Escape") setFull(false); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [full]);
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id: widget.id, disabled: !editable });

  // A dashboard has no environment: each widget reads its own, in its order.
  const widgetEnvs = useMemo(
    () => widget.environment_ids.flatMap((id) => envs.filter((e) => e.id === id)),
    [widget.environment_ids, envs],
  );
  const targetEnv = widgetEnvs[0];
  const envByRef = (ref?: string) =>
    ref ? widgetEnvs.find((e) => e.id === ref || e.name.toLowerCase() === ref.toLowerCase()) : targetEnv;

  // Each edge drags: left/right move the grid columns, top/bottom set a fixed height the content fills.
  const sectionRef = useRef<HTMLElement | null>(null);
  const [drag, setDrag] = useState<Layout | null>(null);
  const minSpan = widget.spec.kind === "kpi" ? MIN_SPAN_KPI : MIN_SPAN;
  const minHeight = widget.spec.kind === "kpi" ? MIN_HEIGHT_KPI : MIN_HEIGHT;
  const gridMetrics = () => {
    const el = sectionRef.current;
    const grid = el?.parentElement;
    if (!el || !grid) return null;
    const gap = parseFloat(getComputedStyle(grid).columnGap) || 0;
    const step = (grid.clientWidth - gap * 11) / 12 + gap;
    if (!(step > 0)) return null;
    const gridLeft = grid.getBoundingClientRect().left;
    const box = el.getBoundingClientRect();
    // Where the widget sits now, also when it flows without a set start.
    const start = widget.col_start ?? Math.max(1, Math.min(13 - widget.col_span, Math.round((box.left - gridLeft) / step) + 1));
    return { step, gridLeft, start, height: box.height };
  };
  type Metrics = NonNullable<ReturnType<typeof gridMetrics>>;
  const layoutFor = (edge: Edge, { start, height, gridLeft, step }: Metrics, pointerX: number, dy: number): Layout => {
    const end = start + widget.col_span - 1;
    if (edge === "left") {
      const s = Math.max(1, Math.min(end - minSpan + 1, Math.round((pointerX - gridLeft) / step) + 1));
      return { col_start: s, col_span: end - s + 1, height: widget.height };
    }
    if (edge === "right") {
      const e = Math.max(start + minSpan - 1, Math.min(12, Math.round((pointerX - gridLeft) / step)));
      return { col_start: widget.col_start, col_span: e - start + 1, height: widget.height };
    }
    const h = Math.round(Math.max(minHeight, Math.min(MAX_HEIGHT, height + (edge === "bottom" ? dy : -dy))));
    return { col_start: widget.col_start, col_span: widget.col_span, height: h };
  };
  const startResize = (edge: Edge) => (event: ReactPointerEvent) => {
    const m = gridMetrics();
    if (!m) return;
    event.preventDefault();
    event.stopPropagation();
    const y0 = event.clientY;
    let next: Layout | null = null;
    const move = (e: PointerEvent) => {
      next = layoutFor(edge, m, e.clientX, e.clientY - y0);
      setDrag(next);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      setDrag(null);
      if (next && (next.col_span !== widget.col_span || next.col_start !== widget.col_start || next.height !== widget.height)) onLayout(next);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  const resizeByKey = (edge: Edge) => (event: ReactKeyboardEvent) => {
    const m = gridMetrics();
    if (!m) return;
    const horizontal = edge === "left" || edge === "right";
    const delta = horizontal
      ? (event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0)
      : (event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0);
    if (!delta) return;
    event.preventDefault();
    const end = m.start + widget.col_span - 1;
    // Keyboard moves the edge one column or 40px; reuse the pointer math with a synthetic position.
    const x = m.gridLeft + (edge === "left" ? m.start - 1 + delta : end + delta) * m.step;
    onLayout(layoutFor(edge, m, x, delta * 40));
  };
  // Double-clicking a top or bottom edge gives the height back to the content.
  const autoHeight = () => { if (widget.height !== undefined) onLayout({ col_start: widget.col_start, col_span: widget.col_span, height: undefined }); };

  const shown: Layout = drag ?? { col_start: widget.col_start, col_span: widget.col_span, height: widget.height };
  const fill = shown.height !== undefined && !full;
  const gridColumn = shown.col_start ? `${shown.col_start} / span ${shown.col_span}` : `span ${shown.col_span} / span ${shown.col_span}`;
  const style = {
    transform: CSS.Transform.toString(transform),
    transition,
    opacity: isDragging ? 0.6 : 1,
    "--gc": gridColumn,
    ...(shown.height !== undefined ? { height: shown.height } : {}),
  } as CSSProperties;

  const doExport = async (rows: Record<string, unknown>[], format: ExportFormat) => {
    const tbl = rowsTable(rows);
    const saved = await saveTable(tbl, format);
    if (saved) showExported(saved);
  };

  const showExported = (path: string) => {
    setExportNote(t("views.exported", { path }));
    window.setTimeout(() => setExportNote(""), 3000);
  };

  const exportArtifact = async (html: string, datasets: Record<string, unknown>, environments: WidgetEnvironment[]) => {
    const stem = widget.title.normalize("NFKD").replace(/[^A-Za-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 80) || "artifact";
    showExported(await ipc.shellExport(`${stem}.html`, artifactExportHtml({ title: widget.title, html, datasets, environments, theme })));
  };

  const artifactQuery = (query: unknown) => ipc.artifactQuery(dashboardId, widget.id, query);
  // A visible note, so an artifact cannot fill the clipboard unnoticed.
  const artifactCopy = (text: string) =>
    navigator.clipboard.writeText(text).then(() => {
      setExportNote(t("dashboards.copiedFromArtifact"));
      window.setTimeout(() => setExportNote(""), 3000);
    });
  const openUrl = (url: string) => void ipc.openExternal(url);

  const openRecord = (model: string, id: number, environment?: string) => {
    const env = envByRef(environment);
    if (!env) return;
    void ipc.openUrl(env.id, { model, id });
  };

  const spec = widget.spec;
  // Errors the artifact's code threw, and the raw datasets it got, to debug an artifact without guessing.
  const [artifactErrors, setArtifactErrors] = useState<string[]>([]);
  const [showDatasets, setShowDatasets] = useState(false);
  const artifactHtml = spec.kind === "artifact" ? spec.html : "";
  useEffect(() => setArtifactErrors([]), [artifactHtml, result?.at]);
  const onArtifactError = (message: string) =>
    setArtifactErrors((prev) => (prev.includes(message) ? prev : [...prev, message].slice(-5)));
  // What clicking a row, bar or pivot row does.
  const act = (value: unknown, row?: Record<string, unknown>) => {
    const action = widget.action;
    if (!action) return;
    if (action.kind === "open_record") {
      if (row && typeof row.id === "number" && "model" in spec) {
        openRecord(spec.model, row.id, typeof row._environment === "string" ? row._environment : undefined);
      }
      return;
    }
    onAction?.(action, clickValue(value));
  };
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

  const renderBody = () => {
    if (spec.kind === "markdown") {
      return (
        <div className={cx("prose-odx text-sm text-fg leading-relaxed space-y-2", scroller(fill))}>
          <Markdown remarkPlugins={[remarkGfm]} components={markdownComponents}>{spec.content || ""}</Markdown>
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
      return <Banner tone="danger">{result.error}</Banner>;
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
          <Button size="sm" onClick={onRefresh} disabled={running}>
            <Icon name="refresh" /> {t("dashboards.runWidget")}
          </Button>
        </div>
      );
    }

    if (spec.kind === "kpi" && result.data.kind === "kpi") {
      const values = result.data.values;
      const toneOf = (val: number) => spec.err_above !== undefined && val > spec.err_above
        ? "text-err"
        : spec.warn_above !== undefined && val > spec.warn_above
          ? "text-warn"
          : "text-fg";
      const compare = values.length > 1;
      return (
        <div className="py-2 flex flex-col gap-1">
          <div className={compare ? "grid grid-cols-[repeat(auto-fit,minmax(120px,1fr))] gap-3" : undefined}>
            {values.map((v) => (
              <div key={v.environment} className="flex flex-col gap-0.5 min-w-0">
                {compare && <span className="text-2xs text-fg-3 truncate">{v.environment}</span>}
                <div className={cx(compare ? "text-2xl" : "text-3xl", "font-semibold tracking-tight mono", toneOf(v.value))}>
                  {formatKpiValue(v.value, spec.format, spec.suffix)}
                </div>
                {v.previous !== undefined && v.previous !== null && <KpiDelta value={v.value} previous={v.previous} />}
                {compare && spec.aggregate.kind !== "count" && (
                  <span className="text-2xs text-fg-3">{t("dashboards.kpiRecords", { count: v.count })}</span>
                )}
              </div>
            ))}
          </div>
          <div className="flex items-center gap-2 text-xs text-fg-3">
            <span className="mono">{spec.model}</span>
            {!compare && spec.aggregate.kind !== "count" && values[0] && (
              <span>· {t("dashboards.kpiRecords", { count: values[0].count })}</span>
            )}
          </div>
        </div>
      );
    }

    if (spec.kind === "chart" && result.data.kind === "chart") {
      if (result.data.points.length === 0) {
        return <div className="py-10 text-center text-xs text-fg-3">{t("views.noRows")}</div>;
      }
      return (
        <ChartWidget
          chartType={spec.chart_type}
          points={result.data.points}
          height={240}
          fill={fill}
          onPointClick={widget.action && widget.action.kind !== "open_record"
            ? (point) => act(point.key ?? point.label)
            : undefined}
        />
      );
    }

    if (spec.kind === "table" && result.data.kind === "table") {
      const rows = result.data.rows;
      const columns = spec.columns ?? [];
      const fieldCols = spec.fields.length > 0
        ? spec.fields
        : rows[0] ? Object.keys(rows[0]).filter((k) => !k.startsWith("_") && !columns.some((c) => c.name === k)) : ["id"];
      const rowEnv = (row: Record<string, unknown>) => (typeof row._environment === "string" ? row._environment : undefined);
      return (
        <div className="flex flex-col gap-2 flex-1 min-h-0">
          <div className="flex items-center justify-between gap-2 text-xs text-fg-3 flex-wrap">
            <span>
              {t("dashboards.rowsShown", { shown: formatNumber(rows.length), total: formatNumber(result.data.total_count) })}
              {" · "}
              <span className="mono">{spec.model}</span>
            </span>
            <div className="flex items-center gap-1.5">
              {exportNote && <span className="text-ok">{exportNote}</span>}
              {openInShell && targetEnv && widgetEnvs.length === 1 && (
                <Button
                  size="sm"
                  onClick={() => openInShell(targetEnv.name, shellCommand({ model: spec.model, method: "search_read", args: [spec.domain], kwargs: { fields: spec.fields, order: spec.order, limit: spec.limit } }))}
                >
                  <Icon name="terminal" /> {t("dashboards.openInTerminal")}
                </Button>
              )}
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
              fields={fieldCols}
              columns={columns}
              environmentLabel={t("dashboards.environment")}
              fill={fill}
              onRowClick={widget.action
                ? (row) => act(widget.action?.kind === "set_param" ? row[widget.action.field ?? "id"] : undefined, row)
                : undefined}
              onOpenRecord={targetEnv
                ? (row) => typeof row.id === "number" && openRecord(spec.model, row.id, rowEnv(row))
                : undefined}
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
          fill={fill}
          onRowClick={widget.action && widget.action.kind !== "open_record" ? (row) => act(row.key) : undefined}
        />
      );
    }

    if (spec.kind === "text" && result.data.kind === "text") {
      return <TextBlock content={result.data.content} fill={fill} />;
    }

    if (spec.kind === "artifact" && result.data.kind === "artifact") {
      const { html, datasets } = result.data;
      const environments = result.environments;
      const datasetsJson = showDatasets ? JSON.stringify(datasets, null, 2) : "";
      return (
        <div className={cx("flex flex-col gap-2", full && "h-full", fill && "flex-1 min-h-0")}>
          <div className="flex items-center justify-end gap-1.5 text-xs">
            <Button size="sm" aria-pressed={showDatasets} onClick={() => setShowDatasets((v) => !v)}>
              {t("dashboards.datasetsJson")}
            </Button>
            <Button size="sm" onClick={() => setFull((v) => !v)}>
              {full ? t("dashboards.exitFullScreen") : t("dashboards.fullScreen")}
            </Button>
            {exportNote && <span className="text-ok">{exportNote}</span>}
            <Button size="sm" onClick={() => void exportArtifact(html, datasets, environments).catch(() => setExportNote(t("dashboards.exportFailed")))}>
              {t("dashboards.exportHtml")}
            </Button>
          </div>
          {artifactErrors.length > 0 && (
            <Banner tone="danger" className="flex items-start gap-2" role="alert">
              <span className="flex-1 min-w-0">
                <strong className="block">{t("dashboards.artifactErrors")}</strong>
                {artifactErrors.map((e) => <span key={e} className="block mono text-2xs break-words">{e}</span>)}
              </span>
              <CopyButton text={artifactErrors.join("\n")} label={t("dashboards.copyErrors")} />
            </Banner>
          )}
          {showDatasets && (
            <div className="relative">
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
              fill={full || fill}
              onOpenRecord={openRecord}
              onOpenUrl={openUrl}
              onQuery={artifactQuery}
              onCopy={artifactCopy}
              onError={onArtifactError}
              loadDocument={ipc.artifactDocumentUrl}
            />
          </div>
        </div>
      );
    }

    return null;
  };

  return (
    <>
    {full && <div className="fixed inset-0 z-40 bg-overlay" onClick={() => setFull(false)} aria-hidden="true" />}
    <section
      ref={(node) => { setNodeRef(node); sectionRef.current = node; }}
      style={full ? undefined : style}
      className={cx(
        full ? "fixed inset-4 z-50 shadow-pop" : "col-span-12 md:[grid-column:var(--gc)]",
        "relative flex flex-col border border-line rounded-md bg-surface overflow-hidden shadow-[0_1px_2px_rgba(0,0,0,0.03)]",
        drag !== null && "ring-2 ring-accent",
      )}
      data-testid={`widget-card-${widget.id}`}
    >
      <header className="flex items-center gap-2 px-3 py-2 border-b border-line bg-surface-2/60">
        {editable ? (
          <button
            type="button"
            className="cursor-grab active:cursor-grabbing text-fg-3 hover:text-fg bg-transparent border-0 p-0.5 flex items-center"
            title={t("dashboards.dragWidget")}
            aria-label={t("dashboards.dragWidget")}
            {...attributes}
            {...listeners}
          >
            <Icon name={kindIcon} />
          </button>
        ) : (
          <span className="text-fg-3 p-0.5 flex items-center" aria-hidden="true"><Icon name={kindIcon} /></span>
        )}
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5 min-w-0">
            <h3 className="m-0 text-sm font-semibold text-fg truncate">{widget.title}</h3>
            {widgetEnvs.map((env) => <Chip key={env.id}>{env.name}</Chip>)}
          </div>
          {widget.description && (
            <p className="m-0 text-2xs text-fg-3 truncate">{widget.description}</p>
          )}
        </div>
        <div className="flex items-center gap-0.5 shrink-0">
          {editable && (
            <button
              type="button"
              className="text-2xs mono px-1.5 py-0.5 rounded-sm border border-line bg-surface text-fg-3 hover:text-fg cursor-pointer"
              title={t("dashboards.cycleWidth")}
              onClick={() => {
                const span = nextSpan(widget.col_span);
                const start = widget.col_start && widget.col_start + span > 13 ? 13 - span : widget.col_start;
                onLayout({ col_start: start, col_span: span, height: widget.height });
              }}
            >
              {widget.col_span}/12
            </button>
          )}
          {spec.kind !== "markdown" && (
            <IconButton
              aria-label={t("dashboards.runWidget")}
              onClick={onRefresh}
              disabled={running}
            >
              <Icon name={running ? "spinner" : "refresh"} className={running ? "animate-spin" : undefined} />
            </IconButton>
          )}
          {editable && (
            <>
              <IconButton aria-label={t("common.edit")} onClick={onEdit}><Icon name="pencil" /></IconButton>
              <IconButton aria-label={t("common.delete")} onClick={onDelete}><Icon name="trash" /></IconButton>
            </>
          )}
        </div>
      </header>
      <div className={cx("p-3 flex-1 min-w-0", (full || fill) && "min-h-0 flex flex-col", fill && "overflow-auto")}>
        {renderBody()}
      </div>
      {editable && !full && EDGES.map((edge) => {
        const horizontal = edge === "left" || edge === "right";
        return (
          <div
            key={edge}
            role="separator"
            aria-orientation={horizontal ? "vertical" : "horizontal"}
            aria-label={t(`dashboards.resizeEdge.${edge}`)}
            aria-valuemin={horizontal ? minSpan : minHeight}
            aria-valuemax={horizontal ? 12 : MAX_HEIGHT}
            aria-valuenow={horizontal ? shown.col_span : Math.round(shown.height ?? sectionRef.current?.offsetHeight ?? minHeight)}
            tabIndex={0}
            className={cx("absolute z-10 hover:bg-accent/40 focus-visible:bg-accent/40 focus-visible:outline-none touch-none", EDGE_CLASSES[edge])}
            onPointerDown={startResize(edge)}
            onKeyDown={resizeByKey(edge)}
            onDoubleClick={horizontal ? undefined : autoHeight}
          />
        );
      })}
      {drag !== null && (
        <span className="absolute top-2 right-3 z-20 text-2xs mono px-1.5 py-0.5 rounded-sm bg-accent text-accent-fg pointer-events-none">
          {drag.col_span}/12{drag.height !== undefined ? ` · ${drag.height}px` : ""}
        </span>
      )}
    </section>
    </>
  );
});
