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

function withTimeout(widgetId: string, call: Promise<WidgetRunResult>): Promise<WidgetRunResult> {
  let timer: number | undefined;
  const timeout = new Promise<WidgetRunResult>((resolve) => {
    timer = window.setTimeout(
      () => resolve(failed(widgetId, i18n.t("dashboards.runTimedOut", { seconds: RUN_TIMEOUT_MS / 1000 }))),
      RUN_TIMEOUT_MS,
    );
  });
  return Promise.race([
    call.catch((reason: unknown) => failed(widgetId, formatAppError(normalizeAppError(reason)))),
    timeout,
  ]).finally(() => window.clearTimeout(timer));
}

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
    for (const id of Object.keys(usedParams.current)) if (!keep.has(id)) delete usedParams.current[id];
    for (const key of Object.keys(latest.current)) if (!keep.has(key.split("\n")[0])) delete latest.current[key];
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

  const enqueue = useCallback(<T,>(
    taskKey: string,
    envs: string[],
    priority: number,
    fn: () => Promise<T>,
    dropKeys: string[] = [taskKey],
  ) => new Promise<T>((resolve, reject) => {
    const start = async () => {
      try {
        resolve(await fn());
      } catch (err) {
        reject(err);
      }
    };
    // A newer run of the same widget replaces one still waiting for a slot.
    queue.current = queue.current.filter((task) => !dropKeys.includes(task.key) || void task.drop());
    const at = queue.current.findIndex((task) => task.priority > priority);
    const task: Task = { key: taskKey, envs: envs.length ? envs : [""], priority, start, drop: () => resolve(undefined as T) };
    queue.current.splice(at === -1 ? queue.current.length : at, 0, task);
    pump();
  }), [pump]);

  /** Resolves once the run's result landed (or was dropped as outdated). */
  const run = useCallback((dashId: string, widget: DashboardWidget, params: ParamValues, priority = 0) => {
    if (widget.spec.kind === "markdown") return Promise.resolve();
    const key = `${dashId}\n${widget.id}`;
    const mine = ++seq.current;
    latest.current[key] = mine;
    (ranWith.current[dashId] ??= {})[widget.id] = signature(widget, params, usedParams.current[dashId]?.[widget.id]);
    patch(dashId, (d) => ({ running: { ...d.running, [widget.id]: true } }));
    return enqueue<void>(key, widget.environment_ids, priority, async () => {
      const result = await withTimeout(widget.id, ipc.runDashboardWidget(dashId, widget.id, params));
      if (latest.current[key] === mine) {
        if (!result.error) {
          (usedParams.current[dashId] ??= {})[widget.id] = result.params;
          if (ranWith.current[dashId]) ranWith.current[dashId][widget.id] = signature(widget, params, result.params);
        }
        patch(dashId, (d) => ({ results: { ...d.results, [widget.id]: result }, running: { ...d.running, [widget.id]: false } }));
      }
    }, [key, `${key}\nmore`]);
  }, [enqueue, patch]);

  const isStale = useCallback((dashId: string, widget: DashboardWidget, params: ParamValues) =>
    ranWith.current[dashId]?.[widget.id] !== signature(widget, params, usedParams.current[dashId]?.[widget.id]), []);

  /** Widgets count as not run (for one dashboard, or all of them), e.g. after a restore. */
  const forget = useCallback((dashboardId?: string) => {
    if (dashboardId) delete ranWith.current[dashboardId];
    else ranWith.current = {};
  }, []);

  /** A table's next page, appended to the rows shown; shares the per-environment pool and timeout. */
  const loadMore = useCallback((dashId: string, widget: DashboardWidget, params: ParamValues, offset: number) => {
    const key = `${dashId}\n${widget.id}`;
    const mine = latest.current[key];
    return enqueue<void>(`${key}\nmore`, widget.environment_ids, 0, async () => {
      if (latest.current[key] !== mine || !keptRef.current.includes(dashId)) return;
      const page = await withTimeout(widget.id, ipc.runDashboardWidget(dashId, widget.id, params, offset));
      // A rerun meanwhile replaced the rows this page would extend.
      if (latest.current[key] !== mine) return;
      if (page.error) throw new Error(page.error);
      patch(dashId, (d) => {
        const shown = d.results[widget.id];
        if (shown?.data?.kind !== "table" || page.data?.kind !== "table") return {};
        return { results: { ...d.results, [widget.id]: { ...shown, data: { ...shown.data, rows: [...shown.data.rows, ...page.data.rows] } } } };
      });
    });
  }, [enqueue, patch]);

  /** Results of one dashboard; the same object while nothing in it changes. */
  const of = useCallback((dashId: string | null) => (dashId && state[dashId]) || NONE, [state]);

  return { of, run, isStale, forget, loadMore };
}
