import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { ComputedColumn, PivotRow } from "../ipc";
import { Icon } from "../Icon";
import CopyButton from "../CopyButton";
import { formatNumber } from "../i18n/format";
import { cx, valuesTable, valuesTables } from "../ui";

type Row = Record<string, unknown>;

// A widget with a fixed height scrolls inside it; otherwise long content stops at 420px.
export const scroller = (fill: boolean) => (fill ? "flex-1 min-h-0 overflow-auto" : "max-h-[420px] overflow-auto");

export function formatCell(value: unknown): string {
  if (value === null || value === undefined || value === false) return "—";
  if (value === true) return "✓";
  if (Array.isArray(value) && value.length === 2 && typeof value[0] === "number" && typeof value[1] === "string") return value[1];
  if (typeof value === "object") return JSON.stringify(value);
  return String(value);
}

/** The value a click hands to a parameter: a many2one gives its id. */
export function clickValue(value: unknown): unknown {
  return Array.isArray(value) && value.length === 2 && typeof value[0] === "number" ? value[0] : value;
}

const TONE: Record<string, string> = { ok: "text-ok", warn: "text-warn", danger: "text-err" };

function sortKey(value: unknown): number | string {
  const v = clickValue(value);
  if (typeof v === "number") return v;
  if (Array.isArray(value)) return formatCell(value).toLowerCase();
  if (v === null || v === undefined || v === false) return "";
  return String(v).toLowerCase();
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
            className={cx("h-full rounded-full", tone === "danger" ? "bg-err" : tone === "warn" ? "bg-warn" : tone === "ok" ? "bg-ok" : "bg-accent")}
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
      ? `${n.toLocaleString(undefined, { maximumFractionDigits: 1 })}%`
      : column.format === "currency"
        ? n.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 })
        : column.format === "number"
          ? n.toLocaleString(undefined, { maximumFractionDigits: 2 })
          : formatCell(value);
  return <span className={toneClass}>{text}</span>;
}

/** A table that sorts by any column, searches its rows and colors computed columns. */
export function DataTable({
  rows,
  fields,
  columns,
  environmentLabel,
  onRowClick,
  onOpenRecord,
  fill = false,
}: {
  rows: Row[];
  fields: string[];
  columns: ComputedColumn[];
  environmentLabel: string;
  onRowClick?: (row: Row) => void;
  onOpenRecord?: (row: Row) => void;
  /** Fill a widget of fixed height instead of capping at 420px. */
  fill?: boolean;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ col: string; desc: boolean } | null>(null);
  const computed = useMemo(() => new Map(columns.map((c) => [c.name, c])), [columns]);
  const compare = rows.some((r) => typeof r._environment === "string");
  const cols = [...(compare ? ["_environment"] : []), ...fields.filter((f) => !computed.has(f)), ...columns.map((c) => c.name)];

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    const found = q ? rows.filter((r) => cols.some((c) => formatCell(r[c]).toLowerCase().includes(q))) : rows;
    if (!sort) return found;
    return [...found].sort((a, b) => {
      const x = sortKey(a[sort.col]);
      const y = sortKey(b[sort.col]);
      const order = typeof x === "number" && typeof y === "number" ? x - y : String(x).localeCompare(String(y));
      return sort.desc ? -order : order;
    });
    // cols derives from fields and columns
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rows, query, sort, fields, columns]);

  const header = (col: string) => (col === "_environment" ? environmentLabel : computed.get(col)?.label || col);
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
                <th key={col} aria-sort={sort?.col === col ? (sort.desc ? "descending" : "ascending") : undefined}>
                  <button
                    type="button"
                    className="inline-flex items-center gap-0.5 bg-transparent border-0 p-0 cursor-pointer text-inherit font-inherit"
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
            {shown.map((row, idx) => (
              <tr
                key={`${String(row._environment ?? "")}-${String(row.id ?? idx)}`}
                className={onRowClick ? "cursor-pointer hover:bg-surface-2" : undefined}
                onClick={onRowClick ? () => onRowClick(row) : undefined}
              >
                {cols.map((col) => {
                  const column = computed.get(col);
                  return (
                    <td key={col} className="mono text-xs">
                      {column ? <ComputedCell column={column} value={row[col]} tone={row[`_tone:${col}`]} /> : formatCell(row[col])}
                    </td>
                  );
                })}
                {onOpenRecord && (
                  <td className="w-7 text-right">
                    {typeof row.id === "number" && (
                      <button
                        type="button"
                        className="text-fg-3 hover:text-fg cursor-pointer bg-transparent border-0 p-0.5"
                        title={t("dashboards.openRecord")}
                        onClick={(e) => { e.stopPropagation(); onOpenRecord(row); }}
                      >
                        <Icon name="external" />
                      </button>
                    )}
                  </td>
                )}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

function num(n: number): string {
  return n.toLocaleString(undefined, { maximumFractionDigits: 2 });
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
  const max = Math.max(1, ...rows.flatMap((r) => r.cells));
  return (
    <div className={cx(valuesTables, scroller(fill))}>
      <table className={valuesTable}>
        <thead>
          <tr>
            <th />
            {!single && columns.map((c) => <th key={c} className="text-right">{c || "—"}</th>)}
            <th className="text-right">{t("dashboards.total")}</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr
              key={row.label}
              className={onRowClick ? "cursor-pointer hover:bg-surface-2" : undefined}
              onClick={onRowClick ? () => onRowClick(row) : undefined}
            >
              <td className="text-xs">{row.label || "—"}</td>
              {!single && row.cells.map((v, i) => (
                <td
                  key={i}
                  className="mono text-xs text-right"
                  // A heat tint shows where the values gather.
                  style={v ? { background: `color-mix(in srgb, var(--accent) ${Math.round((v / max) * 28)}%, transparent)` } : undefined}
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
              <td className="text-xs font-semibold">{t("dashboards.total")}</td>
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
      <div className={cx("prose-odx text-sm text-fg leading-relaxed space-y-2", scroller(fill))}>
        <Markdown remarkPlugins={[remarkGfm]}>{content}</Markdown>
      </div>
    </div>
  );
}

/** The change against the month before. */
export function KpiDelta({ value, previous }: { value: number; previous: number }) {
  const { t } = useTranslation();
  const diff = value - previous;
  const pct = previous ? (diff / Math.abs(previous)) * 100 : null;
  const tone = diff > 0 ? "text-ok" : diff < 0 ? "text-err" : "text-fg-3";
  return (
    <span className={cx("text-2xs mono", tone)} title={t("dashboards.previousValue", { value: num(previous) })}>
      {diff > 0 ? "▲" : diff < 0 ? "▼" : "＝"} {num(Math.abs(diff))}
      {pct !== null && ` (${pct > 0 ? "+" : ""}${pct.toFixed(1)}%)`}
      <span className="text-fg-3"> {t("dashboards.vsPreviousMonth")}</span>
    </span>
  );
}
