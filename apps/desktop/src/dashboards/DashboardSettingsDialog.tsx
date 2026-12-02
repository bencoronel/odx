import { useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useTranslation } from "react-i18next";
import { RANGE_PRESETS } from "./DatePickers";
import type { AlertCondition, Dashboard, DashboardDraft, DashboardPage, DashboardParam, DashboardWidget, Environment, ViewScheduleDraft } from "../ipc";
import Select from "../Select";
import { Icon } from "../Icon";
import { dialogContent, dialogOverlay } from "../ConfirmDialog";
import { formatAppError, normalizeAppError, type ErrorState } from "../appError";
import { Banner, Button, IconButton, field } from "../ui";

const INTERVALS = [5, 15, 30, 60, 360, 1440] as const;

/** One page per line as "id: Title". */
function parsePages(text: string): DashboardPage[] {
  return text.split("\n").map((l) => l.trim()).filter(Boolean).map((line) => {
    const at = line.indexOf(":");
    const id = (at < 0 ? line : line.slice(0, at)).trim();
    return { id, title: (at < 0 ? line : line.slice(at + 1)).trim() || id };
  });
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
  const [pagesText, setPagesText] = useState((initial?.pages ?? []).map((p) => `${p.id}: ${p.title}`).join("\n"));
  const [paramsText, setParamsText] = useState(initial?.params.length ? JSON.stringify(initial.params, null, 2) : "");
  const [paramsError, setParamsError] = useState("");
  const [error, setError] = useState<ErrorState>("");

  const toggleMonitorEnv = (id: string) => {
    setMonitorEnvIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    let params: DashboardParam[] = [];
    if (paramsText.trim()) {
      try {
        const parsed: unknown = JSON.parse(paramsText);
        if (!Array.isArray(parsed)) throw new Error("array");
        params = parsed as DashboardParam[];
      } catch {
        setParamsError(t("dashboards.invalidParams"));
        return;
      }
    }
    const pages = parsePages(pagesText);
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
        widgets: keepReferences(initial?.widgets ?? [], pages, params),
        pages,
        params,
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

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Overlay className={dialogOverlay} />
        <Dialog.Content className={`${dialogContent} w-[min(560px,calc(100%-32px))] p-0`}>
          <form onSubmit={(e) => void handleSubmit(e)} className="flex flex-col max-h-[85vh]">
            <div className="flex items-center justify-between px-4 py-3 border-b border-line">
              <Dialog.Title className="m-0 text-base font-semibold">
                {initial ? t("dashboards.editDashboard") : t("dashboards.newDashboard")}
              </Dialog.Title>
              <IconButton aria-label={t("common.close")} onClick={onClose}><Icon name="x" /></IconButton>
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
              <div className="grid grid-cols-12 gap-2.5">
                <div className="col-span-12">
                  <label className={field}>
                    <span>{t("dashboards.tags")}</span>
                    <input value={tagsText} onChange={(e) => setTagsText(e.target.value)} placeholder="acme, ops" />
                  </label>
                </div>
              </div>

              <div className="border-t border-line pt-3 grid gap-2.5">
                <label className={field}>
                  <span>{t("dashboards.pages")}</span>
                  <textarea rows={3} className="mono text-xs" value={pagesText} onChange={(e) => setPagesText(e.target.value)} placeholder={"resumen: Resumen\nequipo: Equipo"} />
                  <span className="text-2xs text-fg-3">{t("dashboards.pagesHint")}</span>
                </label>
                <label className={field}>
                  <span>{t("dashboards.filters")}</span>
                  <textarea
                    rows={4}
                    className="mono text-xs"
                    value={paramsText}
                    onChange={(e) => { setParamsText(e.target.value); setParamsError(""); }}
                    placeholder={'[{"id": "mes", "label": "Mes", "kind": "month"}, {"id": "periodo", "label": "Periodo", "kind": "date_range", "default_preset": "this_month"}]'}
                  />
                  <span className={paramsError ? "text-2xs text-danger" : "text-2xs text-fg-3"}>{paramsError || t("dashboards.paramsHint", { placeholder: "{{param:id}}" })} {t("dashboards.paramsDateRangeHint", { presets: RANGE_PRESETS.join(", ") })}</span>
                </label>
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
