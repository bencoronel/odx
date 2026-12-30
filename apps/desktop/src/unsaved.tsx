import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "./ConfirmDialog";

/** Editors on screen; `current` says whether each has changes not saved yet. */
const editors = new Set<{ current: boolean }>();

/** Mark this editor's changes, so whoever replaces it asks first. */
export function useUnsaved(changed: boolean) {
  const editor = useRef(changed);
  editor.current = changed;
  useLayoutEffect(() => {
    editors.add(editor);
    return () => { editors.delete(editor); };
  }, []);
}

/** Whether `value` differs from what it was on the first render; compared only when called. */
export function useChanged(value: unknown): () => boolean {
  const [first] = useState(() => JSON.stringify(value));
  const latest = useRef(value);
  latest.current = value;
  return () => JSON.stringify(latest.current) !== first;
}

/** `leave(next)` runs `next` at once, or after the user agrees to lose the changes. Render `dialog` beside the editor. */
export function useDiscardConfirm(changed = () => [...editors].some((editor) => editor.current)): { leave: (next: () => void) => void; dialog: ReactNode } {
  const { t } = useTranslation();
  const [next, setNext] = useState<(() => void) | null>(null);
  return {
    leave: (then) => { if (changed()) setNext(() => then); else then(); },
    dialog: <ConfirmDialog open={next !== null} busy={false} destructive tone="warn" title={t("common.unsavedTitle")} description={t("common.unsavedBody")} confirmLabel={t("common.discardChanges")}
      onOpenChange={(open) => { if (!open) setNext(null); }} onConfirm={async () => { next?.(); }} />,
  };
}
