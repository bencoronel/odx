import { useCallback, useEffect, useRef, useState } from "react";
import { ipc, type DashboardWidget, type WidgetRunResult } from "../ipc";
import { formatAppError, normalizeAppError } from "../appError";
import { i18n } from "../i18n";
import type { ParamValues } from "./FilterBar";

/** The backend runs 4 widgets per environment at once and queues a few more; beyond that it refuses with "capacity". */
export const RUNS_PER_ENV = 4;
/** A run that takes longer shows an error, so one stuck widget never keeps the dashboard busy. */
export const RUN_TIMEOUT_MS = 60_000;

type DashRuns = { results: Record<string, WidgetRunResult>; running: Record<string, boolean> };
type Task = { key: string; envs: string[]; priority: number; start: () => Promise<void>; drop: () => void };
const NONE: DashRuns = { results: {}, running: {} };

const failed = (widgetId: string, error: string): WidgetRunResult =>
  ({ widget_id: widgetId, environments: [], error, duration_ms: 0, at: new Date().toISOString() });

/** What a widget's data depends on: the filter values it uses (`used`, from its last result; unknown means all of them)
 * and its own definition, not its place on the grid. */
export function signature(widget: DashboardWidget, params: ParamValues, used?: string[]): string {
  const relevant = used ? Object.fromEntries(Object.entries(params).filter(([id]) => used.includes(id))) : params;
  return `${JSON.stringify(relevant)}\n${JSON.stringify([widget.spec, widget.environment_ids])}`;
}

/** Widget results of the dashboards in `kept` (the one on screen and the few kept mounted behind it). Widget ids repeat
 * across dashboards (migrated views all use "main"), so results are per dashboard, and only a widget's latest run may land:
 * a slow earlier reply neither overwrites a newer result nor stops the spinner early. Runs go through a pool of
 * RUNS_PER_ENV per environment, lower `priority` first, so a big dashboard never trips the backend's capacity limit. */
export function useWidgetRuns(kept: string[]) {
  const [state, setState] = useState<Record<string, DashRuns>>({});
  const seq = useRef(0);
  const latest = useRef<Record<string, number>>({});
  // What each widget last ran with, so a page shows fresh data without rerunning the rest.
  const ranWith = useRef<Record<string, Record<string, string>>>({});
  // The parameters each widget said it uses (WidgetRunResult.params).
  const usedParams = useRef<Record<string, Record<string, string[] | undefined>>>({});
  const keptRef = useRef(kept);
  keptRef.current = kept;
  const queue = useRef<Task[]>([]);
  const active = useRef(new Map<string, number>());

  const keptKey = kept.join("\n");
  useEffect(() => {
    const keep = new Set(keptRef.current);
    queue.current = queue.current.filter((task) => keep.has(task.key.split("\n")[0]) || void task.drop());
    for (const id of Object.keys(ranWith.current)) if (!keep.has(id)) delete ranWith.current[id];
    setState((prev) => Object.keys(prev).every((id) => keep.has(id)) ? prev : Object.fromEntries(Object.entries(prev).filter(([id]) => keep.has(id))));
  }, [keptKey]);

  const pump = useCallback(() => {
    for (let i = 0; i < queue.current.length;) {
      const task = queue.current[i];
      if (!task.envs.every((env) => (active.current.get(env) ?? 0) < RUNS_PER_ENV)) { i++; continue; }
      queue.current.splice(i, 1);
      for (const env of task.envs) active.current.set(env, (active.current.get(env) ?? 0) + 1);
      void task.start().finally(() => {
        for (const env of task.envs) active.current.set(env, (active.current.get(env) ?? 1) - 1);
        pump();
      });
    }
  }, []);

  const patch = useCallback((dashId: string, change: (d: DashRuns) => Partial<DashRuns>) => setState((prev) => {
    if (!keptRef.current.includes(dashId)) return prev;
    const base = prev[dashId] ?? NONE;
    return { ...prev, [dashId]: { ...base, ...change(base) } };
  }), []);

  /** Resolves once the run's result landed (or was dropped as outdated). */
  const run = useCallback((dashId: string, widget: DashboardWidget, params: ParamValues, priority = 0) => {
    if (widget.spec.kind === "markdown") return Promise.resolve();
    const key = `${dashId}\n${widget.id}`;
    const mine = ++seq.current;
    latest.current[key] = mine;
    (ranWith.current[dashId] ??= {})[widget.id] = signature(widget, params, usedParams.current[dashId]?.[widget.id]);
    patch(dashId, (d) => ({ running: { ...d.running, [widget.id]: true } }));
    return new Promise<void>((done) => {
      const start = async () => {
        let timer: number | undefined;
        const timeout = new Promise<WidgetRunResult>((resolve) => {
          timer = window.setTimeout(() => resolve(failed(widget.id, i18n.t("dashboards.runTimedOut", { seconds: RUN_TIMEOUT_MS / 1000 }))), RUN_TIMEOUT_MS);
        });
        const call = ipc.runDashboardWidget(dashId, widget.id, params)
          .catch((reason: unknown) => failed(widget.id, formatAppError(normalizeAppError(reason))));
        const result = await Promise.race([call, timeout]);
        window.clearTimeout(timer);
        if (latest.current[key] === mine) {
          if (!result.error) {
            (usedParams.current[dashId] ??= {})[widget.id] = result.params;
            if (ranWith.current[dashId]) ranWith.current[dashId][widget.id] = signature(widget, params, result.params);
          }
          patch(dashId, (d) => ({ results: { ...d.results, [widget.id]: result }, running: { ...d.running, [widget.id]: false } }));
        }
        done();
      };
      // A newer run of the same widget replaces one still waiting for a slot.
      queue.current = queue.current.filter((task) => task.key !== key || void task.drop());
      const at = queue.current.findIndex((task) => task.priority > priority);
      const task = { key, envs: widget.environment_ids.length ? widget.environment_ids : [""], priority, start, drop: done };
      queue.current.splice(at === -1 ? queue.current.length : at, 0, task);
      pump();
    });
  }, [pump, patch]);

  const isStale = useCallback((dashId: string, widget: DashboardWidget, params: ParamValues) =>
    ranWith.current[dashId]?.[widget.id] !== signature(widget, params, usedParams.current[dashId]?.[widget.id]), []);

  /** Every widget counts as not run, e.g. after a restore. */
  const forget = useCallback(() => { ranWith.current = {}; }, []);

  /** A table's next page, appended to the rows shown. */
  const loadMore = useCallback(async (dashId: string, widget: DashboardWidget, params: ParamValues, offset: number) => {
    const key = `${dashId}\n${widget.id}`;
    const mine = latest.current[key];
    const page = await ipc.runDashboardWidget(dashId, widget.id, params, offset);
    // A rerun meanwhile replaced the rows this page would extend.
    if (latest.current[key] !== mine) return;
    if (page.error) throw new Error(page.error);
    patch(dashId, (d) => {
      const shown = d.results[widget.id];
      if (shown?.data?.kind !== "table" || page.data?.kind !== "table") return {};
      return { results: { ...d.results, [widget.id]: { ...shown, data: { ...shown.data, rows: [...shown.data.rows, ...page.data.rows] } } } };
    });
  }, [patch]);

  /** Results of one dashboard; the same object while nothing in it changes. */
  const of = useCallback((dashId: string | null) => (dashId && state[dashId]) || NONE, [state]);

  return { of, run, isStale, forget, loadMore };
}
