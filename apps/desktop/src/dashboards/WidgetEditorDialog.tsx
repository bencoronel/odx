import { useEffect, useRef, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useTranslation } from "react-i18next";
import type {
  ArtifactDataset,
  ArtifactDatasetKind,
  ChartType,
  ComputedColumn,
  DashboardPage,
  DashboardParam,
  DashboardWidget,
  Environment,
  KpiAggregate,
  KpiFormat,
  WidgetSpec,
} from "../ipc";
import { Icon } from "../Icon";
import Select from "../Select";
import { dialogContent, dialogOverlay } from "../ConfirmDialog";
import { FilterGroupEditor, createEmptyRoot, domainToTree, treeToDomain, type FilterGroup } from "../ViewFilterBuilder";
import { Button, IconButton, field } from "../ui";

const WIDGET_KINDS = ["kpi", "table", "chart", "pivot", "text", "markdown", "artifact"] as const;
const ACTION_KINDS = ["none", "open_record", "set_param", "open_page"] as const;
type ActionKind = (typeof ACTION_KINDS)[number];
type WidgetKind = (typeof WIDGET_KINDS)[number];

const DEFAULT_ARTIFACT_HTML = `<div id="app" style="font-family: inherit;">Loading…</div>
<script>
  window.odx.onData(function(payload) {
    var el = document.getElementById("app");
    el.innerHTML = "<pre style='margin:0;font-size:12px;white-space:pre-wrap'>" +
      JSON.stringify(payload.datasets, null, 2) + "</pre>";
  });
</script>`;

function defaultSpec(kind: WidgetKind): WidgetSpec {
  switch (kind) {
    case "kpi":
      return {
        kind: "kpi",
        model: "account.move",
        domain: [["state", "=", "draft"]],
        aggregate: { kind: "count" },
        format: "number",
        suffix: "",
      };
    case "table":
      return {
        kind: "table",
        model: "res.partner",
        domain: [],
        fields: ["id", "name", "email"],
        order: "id desc",
        limit: 50,
      };
    case "chart":
      return {
        kind: "chart",
        chart_type: "bar",
        model: "sale.order",
        domain: [],
        groupby: "state",
        measure: { kind: "count" },
        limit: 12,
      };
    case "pivot":
      return {
        kind: "pivot",
        model: "project.task",
        domain: [],
        rows: "user_ids",
        columns: "stage_id",
        measure: { kind: "count" },
        limit: 20,
      };
    case "text":
      return {
        kind: "text",
        template: "*{{records}} records*\n{{#each records}}\n- {{name}}\n{{/each}}",
        datasets: [{ name: "records", kind: "search_read", model: "res.partner", domain: [], fields: ["id", "name"], groupby: [], limit: 20 }],
      };
    case "markdown":
      return {
        kind: "markdown",
        content: "## Notes\n\n- Checklist item 1\n- Checklist item 2",
      };
    case "artifact":
      return {
        kind: "artifact",
        datasets: [
          {
            name: "records",
            kind: "search_read",
            model: "res.partner",
            domain: [],
            fields: ["id", "name"],
            groupby: [],
            limit: 20,
          },
        ],
        html: DEFAULT_ARTIFACT_HTML,
        height: 320,
      };
  }
}

function defaultSpanFor(kind: WidgetKind): number {
  if (kind === "kpi") return 4;
  if (kind === "chart" || kind === "markdown" || kind === "text") return 6;
  return 12;
}

export function WidgetEditorDialog({
  initial,
  envs,
  pages = [],
  params = [],
  defaultPage,
  onSave,
  onClose,
}: {
  initial: DashboardWidget | null;
  envs: Environment[];
  pages?: DashboardPage[];
  params?: DashboardParam[];
  defaultPage?: string;
  onSave: (widget: DashboardWidget) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const idCounter = useRef(1);
  const nextFilterId = () => idCounter.current++;
  const [title, setTitle] = useState(initial?.title ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [colSpan, setColSpan] = useState<number>(initial?.col_span ?? 4);
  const [envIds, setEnvIds] = useState<string[]>(initial?.environment_ids ?? (envs[0] ? [envs[0].id] : []));
  const toggleEnv = (id: string) =>
    setEnvIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  const [kind, setKind] = useState<WidgetKind>(initial?.spec.kind ?? "kpi");

  // Query-based fields
  const initSpec = initial?.spec ?? defaultSpec("kpi");
  const queried = initSpec.kind === "kpi" || initSpec.kind === "table" || initSpec.kind === "chart" || initSpec.kind === "pivot";
  const [model, setModel] = useState(queried ? initSpec.model : "res.partner");
  const [filterTree, setFilterTree] = useState<FilterGroup>(() => {
    const dom = queried ? initSpec.domain : [];
    return domainToTree(dom, nextFilterId) ?? createEmptyRoot(nextFilterId);
  });
  const [fieldsText, setFieldsText] = useState(
    initSpec.kind === "table" ? initSpec.fields.join(", ") : "id, name",
  );
  const [order, setOrder] = useState(
    initSpec.kind === "table" || initSpec.kind === "chart" ? (initSpec.order ?? "") : "",
  );
  const [limit, setLimit] = useState(
    initSpec.kind === "table" || initSpec.kind === "chart" || initSpec.kind === "pivot" ? initSpec.limit : 50,
  );
  const [page, setPage] = useState(initial?.page ?? defaultPage ?? "");
  const [actionKind, setActionKind] = useState<ActionKind>(initial?.action?.kind ?? "none");
  const [actionParam, setActionParam] = useState(initial?.action?.kind === "set_param" ? initial.action.param : (params[0]?.id ?? ""));
  const [actionField, setActionField] = useState(initial?.action?.kind === "set_param" ? (initial.action.field ?? "") : "");
  const [actionPage, setActionPage] = useState(
    initial?.action?.kind === "set_param" || initial?.action?.kind === "open_page" ? (initial.action.page ?? "") : "",
  );
  const [columnsText, setColumnsText] = useState(
    initSpec.kind === "table" && initSpec.columns?.length ? JSON.stringify(initSpec.columns, null, 2) : "",
  );
  const [columnsError, setColumnsError] = useState("");
  const [compareParam, setCompareParam] = useState(initSpec.kind === "kpi" ? (initSpec.compare_param ?? "") : "");
  const [seriesGroupby, setSeriesGroupby] = useState(initSpec.kind === "chart" ? (initSpec.series_groupby ?? "") : "");
  const [pivotColumns, setPivotColumns] = useState(initSpec.kind === "pivot" ? initSpec.columns : "");
  const [template, setTemplate] = useState(
    initSpec.kind === "text" ? initSpec.template : (defaultSpec("text") as Extract<WidgetSpec, { kind: "text" }>).template,
  );
  const monthParams = params.filter((p) => p.kind === "month");

  // KPI / Chart aggregate
  const initAgg: KpiAggregate = initSpec.kind === "kpi" ? initSpec.aggregate : initSpec.kind === "chart" || initSpec.kind === "pivot" ? initSpec.measure : { kind: "count" };
  const [aggKind, setAggKind] = useState<"count" | "sum" | "avg">(initAgg.kind);
  const [aggField, setAggField] = useState(initAgg.kind === "count" ? "" : initAgg.field);
  const [kpiFormat, setKpiFormat] = useState<KpiFormat>(initSpec.kind === "kpi" ? initSpec.format : "number");
  const [suffix, setSuffix] = useState(initSpec.kind === "kpi" ? initSpec.suffix : "");
  const [warnAbove, setWarnAbove] = useState(initSpec.kind === "kpi" && initSpec.warn_above !== undefined ? String(initSpec.warn_above) : "");
  const [errAbove, setErrAbove] = useState(initSpec.kind === "kpi" && initSpec.err_above !== undefined ? String(initSpec.err_above) : "");

  // Chart specific
  const [chartType, setChartType] = useState<ChartType>(initSpec.kind === "chart" ? initSpec.chart_type : "bar");
  const [groupby, setGroupby] = useState(initSpec.kind === "chart" ? initSpec.groupby : initSpec.kind === "pivot" ? initSpec.rows : "state");

  // Markdown specific
  const [markdown, setMarkdown] = useState(initSpec.kind === "markdown" ? initSpec.content : "");

  // Artifact specific
  const [artifactHtml, setArtifactHtml] = useState(initSpec.kind === "artifact" ? initSpec.html : DEFAULT_ARTIFACT_HTML);
  const [artifactHeight, setArtifactHeight] = useState(initSpec.kind === "artifact" ? initSpec.height : 320);
  const [allowedModels, setAllowedModels] = useState(initSpec.kind === "artifact" ? (initSpec.allowed_models ?? []).join(", ") : "");
  const [datasets, setDatasets] = useState<ArtifactDataset[]>(
    initSpec.kind === "artifact" || initSpec.kind === "text"
      ? initSpec.datasets
      : (defaultSpec("artifact") as Extract<WidgetSpec, { kind: "artifact" }>).datasets,
  );

  useEffect(() => {
    if (!initial) {
      setColSpan(defaultSpanFor(kind));
      if (kind === "markdown" && !markdown) {
        const s = defaultSpec("markdown");
        if (s.kind === "markdown") setMarkdown(s.content);
      }
      if (kind === "chart" && limit > 100) setLimit(12);
    }
  }, [kind, initial, markdown, limit]);

  const buildAggregate = (): KpiAggregate => {
    if (aggKind === "sum") return { kind: "sum", field: aggField.trim() };
    if (aggKind === "avg") return { kind: "avg", field: aggField.trim() };
    return { kind: "count" };
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const id = initial?.id || `w-${crypto.randomUUID().slice(0, 8)}`;
    const domain = treeToDomain(filterTree);
    let columns: ComputedColumn[] | undefined;
    if (kind === "table" && columnsText.trim()) {
      try {
        const parsed: unknown = JSON.parse(columnsText);
        if (!Array.isArray(parsed)) throw new Error("array");
        columns = parsed as ComputedColumn[];
      } catch {
        setColumnsError(t("dashboards.invalidColumns"));
        return;
      }
    }
    let spec: WidgetSpec;
    if (kind === "kpi") {
      spec = {
        kind: "kpi",
        model: model.trim(),
        domain,
        aggregate: buildAggregate(),
        format: kpiFormat,
        suffix: suffix.trim(),
        warn_above: warnAbove.trim() ? Number(warnAbove) : undefined,
        err_above: errAbove.trim() ? Number(errAbove) : undefined,
        compare_param: compareParam || undefined,
      };
    } else if (kind === "table") {
      spec = {
        kind: "table",
        model: model.trim(),
        domain,
        fields: fieldsText.split(",").map((s) => s.trim()).filter(Boolean),
        order: order.trim() || undefined,
        limit: Math.max(1, Math.min(500, Number(limit) || 50)),
        columns,
      };
    } else if (kind === "chart") {
      spec = {
        kind: "chart",
        chart_type: chartType,
        model: model.trim(),
        domain,
        groupby: groupby.trim(),
        measure: buildAggregate(),
        limit: Math.max(1, Math.min(100, Number(limit) || 12)),
        order: order.trim() || undefined,
        series_groupby: seriesGroupby.trim() || undefined,
      };
    } else if (kind === "pivot") {
      spec = {
        kind: "pivot",
        model: model.trim(),
        domain,
        rows: groupby.trim(),
        columns: pivotColumns.trim(),
        measure: buildAggregate(),
        limit: Math.max(1, Math.min(100, Number(limit) || 20)),
      };
    } else if (kind === "text") {
      spec = { kind: "text", template, datasets: datasets.map((d) => (d.environment_id && !envIds.includes(d.environment_id) ? { ...d, environment_id: undefined } : d)) };
    } else if (kind === "markdown") {
      spec = { kind: "markdown", content: markdown };
    } else {
      spec = {
        kind: "artifact",
        datasets: datasets.map((d) => (d.environment_id && !envIds.includes(d.environment_id) ? { ...d, environment_id: undefined } : d)),
        html: artifactHtml,
        height: Math.max(120, Math.min(1200, Number(artifactHeight) || 320)),
        allowed_models: allowedModels.split(/[\s,]+/).map((m) => m.trim()).filter(Boolean),
      };
    }
    onSave({
      id,
      title: title.trim() || t(`dashboards.widgetKinds.${kind}`),
      description: description.trim(),
      col_span: colSpan,
      // Kept in the environments list's order, so results read in a stable order.
      environment_ids: envs.filter((e) => envIds.includes(e.id)).map((e) => e.id),
      page: page || undefined,
      action: actionKind === "none"
        ? undefined
        : actionKind === "open_record"
          ? { kind: "open_record" }
          : actionKind === "open_page"
            ? { kind: "open_page", page: actionPage || pages[0]?.id || "" }
            : { kind: "set_param", param: actionParam, field: actionField.trim() || undefined, page: actionPage || undefined },
      spec,
    });
  };

  const updateDataset = (idx: number, patch: Partial<ArtifactDataset>) => {
    setDatasets((prev) => prev.map((d, i) => (i === idx ? { ...d, ...patch } : d)));
  };

  const datasetsEditor = (
                  <div className="grid gap-2">
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-medium text-fg-2">{t("dashboards.artifactDatasets")}</span>
                      <Button
                        size="sm"
                        type="button"
                        onClick={() => setDatasets((prev) => [
                          ...prev,
                          { name: `ds_${prev.length + 1}`, kind: "search_read", model: "res.partner", domain: [], fields: ["id", "name"], groupby: [], limit: 20 },
                        ])}
                      >
                        <Icon name="plus" /> {t("dashboards.addDataset")}
                      </Button>
                    </div>
                    {datasets.map((ds, idx) => (
                      <div key={idx} className="grid grid-cols-12 gap-1.5 p-2 border border-line rounded-sm bg-surface-2/40 items-end">
                        <div className="col-span-3">
                          <label className={field}>
                            <span>{t("dashboards.datasetName")}</span>
                            <input className="mono text-xs" value={ds.name} onChange={(e) => updateDataset(idx, { name: e.target.value })} required />
                          </label>
                        </div>
                        <div className="col-span-3">
                          <label className={field}>
                            <span>{t("dashboards.datasetKind")}</span>
                            <Select
                              label={t("dashboards.datasetKind")}
                              value={ds.kind}
                              onChange={(v) => updateDataset(idx, { kind: v as ArtifactDatasetKind })}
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
                            <input className="mono text-xs" value={ds.model} onChange={(e) => updateDataset(idx, { model: e.target.value })} required />
                          </label>
                        </div>
                        <div className="col-span-1 flex justify-end">
                          <IconButton
                            aria-label={t("common.delete")}
                            onClick={() => setDatasets((prev) => prev.filter((_, i) => i !== idx))}
                          >
                            <Icon name="trash" />
                          </IconButton>
                        </div>
                        {envIds.length > 1 && (
                          <div className="col-span-12">
                            <label className={field}>
                              <span>{t("dashboards.environment")}</span>
                              <Select
                                label={t("dashboards.environment")}
                                value={ds.environment_id ?? ""}
                                onChange={(v) => updateDataset(idx, { environment_id: v || undefined })}
                                options={[
                                  { value: "", label: t("dashboards.firstEnvironment") },
                                  ...envs.filter((e) => envIds.includes(e.id)).map((e) => ({ value: e.id, label: e.name })),
                                ]}
                              />
                            </label>
                          </div>
                        )}
                      </div>
                    ))}
                  </div>
  );

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Overlay className={dialogOverlay} />
        <Dialog.Content className={`${dialogContent} w-[min(680px,calc(100%-32px))] p-0`}>
          <form onSubmit={handleSubmit} className="flex flex-col max-h-[85vh]">
            <div className="flex items-center justify-between px-4 py-3 border-b border-line">
              <Dialog.Title className="m-0 text-base font-semibold">
                {initial ? t("dashboards.editWidget") : t("dashboards.addWidget")}
              </Dialog.Title>
              <IconButton aria-label={t("common.close")} onClick={onClose}><Icon name="x" /></IconButton>
            </div>
            <div className="p-4 overflow-y-auto grid gap-3">
              <div className="grid grid-cols-12 gap-2.5">
                <div className="col-span-5">
                  <label className={field}>
                    <span>{t("dashboards.widgetType")}</span>
                    <Select
                      label={t("dashboards.widgetType")}
                      value={kind}
                      onChange={(v) => setKind(v as WidgetKind)}
                      options={WIDGET_KINDS.map((k) => ({ value: k, label: t(`dashboards.widgetKinds.${k}`) }))}
                    />
                  </label>
                </div>
                <div className="col-span-5">
                  <label className={field}>
                    <span>{t("dashboards.widgetTitle")}</span>
                    <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder={t(`dashboards.widgetKinds.${kind}`)} required />
                  </label>
                </div>
                <div className="col-span-2">
                  <label className={field}>
                    <span>{t("dashboards.width")}</span>
                    <Select
                      label={t("dashboards.width")}
                      value={String(colSpan)}
                      onChange={(v) => setColSpan(Number(v))}
                      options={Array.from({ length: 12 }, (_, i) => ({ value: String(i + 1), label: `${i + 1}/12` }))}
                    />
                  </label>
                </div>
              </div>

              <div className="grid grid-cols-12 gap-2.5">
                <div className="col-span-12">
                  <label className={field}>
                    <span>{t("views.description")}</span>
                    <input value={description} onChange={(e) => setDescription(e.target.value)} />
                  </label>
                </div>
              </div>

              {kind !== "markdown" && (
                <fieldset className="grid gap-1 border-0 p-0 m-0">
                  <legend className="text-xs font-medium text-fg-2 mb-1">{t("dashboards.widgetEnvironments")}</legend>
                  <div className="flex flex-wrap gap-x-3 gap-y-1.5">
                    {envs.map((env) => (
                      <label key={env.id} className="inline-flex items-center gap-1.5 text-xs cursor-pointer">
                        <input type="checkbox" checked={envIds.includes(env.id)} onChange={() => toggleEnv(env.id)} />
                        <span>{env.name}</span>
                      </label>
                    ))}
                  </div>
                  <p className="m-0 text-2xs text-fg-3">{t("dashboards.widgetEnvironmentsHint")}</p>
                </fieldset>
              )}

              {(kind === "kpi" || kind === "table" || kind === "chart" || kind === "pivot") && (
                <>
                  <div className="grid grid-cols-12 gap-2.5">
                    <div className="col-span-6">
                      <label className={field}>
                        <span>{t("views.model")}</span>
                        <input className="mono" value={model} onChange={(e) => setModel(e.target.value)} placeholder="account.move" required />
                      </label>
                    </div>
                    {kind === "chart" && (
                      <>
                        <div className="col-span-3">
                          <label className={field}>
                            <span>{t("dashboards.chartType")}</span>
                            <Select
                              label={t("dashboards.chartType")}
                              value={chartType}
                              onChange={(v) => setChartType(v as ChartType)}
                              options={[
                                { value: "bar", label: t("dashboards.chartTypes.bar") },
                                { value: "horizontal_bar", label: t("dashboards.chartTypes.horizontal_bar") },
                                { value: "stacked_bar", label: t("dashboards.chartTypes.stacked_bar") },
                                { value: "line", label: t("dashboards.chartTypes.line") },
                                { value: "donut", label: t("dashboards.chartTypes.donut") },
                              ]}
                            />
                          </label>
                        </div>
                        <div className="col-span-3">
                          <label className={field}>
                            <span>{t("dashboards.groupby")}</span>
                            <input className="mono" value={groupby} onChange={(e) => setGroupby(e.target.value)} placeholder="date:month" />
                          </label>
                        </div>
                        <div className="col-span-6 col-start-7">
                          <label className={field}>
                            <span>{t("dashboards.seriesGroupby")}</span>
                            <input className="mono" value={seriesGroupby} onChange={(e) => setSeriesGroupby(e.target.value)} placeholder="stage_id" />
                          </label>
                        </div>
                      </>
                    )}
                    {kind === "pivot" && (
                      <>
                        <div className="col-span-3">
                          <label className={field}>
                            <span>{t("dashboards.pivotRows")}</span>
                            <input className="mono" value={groupby} onChange={(e) => setGroupby(e.target.value)} placeholder="user_ids" required />
                          </label>
                        </div>
                        <div className="col-span-3">
                          <label className={field}>
                            <span>{t("dashboards.pivotColumns")}</span>
                            <input className="mono" value={pivotColumns} onChange={(e) => setPivotColumns(e.target.value)} placeholder="stage_id" />
                          </label>
                        </div>
                      </>
                    )}
                    {kind === "table" && (
                      <div className="col-span-6">
                        <label className={field}>
                          <span>{t("views.fields")}</span>
                          <input className="mono" value={fieldsText} onChange={(e) => setFieldsText(e.target.value)} placeholder="id, name, partner_id" />
                        </label>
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
                            value={aggKind}
                            onChange={(v) => setAggKind(v as "count" | "sum" | "avg")}
                            options={[
                              { value: "count", label: t("dashboards.aggregates.count") },
                              { value: "sum", label: t("dashboards.aggregates.sum") },
                              { value: "avg", label: t("dashboards.aggregates.avg") },
                            ]}
                          />
                        </label>
                      </div>
                      {aggKind !== "count" && (
                        <div className="col-span-4">
                          <label className={field}>
                            <span>{t("dashboards.aggregateField")}</span>
                            <input className="mono" value={aggField} onChange={(e) => setAggField(e.target.value)} placeholder="amount_total" required />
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
                                value={kpiFormat}
                                onChange={(v) => setKpiFormat(v as KpiFormat)}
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
                              <input value={suffix} onChange={(e) => setSuffix(e.target.value)} placeholder="€" />
                            </label>
                          </div>
                          <div className="col-span-4">
                            <label className={field}>
                              <span>{t("dashboards.warnAbove")}</span>
                              <input type="number" step="any" value={warnAbove} onChange={(e) => setWarnAbove(e.target.value)} />
                            </label>
                          </div>
                          <div className="col-span-4">
                            <label className={field}>
                              <span>{t("dashboards.errAbove")}</span>
                              <input type="number" step="any" value={errAbove} onChange={(e) => setErrAbove(e.target.value)} />
                            </label>
                          </div>
                          {monthParams.length > 0 && (
                            <div className="col-span-4">
                              <label className={field}>
                                <span>{t("dashboards.comparePrevious")}</span>
                                <Select
                                  label={t("dashboards.comparePrevious")}
                                  value={compareParam}
                                  onChange={setCompareParam}
                                  options={[{ value: "", label: t("dashboards.noCompare") }, ...monthParams.map((p) => ({ value: p.id, label: p.label }))]}
                                />
                              </label>
                            </div>
                          )}
                        </>
                      )}
                    </div>
                  )}

                  {(kind === "table" || kind === "chart" || kind === "pivot") && (
                    <div className="grid grid-cols-12 gap-2.5">
                      <div className="col-span-8">
                        <label className={field}>
                          <span>{t("views.order")}</span>
                          <input className="mono" value={order} onChange={(e) => setOrder(e.target.value)} placeholder="id desc" />
                        </label>
                      </div>
                      <div className="col-span-4">
                        <label className={field}>
                          <span>{t("views.limit")}</span>
                          <input type="number" min={1} max={kind === "table" ? 500 : 100} value={limit} onChange={(e) => setLimit(Number(e.target.value))} />
                        </label>
                      </div>
                    </div>
                  )}

                  {kind === "table" && (
                    <label className={field}>
                      <span>{t("dashboards.computedColumns")}</span>
                      <textarea
                        rows={4}
                        className="mono text-xs"
                        value={columnsText}
                        placeholder='[{"name": "pct", "label": "%", "expr": "pct(effective_hours, planned_hours)", "format": "progress", "tone": "if(pct > 100, &apos;danger&apos;, &apos;ok&apos;)"}]'
                        onChange={(e) => { setColumnsText(e.target.value); setColumnsError(""); }}
                      />
                      <span className="text-2xs text-fg-3">{columnsError || t("dashboards.computedColumnsHint")}</span>
                    </label>
                  )}

                  <div className="grid gap-1">
                    <span className="text-xs font-medium text-fg-2">{t("views.domain")}</span>
                    <FilterGroupEditor group={filterTree} onChange={setFilterTree} fieldSuggestions={[]} nextId={nextFilterId} />
                  </div>
                </>
              )}

              {kind === "markdown" && (
                <label className={field}>
                  <span>{t("dashboards.markdownContent")}</span>
                  <textarea
                    rows={8}
                    className="mono text-xs"
                    value={markdown}
                    onChange={(e) => setMarkdown(e.target.value)}
                  />
                </label>
              )}

              {kind === "text" && (
                <div className="grid gap-3">
                  {datasetsEditor}
                  <label className={field}>
                    <span>{t("dashboards.textTemplate")}</span>
                    <textarea rows={8} className="mono text-xs" value={template} onChange={(e) => setTemplate(e.target.value)} />
                    <span className="text-2xs text-fg-3">{t("dashboards.textTemplateHint", { syntax: "{{dataset}}, {{#each dataset}}{{name}}{{/each}}, {{#if dataset}}…{{else}}…{{/if}}, {{param:id}}, {{= expr}}" })}</span>
                  </label>
                </div>
              )}

              {kind !== "markdown" && kind !== "artifact" && (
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
                            value={actionKind}
                            onChange={(v) => setActionKind(v as ActionKind)}
                            options={ACTION_KINDS
                              .filter((k) => (k !== "set_param" || params.length > 0) && (k !== "open_page" || pages.length > 0) && (k !== "open_record" || kind === "table"))
                              .map((k) => ({ value: k, label: t(`dashboards.actions.${k}`) }))}
                          />
                        </label>
                      </div>
                      {actionKind === "set_param" && (
                        <div className="col-span-4">
                          <label className={field}>
                            <span>{t("dashboards.actionParam")}</span>
                            <Select label={t("dashboards.actionParam")} value={actionParam} onChange={setActionParam} options={params.map((p) => ({ value: p.id, label: p.label }))} />
                          </label>
                        </div>
                      )}
                      {actionKind === "set_param" && kind === "table" && (
                        <div className="col-span-4">
                          <label className={field}>
                            <span>{t("dashboards.actionField")}</span>
                            <input className="mono" value={actionField} onChange={(e) => setActionField(e.target.value)} placeholder="user_id" />
                          </label>
                        </div>
                      )}
                      {(actionKind === "set_param" || actionKind === "open_page") && pages.length > 0 && (
                        <div className="col-span-4">
                          <label className={field}>
                            <span>{t("dashboards.actionPage")}</span>
                            <Select
                              label={t("dashboards.actionPage")}
                              value={actionPage}
                              onChange={setActionPage}
                              options={[...(actionKind === "set_param" ? [{ value: "", label: t("dashboards.stayOnPage") }] : []), ...pages.map((p) => ({ value: p.id, label: p.title }))]}
                            />
                          </label>
                        </div>
                      )}
                    </>
                  )}
                </div>
              )}

              {kind === "artifact" && (
                <div className="grid gap-3">
                  {datasetsEditor}
                  <div className="grid grid-cols-12 gap-2.5">
                    <div className="col-span-4">
                      <label className={field}>
                        <span>{t("dashboards.artifactHeight")}</span>
                        <input type="number" min={120} max={1200} value={artifactHeight} onChange={(e) => setArtifactHeight(Number(e.target.value))} />
                      </label>
                    </div>
                    <div className="col-span-8">
                      <label className={field}>
                        <span>{t("dashboards.allowedModels")}</span>
                        <input
                          className="mono text-xs"
                          value={allowedModels}
                          placeholder="project.task, account.analytic.line"
                          onChange={(e) => setAllowedModels(e.target.value)}
                        />
                      </label>
                      <p className="m-0 mt-1 text-2xs text-fg-3">{t("dashboards.allowedModelsHint")}</p>
                    </div>
                  </div>
                  <label className={field}>
                    <span>{t("dashboards.artifactHtml")}</span>
                    <textarea
                      rows={9}
                      className="mono text-xs"
                      value={artifactHtml}
                      onChange={(e) => setArtifactHtml(e.target.value)}
                    />
                  </label>
                </div>
              )}
            </div>
            <div className="flex justify-end gap-2 px-4 py-3 border-t border-line">
              <Button type="button" onClick={onClose}>{t("common.cancel")}</Button>
              <Button type="submit" variant="primary">{t("common.save")}</Button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
