import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { CellValue } from "./ApprovalDetails";
import { ConfirmDialog } from "./ConfirmDialog";
import { Icon } from "./Icon";
import { ipc, type UndoPreview } from "./ipc";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { Banner, chip, valuesTable } from "./ui";

/** Changes listed; the rest are counted. */
const SHOWN = 100;

/** Put back what a write replaced, after comparing it with what Odoo has now. */
export default function UndoDialog({ requestId, close }: { requestId: string; close: () => void }) {
  const { t } = useTranslation();
  const [preview, setPreview] = useState<UndoPreview | null>(null);
  const [error, setError] = useState<ErrorState>("");
  const [busy, setBusy] = useState(false);
  const load = () => ipc.undoPreview(requestId).then(setPreview, (reason) => setError(normalizeAppError(reason)));
  useEffect(() => { void load(); }, [requestId]);
  const undo = async () => {
    setBusy(true);
    try { await ipc.undoWrite(requestId, preview!.seen); }
    catch (reason) {
      // Odoo changed meanwhile, or only some records were restored: show what is left.
      await load();
      throw reason;
    }
    finally { setBusy(false); }
  };
  const changes = preview?.changes ?? [];
  return <ConfirmDialog open wide busy={busy} tone="warn" title={t("activity.undo.title")} confirmLabel={t("activity.undo.confirm")} confirmDisabled={!changes.length}
    description={preview ? t("activity.undo.description", { model: preview.model, environment: preview.environment_name }) : t("activity.undo.loading")}
    onOpenChange={(open) => { if (!open) close(); }} onConfirm={undo}>
    {error && <Banner tone="danger" role="alert"><Icon name="alert" />{formatAppError(error)}</Banner>}
    {preview && !changes.length && <p className="text-sm text-fg-2">{t("activity.undo.nothing")}</p>}
    {changes.some((change) => change.changed_since) && <Banner tone="warn"><Icon name="alert" />{t("activity.undo.changedSince")}</Banner>}
    {!!preview?.missing.length && <Banner tone="warn"><Icon name="alert" />{t("activity.undo.missing", { count: preview.missing.length, ids: preview.missing.map((id) => `#${id}`).join(", ") })}</Banner>}
    {changes.length > 0 && <div className="max-h-[320px] overflow-auto border border-line rounded-md"><table className={valuesTable}>
      <thead><tr><th scope="col">{t("activity.undo.record")}</th><th scope="col">{t("activity.undo.now")}</th><th scope="col">{t("activity.undo.before")}</th></tr></thead>
      <tbody>{changes.slice(0, SHOWN).map((change) => <tr key={`${change.id}:${change.field}`}>
        <th scope="row" className="mono">#{change.id} {change.field}</th>
        <td><CellValue value={change.current} />{change.changed_since && <> <span className={chip({ tone: "warn" })}>{t("activity.undo.later")}</span></>}</td>
        <td><CellValue value={change.before} /></td>
      </tr>)}</tbody>
    </table></div>}
    {changes.length > SHOWN && <p className="text-fg-3 text-sm">{t("activity.undo.more", { count: changes.length - SHOWN })}</p>}
  </ConfirmDialog>;
}
