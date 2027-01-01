import { memo, useDeferredValue, useEffect, useMemo, useState, type CSSProperties, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import type { ChartPoint, ComputedColumn, PivotRow, TableColumn } from "../ipc";
import { Icon } from "../Icon";
import CopyButton from "../CopyButton";
import { formatDateTime, formatNumber } from "../i18n/format";
import { lazyComponent } from "../lazyComponent";
import { useStable } from "../pageVisibility";
import { useSeen } from "../useSeen";
import { cellText, isM2o, type Table } from "../table";
import { Button, cx, valuesTable, valuesTables } from "../ui";

type Row = Record<string, unknown>;

const MarkdownView = lazyComponent(() => import("./MarkdownView"));
/** Rendered Markdown; the raw text shows while the renderer's chunk loads. */
export function MarkdownBlock({ content }: { content: string }) {
  return <MarkdownView content={content} fallback={<div className="whitespace-pre-wrap">{content}</div>} />;
}

// Long tables draw their first rows, and more as they are scrolled to: a dashboard of 500-row tables laid out every row on each visit.
const FIRST_ROWS = 60;

/** Past the last drawn row: asks for more when scrolled to. */
function MoreRows({ columns, draw }: { columns: number; draw: () => void }) {
  const { ref, seen } = useSeen<HTMLTableRowElement>();
  useEffect(() => { if (seen) draw(); }, [seen, draw]);
  return <tr ref={ref} aria-hidden="true"><td colSpan={columns} className="h-px p-0! border-0!" /></tr>;
}

// A widget with a fixed height scrolls inside it; otherwise long content stops at 420px.
export const scroller = (fill: boolean) => (fill ? "flex-1 min-h-0 overflow-auto" : "max-h-[420px] overflow-auto");

/** A cell as read on screen: a many2one shows its name, an empty value a dash. */
export function formatCell(value: unknown): string {
  if (value === null || value === undefined || value === false) return "—";
  if (value === true) return "✓";
  return isM2o(value) ? value[1] : cellText(value);
}

const NUMERIC = new Set(["integer", "float", "monetary"]);

/** A cell by its Odoo field type: numbers and money in the app's language, dates and datetimes (stored in UTC) in local
 * time, booleans as marks; other types, or no type, as formatCell. */
export function formatTyped(value: unknown, type?: string, selection?: [string, string][]): string {
  if (type === "selection" && typeof value === "string") return selection?.find(([key]) => key === value)?.[1] ?? value;
  if (type === "boolean") return value ? "✓" : "✗";
  if (typeof value === "number" && type && NUMERIC.has(type)) {
    return formatNumber(value, type === "monetary" ? { minimumFractionDigits: 2, maximumFractionDigits: 2 } : { maximumFractionDigits: 2 });
  }
  if (typeof value === "string" && type === "date" && /^\d{4}-\d{2}-\d{2}$/.test(value)) {
    const [y, m, d] = value.split("-").map(Number);
    return formatDateTime(new Date(y, m - 1, d), { dateStyle: "medium" });
  }
  if (typeof value === "string" && type === "datetime" && /^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}/.test(value)) {
    const at = new Date(`${value.replace(" ", "T")}${/[zZ]|[+-]\d{2}:?\d{2}$/.test(value) ? "" : "Z"}`);
    if (!Number.isNaN(at.getTime())) return formatDateTime(at, { dateStyle: "medium", timeStyle: "short" });
  }
  return formatCell(value);
}

/** Props that make a clickable table row reachable and usable from the keyboard. */
function clickableRow(onClick?: () => void) {
  // `group`: the row's open-record button shows on hover.
  if (!onClick) return { className: "group" };
  return {
    className: "group cursor-pointer hover:bg-surface-2 focus-visible:bg-surface-2 focus-visible:outline-none",
    tabIndex: 0,
    onClick,
    onKeyDown: (event: KeyboardEvent<HTMLTableRowElement>) => {
      if (event.target !== event.currentTarget || (event.key !== "Enter" && event.key !== " ")) return;
      event.preventDefault();
      onClick();
    },
  };
}

/** The value a click hands to a parameter: a many2one gives its id. */
export function clickValue(value: unknown): unknown {
  return Array.isArray(value) && value.length === 2 && typeof value[0] === "number" ? value[0] : value;
}

const TONE: Record<string, string> = { ok: "text-ok", warn: "text-warn", danger: "text-danger" };

export function sortKey(value: unknown): number | string {
  if (isM2o(value)) return value[1].toLowerCase();
  const v = clickValue(value);
  if (typeof v === "number") return v;
  if (Array.isArray(value)) return formatCell(value).toLowerCase();
  if (v === null || v === undefined || v === false) return "";
  return String(v).toLowerCase();
}

export function sortTableRows(rows: Row[], col: string, desc: boolean): Row[] {
  return [...rows].sort((a, b) => {
    const x = sortKey(a[col]);
    const y = sortKey(b[col]);
    const order = typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y));
    return desc ? -order : order;
  });
}

function ComputedCell({ column, value, tone }: { column: ComputedColumn; value: unknown; tone: unknown }) {
  const toneClass = typeof tone === "string" ? TONE[tone] : undefined;
  const n = typeof value === "number" ? value : NaN;
  if (column.format === "progress" && Number.isFinite(n)) {
    const pct = Math.max(0, Math.min(100, n));
    return (
      <div className="flex items-center gap-1.5 min-w-[90px]">
        <div className="flex-1 h-1.5 rounded-full bg-surface-2 overflow-hidden">
          <div
            className={cx("h-full rounded-full", tone === "danger" ? "bg-danger" : tone === "warn" ? "bg-warn" : tone === "ok" ? "bg-ok" : "bg-accent")}
            style={{ width: `${pct}%` }}
          />
        </div>
        <span className={cx("text-2xs w-9 text-right", toneClass)}>{Math.round(n)}%</span>
      </div>
    );
  }
  const text = !Number.isFinite(n)
    ? formatCell(value)
    : column.format === "percent"
      ? `${formatNumber(n, { maximumFractionDigits: 1 })}%`
      : column.format === "currency"
        ? formatNumber(n, { minimumFractionDigits: 2, maximumFractionDigits: 2 })
        : column.format === "number"
          ? num(n)
          : formatCell(value);
  return <span className={toneClass}>{text}</span>;
}

/** One row. Memoized: typing in the search re-renders only the rows that change. */
const DataRow = memo(function DataRow({ row, cols, computed, info, onClick, onOpen }: {
  row: Row; cols: string[]; computed: Map<string, ComputedColumn>; info: Map<string, TableColumn>;
  onClick?: (row: Row) => void; onOpen?: (row: Row) => void;
}) {
  const { t } = useTranslation();
  const typeOf = (col: string) => info.get(col)?.type;
  const numeric = (col: string) => NUMERIC.has(typeOf(col) ?? "");
  return (
    <tr
      {...clickableRow(onClick && (() => onClick(row)))}
    >
      {cols.map((col) => {
        const column = computed.get(col);
        return (
          <td key={col} className={cx("text-xs", (numeric(col) || column || col === "id") && "mono", numeric(col) && "text-right!", (numeric(col) || typeOf(col)?.startsWith("date")) && "whitespace-nowrap")}>
            {column ? <ComputedCell column={column} value={row[col]} tone={row[`_tone:${col}`]} /> : formatTyped(row[col], typeOf(col), info.get(col)?.selection)}
          </td>
        );
      })}
      {onOpen && (
        <td className="w-7 text-right">
          {typeof row.id === "number" && (
            <button
              type="button"
              className="text-fg-3 hover:text-fg cursor-pointer bg-transparent border-0 p-0.5 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
              title={t("dashboards.openRecord")}
              onClick={(e) => { e.stopPropagation(); onOpen(row); }}
            >
              <Icon name="external" />
            </button>
          )}
        </td>
      )}
    </tr>
  );
});

/** A table that sorts by any column, searches its rows and colors computed columns. */
export const DataTable = memo(function DataTable({
  rows,
  fields,
  columns,
  environmentLabel,
  onRowClick,
  onOpenRecord,
  fill = false,
  fieldInfo,
  totals,
  totalCount,
  onLoadMore,
}: {
  rows: Row[];
  fields: string[];
  columns: ComputedColumn[];
  environmentLabel: string;
  onRowClick?: (row: Row) => void;
  onOpenRecord?: (row: Row) => void;
  /** Fill a widget of fixed height instead of capping at 420px. */
  fill?: boolean;
  /** Labels and types of `fields`, from the run. */
  fieldInfo?: TableColumn[];
  /** Field → sum over every matching record: a totals row. */
  totals?: Record<string, number>;
  totalCount?: number;
  /** Fetches the next page; shown while fewer than totalCount rows are loaded. */
  onLoadMore?: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  // Typing stays quick: the rows follow behind.
  const search = useDeferredValue(query);
  const [sort, setSort] = useState<{ col: string; desc: boolean } | null>(null);
  const computed = useMemo(() => new Map(columns.map((c) => [c.name, c])), [columns]);
  const compare = rows.some((r) => typeof r._environment === "string");
  const cols = useMemo(() => [...(compare ? ["_environment"] : []), ...fields.filter((f) => !computed.has(f)), ...columns.map((c) => c.name)], [compare, fields, columns, computed]);
  const rowClick = useStable((row: Row) => onRowClick?.(row));
  const openRecord = useStable((row: Row) => onOpenRecord?.(row));

  const info = useMemo(() => new Map((fieldInfo ?? []).map((c) => [c.name, c])), [fieldInfo]);
  const typeOf = (col: string) => info.get(col)?.type;

  const shown = useMemo(() => {
    const q = search.trim().toLowerCase();
    const found = q
      ? rows.filter((r) =>
          cols.some((c) => {
            const raw = formatCell(r[c]).toLowerCase();
            if (raw.includes(q)) return true;
            const typed = formatTyped(r[c], info.get(c)?.type, info.get(c)?.selection).toLowerCase();
            return typed !== raw && typed.includes(q);
          }),
        )
      : rows;
    if (!sort) return found;
    return sortTableRows(found, sort.col, sort.desc);
  }, [rows, search, sort, cols, info]);

  const [drawn, setDrawn] = useState(FIRST_ROWS);
  const drawMore = useStable(() => setDrawn((n) => n * 2));
  // Another search or order draws from the top again. During render, not in an effect: that would first draw every row.
  const [drawnFor, setDrawnFor] = useState({ search, sort });
  if (drawnFor.search !== search || drawnFor.sort !== sort) {
    setDrawnFor({ search, sort });
    setDrawn(FIRST_ROWS);
  }

  const numeric = (col: string) => NUMERIC.has(typeOf(col) ?? "");
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState(false);
  const more = () => {
    if (!onLoadMore) return;
    setLoading(true);
    setLoadError(false);
    onLoadMore().catch(() => setLoadError(true)).finally(() => setLoading(false));
  };
  const header = (col: string) => (col === "_environment" ? environmentLabel : computed.get(col)?.label || info.get(col)?.label || col);
  const toggleSort = (col: string) =>
    setSort((s) => (s?.col !== col ? { col, desc: false } : s.desc ? null : { col, desc: true }));

  return (
    <div className={cx("flex flex-col gap-1.5 min-h-0", fill && "flex-1")}>
      {rows.length > 8 && (
        <label className="flex items-center gap-1.5 text-xs text-fg-3 border border-line rounded-sm px-2 py-1 bg-surface">
          <Icon name="search" />
          <input
            className="flex-1 bg-transparent border-0 outline-none text-fg text-xs"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("dashboards.searchRows")}
            aria-label={t("dashboards.searchRows")}
          />
          {query && <span>{formatNumber(shown.length)}</span>}
        </label>
      )}
      <div className={cx(valuesTables, scroller(fill))}>
        <table className={valuesTable}>
          <thead>
            <tr>
              {cols.map((col) => (
                <th key={col} className={numeric(col) ? "text-right!" : undefined} aria-sort={sort?.col === col ? (sort.desc ? "descending" : "ascending") : undefined}>
                  <button
                    type="button"
                    className="inline-flex items-center gap-0.5 bg-transparent border-0 p-0 cursor-pointer text-inherit font-[inherit]"
                    onClick={() => toggleSort(col)}
                  >
                    {header(col)}
                    {sort?.col === col && <Icon name={sort.desc ? "caretDown" : "caretUp"} />}
                  </button>
                </th>
              ))}
              {onOpenRecord && <th className="w-7" />}
            </tr>
          </thead>
          <tbody>
            {shown.slice(0, drawn).map((row, idx) => (
              <DataRow key={`${String(row._environment ?? "")}-${String(row.id ?? idx)}`} row={row} cols={cols} computed={computed} info={info}
                onClick={onRowClick && rowClick} onOpen={onOpenRecord && openRecord} />
            ))}
            {drawn < shown.length && <MoreRows key={drawn} columns={cols.length + (onOpenRecord ? 1 : 0)} draw={drawMore} />}
          </tbody>
          {totals && Object.keys(totals).length > 0 && (
            <tfoot>
              <tr>
                {cols.map((col, i) => (
                  <td key={col} className={cx("mono text-xs font-semibold", numeric(col) && "text-right! whitespace-nowrap")}>
                    {totals[col] !== undefined ? formatTyped(totals[col], typeOf(col) ?? "float") : i === 0 ? t("dashboards.total") : ""}
                  </td>
                ))}
                {onOpenRecord && <td />}
              </tr>
            </tfoot>
          )}
        </table>
      </div>
      {onLoadMore && totalCount !== undefined && rows.length < totalCount && (
        <div className="flex items-center justify-center gap-2">
          <Button size="sm" disabled={loading} onClick={more}>
            {loading && <Icon name="spinner" className="animate-spin" />}
            {t("dashboards.loadMore", { shown: formatNumber(rows.length), total: formatNumber(totalCount) })}
          </Button>
          {loadError && <span className="text-2xs text-danger">{t("dashboards.loadMoreFailed")}</span>}
        </div>
      )}
    </div>
  );
});

function num(n: number): string {
  return formatNumber(n, { maximumFractionDigits: 2 });
}

// The row label stays in view while the values scroll sideways; a long one is cut, its tooltip has it whole.
const PIVOT_LABEL = "sticky left-0 z-1 bg-surface text-xs";
const pivotLabel = (text: string) => <span className="block max-w-[180px] truncate" title={text}>{text}</span>;

/** Largest absolute cell value across pivot rows (at least 1 so division is safe). */
export function pivotMaxAbs(rows: PivotRow[]): number {
  let maxAbs = 1;
  for (const row of rows) {
    for (const v of row.cells) {
      const abs = Math.abs(v);
      if (Number.isFinite(abs) && abs > maxAbs) maxAbs = abs;
    }
  }
  return maxAbs;
}

/** Heat-tint style for a pivot cell, using magnitude so negative values never yield negative percentages. */
export function pivotHeatStyle(value: number, maxAbs: number): CSSProperties | undefined {
  if (!value || !Number.isFinite(value) || maxAbs <= 0) return undefined;
  const pct = Math.min(28, Math.round((Math.abs(value) / maxAbs) * 28));
  if (pct <= 0) return undefined;
  const color = value < 0 ? "var(--danger)" : "var(--accent)";
  return { background: `color-mix(in srgb, ${color} ${pct}%, transparent)` };
}

/** Converts a pivot result into a Table suitable for CSV/JSON export. */
export function pivotRowsTable({
  columns,
  rows,
  columnTotals,
  total,
  rowHeader = "Row",
  totalLabel = "Total",
  model,
}: {
  columns: string[];
  rows: PivotRow[];
  columnTotals: number[];
  total: number;
  rowHeader?: string;
  totalLabel?: string;
  model?: string;
}): Table {
  const single = columns.length === 1 && columns[0] === "";
  const header = single ? [rowHeader, totalLabel] : [rowHeader, ...columns.map((c) => c || "—"), totalLabel];
  const body = rows.map((row) => (single ? [row.label || "—", row.total] : [row.label || "—", ...row.cells, row.total]));
  if (rows.length > 1) {
    body.push(single ? [totalLabel, total] : [totalLabel, ...columnTotals, total]);
  }
  return { columns: header, rows: body, model };
}

/** Rows by columns with totals; a click on a row label hands its group value to the widget's action. */
export function PivotTable({
  columns,
  rows,
  columnTotals,
  total,
  onRowClick,
  fill = false,
}: {
  columns: string[];
  rows: PivotRow[];
  columnTotals: number[];
  total: number;
  onRowClick?: (row: PivotRow) => void;
  fill?: boolean;
}) {
  const { t } = useTranslation();
  // One unnamed column: a plain grouped list.
  const single = columns.length === 1 && columns[0] === "";
  const maxAbs = useMemo(() => pivotMaxAbs(rows), [rows]);
  return (
    <div className={cx(valuesTables, scroller(fill))}>
      <table className={valuesTable}>
        <thead>
          <tr>
            <th className={PIVOT_LABEL} />
            {!single && columns.map((c) => <th key={c} className="text-right">{c || "—"}</th>)}
            <th className="text-right">{t("dashboards.total")}</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr
              key={row.label}
              {...clickableRow(onRowClick && (() => onRowClick(row)))}
            >
              <td className={PIVOT_LABEL}>{pivotLabel(row.label || "—")}</td>
              {!single && row.cells.map((v, i) => (
                <td
                  key={i}
                  className="mono text-xs text-right"
                  style={pivotHeatStyle(v, maxAbs)}
                >
                  {v ? num(v) : "·"}
                </td>
              ))}
              <td className="mono text-xs text-right font-semibold">{num(row.total)}</td>
            </tr>
          ))}
        </tbody>
        {rows.length > 1 && (
          <tfoot>
            <tr>
              <td className={cx(PIVOT_LABEL, "font-semibold")}>{pivotLabel(t("dashboards.total"))}</td>
              {!single && columnTotals.map((v, i) => <td key={i} className="mono text-xs text-right font-semibold">{num(v)}</td>)}
              <td className="mono text-xs text-right font-semibold">{num(total)}</td>
            </tr>
          </tfoot>
        )}
      </table>
    </div>
  );
}

/** Rendered template text (Markdown) with a button that copies the raw text, e.g. for a status update. */
export function TextBlock({ content, fill = false }: { content: string; fill?: boolean }) {
  const { t } = useTranslation();
  return (
    <div className={cx("flex flex-col gap-2", fill && "flex-1 min-h-0")}>
      <div className="flex justify-end">
        <CopyButton text={content} label={t("dashboards.copyText")} />
      </div>
      <div className={cx("prose-odx text-sm text-fg leading-relaxed", scroller(fill))}>
        <MarkdownBlock content={content} />
      </div>
    </div>
  );
}

/** The change against the period before; with `lowerIsBetter` a drop is the good news. */
export function KpiDelta({
  value,
  previous,
  lowerIsBetter = false,
  periodLabel,
  previousTitle,
}: {
  value: number;
  previous: number;
  lowerIsBetter?: boolean;
  /** Optional comparison period label (defaults to "vs previous period"). */
  periodLabel?: string;
  /** Optional tooltip title for the previous value. */
  previousTitle?: string;
}) {
  const { t } = useTranslation();
  const diff = value - previous;
  const pct = previous ? (diff / Math.abs(previous)) * 100 : null;
  const good = lowerIsBetter ? diff < 0 : diff > 0;
  const tone = diff === 0 ? "text-fg-3" : good ? "text-ok" : "text-danger";
  return (
    <span className={cx("text-2xs mono", tone)} title={previousTitle ?? t("dashboards.previousValue", { value: num(previous) })}>
      {diff > 0 ? "▲" : diff < 0 ? "▼" : "＝"} {num(Math.abs(diff))}
      {pct !== null && ` (${pct > 0 ? "+" : ""}${formatNumber(pct, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}%)`}
      <span className="text-fg-3"> {periodLabel ?? t("dashboards.vsPreviousMonth")}</span>
    </span>
  );
}

/** Points of a sparkline in a 100×28 box: the oldest at the left, the range from the lowest to the highest value. */
export function sparklinePath(values: number[]): string {
  if (values.length === 0) return "";
  const min = Math.min(...values);
  const span = Math.max(...values) - min || 1;
  const step = values.length > 1 ? 100 / (values.length - 1) : 0;
  return values.map((v, i) => `${Math.round(i * step * 100) / 100},${Math.round((26 - ((v - min) / span) * 24) * 100) / 100}`).join(" ");
}

/** The KPI's trend as a line (inline SVG: no chart library for a few points). */
export function KpiSparkline({ points }: { points: ChartPoint[] }) {
  if (points.length < 2) return null;
  const first = points[0];
  const last = points[points.length - 1];
  return (
    <svg className="w-full h-7 text-accent-text overflow-visible" viewBox="0 0 100 28" preserveAspectRatio="none" role="img"
      aria-label={`${first.label}: ${num(first.value)} → ${last.label}: ${num(last.value)}`}>
      <title>{`${first.label}: ${num(first.value)} → ${last.label}: ${num(last.value)}`}</title>
      <polyline points={sparklinePath(points.map((p) => p.value))} fill="none" stroke="currentColor" strokeWidth={1.5} vectorEffect="non-scaling-stroke" strokeLinejoin="round" />
    </svg>
  );
}

/** How far the value is towards its target. */
export function KpiProgress({ progress, target, lowerIsBetter = false }: { progress: number; target?: number; lowerIsBetter?: boolean }) {
  const { t } = useTranslation();
  const reached = lowerIsBetter ? progress <= 1 : progress >= 1;
  return (
    <div className="grid gap-0.5" title={target !== undefined ? t("dashboards.targetValue", { value: num(target) }) : undefined}>
      <div className="h-1.5 rounded-full bg-surface-2 overflow-hidden">
        <div className={cx("h-full rounded-full", reached ? "bg-ok" : lowerIsBetter ? "bg-warn" : "bg-accent")} style={{ width: `${Math.max(0, Math.min(100, progress * 100))}%` }} />
      </div>
      <span className="text-2xs text-fg-3">
        {t("dashboards.ofTarget", { pct: formatNumber(progress * 100, { maximumFractionDigits: 0 }), target: target !== undefined ? num(target) : "—" })}
      </span>
    </div>
  );
}
