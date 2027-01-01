import { useCallback, useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { ipc, type Dashboard, type DashboardDraft } from "../ipc";

/** The list as loaded, reusing the version already held of each dashboard when it is the same or newer: unchanged
 * dashboards keep their identity (their widgets re-render nothing), and a list fetched before a save landed never undoes it. */
export function mergeDashboards(held: Record<string, Dashboard>, all: Dashboard[]): Dashboard[] {
  return all.map((d) => {
    const h = held[d.id];
    const use = h && (h.updated_at === d.updated_at || Date.parse(h.updated_at) > Date.parse(d.updated_at)) ? h : d;
    held[d.id] = use;
    return use;
  }).sort((a, b) => a.name.localeCompare(b.name));
}

/** The dashboards and their saves. `listed`: the list App already loaded; a selected dashboard no longer in the list is
 * deselected. `setSelectedId` and `showError` must be stable. */
export function useDashboards(listed: Dashboard[] | null | undefined, setSelectedId: Dispatch<SetStateAction<string | null>>, showError: (reason: unknown) => void) {
  const [dashboards, setDashboards] = useState<Dashboard[] | null>(null);
  // The last version the store confirmed for each dashboard: saves build on it and send its updated_at.
  const confirmed = useRef<Record<string, Dashboard>>({});
  const saveQueue = useRef<Promise<unknown>>(Promise.resolve());
  const savesPending = useRef(0);
  const savesDone = useRef(0);

  const apply = useCallback((all: Dashboard[]) => {
    const merged = mergeDashboards(confirmed.current, all);
    setDashboards((prev) => (prev && prev.length === merged.length && merged.every((d, i) => d === prev[i]) ? prev : merged));
    setSelectedId((prev) => (prev && merged.some((d) => d.id === prev) ? prev : null));
  }, [setSelectedId]);

  const load = useCallback(async () => {
    // While saves run, the last one reloads; an earlier list would show their edits undone.
    if (savesPending.current > 0) return;
    const done = savesDone.current;
    try {
      const all = await ipc.dashboards();
      if (done !== savesDone.current || savesPending.current > 0) return;
      apply(all);
    } catch (reason) {
      showError(reason);
    }
  }, [showError, apply]);

  /** Saves an existing dashboard. Saves run one at a time, each on top of the version the previous one stored, so quick
   * edits never undo one another; `basedOn` pins the version a dialog's edit started from, and the store rejects the
   * save if the dashboard changed since. Once the queue drains the list reloads, which also takes back failed edits. */
  const save = useCallback((id: string, edit: (base: Dashboard) => DashboardDraft, basedOn?: string) => {
    savesPending.current++;
    const run = saveQueue.current.then(async () => {
      const base = confirmed.current[id];
      const saved = await ipc.saveDashboard({ ...edit(base), expected_updated_at: basedOn ?? base.updated_at });
      confirmed.current[saved.id] = saved;
      return saved;
    });
    const drain = () => {
      savesDone.current++;
      if (--savesPending.current === 0) void load();
    };
    saveQueue.current = run.then(drain, drain);
    return run;
  }, [load]);

  const create = useCallback(async (draft: DashboardDraft) => {
    const saved = await ipc.saveDashboard(draft);
    confirmed.current[saved.id] = saved;
    return saved;
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // Agents' edits and schedule alerts arrive through App's list.
  useEffect(() => {
    if (listed && savesPending.current === 0) apply(listed);
  }, [listed, apply]);

  return { dashboards, setDashboards, load, save, create };
}
