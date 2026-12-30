import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import { ipc } from "./ipc";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { Banner, Button, PanelHeader, panel, panelBody, settingRow } from "./ui";

/** Folders the agents' upload tool may read; none by default. */
export default function UploadFoldersPanel() {
  const { t } = useTranslation();
  const [folders, setFolders] = useState<string[] | null>(null);
  const [error, setError] = useState<ErrorState>("");
  const [busy, setBusy] = useState(false);
  const run = async (action: () => Promise<string[] | null>) => {
    setBusy(true);
    setError("");
    try { const next = await action(); if (next) setFolders(next); } catch (reason) { setError(normalizeAppError(reason)); } finally { setBusy(false); }
  };
  useEffect(() => { void run(() => ipc.uploadFolders()); }, []);
  const add = () => run(async () => {
    const folder = await ipc.pickPath(true, t("uploads.pickFolder"));
    return folder ? ipc.saveUploadFolders([...folders!, folder]) : null;
  });
  return <section className={panel} aria-labelledby="uploads-title">
    <PanelHeader>
      <div className="flex-auto min-w-0"><h3 id="uploads-title">{t("uploads.title")}</h3><p className="text-fg-3 text-sm normal-case tracking-normal font-normal mt-px">{t("uploads.subtitle")}</p></div>
      <Button size="sm" disabled={busy || !folders} onClick={() => void add()}><Icon name="plus" />{t("uploads.add")}</Button>
    </PanelHeader>
    {error && <div className={panelBody}><Banner tone="danger" compact role="alert"><Icon name="alert" />{formatAppError(error)}</Banner></div>}
    {folders?.length === 0 && <p className={`${panelBody} text-fg-3 text-sm`}>{t("uploads.none")}</p>}
    {folders?.map((folder) => <div key={folder} className={settingRow}>
      <span className="min-w-0 break-all">{folder}</span>
      <Button size="sm" variant="ghost" disabled={busy} aria-label={t("uploads.remove", { folder })} onClick={() => void run(() => ipc.saveUploadFolders(folders.filter((other) => other !== folder)))}><Icon name="trash" /></Button>
    </div>)}
  </section>;
}
