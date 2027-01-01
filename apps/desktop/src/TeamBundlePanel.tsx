import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ipc } from "./ipc";
import { Icon } from "./Icon";
import { MoreMenu } from "./Menu";
import { StageBadge } from "./StageBadge";
import type { FormDraft } from "./EnvironmentForm";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { readPendingBundleEnvsRaw, writePendingBundleEnvsRaw } from "./prefs";
import type { ScopeWarning } from "./pluginBundle";
import { ScopeWarnings } from "./ScopeWarnings";
import { applyBundle, buildBundle, envKey, loadExportSource, parseBundle, parseBundleEnvironments, previewBundle, type BundleEnvironment, type ExportSource, type PreviewStats, type TeamBundle } from "./teamBundle";
import TeamBundlePanelWizard from "./TeamBundlePanelWizard";
import { Banner, Button, IconButton, PanelHeader, cx, panel, panelBody, settingRow } from "./ui";

export default function TeamBundlePanel({
  onConfigureEnvironment,
  onEnvironmentSaved,
  onExtensionsChanged,
}: {
  onConfigureEnvironment?: (draft: FormDraft) => void;
  onEnvironmentSaved?: () => Promise<void> | void;
  /** Themes or plugins were imported. */
  onExtensionsChanged?: () => void;
}) {
  const { t } = useTranslation();
  const fileInput = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ErrorState>("");
  const [note, setNote] = useState("");
  const [scopeWarnings, setScopeWarnings] = useState<ScopeWarning[]>([]);
  const [preview, setPreview] = useState<TeamBundle | null>(null);
  const [previewStats, setPreviewStats] = useState<PreviewStats | null>(null);
  const [pickViews, setPickViews] = useState(true);
  const [pickDashboards, setPickDashboards] = useState(true);
  const [pickSnippets, setPickSnippets] = useState(true);
  const [pickRules, setPickRules] = useState(true);
  const [pickColors, setPickColors] = useState(true);
  const [pickProxies, setPickProxies] = useState(true);
  const [pickEnvs, setPickEnvs] = useState(true);
  const [selectedImportEnvs, setSelectedImportEnvs] = useState<Record<string, boolean>>({});
  const [showImportEnvPicker, setShowImportEnvPicker] = useState(false);
  const [pasteOpen, setPasteOpen] = useState(false);
  const [pasteText, setPasteText] = useState("");

  // Selective export panel state.
  const [exportSource, setExportSource] = useState<ExportSource | null>(null);
  const [expEnvIds, setExpEnvIds] = useState<Record<string, boolean>>({});
  const [expDashIds, setExpDashIds] = useState<Record<string, boolean>>({});
  const [expIncludeRules, setExpIncludeRules] = useState(true);
  const [expIncludeSnippets, setExpIncludeSnippets] = useState(true);
  const [expIncludeColors, setExpIncludeColors] = useState(true);
  const [expIncludeThemes, setExpIncludeThemes] = useState(true);
  const [expIncludePlugins, setExpIncludePlugins] = useState(true);
  const [pickThemes, setPickThemes] = useState(true);
  const [pickPlugins, setPickPlugins] = useState(true);

  // Persisted templates (strictly no login/secret) so users can configure environments across sessions.
  const [pendingEnvs, setPendingEnvs] = useState<BundleEnvironment[]>(() => parseBundleEnvironments(readPendingBundleEnvsRaw()));

  function updatePendingEnvs(updater: (cur: BundleEnvironment[]) => BundleEnvironment[]) {
    setPendingEnvs((cur) => {
      const next = updater(cur);
      writePendingBundleEnvsRaw(next);
      return next;
    });
  }

  function clearMessages() {
    setError("");
    setNote("");
    setScopeWarnings([]);
  }

  async function exportBundle(target: "file" | "clipboard" = "file", useSelection = false) {
    setBusy(true);
    clearMessages();
    try {
      const source = useSelection && exportSource ? exportSource : await loadExportSource();
      const bundle = useSelection
        ? buildBundle(source, { envIds: expEnvIds, dashIds: expDashIds, rules: expIncludeRules, snippets: expIncludeSnippets, colors: expIncludeColors, themes: expIncludeThemes, plugins: expIncludePlugins })
        : buildBundle(source);
      const json = JSON.stringify(bundle, null, 2);
      const left = source.privateRules && (!useSelection || expIncludeRules) ? " " + t("settingsPage.bundle.rulesLeftOut", { count: source.privateRules }) : "";
      if (target === "clipboard") {
        await navigator.clipboard.writeText(json);
        setNote(t("settingsPage.bundle.copied") + left);
      } else {
        const stamp = new Date().toISOString().slice(0, 19).replace(/[-:]/g, "").replace("T", "-");
        const path = await ipc.shellExport(`odx-team-bundle-${stamp}.json`, json);
        setNote(t("settingsPage.bundle.exported", { path }) + left);
      }
      if (useSelection) setExportSource(null);
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally { setBusy(false); }
  }

  async function openSelectiveExport() {
    if (exportSource) { setExportSource(null); return; }
    setBusy(true);
    setError("");
    try {
      const source = await loadExportSource();
      setExportSource(source);
      setExpEnvIds(Object.fromEntries(source.envs.map((e) => [e.id, true])));
      setExpDashIds(Object.fromEntries(source.dashboards.map((d) => [d.id, true])));
      setExpIncludeRules(source.rules.length > 0);
      setExpIncludeSnippets(source.snippets.length > 0);
      setExpIncludeThemes(source.themes.length > 0);
      setExpIncludePlugins(source.plugins.length > 0);
      setExpIncludeColors(Object.keys(source.tagColors).length > 0);
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally { setBusy(false); }
  }

  async function loadPreviewText(text: string) {
    clearMessages();
    const parsed = parseBundle(text);
    if (!parsed) {
      setError(t("settingsPage.bundle.invalid"));
      return;
    }
    const stats = await previewBundle(parsed);
    setPreview(parsed);
    setPreviewStats(stats);
    setPickThemes(stats.newThemesCount > 0);
    setPickPlugins(stats.newPluginsCount > 0);
    setPickViews(stats.newViewsCount > 0);
    setPickDashboards(stats.newDashboardsCount > 0);
    setPickSnippets(stats.newSnippetsCount > 0);
    setPickRules(stats.newRulesCount > 0);
    setPickColors(Object.keys(parsed.tag_colors).length > 0);
    setPickProxies(stats.newProxiesCount > 0);
    setPickEnvs(stats.newEnvs.length > 0);
    setSelectedImportEnvs(Object.fromEntries(stats.newEnvs.map((e) => [envKey(e), true])));
    setShowImportEnvPicker(false);
    setPasteOpen(false);
    setPasteText("");
  }

  async function onFileSelected(file: File | undefined) {
    if (!file) return;
    try {
      await loadPreviewText(await file.text());
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally {
      if (fileInput.current) fileInput.current.value = "";
    }
  }

  async function onPasteClick() {
    if (pasteOpen) { setPasteOpen(false); return; }
    setError("");
    try {
      if (navigator.clipboard?.readText) {
        const text = await navigator.clipboard.readText();
        if (text.trim() && parseBundle(text)) {
          await loadPreviewText(text);
          return;
        }
      }
    } catch {
      // Clipboard read may be denied; fall back to manual paste textarea.
    }
    setPasteOpen(true);
  }

  async function applyImport() {
    if (!preview) return;
    setBusy(true);
    clearMessages();
    try {
      const result = await applyBundle(
        preview,
        { views: pickViews, dashboards: pickDashboards, snippets: pickSnippets, rules: pickRules, colors: pickColors, proxies: pickProxies, themes: pickThemes, plugins: pickPlugins },
        pickEnvs && preview.environments.length ? preview.environments.filter((e) => selectedImportEnvs[envKey(e)] ?? true) : null,
        pendingEnvs,
        setScopeWarnings,
      );
      const { viewsAdded, snippetsAdded, rulesAdded, themesAdded, pluginsAdded, pendingAdded, failed } = result;
      if (result.pendingEnvs) setPendingEnvs(result.pendingEnvs);
      setPreview(null);
      setPreviewStats(null);
      const imported = pendingAdded > 0
        ? t("settingsPage.bundle.importedWithEnvs", { views: viewsAdded, snippets: snippetsAdded, rules: rulesAdded, envs: pendingAdded })
        : t("settingsPage.bundle.imported", { views: viewsAdded, snippets: snippetsAdded, rules: rulesAdded });
      const extensions = themesAdded + pluginsAdded > 0 ? " " + t("settingsPage.bundle.importedExtensions", { themes: themesAdded, plugins: pluginsAdded }) : "";
      setNote(imported + extensions);
      if (failed.length) setError(failed.map(({ name, reason }) => t("settingsPage.bundle.notImported", { name, detail: formatAppError(normalizeAppError(reason)) })).join("\n"));
      if (themesAdded + pluginsAdded > 0) onExtensionsChanged?.();
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally { setBusy(false); }
  }

  const selectedImportEnvCount = useMemo(
    () => (previewStats?.newEnvs ?? []).filter((e) => selectedImportEnvs[envKey(e)] ?? true).length,
    [previewStats, selectedImportEnvs],
  );

  // Artifacts run their own code: the preview says how many come in.
  const artifactCount = (preview?.dashboards ?? []).flatMap((d) => d.widgets).filter((w) => w.spec?.kind === "artifact").length;

  return <section className={panel}>
    <PanelHeader><h3>{t("settingsPage.bundle.title")}</h3></PanelHeader>
    <div className={settingRow}>
      <div>
        <strong>{t("settingsPage.bundle.subtitle")}</strong>
        <p className="text-fg-3 text-xs mt-px">{t("settingsPage.bundle.noSecretsNote")}</p>
      </div>
      <span className="inline-flex items-center gap-1.5">
        <Button size="sm" disabled={busy} onClick={() => void exportBundle("file", false)}><Icon name="external" />{t("settingsPage.bundle.export")}</Button>
        <Button size="sm" disabled={busy} onClick={() => fileInput.current?.click()}><Icon name="plus" />{t("settingsPage.bundle.import")}</Button>
        <MoreMenu
          label={t("settingsPage.bundle.moreActions")}
          disabled={busy}
          items={[
            { label: t("settingsPage.bundle.selectExport"), icon: "filter", run: () => void openSelectiveExport() },
            { label: t("settingsPage.bundle.copyJson"), icon: "copy", run: () => void exportBundle("clipboard", false) },
            null,
            { label: t("settingsPage.bundle.pasteJson"), icon: "code", run: () => void onPasteClick() },
          ]}
        />
        <input ref={fileInput} type="file" accept=".json,application/json" className="hidden" onChange={(e) => void onFileSelected(e.target.files?.[0])} />
      </span>
    </div>
    {error && <div className={cx(panelBody, "border-t border-line")}><Banner tone="danger" compact role="alert"><Icon name="alert" />{typeof error === "string" ? error : formatAppError(error)}</Banner></div>}
    {note && <div className={cx(panelBody, "border-t border-line")}><Banner tone="ok" compact role="status"><Icon name="check" />{note}</Banner></div>}
    {scopeWarnings.length > 0 && <div className={cx(panelBody, "border-t border-line")}><ScopeWarnings warnings={scopeWarnings} /></div>}

    {exportSource && (
      <div className={cx(panelBody, "grid gap-2.5 border-t border-line bg-surface-2 min-w-0")}>
        <div className="flex items-center justify-between gap-2">
          <strong className="text-sm text-fg">{t("settingsPage.bundle.selectExportTitle")}</strong>
          <IconButton size="sm" aria-label={t("common.cancel")} onClick={() => setExportSource(null)}><Icon name="x" /></IconButton>
        </div>
        {exportSource.envs.length > 0 && (
          <div className="grid gap-1">
            <div className="flex items-center justify-between text-xs text-fg-2">
              <strong>{t("settingsPage.bundle.envsCount", { count: exportSource.envs.filter((e) => expEnvIds[e.id]).length })}</strong>
              <span className="inline-flex gap-2">
                <button type="button" className="text-2xs text-accent bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpEnvIds(Object.fromEntries(exportSource.envs.map((e) => [e.id, true])))}>{t("settingsPage.bundle.selectAll")}</button>
                <button type="button" className="text-2xs text-fg-3 bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpEnvIds({})}>{t("settingsPage.bundle.selectNone")}</button>
              </span>
            </div>
            <div className="max-h-36 overflow-y-auto grid grid-cols-2 max-sm:grid-cols-1 gap-1 p-1.5 rounded-sm border border-line bg-surface">
              {exportSource.envs.map((e) => (
                <label key={e.id} className="flex items-center gap-1.5 text-xs text-fg-2 cursor-pointer min-w-0">
                  <input type="checkbox" checked={Boolean(expEnvIds[e.id])} onChange={(ev) => setExpEnvIds((cur) => ({ ...cur, [e.id]: ev.target.checked }))} />
                  <StageBadge stage={e.stage} compact />
                  <span className="truncate">{e.name}</span>
                </label>
              ))}
            </div>
          </div>
        )}
        {exportSource.dashboards.length > 0 && (
          <div className="grid gap-1">
            <div className="flex items-center justify-between text-xs text-fg-2">
              <strong>{t("settingsPage.bundle.dashboardsCount", { count: exportSource.dashboards.filter((d) => expDashIds[d.id]).length })}</strong>
              <span className="inline-flex gap-2">
                <button type="button" className="text-2xs text-accent bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpDashIds(Object.fromEntries(exportSource.dashboards.map((d) => [d.id, true])))}>{t("settingsPage.bundle.selectAll")}</button>
                <button type="button" className="text-2xs text-fg-3 bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setExpDashIds({})}>{t("settingsPage.bundle.selectNone")}</button>
              </span>
            </div>
            <div className="max-h-28 overflow-y-auto grid grid-cols-2 max-sm:grid-cols-1 gap-1 p-1.5 rounded-sm border border-line bg-surface">
              {exportSource.dashboards.map((d) => (
                <label key={d.id} className="flex items-center gap-1.5 text-xs text-fg-2 cursor-pointer min-w-0">
                  <input type="checkbox" checked={Boolean(expDashIds[d.id])} onChange={(ev) => setExpDashIds((cur) => ({ ...cur, [d.id]: ev.target.checked }))} />
                  <span className="truncate">{d.name}</span>
                </label>
              ))}
            </div>
          </div>
        )}
        <div className="flex flex-wrap gap-3 text-xs text-fg-2">
          {exportSource.rules.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeRules} onChange={(e) => setExpIncludeRules(e.target.checked)} />{t("settingsPage.bundle.rulesCount", { count: exportSource.rules.length })}</label>}
          {exportSource.snippets.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeSnippets} onChange={(e) => setExpIncludeSnippets(e.target.checked)} />{t("settingsPage.bundle.snippetsCount", { count: exportSource.snippets.length })}</label>}
          {exportSource.themes.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeThemes} onChange={(e) => setExpIncludeThemes(e.target.checked)} />{t("settingsPage.bundle.themesCount", { count: exportSource.themes.length })}</label>}
          {exportSource.plugins.length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludePlugins} onChange={(e) => setExpIncludePlugins(e.target.checked)} />{t("settingsPage.bundle.pluginsCount", { count: exportSource.plugins.length })}</label>}
          {Object.keys(exportSource.tagColors).length > 0 && <label className="inline-flex items-center gap-1.5 cursor-pointer"><input type="checkbox" checked={expIncludeColors} onChange={(e) => setExpIncludeColors(e.target.checked)} />{t("settingsPage.bundle.colorsCount", { count: Object.keys(exportSource.tagColors).length })}</label>}
        </div>
        <div className="flex justify-end gap-2">
          <Button size="sm" disabled={busy} onClick={() => setExportSource(null)}>{t("common.cancel")}</Button>
          <Button size="sm" disabled={busy} onClick={() => void exportBundle("clipboard", true)}><Icon name="copy" />{t("settingsPage.bundle.copyJson")}</Button>
          <Button size="sm" variant="primary" disabled={busy} onClick={() => void exportBundle("file", true)}><Icon name="external" />{t("settingsPage.bundle.export")}</Button>
        </div>
      </div>
    )}

    {pasteOpen && (
      <div className={cx(panelBody, "grid gap-2 border-t border-line bg-surface-2")}>
        <strong className="text-xs text-fg-2">{t("settingsPage.bundle.pasteTitle")}</strong>
        <textarea
          rows={5}
          className="text-xs mono px-2 py-1.5 rounded-sm border border-line bg-surface text-fg resize-y"
          value={pasteText}
          onChange={(e) => setPasteText(e.target.value)}
          placeholder='{"version": 1, "environments": [...]}'
        />
        <div className="flex justify-end gap-2">
          <Button size="sm" onClick={() => { setPasteOpen(false); setPasteText(""); }}>{t("common.cancel")}</Button>
          <Button size="sm" variant="primary" disabled={!pasteText.trim()} onClick={() => void loadPreviewText(pasteText)}>{t("settingsPage.bundle.previewPaste")}</Button>
        </div>
      </div>
    )}

    {preview && <div className={cx(panelBody, "grid gap-2.5 border-t border-line bg-surface-2 min-w-0")}>
      <strong className="text-sm text-fg">{t("settingsPage.bundle.previewTitle")}</strong>
      <div className="flex flex-wrap gap-3 text-xs text-fg-2">
        {preview.views.length > 0 && !preview.dashboards?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickViews} onChange={(e) => setPickViews(e.target.checked)} />
              <span>{t("settingsPage.bundle.viewsCount", { count: preview.views.length })}</span>
            </label>
            {previewStats && previewStats.existingViewsCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newViewsCount, existing: previewStats.existingViewsCount })})</span>
            )}
          </span>
        )}
        {!!preview.dashboards?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickDashboards} onChange={(e) => setPickDashboards(e.target.checked)} />
              <span>{t("settingsPage.bundle.dashboardsCount", { count: preview.dashboards.length })}</span>
            </label>
            {previewStats && previewStats.existingDashboardsCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newDashboardsCount, existing: previewStats.existingDashboardsCount })})</span>
            )}
          </span>
        )}
        {preview.snippets.length > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickSnippets} onChange={(e) => setPickSnippets(e.target.checked)} />
              <span>{t("settingsPage.bundle.snippetsCount", { count: preview.snippets.length })}</span>
            </label>
            {previewStats && previewStats.existingSnippetsCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newSnippetsCount, existing: previewStats.existingSnippetsCount })})</span>
            )}
          </span>
        )}
        {preview.global_rules.length > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickRules} onChange={(e) => setPickRules(e.target.checked)} />
              <span>{t("settingsPage.bundle.rulesCount", { count: preview.global_rules.length })}</span>
            </label>
            {previewStats && previewStats.existingRulesCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newRulesCount, existing: previewStats.existingRulesCount })})</span>
            )}
          </span>
        )}
        {!!preview.themes?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickThemes} onChange={(e) => setPickThemes(e.target.checked)} />
              <span>{t("settingsPage.bundle.themesCount", { count: preview.themes.length })}</span>
            </label>
            {previewStats && previewStats.newThemesCount < preview.themes.length && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newThemesCount, existing: preview.themes.length - previewStats.newThemesCount })})</span>
            )}
          </span>
        )}
        {!!preview.plugins?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickPlugins} onChange={(e) => setPickPlugins(e.target.checked)} />
              <span>{t("settingsPage.bundle.pluginsCount", { count: preview.plugins.length })}</span>
            </label>
            {previewStats && previewStats.newPluginsCount < preview.plugins.length && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newPluginsCount, existing: preview.plugins.length - previewStats.newPluginsCount })})</span>
            )}
          </span>
        )}
        {Object.keys(preview.tag_colors).length > 0 && (
          <label className="inline-flex items-center gap-1.5 cursor-pointer">
            <input type="checkbox" checked={pickColors} onChange={(e) => setPickColors(e.target.checked)} />
            {t("settingsPage.bundle.colorsCount", { count: Object.keys(preview.tag_colors).length })}
          </label>
        )}
        {!!preview.proxies?.length && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickProxies} onChange={(e) => setPickProxies(e.target.checked)} />
              <span>{t("settingsPage.bundle.proxiesCount", { count: preview.proxies.length })}</span>
            </label>
            {previewStats && previewStats.existingProxiesCount > 0 && (
              <span className="text-2xs text-fg-3">({t("settingsPage.bundle.newVsExisting", { added: previewStats.newProxiesCount, existing: previewStats.existingProxiesCount })})</span>
            )}
          </span>
        )}
        {preview.environments.length > 0 && (
          <span className="inline-flex items-center gap-1.5">
            <label className="inline-flex items-center gap-1.5 cursor-pointer">
              <input type="checkbox" checked={pickEnvs} disabled={(previewStats?.newEnvs.length ?? 0) === 0} onChange={(e) => setPickEnvs(e.target.checked)} />
              <span>{t("settingsPage.bundle.envsCount", { count: preview.environments.length })}</span>
            </label>
            {previewStats && (
              <span className="text-2xs text-fg-3">
                ({t("settingsPage.bundle.newVsExisting", { added: selectedImportEnvCount, existing: previewStats.existingEnvsCount })})
              </span>
            )}
            {pickEnvs && (previewStats?.newEnvs.length ?? 0) > 1 && (
              <button type="button" className="text-2xs text-accent bg-transparent border-0 p-0 cursor-pointer hover:underline" onClick={() => setShowImportEnvPicker((v) => !v)}>
                {showImportEnvPicker ? t("settingsPage.bundle.hideEnvList") : t("settingsPage.bundle.chooseEnvs")}
              </button>
            )}
          </span>
        )}
      </div>
      {pickEnvs && showImportEnvPicker && previewStats && previewStats.newEnvs.length > 0 && (
        <div className="max-h-40 overflow-y-auto grid grid-cols-2 max-sm:grid-cols-1 gap-1 p-1.5 rounded-sm border border-line bg-surface">
          {previewStats.newEnvs.map((e) => {
            const k = envKey(e);
            return (
              <label key={k} className="flex items-center gap-1.5 text-xs text-fg-2 cursor-pointer min-w-0">
                <input type="checkbox" checked={selectedImportEnvs[k] ?? true} onChange={(ev) => setSelectedImportEnvs((cur) => ({ ...cur, [k]: ev.target.checked }))} />
                <StageBadge stage={e.stage} compact />
                <span className="truncate">{e.name}</span>
              </label>
            );
          })}
        </div>
      )}
      {artifactCount > 0 && <Banner tone="warn" compact role="alert"><Icon name="alert" />{t("settingsPage.bundle.dashboardsArtifacts", { count: artifactCount })}</Banner>}
      <div className="flex justify-end gap-2">
        <Button size="sm" disabled={busy} onClick={() => { setPreview(null); setPreviewStats(null); }}>{t("common.cancel")}</Button>
        <Button size="sm" variant="primary" disabled={busy} onClick={() => void applyImport()}>{t("settingsPage.bundle.importAction")}</Button>
      </div>
    </div>}

    <TeamBundlePanelWizard
      pendingEnvs={pendingEnvs}
      updatePendingEnvs={updatePendingEnvs}
      busy={busy}
      setBusy={setBusy}
      setError={setError}
      setNote={setNote}
      clearMessages={clearMessages}
      onConfigureEnvironment={onConfigureEnvironment}
      onEnvironmentSaved={onEnvironmentSaved}
    />
  </section>;
}
