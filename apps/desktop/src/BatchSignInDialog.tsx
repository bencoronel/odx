import * as Dialog from "@radix-ui/react-dialog";
import { useTranslation } from "react-i18next";
import { dialogContent, dialogOverlay } from "./ConfirmDialog";
import { Icon } from "./Icon";
import { formatAppError, type ErrorState } from "./appError";
import type { BatchSignInProgress, BatchSignInReport, BatchSignInStatus } from "./ipc";
import { Banner, Button, chip, type Tone } from "./ui";

export interface BatchSignInState {
  running: boolean;
  cancelling: boolean;
  progress: BatchSignInProgress | null;
  report: BatchSignInReport | null;
  error: ErrorState;
}

const statusTone: Record<BatchSignInStatus, Tone> = {
  succeeded: "ok",
  failed: "danger",
  skipped: "neutral",
  cancelled: "warn",
};

export default function BatchSignInDialog({
  state,
  onCancel,
  onClose,
}: {
  state: BatchSignInState | null;
  onCancel: () => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  if (!state) return null;

  const progress = state.progress;
  // `index` counts from 0 and arrives before each sign-in, so it is also how many are finished.
  const pct = progress && progress.total > 0 ? Math.min(100, Math.round((progress.index / progress.total) * 100)) : 0;
  const report = state.report;

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open && !state.running) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Overlay className={dialogOverlay} />
        <Dialog.Content className={`${dialogContent} w-[min(520px,calc(100%-32px))] gap-3 p-4`} aria-describedby={undefined}>
          <Dialog.Title className="flex items-center gap-2 text-base font-semibold">
            <Icon name={state.running ? "refresh" : "key"} className={state.running ? "animate-spin" : undefined} />
            {t("environments.batchSignIn.title")}
          </Dialog.Title>

          {state.running && (
            <div className="grid gap-2">
              <p className="text-sm text-fg-2" role="status">
                {state.cancelling
                  ? t("environments.batchSignIn.cancelling")
                  : progress
                    ? t("environments.batchSignIn.progress", {
                        current: progress.index + 1,
                        total: progress.total,
                        name: progress.environment_name,
                      })
                    : t("common.loading")}
              </p>
              <div className="h-1.5 w-full rounded-full bg-surface-2 overflow-hidden" role="progressbar" aria-label={t("environments.batchSignIn.title")}
                aria-valuemin={0} aria-valuemax={progress?.total ?? 1} aria-valuenow={progress?.index ?? 0}>
                <div className="h-full bg-accent transition-[width] duration-200" style={{ width: `${pct}%` }} />
              </div>
            </div>
          )}

          {state.error && (
            <Banner tone="danger" role="alert">
              <Icon name="alert" />
              {formatAppError(state.error)}
            </Banner>
          )}

          {report && (
            <div className="grid gap-2.5">
              <Banner
                tone={report.cancelled ? "warn" : report.failed > 0 ? "warn" : "ok"}
                role="status"
              >
                <Icon name={report.failed === 0 && !report.cancelled ? "check" : "alert"} />
                <span className="grid gap-0.5">
                  <span>
                    {t("environments.batchSignIn.summary", {
                      succeeded: report.succeeded,
                      failed: report.failed,
                      skipped: report.skipped,
                    })}
                  </span>
                  {report.cancelled && (
                    <small className="text-xs opacity-90">{t("environments.batchSignIn.cancelledNotice")}</small>
                  )}
                </span>
              </Banner>
              <ul className="grid max-h-[260px] overflow-auto border border-line rounded-md divide-y divide-line">
                {report.items.map((item) => (
                  <li key={item.environment_id} className="flex items-center gap-2 px-2.5 py-2 text-sm">
                    <span className="min-w-0 flex-1 grid gap-0.5">
                      <span className="truncate font-medium">{item.environment_name}</span>
                      {item.error_code && (
                        <small className="text-xs text-fg-3 truncate">
                          {formatAppError({ code: item.error_code })}
                        </small>
                      )}
                    </span>
                    <span className={chip({ tone: statusTone[item.status] })}>
                      {t(`environments.batchSignIn.statuses.${item.status}`)}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          )}

          <footer className="flex justify-end gap-2 pt-1">
            {state.running ? (
              <Button variant="danger" disabled={state.cancelling} onClick={onCancel}>
                {state.cancelling ? t("environments.batchSignIn.cancelling") : t("common.cancel")}
              </Button>
            ) : (
              <Button variant="primary" onClick={onClose}>
                {t("common.close")}
              </Button>
            )}
          </footer>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
