import { useMemo, useRef, useState } from "react";
import { useChanged, useDiscardConfirm } from "../unsaved";
import * as Dialog from "@radix-ui/react-dialog";
import { useTranslation } from "react-i18next";
import type { DashboardPage, DashboardParam, DashboardWidget, Environment, WidgetSpec } from "../ipc";
import { Icon, type IconName } from "../Icon";
import SearchField from "../SearchField";
import Select from "../Select";
import { formatAppError, normalizeAppError, type ErrorState } from "../appError";
import { Banner, Button, Chip, IconButton, cx, field } from "../ui";
import {
  ArtifactFields,
  DEFAULT_MARKDOWN,
  MarkdownFields,
  PlacementFields,
  QueryFields,
  TextFields,
  WIDGET_KINDS,
  artifactSpec,
  buildAction,
  defaultSpanFor,
  initAction,
  initArtifact,
  initDatasets,
  initQuery,
  initTemplate,
  isQueryKind,
  querySpec,
  textSpec,
  utf8ByteLength,
  type ActionState,
  type ArtifactState,
  type QueryState,
  type WidgetKind,
} from "./WidgetForms";
import { MAX_ARTIFACT_HTML_LEN } from "../bindings/limits";

const KIND_ICON: Record<WidgetKind, IconName> = {
  kpi: "activity",
  chart: "monitor",
  table: "table",
  pivot: "rows",
  markdown: "pencil",
  text: "copy",
  artifact: "code",
};
const DRAWER_SECTION = "grid gap-3 p-3.5 rounded-md border border-line bg-surface-2/40";
const DRAWER_HEADING = "m-0 text-xs font-semibold uppercase tracking-wide text-fg-3";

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
  /** Saves the widget; a rejection shows in the dialog, which stays open. */
  onSave: (widget: DashboardWidget) => Promise<void>;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const idCounter = useRef(1);
  const nextFilterId = () => idCounter.current++;
  const spec = initial?.spec;
  const [title, setTitle] = useState(initial?.title ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [colSpan, setColSpan] = useState<number>(initial?.col_span ?? 4);
  const [colStart, setColStart] = useState<number | undefined>(initial?.col_start);
  const [hideHeader, setHideHeader] = useState(initial?.hide_header ?? false);
  const PRESET_REFRESH = ["0", "1", "5", "15", "30", "60"] as const;
  const initRefresh = initial?.refresh_minutes;
  const [refreshMode, setRefreshMode] = useState<string>(() =>
    initRefresh === undefined ? "inherit"
      : (PRESET_REFRESH as readonly string[]).includes(String(initRefresh)) ? String(initRefresh) : "custom",
  );
  const [customRefresh, setCustomRefresh] = useState<string>(() =>
    initRefresh !== undefined && initRefresh > 0 ? String(initRefresh) : "10",
  );
  const [css, setCss] = useState(initial?.css ?? "");
  const [envIds, setEnvIds] = useState<string[]>(initial?.environment_ids ?? (envs[0] ? [envs[0].id] : []));
  const [envSearch, setEnvSearch] = useState("");
  const filteredEnvs = useMemo(() => {
    const q = envSearch.trim().toLowerCase();
    return q ? envs.filter((e) => e.name.toLowerCase().includes(q) || (e.project ?? "").toLowerCase().includes(q)) : envs;
  }, [envs, envSearch]);
  const selectedEnvs = useMemo(() => envs.filter((e) => envIds.includes(e.id)), [envs, envIds]);
  const toggleEnv = (id: string) =>
    setEnvIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  const [kind, setKind] = useState<WidgetKind>(spec?.kind ?? "kpi");
  const [page, setPage] = useState(initial?.page ?? defaultPage ?? "");
  const [action, setAction] = useState<ActionState>(() => initAction(initial?.action, params));
  // Each kind's form keeps its values while another kind is picked.
  const [query, setQuery] = useState<QueryState>(() => initQuery(spec, nextFilterId));
  const [columnsError, setColumnsError] = useState("");
  const [datasets, setDatasets] = useState(() => initDatasets(spec));
  const [datasetsValid, setDatasetsValid] = useState(true);
  const [template, setTemplate] = useState(() => initTemplate(spec));
  const [markdown, setMarkdown] = useState(spec?.kind === "markdown" ? spec.content : "");
  const [section, setSection] = useState(spec?.kind === "markdown" && Boolean(spec.section));
  const [artifact, setArtifact] = useState<ArtifactState>(() => initArtifact(spec));
  const [error, setError] = useState<ErrorState>("");
  const [saving, setSaving] = useState(false);
  const { leave, dialog: discardDialog } = useDiscardConfirm(useChanged({ title, description, colSpan, colStart, hideHeader, refreshMode, customRefresh, css, envIds, kind, page, action, query, datasets, template, markdown, section, artifact }));

  const patchQuery = (patch: Partial<QueryState>) => {
    setQuery((prev) => ({ ...prev, ...patch }));
    if ("columnsText" in patch || "columns" in patch) setColumnsError("");
  };

  // A new widget takes the picked kind's defaults; an edited one keeps its own values.
  const changeKind = (next: WidgetKind) => {
    setKind(next);
    if (initial) return;
    setColSpan(defaultSpanFor(next));
    if (next === "markdown" && !markdown) setMarkdown(DEFAULT_MARKDOWN);
    if (next === "chart" && query.limit > 100) patchQuery({ limit: 12 });
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if ((kind === "text" || kind === "artifact") && !datasetsValid) {
      setError(t("views.invalidDatasetDomain", "Fix invalid dataset domain JSON before saving."));
      return;
    }
    if (kind === "artifact" && utf8ByteLength(artifact.html) > MAX_ARTIFACT_HTML_LEN) {
      setError(t("views.artifactHtmlTooLarge", "Artifact HTML exceeds the 512 KB (512,000 bytes) limit."));
      return;
    }
    let built: WidgetSpec | null;
    if (isQueryKind(kind)) built = querySpec(kind, query);
    else if (kind === "text") built = textSpec(template, datasets, envIds);
    else if (kind === "markdown") built = { kind: "markdown", content: markdown, section: section || undefined };
    else built = artifactSpec(artifact, datasets, envIds);
    if (!built) {
      setColumnsError(t("dashboards.invalidColumns"));
      return;
    }
    setSaving(true);
    setError("");
    const span = kind === "markdown" && section ? 12 : colSpan;
    onSave({
      id: initial?.id || `w-${crypto.randomUUID().slice(0, 8)}`,
      title: title.trim() || t(`dashboards.widgetKinds.${kind}`),
      description: description.trim(),
      // A section header spans the row (the backend enforces it too).
      col_span: span,
      // Position can be resized/dragged on the grid or cleared to auto-flow in the editor.
      col_start: span === 12 || !colStart ? undefined : Math.min(colStart, 13 - span),
      row_start: span === 12 || !colStart ? undefined : initial?.row_start,
      height: initial?.height,
      refresh_minutes: kind === "markdown" || refreshMode === "inherit"
        ? undefined
        : refreshMode === "custom"
          ? Math.max(1, Math.min(60, Math.round(Number.parseInt(customRefresh, 10) || 1)))
          : Number(refreshMode),
      hide_header: hideHeader || undefined,
      css: css.trim() || undefined,
      // Kept in the environments list's order, so results read in a stable order.
      environment_ids: envs.filter((e) => envIds.includes(e.id)).map((e) => e.id),
      page: page || undefined,
      action: buildAction(action, pages),
      spec: built,
    }).catch((reason: unknown) => setError(normalizeAppError(reason))).finally(() => setSaving(false));
  };

  const datasetProps = { datasets, setDatasets, onValidityChange: setDatasetsValid, envs, envIds };

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) leave(onClose); }}>
      {discardDialog}
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-black/35 backdrop-blur-[1px]" />
        <Dialog.Content className="fixed top-0 right-0 bottom-0 z-51 w-[min(600px,92vw)] bg-surface border-l border-line-strong shadow-pop focus:outline-none flex flex-col">
          <form onSubmit={handleSubmit} className="flex flex-col h-full min-h-0">
            <div className="flex items-center justify-between px-5 py-3.5 border-b border-line shrink-0">
              <div className="flex items-center gap-2 min-w-0">
                <Icon name={KIND_ICON[kind]} className="text-accent-text shrink-0" />
                <Dialog.Title className="m-0 text-base font-semibold truncate">
                  {initial ? t("dashboards.editWidget") : t("dashboards.addWidget")}
                </Dialog.Title>
              </div>
              <IconButton aria-label={t("common.close")} onClick={() => leave(onClose)}><Icon name="x" /></IconButton>
            </div>
            <Dialog.Description className="sr-only">{t("dashboards.widgetEditorDescription")}</Dialog.Description>
            <div className="flex-1 min-h-0 p-4 overflow-y-auto scroll-list grid gap-3.5 content-start">
              <section className={DRAWER_SECTION}>
                <div className="grid gap-1.5">
                  <span className={DRAWER_HEADING}>{t("dashboards.widgetType")}</span>
                  <div className="flex flex-wrap gap-1.5" role="radiogroup" aria-label={t("dashboards.widgetType")}>
                    {WIDGET_KINDS.map((k) => {
                      const active = k === kind;
                      return (
                        <button
                          key={k}
                          type="button"
                          role="radio"
                          aria-checked={active}
                          onClick={() => changeKind(k)}
                          className={cx(
                            "inline-flex items-center gap-1.5 h-7 px-2.5 rounded-md border text-xs font-medium cursor-pointer transition-colors",
                            active
                              ? "border-accent bg-accent-soft text-accent-text"
                              : "border-line bg-surface text-fg-2 hover:text-fg hover:border-line-strong",
                          )}
                        >
                          <Icon name={KIND_ICON[k]} />
                          <span>{t(`dashboards.widgetKinds.${k}`)}</span>
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="grid grid-cols-12 gap-2.5">
                  <div className="col-span-9">
                    <label className={field}>
                      <span>{t("dashboards.widgetTitle")}</span>
                      <input value={title} onChange={(e) => setTitle(e.target.value)} placeholder={t(`dashboards.widgetKinds.${kind}`)} required />
                    </label>
                  </div>
                  <div className="col-span-3">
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
                  <div className="col-span-12">
                    <label className={field}>
                      <span>{t("views.description")}</span>
                      <input value={description} onChange={(e) => setDescription(e.target.value)} />
                    </label>
                  </div>
                  {!(kind === "markdown" && section) && (
                    <label className="col-span-12 inline-flex items-center gap-1.5 text-xs cursor-pointer">
                      <input type="checkbox" checked={hideHeader} onChange={(e) => setHideHeader(e.target.checked)} />
                      <span>{t("dashboards.hideHeader")}</span>
                    </label>
                  )}
                </div>
              </section>

              {kind !== "markdown" && (
                <section className={DRAWER_SECTION}>
                  <div className="flex items-center justify-between gap-2">
                    <span className={DRAWER_HEADING}>{t("dashboards.widgetEnvironments")}</span>
                    {selectedEnvs.length > 0 && <span className="text-2xs text-fg-3 tabular-nums">{selectedEnvs.length}/{envs.length}</span>}
                  </div>
                  {selectedEnvs.length > 0 && (
                    <div className="flex flex-wrap gap-1">
                      {selectedEnvs.map((env) => (
                        <Chip key={env.id} tone="info" className="gap-1">
                          <span className="truncate max-w-[160px]">{env.name}</span>
                          <button
                            type="button"
                            className="bg-transparent border-0 p-0 text-current opacity-70 hover:opacity-100 cursor-pointer leading-none"
                            aria-label={`${t("common.delete")} ${env.name}`}
                            onClick={() => toggleEnv(env.id)}
                          >×</button>
                        </Chip>
                      ))}
                    </div>
                  )}
                  {envs.length > 6 && (
                    <SearchField
                      value={envSearch}
                      onChange={setEnvSearch}
                      placeholder={t("environments.filterPlaceholder")}
                      label={t("dashboards.widgetEnvironments")}
                    />
                  )}
                  <div className="grid grid-cols-2 gap-x-3 gap-y-1.5 max-h-[148px] overflow-y-auto scroll-list pr-1">
                    {filteredEnvs.map((env) => (
                      <label key={env.id} className="inline-flex items-center gap-1.5 text-xs cursor-pointer min-w-0">
                        <input type="checkbox" checked={envIds.includes(env.id)} onChange={() => toggleEnv(env.id)} />
                        <span className="truncate" title={env.name}>{env.name}</span>
                      </label>
                    ))}
                  </div>
                  <p className="m-0 text-2xs text-fg-3">{t("dashboards.widgetEnvironmentsHint")}</p>
                </section>
              )}

              <section className={DRAWER_SECTION}>
                {isQueryKind(kind) && (
                  <QueryFields kind={kind} value={query} onChange={patchQuery} columnsError={columnsError} params={params} nextFilterId={nextFilterId} envId={envs.find((e) => envIds.includes(e.id))?.id} />
                )}
                {kind === "markdown" && <MarkdownFields markdown={markdown} setMarkdown={setMarkdown} section={section} setSection={setSection} />}
                {kind === "text" && <TextFields {...datasetProps} template={template} setTemplate={setTemplate} />}
                {kind === "artifact" && (
                  <ArtifactFields {...datasetProps} value={artifact} onChange={(patch) => setArtifact((prev) => ({ ...prev, ...patch }))} />
                )}
              </section>

              <section className={DRAWER_SECTION}>
                {kind !== "markdown" && (
                  <div className="grid grid-cols-12 gap-2.5 items-end">
                    <label className={cx(field, refreshMode === "custom" ? "col-span-8" : "col-span-12")}>
                      <span>{t("dashboards.autoRefresh")}</span>
                      <Select
                        label={t("dashboards.autoRefresh")}
                        value={refreshMode}
                        options={[
                          { value: "inherit", label: t("dashboards.autoRefreshInherit") },
                          { value: "0", label: t("dashboards.autoRefreshOff") },
                          { value: "1", label: t("dashboards.autoRefreshEvery", { count: 1 }) },
                          { value: "5", label: t("dashboards.autoRefreshEvery", { count: 5 }) },
                          { value: "15", label: t("dashboards.autoRefreshEvery", { count: 15 }) },
                          { value: "30", label: t("dashboards.autoRefreshEvery", { count: 30 }) },
                          { value: "60", label: t("dashboards.autoRefreshEvery", { count: 60 }) },
                          { value: "custom", label: t("dashboards.autoRefreshCustom") },
                        ]}
                        onChange={setRefreshMode}
                      />
                    </label>
                    {refreshMode === "custom" && (
                      <label className={cx(field, "col-span-4")}>
                        <span>{t("dashboards.autoRefreshMinutes")}</span>
                        <input
                          type="number"
                          min={1}
                          max={60}
                          step={1}
                          value={customRefresh}
                          onChange={(e) => setCustomRefresh(e.target.value)}
                        />
                      </label>
                    )}
                  </div>
                )}
                <PlacementFields
                  kind={kind}
                  page={page}
                  setPage={setPage}
                  colSpan={colSpan}
                  colStart={colStart}
                  setColStart={setColStart}
                  section={kind === "markdown" && section}
                  action={action}
                  onAction={(patch) => setAction((prev) => ({ ...prev, ...patch }))}
                  pages={pages}
                  params={params}
                />
                <details className="grid gap-1 pt-1 border-t border-line/60" open={Boolean(css)}>
                  <summary className="text-xs font-medium text-fg-2 cursor-pointer">{t("dashboards.widgetCss")}</summary>
                  <label className={cx(field, "mt-1.5")}>
                    <span className="sr-only">{t("dashboards.widgetCss")}</span>
                    <textarea className="mono text-xs min-h-[96px]" spellCheck={false} value={css} onChange={(e) => setCss(e.target.value)}
                      placeholder={":scope { border-color: var(--accent) }\n[data-part=header] { background: var(--accent-soft) }"} />
                  </label>
                  <p className="m-0 text-2xs text-fg-3">{t("dashboards.widgetCssHint")}</p>
                </details>
              </section>
            </div>
            {/* Beside Save, not in the scrolled form: a long form would leave it out of view. */}
            {error && <div className="px-4 py-2 shrink-0"><Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(error)}</Banner></div>}
            <div className="flex justify-end gap-2 px-5 py-3 border-t border-line shrink-0 bg-surface">
              <Button type="button" onClick={onClose}>{t("common.cancel")}</Button>
              <Button type="submit" variant="primary" disabled={saving}>{t("common.save")}</Button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
