import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import { ipc, type BackupFile } from "./ipc";
import { formatDateTime } from "./i18n/format";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { Banner, Button, field } from "./ui";

/** Lock screen form: start again from an encrypted copy, opened with the password it had when it was made. */
export default function RestoreBackup({ busy, replaces, error, restore, cancel }: {
  busy: boolean;
  /** There is a vault that will be set aside. */
  replaces: boolean;
  error: string;
  restore: (path: string, password: string) => Promise<boolean>;
  cancel: () => void;
}) {
  const { t } = useTranslation();
  const [files, setFiles] = useState<BackupFile[]>([]);
  const [path, setPath] = useState("");
  const [password, setPassword] = useState("");
  const [pickError, setPickError] = useState<ErrorState>("");
  useEffect(() => { void ipc.localBackups().then((found) => { setFiles(found); setPath((chosen) => chosen || found[0]?.path || ""); }, () => undefined); }, []);
  const pick = async () => {
    setPickError("");
    try { setPath(await ipc.pickPath(false, t("backup.pickFile")) ?? path); } catch (reason) { setPickError(normalizeAppError(reason)); }
  };
  const shown = pickError ? formatAppError(pickError) : error;
  return <form className="grid gap-3.5" onSubmit={(event) => { event.preventDefault(); void restore(path, password); setPassword(""); }}>
    <div>
      <h2 className="text-base">{t("backup.restoreTitle")}</h2>
      <p className="text-fg-3 text-sm">{t(replaces ? "backup.restoreReplaces" : "backup.restoreStart")}</p>
    </div>
    <div role="radiogroup" aria-label={t("backup.title")} className="grid gap-1 max-h-44 overflow-auto">
      {files.map((file) => <label key={file.path} className="flex items-center gap-2 text-sm cursor-pointer"><input type="radio" name="backup" checked={path === file.path} disabled={busy} onChange={() => setPath(file.path)} />{formatDateTime(new Date(file.at), { dateStyle: "medium", timeStyle: "short" })}</label>)}
      {path && !files.some((file) => file.path === path) && <label className="flex items-center gap-2 text-sm"><input type="radio" name="backup" checked readOnly /><span className="min-w-0 break-all">{path}</span></label>}
      {!path && <p className="text-fg-3 text-sm">{t("backup.noneHere")}</p>}
    </div>
    <Button size="sm" className="justify-self-start" disabled={busy} onClick={() => void pick()}><Icon name="search" />{t("backup.chooseFile")}</Button>
    <label className={field}>
      <span>{t("backup.password")}</span>
      <input type="password" autoComplete="current-password" value={password} disabled={busy} onChange={(event) => setPassword(event.target.value)} required />
    </label>
    {shown && <Banner tone="danger" role="alert"><Icon name="alert" />{shown}</Banner>}
    <div className="flex items-center justify-end gap-2">
      <Button variant="ghost" disabled={busy} onClick={cancel}>{t("common.cancel")}</Button>
      <Button type="submit" variant="primary" disabled={busy || !path || !password}>{busy && <Icon name="refresh" className="animate-spin" />}{t("backup.restore")}</Button>
    </div>
  </form>;
}
