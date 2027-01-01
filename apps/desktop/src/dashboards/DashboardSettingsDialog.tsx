import { useRef, useState } from "react";
import { useChanged, useDiscardConfirm } from "../unsaved";
import * as Dialog from "@radix-ui/react-dialog";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { DATE_PRESETS, MAX_OPTIONS, MAX_OPTION_TEXT, MAX_PAGES, MAX_PARAMS, MAX_PARAM_ID, MAX_PARAM_LABEL } from "../bindings/limits";
import { ModelInput } from "./pickers";
import { parseDomainJson } from "./WidgetForms";
import type { AlertCondition, Dashboard, DashboardDraft, DashboardPage, DashboardParam, DashboardWidget, Environment, ViewScheduleDraft } from "../ipc";
import Select from "../Select";
import { Icon } from "../Icon";
import { dialogContent, dialogOverlay } from "../ConfirmDialog";
import { formatAppError, normalizeAppError, type ErrorState } from "../appError";
import { Banner, Button, IconButton, cx, field } from "../ui";

const INTERVALS = [5, 15, 30, 60, 360, 1440] as const;
const PARAM_KINDS = ["month", "date", "date_range", "select", "record", "text"] as const;
type ParamKind = (typeof PARAM_KINDS)[number];
const ID_RE = new RegExp(`^[A-Za-z][A-Za-z0-9_-]{0,${MAX_PARAM_ID - 1}}$`);

function validModel(raw: string): boolean {
  const m = raw.trim();
  return (
    m.length > 0 &&
    m.length <= 128 &&
    /^[a-z_][a-zA-Z0-9_.]*$/.test(m) &&
    !m.includes("..") &&
    !m.endsWith(".")
  );
}

function nextUniqueId(prefix: string, used: string[]): string {
  const taken = new Set(used.map((id) => id.trim()));
  let idx = 1;
  while (taken.has(`${prefix}_${idx}`)) idx += 1;
  return `${prefix}_${idx}`;
}

function moveItem<T>(items: T[], from: number, delta: -1 | 1): T[] {
  const to = from + delta;
  if (to < 0 || to >= items.length) return items;
  const copy = [...items];
  const [picked] = copy.splice(from, 1);
  copy.splice(to, 0, picked);
  return copy;
}

type PageDraft = { key: number; id: string; title: string };
type OptionDraft = { key: number; value: string; label: string };
type ParamDraft = {
  key: number;
  id: string;
  label: string;
  kind: ParamKind;
  defaultPreset: string;
  options: OptionDraft[];
  multiple: boolean;
  model: string;
  environmentId: string;
  domainText: string;
};

function paramToDraft(param: DashboardParam, nextKey: () => number, defaultEnvId: string): ParamDraft {
  return {
    key: nextKey(),
    id: param.id,
    label: param.label,
    kind: param.kind,
    defaultPreset: param.kind === "date_range" ? (param.default_preset ?? "") : "",
    options:
      param.kind === "select" && param.options.length > 0
        ? param.options.map((o) => ({ key: nextKey(), value: o.value, label: o.label }))
        : [{ key: nextKey(), value: "", label: "" }],
    multiple: param.kind === "select" || param.kind === "record" ? Boolean(param.multiple) : false,
    model: param.kind === "record" ? param.model : "",
    environmentId: param.kind === "record" ? param.environment_id : defaultEnvId,
    domainText: param.kind === "record" ? JSON.stringify(param.domain ?? []) : "[]",
  };
}

function draftToParam(d: ParamDraft): DashboardParam {
  const id = d.id.trim();
  const label = d.label.trim();
  if (d.kind === "date_range") {
    return d.defaultPreset
      ? { id, label, kind: "date_range", default_preset: d.defaultPreset }
      : { id, label, kind: "date_range" };
  }
  if (d.kind === "select") {
    return {
      id,
      label,
      kind: "select",
      options: d.options.map((o) => ({ value: o.value.trim(), label: o.label.trim() || o.value.trim() })),
      multiple: d.multiple,
    };
  }
  if (d.kind === "record") {
    const parsed = parseDomainJson(d.domainText);
    return {
      id,
      label,
      kind: "record",
      model: d.model.trim(),
      environment_id: d.environmentId.trim(),
      domain: parsed.ok ? parsed.domain : [],
      multiple: d.multiple,
    };
  }
  return { id, label, kind: d.kind };
}

function isParamKind(value: unknown): value is ParamKind {
  return typeof value === "string" && (PARAM_KINDS as readonly string[]).includes(value);
}

type TFn = TFunction;

/** Validates page rows; returns per-row error strings and any collection-level error. */
function validatePageDrafts(
  pages: PageDraft[],
  t: TFn,
): { rowErrors: string[]; listError: string } {
  const listError = pages.length > MAX_PAGES ? t("views.tooManyPages", { defaultValue: "A dashboard can have at most {{max}} pages.", max: MAX_PAGES }) : "";
  const counts = new Map<string, number>();
  for (const p of pages) {
    const id = p.id.trim();
    if (id) counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  const rowErrors = pages.map((p) => {
    const id = p.id.trim();
    const title = p.title.trim();
    if (!id || !ID_RE.test(id)) {
      return t("views.pageIdRequired", "Page ID is required (letters, digits, _ or -, starting with a letter).");
    }
    if ((counts.get(id) ?? 0) > 1) {
      return t("views.pageIdDuplicate", "Page IDs must be unique.");
    }
    if (!title || title.length > MAX_PARAM_LABEL) {
      return t("views.pageTitleRequired", "Page title is required (1–60 characters).");
    }
    return "";
  });
  return { rowErrors, listError };
}

/** Validates param rows; returns per-row error strings and any collection-level error. */
function validateParamDrafts(
  params: ParamDraft[],
  t: TFn,
): { rowErrors: string[]; listError: string } {
  const listError = params.length > MAX_PARAMS ? t("views.tooManyParams", { defaultValue: "A dashboard can have at most {{max}} filters.", max: MAX_PARAMS }) : "";
  const counts = new Map<string, number>();
  for (const p of params) {
    const id = p.id.trim();
    if (id) counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  const rowErrors = params.map((p) => {
    const id = p.id.trim();
    const label = p.label.trim();
    if (!id || !ID_RE.test(id)) {
      return t("views.paramIdRequired", "Filter ID is required (letters, digits, _ or -, starting with a letter).");
    }
    if ((counts.get(id) ?? 0) > 1) {
      return t("views.paramIdDuplicate", "Filter IDs must be unique.");
    }
    if (!label || label.length > MAX_PARAM_LABEL) {
      return t("views.paramLabelRequired", "Filter label is required (1–60 characters).");
    }
    if (p.kind === "date_range" && p.defaultPreset && !(DATE_PRESETS as readonly string[]).includes(p.defaultPreset)) {
      return t("views.paramInvalidPreset", "Invalid default preset for date range.");
    }
    if (p.kind === "select") {
      if (p.options.length === 0 || p.options.length > MAX_OPTIONS || p.options.some((o) => !o.value.trim())) {
        return t("views.paramOptionsRequired", "Select filters need at least one option with a value.");
      }
      // Counted in characters, like the core, not UTF-16 units.
      if (p.options.some((o) => [o.value, o.label].some((text) => [...text.trim()].length > MAX_OPTION_TEXT))) {
        return t("views.paramOptionTooLong", { defaultValue: "Option values and labels can have at most {{max}} characters.", max: MAX_OPTION_TEXT });
      }
    }
    if (p.kind === "record") {
      if (!p.environmentId.trim()) {
        return t("views.paramEnvRequired", "Record filters require an environment.");
      }
      if (!validModel(p.model)) {
        return t("views.paramModelRequired", "Record filters require a valid Odoo model.");
      }
      const parsed = parseDomainJson(p.domainText);
      if (!parsed.ok) {
        return parsed.error === "syntax"
          ? t("views.domainInvalidJson", "Invalid JSON syntax.")
          : t("views.domainMustBeArray", "Domain must be a JSON array.");
      }
    }
    return "";
  });
  return { rowErrors, listError };
}

function parsePagesJson(
  text: string,
  nextKey: () => number,
  t: TFn,
): { ok: true; drafts: PageDraft[] } | { ok: false; error: string } {
  if (!text.trim()) return { ok: true, drafts: [] };
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { ok: false, error: t("views.invalidPagesJson", "Pages must be a valid JSON list of {id, title}.") };
  }
  if (!Array.isArray(parsed)) {
    return { ok: false, error: t("views.invalidPagesJson", "Pages must be a valid JSON list of {id, title}.") };
  }
  const drafts: PageDraft[] = [];
  for (const item of parsed) {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      return { ok: false, error: t("views.invalidPagesJson", "Pages must be a valid JSON list of {id, title}.") };
    }
    const rec = item as Record<string, unknown>;
    if (typeof rec.id !== "string" || typeof rec.title !== "string") {
      return { ok: false, error: t("views.invalidPagesJson", "Pages must be a valid JSON list of {id, title}.") };
    }
    drafts.push({ key: nextKey(), id: rec.id, title: rec.title });
  }
  const { rowErrors, listError } = validatePageDrafts(drafts, t);
  const firstErr = listError || rowErrors.find(Boolean);
  return firstErr ? { ok: false, error: firstErr } : { ok: true, drafts };
}

function parseParamsJson(
  text: string,
  nextKey: () => number,
  defaultEnvId: string,
  t: TFn,
): { ok: true; drafts: ParamDraft[] } | { ok: false; error: string } {
  if (!text.trim()) return { ok: true, drafts: [] };
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return { ok: false, error: t("dashboards.invalidParams") };
  }
  if (!Array.isArray(parsed)) {
    return { ok: false, error: t("dashboards.invalidParams") };
  }
  const drafts: ParamDraft[] = [];
  for (const item of parsed) {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      return { ok: false, error: t("views.invalidParamItem", "Each filter must be a JSON object with id, label, and kind.") };
    }
    const rec = item as Record<string, unknown>;
    if (typeof rec.id !== "string" || typeof rec.label !== "string" || !isParamKind(rec.kind)) {
      return { ok: false, error: t("views.invalidParamItem", "Each filter must be a JSON object with id, label, and kind.") };
    }
    if (rec.kind === "select") {
      if (!Array.isArray(rec.options)) {
        return { ok: false, error: t("views.paramOptionsRequired", "Select filters need at least one option with a value.") };
      }
      const options: OptionDraft[] = [];
      for (const opt of rec.options) {
        if (!opt || typeof opt !== "object" || Array.isArray(opt)) {
          return { ok: false, error: t("views.paramOptionsRequired", "Select filters need at least one option with a value.") };
        }
        const o = opt as Record<string, unknown>;
        if (typeof o.value !== "string" || (o.label !== undefined && typeof o.label !== "string")) {
          return { ok: false, error: t("views.paramOptionsRequired", "Select filters need at least one option with a value.") };
        }
        options.push({ key: nextKey(), value: o.value, label: typeof o.label === "string" ? o.label : o.value });
      }
      drafts.push({
        key: nextKey(),
        id: rec.id,
        label: rec.label,
        kind: "select",
        defaultPreset: "",
        options,
        multiple: Boolean(rec.multiple),
        model: "",
        environmentId: defaultEnvId,
        domainText: "[]",
      });
    } else if (rec.kind === "record") {
      if (rec.domain !== undefined && !Array.isArray(rec.domain)) {
        return { ok: false, error: t("views.domainMustBeArray", "Domain must be a JSON array.") };
      }
      drafts.push({
        key: nextKey(),
        id: rec.id,
        label: rec.label,
        kind: "record",
        defaultPreset: "",
        options: [{ key: nextKey(), value: "", label: "" }],
        multiple: Boolean(rec.multiple),
        model: typeof rec.model === "string" ? rec.model : "",
        environmentId: typeof rec.environment_id === "string" ? rec.environment_id : defaultEnvId,
        domainText: JSON.stringify(Array.isArray(rec.domain) ? rec.domain : []),
      });
    } else if (rec.kind === "date_range") {
      drafts.push({
        key: nextKey(),
        id: rec.id,
        label: rec.label,
        kind: "date_range",
        defaultPreset: typeof rec.default_preset === "string" ? rec.default_preset : "",
        options: [{ key: nextKey(), value: "", label: "" }],
        multiple: false,
        model: "",
        environmentId: defaultEnvId,
        domainText: "[]",
      });
    } else {
      drafts.push({
        key: nextKey(),
        id: rec.id,
        label: rec.label,
        kind: rec.kind,
        defaultPreset: "",
        options: [{ key: nextKey(), value: "", label: "" }],
        multiple: false,
        model: "",
        environmentId: defaultEnvId,
        domainText: "[]",
      });
    }
  }
  const { rowErrors, listError } = validateParamDrafts(drafts, t);
  const firstErr = listError || rowErrors.find(Boolean);
  return firstErr ? { ok: false, error: firstErr } : { ok: true, drafts };
}

/** Widgets keep only the pages and parameters that still exist. */
export function keepReferences(widgets: DashboardWidget[], pages: DashboardPage[], params: DashboardParam[]): DashboardWidget[] {
  const page = (p?: string) => (p && pages.some((x) => x.id === p) ? p : undefined);
  return widgets.map((w) => {
    const action = w.action?.kind === "set_param"
      ? (params.some((p) => w.action?.kind === "set_param" && p.id === w.action.param) ? { ...w.action, page: page(w.action.page) } : undefined)
      : w.action?.kind === "open_page"
        ? (page(w.action.page) ? w.action : undefined)
        : w.action;
    const spec = w.spec.kind === "kpi" && w.spec.compare_param && !params.some((p) => p.id === (w.spec.kind === "kpi" && w.spec.compare_param) && (p.kind === "month" || p.kind === "date_range"))
      ? { ...w.spec, compare_param: undefined }
      : w.spec;
    return { ...w, page: page(w.page), action, spec };
  });
}

export function DashboardSettingsDialog({
  initial,
  envs,
  onSave,
  onClose,
}: {
  initial: Dashboard | null;
  envs: Environment[];
  onSave: (draft: DashboardDraft) => Promise<void>;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const keyCounter = useRef(1);
  const nextKey = () => keyCounter.current++;
  const defaultEnvId = envs[0]?.id ?? "";

  const [name, setName] = useState(initial?.name ?? "");
  const [description, setDescription] = useState(initial?.description ?? "");
  const [tagsText, setTagsText] = useState((initial?.tags ?? []).join(", "));
  const [monitorEnabled, setMonitorEnabled] = useState(initial?.schedule?.enabled ?? false);
  const [monitorWidgetId, setMonitorWidgetId] = useState(
    initial?.monitor_widget_id ?? initial?.widgets[0]?.id ?? "",
  );
  const [intervalMinutes, setIntervalMinutes] = useState(initial?.schedule?.interval_minutes ?? 30);
  const [alertKind, setAlertKind] = useState<AlertCondition["kind"]>(initial?.schedule?.alert_on.kind ?? "any_rows");
  const [threshold, setThreshold] = useState(
    initial?.schedule?.alert_on.kind === "count_above" ? String(initial.schedule.alert_on.threshold) : "0",
  );
  const [monitorEnvIds, setMonitorEnvIds] = useState<string[]>(initial?.schedule?.environment_ids ?? []);
  const [saving, setSaving] = useState(false);
  const [submitted, setSubmitted] = useState(false);

  const [pages, setPages] = useState<PageDraft[]>(() =>
    (initial?.pages ?? []).map((p) => ({ key: nextKey(), id: p.id, title: p.title })),
  );
  const [pagesJsonMode, setPagesJsonMode] = useState(false);
  const [pagesJsonText, setPagesJsonText] = useState("");
  const [pagesJsonError, setPagesJsonError] = useState("");

  const [params, setParams] = useState<ParamDraft[]>(() =>
    (initial?.params ?? []).map((p) => paramToDraft(p, nextKey, defaultEnvId)),
  );
  const [paramsJsonMode, setParamsJsonMode] = useState(false);
  const [paramsJsonText, setParamsJsonText] = useState("");
  const [paramsJsonError, setParamsJsonError] = useState("");

  const [error, setError] = useState<ErrorState>("");
  const { leave, dialog: discardDialog } = useDiscardConfirm(useChanged({ name, description, tagsText, monitorEnabled, monitorWidgetId, intervalMinutes, alertKind, threshold, monitorEnvIds, pages, pagesJsonText, params, paramsJsonText }));

  const toggleMonitorEnv = (id: string) => {
    setMonitorEnvIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  const togglePagesJson = () => {
    if (!pagesJsonMode) {
      setPagesJsonError("");
      const serialized = pages.map((p) => ({ id: p.id.trim(), title: p.title.trim() }));
      setPagesJsonText(serialized.length ? JSON.stringify(serialized, null, 2) : "");
      setPagesJsonMode(true);
      return;
    }
    const parsed = parsePagesJson(pagesJsonText, nextKey, t);
    if (!parsed.ok) {
      setPagesJsonError(parsed.error);
      return;
    }
    setPagesJsonError("");
    setPages(parsed.drafts);
    setPagesJsonMode(false);
  };

  const toggleParamsJson = () => {
    if (!paramsJsonMode) {
      setParamsJsonError("");
      const serialized = params.map(draftToParam);
      setParamsJsonText(serialized.length ? JSON.stringify(serialized, null, 2) : "");
      setParamsJsonMode(true);
      return;
    }
    const parsed = parseParamsJson(paramsJsonText, nextKey, defaultEnvId, t);
    if (!parsed.ok) {
      setParamsJsonError(parsed.error);
      return;
    }
    setParamsJsonError("");
    setParams(parsed.drafts);
    setParamsJsonMode(false);
  };

  const pageValidation = validatePageDrafts(pages, t);
  const paramValidation = validateParamDrafts(params, t);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setSubmitted(true);

    let finalPages: DashboardPage[];
    if (pagesJsonMode) {
      const parsed = parsePagesJson(pagesJsonText, nextKey, t);
      if (!parsed.ok) {
        setPagesJsonError(parsed.error);
        return;
      }
      finalPages = parsed.drafts.map((p) => ({ id: p.id.trim(), title: p.title.trim() }));
    } else {
      if (pageValidation.listError || pageValidation.rowErrors.some(Boolean)) return;
      finalPages = pages.map((p) => ({ id: p.id.trim(), title: p.title.trim() }));
    }

    let finalParams: DashboardParam[];
    if (paramsJsonMode) {
      const parsed = parseParamsJson(paramsJsonText, nextKey, defaultEnvId, t);
      if (!parsed.ok) {
        setParamsJsonError(parsed.error);
        return;
      }
      finalParams = parsed.drafts.map(draftToParam);
    } else {
      if (paramValidation.listError || paramValidation.rowErrors.some(Boolean)) return;
      finalParams = params.map(draftToParam);
    }

    setSaving(true);
    setError("");
    try {
      const alertOn: AlertCondition = alertKind === "count_above"
        ? { kind: "count_above", threshold: Math.max(0, Number(threshold) || 0) }
        : { kind: alertKind };
      const schedule: ViewScheduleDraft | undefined = monitorEnabled || initial?.schedule
        ? {
            enabled: monitorEnabled,
            environment_ids: monitorEnvIds,
            interval_minutes: intervalMinutes,
            alert_on: alertOn,
          }
        : undefined;
      await onSave({
        id: initial?.id ?? null,
        name: name.trim(),
        description: description.trim(),
        tags: tagsText.split(",").map((s) => s.trim()).filter(Boolean),
        // The page saves the widgets as stored at that moment, not as they were when this dialog opened.
        widgets: keepReferences(initial?.widgets ?? [], finalPages, finalParams),
        pages: finalPages,
        params: finalParams,
        schedule: schedule ?? null,
        monitor_widget_id: monitorWidgetId || null,
      });
      onClose();
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally {
      setSaving(false);
    }
  };

  const countableWidgets = (initial?.widgets ?? []).filter(
    (w) => w.spec.kind === "table" || w.spec.kind === "kpi" || w.spec.kind === "chart",
  );

  // Live duplicate-ID check is shown immediately; empty-field errors appear after submit attempt.
  const pageDupIds = new Set(
    pages.map((p) => p.id.trim()).filter((id, _, arr) => id && arr.filter((x) => x === id).length > 1),
  );
  const paramDupIds = new Set(
    params.map((p) => p.id.trim()).filter((id, _, arr) => id && arr.filter((x) => x === id).length > 1),
  );

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) leave(onClose); }}>
      {discardDialog}
      <Dialog.Portal>
        <Dialog.Overlay className={dialogOverlay} />
        <Dialog.Content className={`${dialogContent} w-[min(640px,calc(100%-32px))] p-0`}>
          <form onSubmit={(e) => void handleSubmit(e)} className="flex flex-col max-h-[85vh]">
            <div className="flex items-center justify-between px-4 py-3 border-b border-line">
              <Dialog.Title className="m-0 text-base font-semibold">
                {initial ? t("dashboards.editDashboard") : t("dashboards.newDashboard")}
              </Dialog.Title>
              <IconButton aria-label={t("common.close")} onClick={() => leave(onClose)}><Icon name="x" /></IconButton>
            </div>
            <Dialog.Description className="sr-only">{t("dashboards.settingsDescription")}</Dialog.Description>
            <div className="p-4 overflow-y-auto grid gap-3">
              {error && <Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(error)}</Banner>}
              <label className={field}>
                <span>{t("views.name")}</span>
                <input value={name} onChange={(e) => setName(e.target.value)} placeholder={t("dashboards.namePlaceholder")} required autoFocus />
              </label>
              <label className={field}>
                <span>{t("views.description")}</span>
                <input value={description} onChange={(e) => setDescription(e.target.value)} />
              </label>
              <label className={field}>
                <span>{t("dashboards.tags")}</span>
                <input value={tagsText} onChange={(e) => setTagsText(e.target.value)} placeholder="acme, ops" />
              </label>

              {/* Pages visual list editor */}
              <div className="border-t border-line pt-3 grid gap-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-medium text-fg-2">{t("dashboards.pages")}</span>
                  <div className="flex items-center gap-1.5">
                    <Button size="sm" aria-pressed={pagesJsonMode} onClick={togglePagesJson}>
                      {t("views.editAsJson", "JSON")}
                    </Button>
                    {!pagesJsonMode && (
                      <Button
                        size="sm"
                        disabled={pages.length >= MAX_PAGES}
                        onClick={() =>
                          setPages((prev) => [
                            ...prev,
                            { key: nextKey(), id: nextUniqueId("page", prev.map((p) => p.id)), title: "" },
                          ])
                        }
                      >
                        <Icon name="plus" /> {t("views.addPage", "Add page")}
                      </Button>
                    )}
                  </div>
                </div>
                {pagesJsonMode ? (
                  <div className="grid gap-1">
                    <textarea
                      rows={4}
                      className={cx("mono text-xs leading-relaxed", pagesJsonError && "border-danger!")}
                      aria-label={t("dashboards.pages")}
                      aria-invalid={Boolean(pagesJsonError)}
                      spellCheck={false}
                      value={pagesJsonText}
                      onChange={(e) => { setPagesJsonText(e.target.value); setPagesJsonError(""); }}
                      placeholder={t("views.pagesJsonPlaceholder", '[{"id": "overview", "title": "Overview"}]')}
                    />
                    {pagesJsonError && <span role="alert" className="text-2xs text-danger">{pagesJsonError}</span>}
                  </div>
                ) : pages.length === 0 ? (
                  <p className="m-0 text-2xs text-fg-3">{t("views.noPages", "No pages yet. All widgets appear on one screen.")}</p>
                ) : (
                  <div className="grid gap-1.5">
                    {pages.map((p, idx) => {
                      const rowErr = pageValidation.rowErrors[idx];
                      const showErr = Boolean(rowErr) && (submitted || pageDupIds.has(p.id.trim()) || (p.id.trim() !== "" && !ID_RE.test(p.id.trim())));
                      return (
                        <div key={p.key} className="grid gap-1 p-2 border border-line rounded-sm bg-surface-2/40">
                          <div className="grid grid-cols-[1fr_1.4fr_auto] gap-1.5 items-center">
                            <input
                              className={cx("mono text-xs", showErr && (!p.id.trim() || !ID_RE.test(p.id.trim()) || pageDupIds.has(p.id.trim())) && "border-danger!")}
                              aria-label={t("views.pageId", "Page ID")}
                              placeholder={t("views.pageIdPlaceholder", "overview")}
                              value={p.id}
                              onChange={(e) => setPages((prev) => prev.map((x) => (x.key === p.key ? { ...x, id: e.target.value } : x)))}
                            />
                            <input
                              className={cx("text-xs", showErr && !p.title.trim() && "border-danger!")}
                              aria-label={t("views.pageTitle", "Page title")}
                              placeholder={t("views.pageTitlePlaceholder", "Overview")}
                              value={p.title}
                              onChange={(e) => setPages((prev) => prev.map((x) => (x.key === p.key ? { ...x, title: e.target.value } : x)))}
                            />
                            <div className="flex items-center gap-0.5">
                              <IconButton size="sm" aria-label={t("views.moveUp", "Move up")} disabled={idx === 0}
                                onClick={() => setPages((prev) => moveItem(prev, idx, -1))}>
                                <Icon name="caretUp" />
                              </IconButton>
                              <IconButton size="sm" aria-label={t("views.moveDown", "Move down")} disabled={idx === pages.length - 1}
                                onClick={() => setPages((prev) => moveItem(prev, idx, 1))}>
                                <Icon name="caretDown" />
                              </IconButton>
                              <IconButton size="sm" aria-label={t("common.delete")}
                                onClick={() => setPages((prev) => prev.filter((x) => x.key !== p.key))}>
                                <Icon name="trash" />
                              </IconButton>
                            </div>
                          </div>
                          {showErr && <span role="alert" className="text-2xs text-danger">{rowErr}</span>}
                        </div>
                      );
                    })}
                  </div>
                )}
                {!pagesJsonMode && pageValidation.listError && (
                  <span role="alert" className="text-2xs text-danger">{pageValidation.listError}</span>
                )}
              </div>

              {/* Params (dashboard filters) structured visual builder */}
              <div className="border-t border-line pt-3 grid gap-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-sm font-medium text-fg-2">{t("dashboards.filters")}</span>
                  <div className="flex items-center gap-1.5">
                    <Button size="sm" aria-pressed={paramsJsonMode} onClick={toggleParamsJson}>
                      {t("views.editAsJson", "JSON")}
                    </Button>
                    {!paramsJsonMode && (
                      <Button
                        size="sm"
                        disabled={params.length >= MAX_PARAMS}
                        onClick={() =>
                          setParams((prev) => [
                            ...prev,
                            {
                              key: nextKey(),
                              id: nextUniqueId("filter", prev.map((p) => p.id)),
                              label: "",
                              kind: "month",
                              defaultPreset: "",
                              options: [{ key: nextKey(), value: "", label: "" }],
                              multiple: false,
                              model: "",
                              environmentId: defaultEnvId,
                              domainText: "[]",
                            },
                          ])
                        }
                      >
                        <Icon name="plus" /> {t("views.addFilter")}
                      </Button>
                    )}
                  </div>
                </div>
                {paramsJsonMode ? (
                  <div className="grid gap-1">
                    <textarea
                      rows={5}
                      className={cx("mono text-xs leading-relaxed", paramsJsonError && "border-danger!")}
                      aria-label={t("dashboards.filters")}
                      aria-invalid={Boolean(paramsJsonError)}
                      spellCheck={false}
                      value={paramsJsonText}
                      onChange={(e) => { setParamsJsonText(e.target.value); setParamsJsonError(""); }}
                      placeholder={t("views.paramsJsonPlaceholder", '[{"id": "month", "label": "Month", "kind": "month"}, {"id": "period", "label": "Period", "kind": "date_range", "default_preset": "this_month"}]')}
                    />
                    <span role={paramsJsonError ? "alert" : undefined} className={cx("text-2xs", paramsJsonError ? "text-danger" : "text-fg-3")}>
                      {paramsJsonError || `${t("dashboards.paramsHint", { placeholder: "{{param:id}}" })} ${t("dashboards.paramsDateRangeHint", { presets: DATE_PRESETS.join(", ") })}`}
                    </span>
                  </div>
                ) : (
                  <>
                    {params.length === 0 ? (
                      <p className="m-0 text-2xs text-fg-3">{t("views.noParams", "No filters configured yet.")}</p>
                    ) : (
                      <div className="grid gap-2">
                        {params.map((p, idx) => {
                          const rowErr = paramValidation.rowErrors[idx];
                          const domainBad = p.kind === "record" && !parseDomainJson(p.domainText).ok;
                          const idBad = p.id.trim() !== "" && !ID_RE.test(p.id.trim());
                          const showErr = Boolean(rowErr) && (submitted || paramDupIds.has(p.id.trim()) || idBad || domainBad);
                          const updateParam = (patch: Partial<ParamDraft>) =>
                            setParams((prev) => prev.map((x) => (x.key === p.key ? { ...x, ...patch } : x)));
                          const envOptions = [
                            ...envs.map((env) => ({ value: env.id, label: env.name })),
                            ...(p.environmentId && !envs.some((env) => env.id === p.environmentId)
                              ? [{ value: p.environmentId, label: p.environmentId }]
                              : []),
                          ];
                          return (
                            <div key={p.key} className="grid gap-2 p-2.5 border border-line rounded-sm bg-surface-2/40">
                              <div className="grid grid-cols-12 gap-1.5 items-end">
                                <div className="col-span-3">
                                  <label className={field}>
                                    <span>{t("views.paramId", "ID")}</span>
                                    <input
                                      className={cx("mono text-xs", showErr && (!p.id.trim() || idBad || paramDupIds.has(p.id.trim())) && "border-danger!")}
                                      placeholder={t("views.paramIdPlaceholder", "month")}
                                      value={p.id}
                                      onChange={(e) => updateParam({ id: e.target.value })}
                                    />
                                  </label>
                                </div>
                                <div className="col-span-4">
                                  <label className={field}>
                                    <span>{t("views.paramLabel", "Label")}</span>
                                    <input
                                      className={cx("text-xs", showErr && !p.label.trim() && "border-danger!")}
                                      placeholder={t("views.paramLabelPlaceholder", "Month")}
                                      value={p.label}
                                      onChange={(e) => updateParam({ label: e.target.value })}
                                    />
                                  </label>
                                </div>
                                <div className="col-span-3">
                                  <label className={field}>
                                    <span>{t("views.paramKind", "Type")}</span>
                                    <Select
                                      label={t("views.paramKind", "Type")}
                                      value={p.kind}
                                      onChange={(v) => updateParam({ kind: v as ParamKind })}
                                      options={PARAM_KINDS.map((k) => ({
                                        value: k,
                                        label: t(`views.paramKinds.${k}`, k === "date_range" ? "Date range" : k.charAt(0).toUpperCase() + k.slice(1)),
                                      }))}
                                    />
                                  </label>
                                </div>
                                <div className="col-span-2 flex items-center justify-end gap-0.5 pb-0.5">
                                  <IconButton size="sm" aria-label={t("views.moveUp", "Move up")} disabled={idx === 0}
                                    onClick={() => setParams((prev) => moveItem(prev, idx, -1))}>
                                    <Icon name="caretUp" />
                                  </IconButton>
                                  <IconButton size="sm" aria-label={t("views.moveDown", "Move down")} disabled={idx === params.length - 1}
                                    onClick={() => setParams((prev) => moveItem(prev, idx, 1))}>
                                    <Icon name="caretDown" />
                                  </IconButton>
                                  <IconButton size="sm" aria-label={t("common.delete")}
                                    onClick={() => setParams((prev) => prev.filter((x) => x.key !== p.key))}>
                                    <Icon name="trash" />
                                  </IconButton>
                                </div>
                              </div>

                              {p.kind === "date_range" && (
                                <div className="grid grid-cols-12 gap-1.5">
                                  <div className="col-span-6">
                                    <label className={field}>
                                      <span>{t("views.defaultPreset", "Default preset")}</span>
                                      <Select
                                        label={t("views.defaultPreset", "Default preset")}
                                        value={p.defaultPreset}
                                        onChange={(defaultPreset) => updateParam({ defaultPreset })}
                                        options={[
                                          { value: "", label: t("views.noDefaultPreset", "None (no initial filter)") },
                                          ...DATE_PRESETS.map((preset) => ({
                                            value: preset,
                                            label: t(`dashboards.rangePresets.${preset}`),
                                          })),
                                        ]}
                                      />
                                    </label>
                                  </div>
                                </div>
                              )}

                              {p.kind === "select" && (
                                <div className="grid gap-1.5">
                                  <div className="flex items-center justify-between gap-2">
                                    <span className="text-xs font-medium text-fg-2">{t("views.paramOptions", "Options")}</span>
                                    <div className="flex items-center gap-3">
                                      <label className="inline-flex items-center gap-1.5 text-xs cursor-pointer">
                                        <input
                                          type="checkbox"
                                          checked={p.multiple}
                                          onChange={(e) => updateParam({ multiple: e.target.checked })}
                                        />
                                        <span>{t("views.allowMultiple", "Allow multiple")}</span>
                                      </label>
                                      <Button
                                        size="sm"
                                        disabled={p.options.length >= MAX_OPTIONS}
                                        onClick={() =>
                                          updateParam({
                                            options: [...p.options, { key: nextKey(), value: "", label: "" }],
                                          })
                                        }
                                      >
                                        <Icon name="plus" /> {t("views.addOption", "Add option")}
                                      </Button>
                                    </div>
                                  </div>
                                  <div className="grid gap-1">
                                    {p.options.map((opt) => (
                                      <div key={opt.key} className="grid grid-cols-[1fr_1.4fr_auto] gap-1.5 items-center">
                                        <input
                                          className="mono text-xs"
                                          aria-label={t("views.optionValue", "Value")}
                                          placeholder={t("views.optionValue", "Value")}
                                          value={opt.value}
                                          onChange={(e) =>
                                            updateParam({
                                              options: p.options.map((o) => (o.key === opt.key ? { ...o, value: e.target.value } : o)),
                                            })
                                          }
                                        />
                                        <input
                                          className="text-xs"
                                          aria-label={t("views.optionLabel", "Label")}
                                          placeholder={t("views.optionLabel", "Label")}
                                          value={opt.label}
                                          onChange={(e) =>
                                            updateParam({
                                              options: p.options.map((o) => (o.key === opt.key ? { ...o, label: e.target.value } : o)),
                                            })
                                          }
                                        />
                                        <IconButton
                                          size="sm"
                                          aria-label={t("common.delete")}
                                          disabled={p.options.length <= 1}
                                          onClick={() =>
                                            updateParam({
                                              options: p.options.filter((o) => o.key !== opt.key),
                                            })
                                          }
                                        >
                                          <Icon name="trash" />
                                        </IconButton>
                                      </div>
                                    ))}
                                  </div>
                                </div>
                              )}

                              {p.kind === "record" && (
                                <div className="grid grid-cols-12 gap-1.5">
                                  <div className="col-span-5">
                                    <label className={field}>
                                      <span>{t("dashboards.environment")}</span>
                                      <Select
                                        label={t("dashboards.environment")}
                                        value={p.environmentId}
                                        onChange={(environmentId) => updateParam({ environmentId })}
                                        options={envOptions}
                                      />
                                    </label>
                                  </div>
                                  <div className="col-span-7">
                                    <label className={field}>
                                      <span>{t("views.model")}</span>
                                      <ModelInput
                                        envId={p.environmentId || undefined}
                                        label={t("views.model")}
                                        className="mono text-xs"
                                        value={p.model}
                                        onChange={(model) => updateParam({ model })}
                                      />
                                    </label>
                                  </div>
                                  <div className="col-span-12">
                                    <label className={field}>
                                      <span>{t("views.domain")}</span>
                                      <input
                                        className={cx("mono text-xs", domainBad && "border-danger!")}
                                        aria-invalid={domainBad}
                                        spellCheck={false}
                                        placeholder='[["active", "=", true]]'
                                        value={p.domainText}
                                        onChange={(e) => updateParam({ domainText: e.target.value })}
                                      />
                                    </label>
                                  </div>
                                  <label className="col-span-12 inline-flex items-center gap-1.5 text-xs cursor-pointer">
                                    <input
                                      type="checkbox"
                                      checked={p.multiple}
                                      onChange={(e) => updateParam({ multiple: e.target.checked })}
                                    />
                                    <span>{t("views.allowMultiple", "Allow multiple")}</span>
                                  </label>
                                </div>
                              )}

                              {showErr && <span role="alert" className="text-2xs text-danger">{rowErr}</span>}
                            </div>
                          );
                        })}
                      </div>
                    )}
                    {paramValidation.listError && (
                      <span role="alert" className="text-2xs text-danger">{paramValidation.listError}</span>
                    )}
                    <span className="text-2xs text-fg-3">
                      {t("views.paramsVisualHint", { defaultValue: "Use {{placeholder}} in widget domains and text templates.", placeholder: "{{param:id}}" })}
                    </span>
                  </>
                )}
              </div>

              {initial && countableWidgets.length > 0 && (
                <div className="border-t border-line pt-3 grid gap-2.5">
                  <label className="inline-flex items-center gap-2 text-sm font-medium cursor-pointer">
                    <input
                      type="checkbox"
                      checked={monitorEnabled}
                      onChange={(e) => setMonitorEnabled(e.target.checked)}
                    />
                    <span>{t("views.enableSchedule")}</span>
                  </label>
                  {monitorEnabled && (
                    <div className="grid gap-2.5 pl-1">
                      <div className="grid grid-cols-12 gap-2">
                        <div className="col-span-6">
                          <label className={field}>
                            <span>{t("dashboards.monitorWidget")}</span>
                            <Select
                              label={t("dashboards.monitorWidget")}
                              value={monitorWidgetId}
                              onChange={setMonitorWidgetId}
                              options={countableWidgets.map((w) => ({ value: w.id, label: w.title }))}
                            />
                          </label>
                        </div>
                        <div className="col-span-6">
                          <label className={field}>
                            <span>{t("views.interval")}</span>
                            <Select
                              label={t("views.interval")}
                              value={String(intervalMinutes)}
                              onChange={(v) => setIntervalMinutes(Number(v))}
                              options={INTERVALS.map((m) => ({
                                value: String(m),
                                label: m < 60 ? `${m}m` : m < 1440 ? `${m / 60}h` : `${m / 1440}d`,
                              }))}
                            />
                          </label>
                        </div>
                      </div>
                      <div className="grid grid-cols-12 gap-2">
                        <div className="col-span-8">
                          <label className={field}>
                            <span>{t("views.alertCondition")}</span>
                            <Select
                              label={t("views.alertCondition")}
                              value={alertKind}
                              onChange={(v) => setAlertKind(v as AlertCondition["kind"])}
                              options={[
                                { value: "any_rows", label: t("views.alerts.anyRows") },
                                { value: "count_above", label: t("views.alerts.countAbove") },
                                { value: "changed", label: t("views.alerts.changed") },
                              ]}
                            />
                          </label>
                        </div>
                        {alertKind === "count_above" && (
                          <div className="col-span-4">
                            <label className={field}>
                              <span>{t("views.threshold")}</span>
                              <input type="number" min={0} value={threshold} onChange={(e) => setThreshold(e.target.value)} />
                            </label>
                          </div>
                        )}
                      </div>
                      <div className="grid gap-1">
                        <span className="text-xs font-medium text-fg-2">{t("views.targetEnvironments")}</span>
                        <div className="flex flex-wrap gap-2">
                          {envs.map((env) => (
                            <label key={env.id} className="inline-flex items-center gap-1.5 text-xs cursor-pointer">
                              <input
                                type="checkbox"
                                checked={monitorEnvIds.includes(env.id)}
                                onChange={() => toggleMonitorEnv(env.id)}
                              />
                              <span>{env.name}</span>
                            </label>
                          ))}
                        </div>
                      </div>
                    </div>
                  )}
                </div>
              )}
            </div>
            <div className="flex justify-end gap-2 px-4 py-3 border-t border-line">
              <Button type="button" onClick={onClose}>{t("common.cancel")}</Button>
              <Button type="submit" variant="primary" disabled={saving || !name.trim()}>
                {t("common.save")}
              </Button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
