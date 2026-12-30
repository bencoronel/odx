import * as Dialog from "@radix-ui/react-dialog";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { dialogContent, dialogOverlay } from "./ConfirmDialog";
import { Icon } from "./Icon";
import { StageBadge } from "./StageBadge";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { ipc, type EnvironmentSourceApplyReport, type EnvironmentSourceDiff } from "./ipc";
import { Banner, Button, Chip, chip } from "./ui";

export default function EnvironmentSourceDialog({
  diff,
  onClose,
  onApplied,
}: {
  diff: EnvironmentSourceDiff | null;
  onClose: () => void;
  onApplied: (report: EnvironmentSourceApplyReport) => void;
}) {
  const { t } = useTranslation();
  const [selectedImport, setSelectedImport] = useState<ReadonlySet<string>>(new Set());
  const [selectedRemove, setSelectedRemove] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ErrorState>("");

  useEffect(() => {
    if (!diff) return;
    setSelectedImport(
      new Set([
        ...diff.added.map((d) => d.external_key),
        ...diff.changed.map((c) => c.draft.external_key),
      ]),
    );
    // Removals are always opt-in for safety.
    setSelectedRemove(new Set());
    setError("");
  }, [diff]);

  if (!diff) return null;

  const toggleImport = (key: string) =>
    setSelectedImport((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  const toggleRemove = (id: string) =>
    setSelectedRemove((prev) => {
      const next = new Set(prev);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const totalSelected = selectedImport.size + selectedRemove.size;
  const emptyDiff = diff.added.length === 0 && diff.changed.length === 0 && diff.removed.length === 0;

  async function apply() {
    if (!diff || busy || totalSelected === 0) return;
    setBusy(true);
    setError("");
    try {
      const importDrafts = [
        ...diff.added.filter((d) => selectedImport.has(d.external_key)),
        ...diff.changed
          .filter((c) => selectedImport.has(c.draft.external_key))
          .map((c) => c.draft),
      ];
      const report = await ipc.applyEnvironmentSource({
        plugin_id: diff.plugin_id,
        source_id: diff.source_id,
        import: importDrafts,
        remove_ids: [...selectedRemove],
      });
      onApplied(report);
      onClose();
    } catch (reason) {
      setError(normalizeAppError(reason));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog.Root open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Overlay className={dialogOverlay} />
        <Dialog.Content className={`${dialogContent} w-[min(640px,calc(100%-32px))] gap-3 p-4`} aria-describedby={undefined}>
          <Dialog.Title className="flex items-center gap-2 text-base font-semibold">
            <Icon name="server" />
            <span>{t("environments.sources.title", { plugin: diff.plugin_name, source: diff.source_label })}</span>
          </Dialog.Title>

          <Banner tone="info" compact>
            <Icon name="shield" />
            <span>{t("environments.sources.readOnlyNote")}</span>
          </Banner>

          {error && (
            <Banner tone="danger" role="alert">
              <Icon name="alert" />
              {formatAppError(error)}
            </Banner>
          )}

          {emptyDiff && (
            <Banner tone="ok" role="status">
              <Icon name="check" />
              {t("environments.sources.upToDate", { count: diff.unchanged })}
            </Banner>
          )}

          {!emptyDiff && (
            <div className="grid gap-3 max-h-[55dvh] overflow-auto pr-0.5">
              {diff.added.length > 0 && (
                <section className="grid gap-1.5">
                  <strong className="text-xs font-semibold uppercase tracking-[.05em] text-fg-3">
                    {t("environments.sources.added", { count: diff.added.length })}
                  </strong>
                  <ul className="grid border border-line rounded-md divide-y divide-line">
                    {diff.added.map((draft) => (
                      <li key={draft.external_key} className="px-2.5 py-2 text-sm">
                        <label className="flex items-start gap-2.5 cursor-pointer">
                          <input
                            type="checkbox"
                            className="mt-1 accent-[var(--accent)]"
                            disabled={busy}
                            checked={selectedImport.has(draft.external_key)}
                            onChange={() => toggleImport(draft.external_key)}
                          />
                          <span className="min-w-0 flex-1 grid gap-0.5">
                            <span className="flex flex-wrap items-center gap-1.5">
                              <StageBadge stage={draft.stage} compact />
                              <strong className="font-medium text-fg">{draft.name}</strong>
                              <Chip tone="ok">{t("environments.sources.newBadge")}</Chip>
                            </span>
                            <small className="font-mono text-xs text-fg-3 truncate">
                              {draft.url} · {draft.database} · {draft.login}
                            </small>
                          </span>
                        </label>
                      </li>
                    ))}
                  </ul>
                </section>
              )}

              {diff.changed.length > 0 && (
                <section className="grid gap-1.5">
                  <strong className="text-xs font-semibold uppercase tracking-[.05em] text-fg-3">
                    {t("environments.sources.changed", { count: diff.changed.length })}
                  </strong>
                  <ul className="grid border border-line rounded-md divide-y divide-line">
                    {diff.changed.map((item) => (
                      <li key={item.environment_id} className="px-2.5 py-2 text-sm">
                        <label className="flex items-start gap-2.5 cursor-pointer">
                          <input
                            type="checkbox"
                            className="mt-1 accent-[var(--accent)]"
                            disabled={busy}
                            checked={selectedImport.has(item.draft.external_key)}
                            onChange={() => toggleImport(item.draft.external_key)}
                          />
                          <span className="min-w-0 flex-1 grid gap-1">
                            <span className="flex flex-wrap items-center gap-1.5">
                              <StageBadge stage={item.draft.stage} compact />
                              <strong className="font-medium text-fg">{item.draft.name}</strong>
                              <Chip tone="warn">{t("environments.sources.changedBadge")}</Chip>
                            </span>
                            <small className="font-mono text-xs text-fg-3 truncate">
                              {item.draft.url} · {item.draft.database} · {item.draft.login}
                            </small>
                            <span className="flex flex-wrap gap-1">
                              {item.changes.map((field) => (
                                <span key={field} className={chip()}>{field}</span>
                              ))}
                            </span>
                          </span>
                        </label>
                      </li>
                    ))}
                  </ul>
                </section>
              )}

              {diff.removed.length > 0 && (
                <section className="grid gap-1.5">
                  <strong className="text-xs font-semibold uppercase tracking-[.05em] text-fg-3">
                    {t("environments.sources.removed", { count: diff.removed.length })}
                  </strong>
                  <ul className="grid border border-line rounded-md divide-y divide-line">
                    {diff.removed.map((item) => (
                      <li key={item.environment_id} className="px-2.5 py-2 text-sm">
                        <label className="flex items-center gap-2.5 cursor-pointer">
                          <input
                            type="checkbox"
                            className="accent-[var(--accent)]"
                            disabled={busy}
                            checked={selectedRemove.has(item.environment_id)}
                            onChange={() => toggleRemove(item.environment_id)}
                          />
                          <span className="min-w-0 flex-1 truncate text-fg">{item.name}</span>
                          <Chip tone="danger">{t("environments.sources.removedBadge")}</Chip>
                        </label>
                      </li>
                    ))}
                  </ul>
                </section>
              )}

              {diff.unchanged > 0 && (
                <p className="text-xs text-fg-3">
                  {t("environments.sources.unchanged", { count: diff.unchanged })}
                </p>
              )}
            </div>
          )}

          <footer className="flex justify-end gap-2 pt-1">
            <Button disabled={busy} onClick={onClose}>
              {t(emptyDiff ? "common.close" : "common.cancel")}
            </Button>
            {!emptyDiff && (
              <Button variant="primary" disabled={busy || totalSelected === 0} onClick={() => void apply()}>
                {busy
                  ? t("common.saving")
                  : t("environments.sources.apply", { count: totalSelected })}
              </Button>
            )}
          </footer>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
