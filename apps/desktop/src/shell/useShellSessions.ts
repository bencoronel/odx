import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { formatDateTime } from "../i18n/format";
import { ipc } from "../ipc";
import { currentShellFlush, registerShellFlush } from "../shellFlush";
import { hasWindowState, useWindowState } from "../windowState";
import { pristine, restore, savedAliases, seedEntryIds, snapshot, type ShellTab } from "./sessions";

/** Quiet time before changed sessions are saved to the vault, so a burst of output is one save. */
export const SAVE_DELAY_MS = 800;

/** The Terminal's tabs and aliases: loaded from the vault after a restart, and saved back as they change. */
export function useShellSessions() {
  const { t } = useTranslation();
  const [tabs, setTabs] = useWindowState<ShellTab[]>("shell.tabs", () => [], (tabs) => tabs.map((tab) => ({
    ...tab, busy: false, runs: undefined, session: { ...tab.session, history: null, models: {}, fields: {} },
  })));
  // Restored entries keep their ids; new entries must not reuse them.
  const seeded = useRef(false);
  if (!seeded.current) {
    seeded.current = true;
    for (const tab of tabs) seedEntryIds(tab.session.entries);
  }
  const [activeId, setActiveId] = useWindowState("shell.activeId", tabs[0]?.id ?? "");
  const [aliases, setAliases] = useWindowState<Record<string, string>>("shell.aliases", {});

  // After a restart (no in-memory window state), load the tabs saved in the vault. Saving waits
  // for this load so an empty start never overwrites the saved sessions.
  const [loaded, setLoaded] = useState(() => hasWindowState("shell.tabs"));
  useEffect(() => {
    if (loaded) return;
    let cancelled = false;
    void Promise.resolve(ipc.shellSessions()).then((data) => {
      if (cancelled || !data) return;
      setAliases((current) => ({ ...savedAliases(data), ...current }));
      const restored = restore(data, t("shell.sessionRestored", { date: formatDateTime(new Date(), { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" }) }));
      if (!restored) return;
      // Keep anything typed while the vault was being read.
      setTabs((current) => [...restored.tabs, ...current.filter((tab) => !pristine(tab))]);
      setActiveId(restored.activeId);
    }).catch(() => undefined).finally(() => { if (!cancelled) setLoaded(true); });
    return () => { cancelled = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  /** The latest values, for callbacks that outlive a render. */
  const state = useRef({ tabs, activeId, aliases });
  state.current = { tabs, activeId, aliases };
  const saveTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const saving = useRef<Promise<void>>(Promise.resolve());
  const [saveFailed, setSaveFailed] = useState(false);
  const save = () => {
    clearTimeout(saveTimer.current);
    saveTimer.current = undefined;
    return saving.current = Promise.resolve().then(() => ipc.saveShellSessions(snapshot(state.current.tabs, state.current.activeId, state.current.aliases)))
      .then(() => setSaveFailed(false), () => setSaveFailed(true));
  };
  const persist = useCallback(() => {
    if (!loaded) return;
    clearTimeout(saveTimer.current);
    saveTimer.current = setTimeout(save, SAVE_DELAY_MS);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loaded]);
  // Switching tabs alone is not worth a save of every tab's output; the next save records it.
  useEffect(persist, [tabs, aliases, persist]);
  // Flush on quit, lock or when the window goes away.
  useEffect(() => {
    const flush = () => saveTimer.current !== undefined ? save() : saving.current;
    const onHide = () => void flush();
    registerShellFlush(flush);
    window.addEventListener("pagehide", onHide);
    return () => { window.removeEventListener("pagehide", onHide); if (currentShellFlush() === flush) registerShellFlush(undefined); void flush(); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return { tabs, setTabs, activeId, setActiveId, aliases, setAliases, state, loaded, persist, saveFailed };
}
