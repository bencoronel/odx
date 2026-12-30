import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import { ipc, type BackupView } from "./ipc";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { formatDateTime, formatNumber } from "./i18n/format";
import { Banner, Button, PanelHeader, panel, panelBody, settingRow } from "./ui";

/** Daily encrypted copies of the vault: on or off, where, and the ones there are. Restoring happens on the lock screen. */
export default function BackupPanel() {
  const { t } = useTranslation();
  const [view, setView] = useState<BackupView | null>(null);
  const [error, setError] = useState<ErrorState>("");
  const [busy, setBusy] = useState(false);
  const run = async (action: () => Promise<BackupView | null>) => {
    setBusy(true);
    setError("");
    try { const next = await action(); if (next) setView(next); } catch (reason) { setError(normalizeAppError(reason)); } finally { setBusy(false); }
  };
  useEffect(() => { void run(() => ipc.backups()); }, []);
  const pick = () => run(async () => {
    const folder = await ipc.pickPath(true, t("backup.pickFolder"));
    return folder ? ipc.saveBackupSettings(view!.enabled, folder) : null;
  });
  const last = view?.files[0];
  const problem = error || (view?.error ? { code: view.error } : "");
  return <section className={panel} aria-labelledby="backup-title">
    <PanelHeader>
      <div className="flex-auto min-w-0"><h3 id="backup-title">{t("backup.title")}</h3><p className="text-fg-3 text-sm normal-case tracking-normal font-normal mt-px">{t("backup.subtitle")}</p></div>
      <Button size="sm" disabled={busy || !view} onClick={() => void run(() => ipc.backupNow())}><Icon name={busy ? "refresh" : "plus"} className={busy ? "animate-spin" : undefined} />{t("backup.now")}</Button>
    </PanelHeader>
    {problem && <div className={panelBody}><Banner tone="danger" compact role="alert"><Icon name="alert" />{formatAppError(problem)}</Banner></div>}
    {view && <>
      <label className={settingRow}><strong>{t("backup.daily")}</strong>
        <input type="checkbox" className="accent-[var(--accent)]" checked={view.enabled} disabled={busy} onChange={(event) => { const on = event.target.checked; void run(() => ipc.saveBackupSettings(on, view.custom ? view.folder : null)); }} /></label>
      <div className={settingRow}>
        <div className="min-w-0"><strong>{t("backup.folder")}</strong><p className="text-fg-3 text-sm mt-px break-all">{view.folder}</p></div>
        <span className="inline-flex flex-none items-center gap-1.5">
          {view.custom && <Button size="sm" variant="ghost" disabled={busy} onClick={() => void run(() => ipc.saveBackupSettings(view.enabled, null))}>{t("backup.defaultFolder")}</Button>}
          <Button size="sm" disabled={busy} onClick={() => void pick()}>{t("backup.change")}</Button>
        </span>
      </div>
      <div className={settingRow}>
        <div><strong>{t("backup.last")}</strong><p className="text-fg-3 text-sm mt-px">{t("backup.restoreHint")}</p></div>
        <span className="flex-none text-sm text-fg-2">{last ? `${formatDateTime(new Date(last.at), { dateStyle: "medium", timeStyle: "short" })} · ${formatNumber(last.bytes / 1_048_576, { maximumFractionDigits: 1 })} ${t("settingsPage.units.mib")}` : t("backup.none")}</span>
      </div>
    </>}
  </section>;
}
