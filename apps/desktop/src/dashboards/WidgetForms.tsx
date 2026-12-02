import { useState } from "react";
import { useTranslation } from "react-i18next";
import type {
  ArtifactDataset,
  ArtifactDatasetKind,
  ChartType,
  ComputedColumn,
  DashboardPage,
  DashboardParam,
  Environment,
  KpiAggregate,
  KpiFormat,
  WidgetAction,
  WidgetSpec,
} from "../ipc";
import type { ColumnFormat } from "../bindings/ColumnFormat";
import { Icon } from "../Icon";
import Select from "../Select";
import { FilterGroupEditor, createEmptyRoot, domainToTree, treeToDomain, type FilterGroup } from "../ViewFilterBuilder";
import { Button, IconButton, cx, field } from "../ui";
import { DATE_TYPES, FieldInput, FieldList, ModelInput, NUMERIC_TYPES, useFields } from "./pickers";

// The widget editor's per-kind sub-forms. The dialog keeps each form's state, so switching kinds back and forth keeps
// what was typed; each form turns its state into a spec.

export const WIDGET_KINDS = ["kpi", "table", "chart", "pivot", "text", "markdown", "artifact"] as const;
export type WidgetKind = (typeof WIDGET_KINDS)[number];
const ACTION_KINDS = ["none", "open_record", "set_param", "open_page"] as const;
type ActionKind = (typeof ACTION_KINDS)[number];
type QueryKind = "kpi" | "table" | "chart" | "pivot";
export const isQueryKind = (kind: WidgetKind): kind is QueryKind => kind === "kpi" || kind === "table" || kind === "chart" || kind === "pivot";

export const DEFAULT_ARTIFACT_HTML = `<div id="app" style="font-family: inherit;">Loading…</div>
<script>
  window.odx.onData(function(payload) {
    var el = document.getElementById("app");
    el.innerHTML = "<pre style='margin:0;font-size:12px;white-space:pre-wrap'>" +
      JSON.stringify(payload.datasets, null, 2) + "</pre>";
  });
</script>`;
export const DEFAULT_MARKDOWN = "## Notes\n\n- Checklist item 1\n- Checklist item 2";
const DEFAULT_TEMPLATE = "*{{records}} records*\n{{#each records}}\n- {{name}}\n{{/each}}";
const defaultDataset = (name: string): ArtifactDataset => ({ name, kind: "search_read", model: "res.partner", domain: [], fields: ["id", "name"], groupby: [], limit: 20 });

export function defaultSpanFor(kind: WidgetKind): number {
  if (kind === "kpi") return 4;
  if (kind === "chart" || kind === "markdown" || kind === "text") return 6;
  return 12;
}

/** Datasets only read environments the widget reads. */
const keepEnvironments = (datasets: ArtifactDataset[], envIds: string[]) =>
  datasets.map((d) => (d.environment_id && !envIds.includes(d.environment_id) ? { ...d, environment_id: undefined } : d));

// ── Query widgets (KPI, table, chart, pivot) ──

export type QueryState = {
  model: string;
  filterTree: FilterGroup;
  fields: string[];
  order: string;
  limit: number;
  columns: ComputedColumn[];
  /** The computed columns edited as JSON (the "advanced" view) instead of as rows. */
  columnsJson: boolean;
  columnsText: string;
  totals: boolean;
  lowerIsBetter: boolean;
  target: string;
  sparkField: string;
  sparkGranularity: string;
  compareParam: string;
  seriesGroupby: string;
  pivotColumns: string;
  aggKind: "count" | "sum" | "avg";
  aggField: string;
  kpiFormat: KpiFormat;
  suffix: string;
  warnAbove: string;
  errAbove: string;
  chartType: ChartType;
  groupby: string;
};

export function initQuery(spec: WidgetSpec | undefined, nextId: () => number): QueryState {
  const queried = spec?.kind === "kpi" || spec?.kind === "table" || spec?.kind === "chart" || spec?.kind === "pivot";
  const agg: KpiAggregate = spec?.kind === "kpi" ? spec.aggregate : spec?.kind === "chart" || spec?.kind === "pivot" ? spec.measure : { kind: "count" };
  return {
    // A new widget starts as the KPI default.
    model: !spec ? "account.move" : queried ? spec.model : "res.partner",
    filterTree: domainToTree(!spec ? [["state", "=", "draft"]] : queried ? spec.domain : [], nextId) ?? createEmptyRoot(nextId),
    fields: spec?.kind === "table" ? spec.fields : ["id", "name"],
    order: spec?.kind === "table" || spec?.kind === "chart" ? (spec.order ?? "") : "",
    limit: spec?.kind === "table" || spec?.kind === "chart" || spec?.kind === "pivot" ? spec.limit : 50,
    columns: spec?.kind === "table" ? (spec.columns ?? []) : [],
    columnsJson: false,
    columnsText: "",
    totals: spec?.kind === "table" ? Boolean(spec.totals) : false,
    lowerIsBetter: spec?.kind === "kpi" ? Boolean(spec.lower_is_better) : false,
    target: spec?.kind === "kpi" && spec.target !== undefined ? String(spec.target) : "",
    sparkField: spec?.kind === "kpi" ? (spec.sparkline?.field ?? "") : "",
    sparkGranularity: spec?.kind === "kpi" ? (spec.sparkline?.granularity ?? "day") : "day",
    compareParam: spec?.kind === "kpi" ? (spec.compare_param ?? "") : "",
    seriesGroupby: spec?.kind === "chart" ? (spec.series_groupby ?? "") : "",
    pivotColumns: spec?.kind === "pivot" ? spec.columns : "",
    aggKind: agg.kind,
    aggField: agg.kind === "count" ? "" : agg.field,
    kpiFormat: spec?.kind === "kpi" ? spec.format : "number",
    suffix: spec?.kind === "kpi" ? spec.suffix : "",
    warnAbove: spec?.kind === "kpi" && spec.warn_above !== undefined ? String(spec.warn_above) : "",
    errAbove: spec?.kind === "kpi" && spec.err_above !== undefined ? String(spec.err_above) : "",
    chartType: spec?.kind === "chart" ? spec.chart_type : "bar",
    groupby: spec?.kind === "chart" ? spec.groupby : spec?.kind === "pivot" ? spec.rows : "state",
  };
}

/** A KPI target: a number, an expression over value/previous/count, or none. */
export function parseTarget(text: string): number | string | undefined {
  const clean = text.trim();
  if (!clean) return undefined;
  const n = Number(clean);
  return Number.isFinite(n) ? n : clean;
}

/** Computed columns typed as JSON, or null when that is not an array. */
export function parseColumns(text: string): ComputedColumn[] | null {
  if (!text.trim()) return [];
  try {
    const parsed: unknown = JSON.parse(text);
    return Array.isArray(parsed) ? (parsed as ComputedColumn[]) : null;
  } catch {
    return null;
  }
}

const COLUMN_FORMATS: ColumnFormat[] = ["text", "number", "percent", "currency", "progress"];
const GRANULARITIES = ["day", "week", "month", "quarter", "year"] as const;

/** Computed columns as rows of inputs, with the JSON underneath one toggle away. */
function ColumnsEditor({ q, onChange, error }: { q: QueryState; onChange: (patch: Partial<QueryState>) => void; error: string }) {
  const { t } = useTranslation();
  const set = (i: number, patch: Partial<ComputedColumn>) => onChange({ columns: q.columns.map((c, j) => (j === i ? { ...c, ...patch } : c)) });
  const toggleJson = () => {
    if (!q.columnsJson) { onChange({ columnsJson: true, columnsText: q.columns.length ? JSON.stringify(q.columns, null, 2) : "" }); return; }
    const parsed = parseColumns(q.columnsText);
    // Invalid JSON stays in the JSON view, where the error shows.
    if (parsed) onChange({ columnsJson: false, columns: parsed });
  };
  return (
    <div className="grid gap-1.5">
      <div className="flex items-center justify-between">
        <span className="text-xs font-medium text-fg-2">{t("dashboards.computedColumns")}</span>
        <div className="flex gap-1.5">
          <Button size="sm" aria-pressed={q.columnsJson} onClick={toggleJson}>JSON</Button>
          {!q.columnsJson && (
            <Button size="sm" onClick={() => onChange({ columns: [...q.columns, { name: `col_${q.columns.length + 1}`, label: "", expr: "", format: "text" }] })}>
              <Icon name="plus" /> {t("dashboards.addColumn")}
            </Button>
          )}
        </div>
      </div>
      {q.columnsJson ? (
        <textarea rows={4} className="mono text-xs" aria-label={t("dashboards.computedColumns")} value={q.columnsText}
          placeholder='[{"name": "pct", "label": "%", "expr": "pct(effective_hours, planned_hours)", "format": "progress"}]'
          onChange={(e) => onChange({ columnsText: e.target.value })} />
      ) : q.columns.map((c, i) => (
        <div key={i} className="grid grid-cols-[1fr_1fr_2fr_110px_1.5fr_auto] gap-1.5 items-center">
          <input className="mono text-xs" aria-label={t("dashboards.columnName")} placeholder={t("dashboards.columnName")} value={c.name} onChange={(e) => set(i, { name: e.target.value })} />
          <input className="text-xs" aria-label={t("dashboards.columnLabel")} placeholder={t("dashboards.columnLabel")} value={c.label} onChange={(e) => set(i, { label: e.target.value })} />
          <input className="mono text-xs" aria-label={t("dashboards.columnExpr")} placeholder="pct(effective_hours, planned_hours)" value={c.expr} onChange={(e) => set(i, { expr: e.target.value })} />
          <Select label={t("dashboards.columnFormat")} value={c.format} onChange={(v) => set(i, { format: v as ColumnFormat })}
            options={COLUMN_FORMATS.map((f) => ({ value: f, label: t(`dashboards.columnFormats.${f}`) }))} />
          <input className="mono text-xs" aria-label={t("dashboards.columnTone")} placeholder="if(pct > 100, 'danger', 'ok')" value={c.tone ?? ""} onChange={(e) => set(i, { tone: e.target.value || undefined })} />
          <IconButton aria-label={t("common.delete")} onClick={() => onChange({ columns: q.columns.filter((_, j) => j !== i) })}><Icon name="trash" /></IconButton>
        </div>
      ))}
      <span className={cx("text-2xs", error ? "text-danger" : "text-fg-3")}>{error || t("dashboards.computedColumnsHint")}</span>
    </div>
  );
}

/** The spec, or null when the computed columns are not a JSON array. */
export function querySpec(kind: QueryKind, q: QueryState): WidgetSpec | null {
  const domain = treeToDomain(q.filterTree);
  const aggregate: KpiAggregate = q.aggKind === "count" ? { kind: "count" } : { kind: q.aggKind, field: q.aggField.trim() };
  if (kind === "kpi") {
    return {
      kind: "kpi",
      model: q.model.trim(),
      domain,
      aggregate,
      format: q.kpiFormat,
      suffix: q.suffix.trim(),
      warn_above: q.warnAbove.trim() ? Number(q.warnAbove) : undefined,
      err_above: q.errAbove.trim() ? Number(q.errAbove) : undefined,
      compare_param: q.compareParam || undefined,
      lower_is_better: q.lowerIsBetter || undefined,
      target: parseTarget(q.target),
      sparkline: q.sparkField.trim() ? { field: q.sparkField.trim(), granularity: q.sparkGranularity } : undefined,
    };
  }
  if (kind === "table") {
    const columns = q.columnsJson ? parseColumns(q.columnsText) : q.columns.filter((c) => c.name.trim());
    if (!columns) return null;
    return {
      kind: "table",
      model: q.model.trim(),
      domain,
      fields: q.fields,
      order: q.order.trim() || undefined,
      limit: Math.max(1, Math.min(500, Number(q.limit) || 50)),
      columns: columns.length ? columns : undefined,
      totals: q.totals || undefined,
    };
  }
  if (kind === "chart") {
    return {
      kind: "chart",
      chart_type: q.chartType,
      model: q.model.trim(),
      domain,
      groupby: q.groupby.trim(),
      measure: aggregate,
      limit: Math.max(1, Math.min(100, Number(q.limit) || 12)),
      order: q.order.trim() || undefined,
      series_groupby: q.seriesGroupby.trim() || undefined,
    };
  }
  return {
    kind: "pivot",
    model: q.model.trim(),
    domain,
    rows: q.groupby.trim(),
    columns: q.pivotColumns.trim(),
    measure: aggregate,
    limit: Math.max(1, Math.min(100, Number(q.limit) || 20)),
  };
}

export function QueryFields({
  kind,
  value: q,
  onChange,
  columnsError,
  params,
  nextFilterId,
  envId,
}: {
  kind: QueryKind;
  value: QueryState;
  onChange: (patch: Partial<QueryState>) => void;
  columnsError: string;
  params: DashboardParam[];
  nextFilterId: () => number;
  /** The environment the pickers list models and fields from. */
  envId?: string;
}) {
  const { t } = useTranslation();
  const fields = useFields(envId, q.model);
  const comparable = params.filter((p) => p.kind === "month" || p.kind === "date_range");
  return (
    <>
      <div className="grid grid-cols-12 gap-2.5">
        <div className="col-span-6">
          <label className={field}>
            <span>{t("views.model")}</span>
            <ModelInput envId={envId} label={t("views.model")} value={q.model} onChange={(model) => onChange({ model })} />
          </label>
        </div>
        {kind === "chart" && (
          <>
            <div className="col-span-3">
              <label className={field}>
                <span>{t("dashboards.chartType")}</span>
                <Select
                  label={t("dashboards.chartType")}
                  value={q.chartType}
                  onChange={(v) => onChange({ chartType: v as ChartType })}
                  options={[
                    { value: "bar", label: t("dashboards.chartTypes.bar") },
                    { value: "horizontal_bar", label: t("dashboards.chartTypes.horizontal_bar") },
                    { value: "stacked_bar", label: t("dashboards.chartTypes.stacked_bar") },
                    { value: "line", label: t("dashboards.chartTypes.line") },
                    { value: "area", label: t("dashboards.chartTypes.area") },
                    { value: "stacked_area", label: t("dashboards.chartTypes.stacked_area") },
                    { value: "donut", label: t("dashboards.chartTypes.donut") },
                    { value: "funnel", label: t("dashboards.chartTypes.funnel") },
                  ]}
                />
              </label>
            </div>
            <div className="col-span-3">
              <label className={field}>
                <span>{t("dashboards.groupby")}</span>
                <FieldInput fields={fields} label={t("dashboards.groupby")} value={q.groupby} onChange={(groupby) => onChange({ groupby })} placeholder="date:month" />
              </label>
            </div>
            <div className="col-span-6 col-start-7">
              <label className={field}>
                <span>{t("dashboards.seriesGroupby")}</span>
                <FieldInput fields={fields} label={t("dashboards.seriesGroupby")} value={q.seriesGroupby} onChange={(seriesGroupby) => onChange({ seriesGroupby })} placeholder="stage_id" />
              </label>
            </div>
          </>
        )}
        {kind === "pivot" && (
          <>
            <div className="col-span-3">
              <label className={field}>
                <span>{t("dashboards.pivotRows")}</span>
                <FieldInput fields={fields} label={t("dashboards.pivotRows")} value={q.groupby} onChange={(groupby) => onChange({ groupby })} placeholder="user_ids" />
              </label>
            </div>
            <div className="col-span-3">
              <label className={field}>
                <span>{t("dashboards.pivotColumns")}</span>
                <FieldInput fields={fields} label={t("dashboards.pivotColumns")} value={q.pivotColumns} onChange={(pivotColumns) => onChange({ pivotColumns })} placeholder="stage_id" />
              </label>
            </div>
          </>
        )}
        {kind === "table" && (
          <div className="col-span-12">
            <div className={field}>
              <span>{t("views.fields")}</span>
              <FieldList fields={fields} label={t("views.fields")} value={q.fields} onChange={(list) => onChange({ fields: list })} placeholder="partner_id.name" />
            </div>
          </div>
        )}
      </div>

      {(kind === "kpi" || kind === "chart" || kind === "pivot") && (
        <div className="grid grid-cols-12 gap-2.5">
          <div className="col-span-4">
            <label className={field}>
              <span>{t("dashboards.aggregate")}</span>
              <Select
                label={t("dashboards.aggregate")}
                value={q.aggKind}
                onChange={(v) => onChange({ aggKind: v as QueryState["aggKind"] })}
                options={[
                  { value: "count", label: t("dashboards.aggregates.count") },
                  { value: "sum", label: t("dashboards.aggregates.sum") },
                  { value: "avg", label: t("dashboards.aggregates.avg") },
                ]}
              />
            </label>
          </div>
          {q.aggKind !== "count" && (
            <div className="col-span-4">
              <label className={field}>
                <span>{t("dashboards.aggregateField")}</span>
                <FieldInput fields={fields} label={t("dashboards.aggregateField")} only={(f) => NUMERIC_TYPES.includes(f.type)} value={q.aggField} onChange={(aggField) => onChange({ aggField })} placeholder="amount_total" />
              </label>
            </div>
          )}
          {kind === "kpi" && (
            <>
              <div className="col-span-4">
                <label className={field}>
                  <span>{t("dashboards.kpiFormat")}</span>
                  <Select
                    label={t("dashboards.kpiFormat")}
                    value={q.kpiFormat}
                    onChange={(v) => onChange({ kpiFormat: v as KpiFormat })}
                    options={[
                      { value: "number", label: "Number" },
                      { value: "currency", label: "Currency" },
                      { value: "percent", label: "Percent" },
                    ]}
                  />
                </label>
              </div>
              <div className="col-span-4">
                <label className={field}>
                  <span>{t("dashboards.suffix")}</span>
                  <input value={q.suffix} onChange={(e) => onChange({ suffix: e.target.value })} placeholder="€" />
                </label>
              </div>
              <div className="col-span-4">
                <label className={field}>
                  <span>{t("dashboards.warnAbove")}</span>
                  <input type="number" step="any" value={q.warnAbove} onChange={(e) => onChange({ warnAbove: e.target.value })} />
                </label>
              </div>
              <div className="col-span-4">
                <label className={field}>
                  <span>{t("dashboards.errAbove")}</span>
                  <input type="number" step="any" value={q.errAbove} onChange={(e) => onChange({ errAbove: e.target.value })} />
                </label>
              </div>
              {comparable.length > 0 && (
                <div className="col-span-4">
                  <label className={field}>
                    <span>{t("dashboards.comparePrevious")}</span>
                    <Select
                      label={t("dashboards.comparePrevious")}
                      value={q.compareParam}
                      onChange={(v) => onChange({ compareParam: v })}
                      options={[{ value: "", label: t("dashboards.noCompare") }, ...comparable.map((p) => ({ value: p.id, label: p.label }))]}
                    />
                  </label>
                </div>
              )}
              <div className="col-span-4">
                <label className={field}>
                  <span>{t("dashboards.target")}</span>
                  <input className="mono" value={q.target} onChange={(e) => onChange({ target: e.target.value })} placeholder="1000 · previous * 1.1" />
                </label>
              </div>
              <div className="col-span-4">
                <label className={field}>
                  <span>{t("dashboards.sparklineField")}</span>
                  <FieldInput fields={fields} label={t("dashboards.sparklineField")} only={(f) => DATE_TYPES.includes(f.type)} value={q.sparkField} onChange={(sparkField) => onChange({ sparkField })} placeholder="date" />
                </label>
              </div>
              {q.sparkField.trim() && (
                <div className="col-span-4">
                  <label className={field}>
                    <span>{t("dashboards.sparklineGranularity")}</span>
                    <Select label={t("dashboards.sparklineGranularity")} value={q.sparkGranularity} onChange={(sparkGranularity) => onChange({ sparkGranularity })}
                      options={GRANULARITIES.map((g) => ({ value: g, label: t(`dashboards.granularities.${g}`) }))} />
                  </label>
                </div>
              )}
              <label className="col-span-12 inline-flex items-center gap-1.5 text-xs cursor-pointer">
                <input type="checkbox" checked={q.lowerIsBetter} onChange={(e) => onChange({ lowerIsBetter: e.target.checked })} />
                <span>{t("dashboards.lowerIsBetter")}</span>
              </label>
            </>
          )}
        </div>
      )}

      {(kind === "table" || kind === "chart" || kind === "pivot") && (
        <div className="grid grid-cols-12 gap-2.5">
          <div className="col-span-8">
            <label className={field}>
              <span>{t("views.order")}</span>
              <FieldInput fields={fields} label={t("views.order")} value={q.order} onChange={(order) => onChange({ order })} placeholder="id desc" />
            </label>
          </div>
          <div className="col-span-4">
            <label className={field}>
              <span>{t("views.limit")}</span>
              <input type="number" min={1} max={kind === "table" ? 500 : 100} value={q.limit} onChange={(e) => onChange({ limit: Number(e.target.value) })} />
            </label>
          </div>
        </div>
      )}

      {kind === "table" && (
        <>
          <label className="inline-flex items-center gap-1.5 text-xs cursor-pointer">
            <input type="checkbox" checked={q.totals} onChange={(e) => onChange({ totals: e.target.checked })} />
            <span>{t("dashboards.totalsRow")}</span>
          </label>
          <ColumnsEditor q={q} onChange={onChange} error={columnsError} />
        </>
      )}

      <div className="grid gap-1">
        <span className="text-xs font-medium text-fg-2">{t("views.domain")}</span>
        <FilterGroupEditor group={q.filterTree} onChange={(filterTree) => onChange({ filterTree })} fieldSuggestions={fields.map((f) => f.name)} nextId={nextFilterId} />
      </div>
    </>
  );
}

// ── Datasets (text and artifact widgets share them) ──

export const initDatasets = (spec: WidgetSpec | undefined): ArtifactDataset[] =>
  spec?.kind === "artifact" || spec?.kind === "text" ? spec.datasets : [defaultDataset("records")];

/** A domain typed as JSON; it applies once it parses as an array. */
function DomainInput({ value, onChange, label }: { value: unknown[]; onChange: (domain: unknown[]) => void; label: string }) {
  const [text, setText] = useState(() => JSON.stringify(value));
  const [bad, setBad] = useState(false);
  return (
    <input className={cx("mono text-xs", bad && "border-danger!")} aria-label={label} aria-invalid={bad} value={text} placeholder={'[["state", "=", "posted"]]'}
      onChange={(e) => {
        setText(e.target.value);
        try {
          const parsed: unknown = JSON.parse(e.target.value || "[]");
          setBad(!Array.isArray(parsed));
          if (Array.isArray(parsed)) onChange(parsed);
        } catch { setBad(true); }
      }} />
  );
}

function DatasetRow({ ds, update, remove, envs, envIds }: {
  ds: ArtifactDataset;
  update: (patch: Partial<ArtifactDataset>) => void;
  remove: () => void;
  envs: Environment[];
  envIds: string[];
}) {
  const { t } = useTranslation();
  const envId = ds.environment_id ?? envIds[0];
  const fields = useFields(envId, ds.model);
  return (
    <div className="grid grid-cols-12 gap-1.5 p-2 border border-line rounded-sm bg-surface-2/40 items-end">
      <div className="col-span-3">
        <label className={field}>
          <span>{t("dashboards.datasetName")}</span>
          <input className="mono text-xs" value={ds.name} onChange={(e) => update({ name: e.target.value })} required />
        </label>
      </div>
      <div className="col-span-3">
        <label className={field}>
          <span>{t("dashboards.datasetKind")}</span>
          <Select
            label={t("dashboards.datasetKind")}
            value={ds.kind}
            onChange={(v) => update({ kind: v as ArtifactDatasetKind })}
            options={[
              { value: "search_read", label: "search_read" },
              { value: "read_group", label: "read_group" },
              { value: "search_count", label: "search_count" },
            ]}
          />
        </label>
      </div>
      <div className="col-span-5">
        <label className={field}>
          <span>{t("views.model")}</span>
          <ModelInput envId={envId} label={t("views.model")} className="mono text-xs" value={ds.model} onChange={(model) => update({ model })} />
        </label>
      </div>
      <div className="col-span-1 flex justify-end">
        <IconButton aria-label={t("common.delete")} onClick={remove}>
          <Icon name="trash" />
        </IconButton>
      </div>
      <div className="col-span-12">
        <label className={field}>
          <span>{t("views.domain")}</span>
          <DomainInput label={t("views.domain")} value={ds.domain} onChange={(domain) => update({ domain })} />
        </label>
      </div>
      {ds.kind !== "search_count" && (
        <div className="col-span-6">
          <div className={field}>
            <span>{ds.kind === "read_group" ? t("dashboards.datasetAggregates") : t("views.fields")}</span>
            <FieldList fields={fields} label={t("views.fields")} value={ds.fields} onChange={(list) => update({ fields: list })} placeholder={ds.kind === "read_group" ? "amount_total:sum" : "name"} />
          </div>
        </div>
      )}
      {ds.kind === "read_group" && (
        <div className="col-span-6">
          <div className={field}>
            <span>{t("dashboards.groupby")}</span>
            <FieldList fields={fields} label={t("dashboards.groupby")} value={ds.groupby} onChange={(list) => update({ groupby: list })} placeholder="date:month" />
          </div>
        </div>
      )}
      {ds.kind !== "search_count" && (
        <>
          <div className="col-span-8">
            <label className={field}>
              <span>{t("views.order")}</span>
              <FieldInput fields={fields} label={t("views.order")} className="mono text-xs" value={ds.order ?? ""} onChange={(order) => update({ order: order || undefined })} placeholder="id desc" />
            </label>
          </div>
          <div className="col-span-4">
            <label className={field}>
              <span>{t("views.limit")}</span>
              <input type="number" min={1} max={2000} value={ds.limit} onChange={(e) => update({ limit: Number(e.target.value) })} />
            </label>
          </div>
        </>
      )}
      {envIds.length > 1 && (
        <div className="col-span-12">
          <label className={field}>
            <span>{t("dashboards.environment")}</span>
            <Select
              label={t("dashboards.environment")}
              value={ds.environment_id ?? ""}
              onChange={(v) => update({ environment_id: v || undefined })}
              options={[
                { value: "", label: t("dashboards.firstEnvironment") },
                ...envs.filter((e) => envIds.includes(e.id)).map((e) => ({ value: e.id, label: e.name })),
              ]}
            />
          </label>
        </div>
      )}
    </div>
  );
}

function DatasetsEditor({ datasets, setDatasets, envs, envIds }: {
  datasets: ArtifactDataset[];
  setDatasets: (update: (prev: ArtifactDataset[]) => ArtifactDataset[]) => void;
  envs: Environment[];
  envIds: string[];
}) {
  const { t } = useTranslation();
  return (
    <div className="grid gap-2">
      <div className="flex items-center justify-between">
        <span className="text-xs font-medium text-fg-2">{t("dashboards.artifactDatasets")}</span>
        <Button size="sm" type="button" onClick={() => setDatasets((prev) => [...prev, defaultDataset(`ds_${prev.length + 1}`)])}>
          <Icon name="plus" /> {t("dashboards.addDataset")}
        </Button>
      </div>
      {datasets.map((ds, idx) => (
        <DatasetRow key={idx} ds={ds} envs={envs} envIds={envIds}
          update={(patch) => setDatasets((prev) => prev.map((d, i) => (i === idx ? { ...d, ...patch } : d)))}
          remove={() => setDatasets((prev) => prev.filter((_, i) => i !== idx))} />
      ))}
    </div>
  );
}

type DatasetProps = Parameters<typeof DatasetsEditor>[0];

// ── Text widgets ──

export const initTemplate = (spec: WidgetSpec | undefined) => (spec?.kind === "text" ? spec.template : DEFAULT_TEMPLATE);

export const textSpec = (template: string, datasets: ArtifactDataset[], envIds: string[]): WidgetSpec =>
  ({ kind: "text", template, datasets: keepEnvironments(datasets, envIds) });

export function TextFields({ template, setTemplate, ...datasets }: DatasetProps & { template: string; setTemplate: (template: string) => void }) {
  const { t } = useTranslation();
  return (
    <div className="grid gap-3">
      <DatasetsEditor {...datasets} />
      <label className={field}>
        <span>{t("dashboards.textTemplate")}</span>
        <textarea rows={8} className="mono text-xs" value={template} onChange={(e) => setTemplate(e.target.value)} />
        <span className="text-2xs text-fg-3">{t("dashboards.textTemplateHint", { syntax: "{{dataset}}, {{#each dataset}}{{name}}{{/each}}, {{#if dataset}}…{{else}}…{{/if}}, {{param:id}}, {{= expr}}" })}</span>
      </label>
    </div>
  );
}

// ── Markdown widgets ──

export function MarkdownFields({ markdown, setMarkdown, section, setSection }: {
  markdown: string;
  setMarkdown: (markdown: string) => void;
  section: boolean;
  setSection: (section: boolean) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="grid gap-2">
      <label className="inline-flex items-center gap-1.5 text-xs cursor-pointer">
        <input type="checkbox" checked={section} onChange={(e) => setSection(e.target.checked)} />
        <span>{t("dashboards.sectionHeader")}</span>
      </label>
      <label className={field}>
        <span>{t("dashboards.markdownContent")}</span>
        <textarea rows={section ? 3 : 8} className="mono text-xs" value={markdown} onChange={(e) => setMarkdown(e.target.value)} />
      </label>
    </div>
  );
}

// ── Artifact widgets ──

export type ArtifactState = { html: string; height: number; allowedModels: string };

export const initArtifact = (spec: WidgetSpec | undefined): ArtifactState => spec?.kind === "artifact"
  ? { html: spec.html, height: spec.height, allowedModels: (spec.allowed_models ?? []).join(", ") }
  : { html: DEFAULT_ARTIFACT_HTML, height: 320, allowedModels: "" };

export const artifactSpec = (a: ArtifactState, datasets: ArtifactDataset[], envIds: string[]): WidgetSpec => ({
  kind: "artifact",
  datasets: keepEnvironments(datasets, envIds),
  html: a.html,
  height: Math.max(120, Math.min(1200, Number(a.height) || 320)),
  allowed_models: a.allowedModels.split(/[\s,]+/).map((m) => m.trim()).filter(Boolean),
});

export function ArtifactFields({ value: a, onChange, ...datasets }: DatasetProps & { value: ArtifactState; onChange: (patch: Partial<ArtifactState>) => void }) {
  const { t } = useTranslation();
  return (
    <div className="grid gap-3">
      <DatasetsEditor {...datasets} />
      <div className="grid grid-cols-12 gap-2.5">
        <div className="col-span-4">
          <label className={field}>
            <span>{t("dashboards.artifactHeight")}</span>
            <input type="number" min={120} max={1200} value={a.height} onChange={(e) => onChange({ height: Number(e.target.value) })} />
          </label>
        </div>
        <div className="col-span-8">
          <label className={field}>
            <span>{t("dashboards.allowedModels")}</span>
            <input
              className="mono text-xs"
              value={a.allowedModels}
              placeholder="project.task, account.analytic.line"
              onChange={(e) => onChange({ allowedModels: e.target.value })}
            />
          </label>
          <p className="m-0 mt-1 text-2xs text-fg-3">{t("dashboards.allowedModelsHint")}</p>
        </div>
      </div>
      <label className={field}>
        <span>{t("dashboards.artifactHtml")}</span>
        <textarea rows={9} className="mono text-xs" value={a.html} onChange={(e) => onChange({ html: e.target.value })} />
      </label>
    </div>
  );
}

// ── Page and click action (query and text widgets) ──

export type ActionState = { kind: ActionKind; param: string; field: string; page: string };

export const initAction = (action: WidgetAction | undefined, params: DashboardParam[]): ActionState => ({
  kind: action?.kind ?? "none",
  param: action?.kind === "set_param" ? action.param : (params[0]?.id ?? ""),
  field: action?.kind === "set_param" ? (action.field ?? "") : "",
  page: action?.kind === "set_param" || action?.kind === "open_page" ? (action.page ?? "") : "",
});

export function buildAction(a: ActionState, pages: DashboardPage[]): WidgetAction | undefined {
  if (a.kind === "none") return undefined;
  if (a.kind === "open_record") return { kind: "open_record" };
  if (a.kind === "open_page") return { kind: "open_page", page: a.page || pages[0]?.id || "" };
  return { kind: "set_param", param: a.param, field: a.field.trim() || undefined, page: a.page || undefined };
}

export function PlacementFields({ kind, page, setPage, action, onAction, pages, params }: {
  kind: WidgetKind;
  page: string;
  setPage: (page: string) => void;
  action: ActionState;
  onAction: (patch: Partial<ActionState>) => void;
  pages: DashboardPage[];
  params: DashboardParam[];
}) {
  const { t } = useTranslation();
  return (
    <div className="grid grid-cols-12 gap-2.5 border-t border-line pt-3">
      {pages.length > 0 && (
        <div className="col-span-4">
          <label className={field}>
            <span>{t("dashboards.page")}</span>
            <Select
              label={t("dashboards.page")}
              value={page}
              onChange={setPage}
              options={[{ value: "", label: t("dashboards.firstPage") }, ...pages.map((p) => ({ value: p.id, label: p.title }))]}
            />
          </label>
        </div>
      )}
      {(kind === "table" || kind === "chart" || kind === "pivot") && (
        <>
          <div className="col-span-4">
            <label className={field}>
              <span>{t("dashboards.onClick")}</span>
              <Select
                label={t("dashboards.onClick")}
                value={action.kind}
                onChange={(v) => onAction({ kind: v as ActionKind })}
                options={ACTION_KINDS
                  .filter((k) => (k !== "set_param" || params.length > 0) && (k !== "open_page" || pages.length > 0) && (k !== "open_record" || kind === "table"))
                  .map((k) => ({ value: k, label: t(`dashboards.actions.${k}`) }))}
              />
            </label>
          </div>
          {action.kind === "set_param" && (
            <div className="col-span-4">
              <label className={field}>
                <span>{t("dashboards.actionParam")}</span>
                <Select label={t("dashboards.actionParam")} value={action.param} onChange={(param) => onAction({ param })} options={params.map((p) => ({ value: p.id, label: p.label }))} />
              </label>
            </div>
          )}
          {action.kind === "set_param" && kind === "table" && (
            <div className="col-span-4">
              <label className={field}>
                <span>{t("dashboards.actionField")}</span>
                <input className="mono" value={action.field} onChange={(e) => onAction({ field: e.target.value })} placeholder="user_id" />
              </label>
            </div>
          )}
          {(action.kind === "set_param" || action.kind === "open_page") && pages.length > 0 && (
            <div className="col-span-4">
              <label className={field}>
                <span>{t("dashboards.actionPage")}</span>
                <Select
                  label={t("dashboards.actionPage")}
                  value={action.page}
                  onChange={(page) => onAction({ page })}
                  options={[...(action.kind === "set_param" ? [{ value: "", label: t("dashboards.stayOnPage") }] : []), ...pages.map((p) => ({ value: p.id, label: p.title }))]}
                />
              </label>
            </div>
          )}
        </>
      )}
    </div>
  );
}
