import { useRef, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useTranslation } from "react-i18next";
import type { DashboardPage, DashboardParam, DashboardWidget, Environment, WidgetSpec } from "../ipc";
import { Icon } from "../Icon";
import Select from "../Select";
import { dialogContent, dialogOverlay } from "../ConfirmDialog";
import { formatAppError, normalizeAppError, type ErrorState } from "../appError";
import { Banner, Button, IconButton, cx, field } from "../ui";
import {
  ArtifactFields,
  DEFAULT_MARKDOWN,
  MAX_ARTIFACT_HTML_BYTES,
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
  const [css, setCss] = useState(initial?.css ?? "");
  const [envIds, setEnvIds] = useState<string[]>(initial?.environment_ids ?? (envs[0] ? [envs[0].id] : []));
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
    if (kind === "artifact" && utf8ByteLength(artifact.html) > MAX_ARTIFACT_HTML_BYTES) {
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
      // Position can be resized on the grid or cleared to auto-flow in the editor.
      col_start: span === 12 || !colStart ? undefined : Math.min(colStart, 13 - span),
      height: initial?.height,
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
            <Dialog.Description className="sr-only">{t("dashboards.widgetEditorDescription")}</Dialog.Description>
            <div className="p-4 overflow-y-auto grid gap-3">
              {error && <Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(error)}</Banner>}
              <div className="grid grid-cols-12 gap-2.5">
                <div className="col-span-5">
                  <label className={field}>
                    <span>{t("dashboards.widgetType")}</span>
                    <Select
                      label={t("dashboards.widgetType")}
                      value={kind}
                      onChange={(v) => changeKind(v as WidgetKind)}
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
                {!(kind === "markdown" && section) && (
                  <label className="col-span-12 inline-flex items-center gap-1.5 text-xs cursor-pointer">
                    <input type="checkbox" checked={hideHeader} onChange={(e) => setHideHeader(e.target.checked)} />
                    <span>{t("dashboards.hideHeader")}</span>
                  </label>
                )}
              </div>

              <details className="grid gap-1" open={Boolean(css)}>
                <summary className="text-xs font-medium text-fg-2 cursor-pointer">{t("dashboards.widgetCss")}</summary>
                <label className={cx(field, "mt-1.5")}>
                  <span className="sr-only">{t("dashboards.widgetCss")}</span>
                  <textarea className="mono text-xs min-h-[96px]" spellCheck={false} value={css} onChange={(e) => setCss(e.target.value)}
                    placeholder={":scope { border-color: var(--accent) }\n[data-part=header] { background: var(--accent-soft) }"} />
                </label>
                <p className="m-0 text-2xs text-fg-3">{t("dashboards.widgetCssHint")}</p>
              </details>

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

              {isQueryKind(kind) && (
                <QueryFields kind={kind} value={query} onChange={patchQuery} columnsError={columnsError} params={params} nextFilterId={nextFilterId} envId={envs.find((e) => envIds.includes(e.id))?.id} />
              )}
              {kind === "markdown" && <MarkdownFields markdown={markdown} setMarkdown={setMarkdown} section={section} setSection={setSection} />}
              {kind === "text" && <TextFields {...datasetProps} template={template} setTemplate={setTemplate} />}
              {kind === "artifact" && (
                <ArtifactFields {...datasetProps} value={artifact} onChange={(patch) => setArtifact((prev) => ({ ...prev, ...patch }))} />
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
            </div>
            <div className="flex justify-end gap-2 px-4 py-3 border-t border-line">
              <Button type="button" onClick={onClose}>{t("common.cancel")}</Button>
              <Button type="submit" variant="primary" disabled={saving}>{t("common.save")}</Button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
