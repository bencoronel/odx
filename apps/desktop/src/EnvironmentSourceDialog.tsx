import * as Dialog from "@radix-ui/react-dialog";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog, dialogContent, dialogOverlay } from "./ConfirmDialog";
import { Icon } from "./Icon";
import { StageBadge } from "./StageBadge";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { ipc, type EnvironmentSourceApplyReport, type EnvironmentSourceDiff, type EnvironmentSourceDraft, type SourceDiffChanged } from "./ipc";
import { Banner, Button, Chip, banner } from "./ui";

const FIELDS = {
  name: "environments.sources.fields.name", url: "environments.sources.fields.url", database: "environments.sources.fields.database", login: "environments.sources.fields.login",
  project: "environments.sources.fields.project", stage: "environments.sources.fields.stage", tags: "environments.sources.fields.tags", headers: "environments.sources.fields.headers",
  credential_provider: "environments.sources.fields.credentialProvider", source: "environments.sources.fields.source",
} as const;

/** Each changed field, before and after. */
function Changes({ item }: { item: SourceDiffChanged }) {
  const { t } = useTranslation();
  const shown = (value: string | undefined) => value || t("environments.sources.emptyValue");
  return <dl className="grid gap-0.5 text-xs">
    {item.changes.map((field) => <div key={field} className="grid grid-cols-[110px_minmax(0,1fr)] gap-2">
      <dt className="text-fg-3">{field in FIELDS ? t(FIELDS[field as keyof typeof FIELDS]) : field}</dt>
      <dd className="font-mono wrap-anywhere"><span className="text-fg-3">{shown(item.before[field])}</span> <span aria-hidden="true">→</span><span className="sr-only">{t("environments.sources.becomes")}</span> <span className="text-fg">{shown(item.after[field])}</span></dd>
    </div>)}
  </dl>;
}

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
  const [confirming, setConfirming] = useState(false);

  useEffect(() => {
    if (!diff) return;
    // A row whose name is taken would fail as it is, also when a removal nobody ticked yet would free it.
    const free = (draft: EnvironmentSourceDraft) => !diff.name_conflicts.includes(draft.external_key) && !diff.removed.some((item) => item.name === draft.name);
    setSelectedImport(
      new Set([
        ...diff.added,
        // Another server or user drops the saved key and more: that takes a decision, row by row.
        ...diff.changed.filter((c) => !c.retarget).map((c) => c.draft),
      ].filter(free).map((draft) => draft.external_key)),
    );
    // Removals are always opt-in for safety.
    setSelectedRemove(new Set());
    setError("");
    setConfirming(false);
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

  const retargeted = diff.changed.filter((c) => c.retarget && selectedImport.has(c.draft.external_key));
  const removed = diff.removed.filter((item) => selectedRemove.has(item.environment_id));
  // The core applies all or nothing, so one of these would make everything else fail.
  const needsRemoval = (draft: EnvironmentSourceDraft) => selectedImport.has(draft.external_key) && diff.removed.some((item) => item.name === draft.name && !selectedRemove.has(item.environment_id));
  const blocked = diff.added.some(needsRemoval) || diff.changed.some((c) => needsRemoval(c.draft));
  const removalNote = (draft: EnvironmentSourceDraft) => needsRemoval(draft) && <small className="text-xs text-danger" role="alert">{t("environments.sources.needsRemoval", { name: draft.name })}</small>;
  const nameOf = (key: string) => diff.added.find((d) => d.external_key === key)?.name ?? diff.changed.find((c) => c.draft.external_key === key)?.draft.name ?? key;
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

          {diff.name_conflicts.length > 0 && (
            <Banner tone="warn" compact>
              <Icon name="alert" />
              <span>{t("environments.sources.nameConflicts", { names: diff.name_conflicts.map(nameOf).join(", ") })}</span>
            </Banner>
          )}
          {diff.skipped.length > 0 && (
            <div className={banner({ tone: "warn", compact: true })}>
              <Icon name="alert" />
              <div className="grid gap-1 min-w-0">
                <strong className="font-medium">{t("environments.sources.skipped", { count: diff.skipped.length })}</strong>
                <ul className="grid gap-0.5 max-h-28 overflow-auto">
                  {diff.skipped.map((row, index) => <li key={index}><code>{row.external_key || "—"}</code>: {row.reason}</li>)}
                </ul>
              </div>
            </div>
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
                            {removalNote(draft)}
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
                              <strong className="font-medium text-fg">{item.current_name}</strong>
                              <Chip tone={item.retarget ? "danger" : "warn"}>{t(item.retarget ? "environments.sources.retargetBadge" : "environments.sources.changedBadge")}</Chip>
                            </span>
                            <Changes item={item} />
                            {item.retarget && <small className="text-xs text-danger">{t("environments.sources.retargetWarning")}</small>}
                            {removalNote(item.draft)}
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
              <Button variant="primary" disabled={busy || blocked || totalSelected === 0} onClick={() => { if (retargeted.length || removed.length) setConfirming(true); else void apply(); }}>
                {busy
                  ? t("common.saving")
                  : t("environments.sources.apply", { count: totalSelected })}
              </Button>
            )}
          </footer>
          <ConfirmDialog
            open={confirming}
            busy={busy}
            destructive
            title={t("environments.sources.confirmTitle")}
            description={[
              retargeted.length ? t("environments.sources.confirmRetarget", { count: retargeted.length, names: retargeted.map((item) => item.current_name).join(", ") }) : "",
              removed.length ? t("environments.sources.confirmRemove", { count: removed.length, names: removed.map((item) => item.name).join(", ") }) : "",
            ].filter(Boolean).join("\n\n")}
            confirmLabel={t("environments.sources.apply", { count: totalSelected })}
            onOpenChange={(open) => { if (!open && !busy) setConfirming(false); }}
            onConfirm={async () => { await apply(); }}
          />
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
