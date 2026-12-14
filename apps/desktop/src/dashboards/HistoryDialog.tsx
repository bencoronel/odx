import { useEffect, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useTranslation } from "react-i18next";
import { ipc, type Dashboard, type DashboardRevision } from "../ipc";
import { Icon } from "../Icon";
import { dialogContent, dialogOverlay } from "../ConfirmDialog";
import { formatAppError, normalizeAppError } from "../appError";
import { formatDateTime } from "../i18n/format";
import { Banner, Button, IconButton } from "../ui";

const BY_KEY = { user: "dashboards.beforeUser", agent: "dashboards.beforeAgent", restore: "dashboards.beforeRestore" } as const;

/** Earlier versions, newest first: a dashboard's (the user's and agents' edits replaced them), or with `deleted` the
 * last version of each deleted dashboard. Restoring one keeps the current version too. */
export function HistoryDialog({
  dashboard,
  deleted = false,
  onRestored,
  onClose,
}: {
  dashboard?: Dashboard;
  deleted?: boolean;
  onRestored: (dashboardId: string) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const [revisions, setRevisions] = useState<DashboardRevision[] | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    (deleted || !dashboard ? ipc.dashboardsDeleted() : ipc.dashboardRevisions(dashboard.id)).then(
      (list) => { if (live) setRevisions(list); },
      (reason: unknown) => { if (live) setError(formatAppError(normalizeAppError(reason))); },
    );
    return () => { live = false; };
  }, [dashboard?.id, deleted]);

  const restore = async (revision: DashboardRevision) => {
    setBusy(revision.replaced_at);
    setError("");
    try {
      await ipc.restoreDashboardRevision(revision.dashboard_id, revision.replaced_at);
      onRestored(revision.dashboard_id);
    } catch (reason) {
      setError(formatAppError(normalizeAppError(reason)));
      setBusy(null);
    }
  };

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Overlay className={dialogOverlay} />
        <Dialog.Content className={`${dialogContent} w-[min(520px,calc(100%-32px))] p-0`}>
          <div className="flex items-center justify-between px-4 py-3 border-b border-line">
            <Dialog.Title className="m-0 text-base font-semibold">{t(deleted ? "dashboards.recentlyDeleted" : "dashboards.history")}</Dialog.Title>
            <IconButton aria-label={t("common.close")} onClick={onClose}><Icon name="x" /></IconButton>
          </div>
          <div className="p-4 grid gap-3">
            <Dialog.Description className="m-0 text-xs text-fg-3">{t(deleted ? "dashboards.recentlyDeletedHint" : "dashboards.historyHint")}</Dialog.Description>
            {error && <Banner tone="danger">{error}</Banner>}
            {revisions === null && !error && <Icon name="spinner" className="animate-spin text-fg-3" />}
            {revisions?.length === 0 && <p className="m-0 text-sm text-fg-3">{t(deleted ? "dashboards.recentlyDeletedEmpty" : "dashboards.historyEmpty")}</p>}
            {revisions && revisions.length > 0 && (
              <ul className="m-0 p-0 list-none grid gap-1.5">
                {revisions.map((r) => (
                  <li key={`${r.dashboard_id}-${r.replaced_at}`} className="flex items-center gap-3 border border-line rounded-md px-3 py-2">
                    <div className="flex-1 min-w-0">
                      <div className="text-sm text-fg truncate">
                        {deleted ? r.dashboard.name : formatDateTime(new Date(r.replaced_at), { dateStyle: "medium", timeStyle: "short" })}
                      </div>
                      <div className="text-2xs text-fg-3 truncate">
                        {deleted
                          ? t("dashboards.deletedAt", { when: formatDateTime(new Date(r.replaced_at), { dateStyle: "medium", timeStyle: "short" }) })
                          : t(BY_KEY[r.replaced_by as keyof typeof BY_KEY] ?? "dashboards.beforeAgent")}
                        {" · "}
                        {t("dashboards.revisionSummary", { widgets: r.dashboard.widgets.length, pages: Math.max(1, r.dashboard.pages.length) })}
                      </div>
                    </div>
                    <Button size="sm" disabled={busy !== null} onClick={() => void restore(r)}>
                      <Icon name={busy === r.replaced_at ? "spinner" : "refresh"} className={busy === r.replaced_at ? "animate-spin" : undefined} />
                      {t("dashboards.restore")}
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
