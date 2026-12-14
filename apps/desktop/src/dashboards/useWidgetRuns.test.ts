import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { DashboardWidget, WidgetRunResult } from "../ipc";

const { runDashboardWidget } = vi.hoisted(() => ({ runDashboardWidget: vi.fn<(id: string, widgetId: string, params?: Record<string, unknown>) => Promise<WidgetRunResult>>() }));
vi.mock("../ipc", () => ({ ipc: { runDashboardWidget } }));

import { RUN_TIMEOUT_MS, RUNS_PER_ENV, useWidgetRuns } from "./useWidgetRuns";

const widget = { id: "w", title: "", description: "", col_span: 4, environment_ids: [], spec: { kind: "text", template: "", datasets: [] } } as DashboardWidget;
const result = (content: string): WidgetRunResult => ({ widget_id: "w", environments: [], duration_ms: 1, at: "", data: { kind: "text", content } });

function deferred() {
  let resolve!: (r: WidgetRunResult) => void;
  const promise = new Promise<WidgetRunResult>((r) => { resolve = r; });
  return { promise, resolve };
}

afterEach(() => { runDashboardWidget.mockReset(); vi.useRealTimers(); });

it("keeps only a widget's latest run, whatever order the replies arrive in", async () => {
  const first = deferred();
  const second = deferred();
  runDashboardWidget.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
  const { result: hook } = renderHook(() => useWidgetRuns(["d"]));
  let a!: Promise<void>, b!: Promise<void>;
  act(() => { a = hook.current.run("d", widget, { x: 1 }); b = hook.current.run("d", widget, { x: 2 }); });
  expect(hook.current.of("d").running.w).toBe(true);

  await act(async () => { second.resolve(result("fresh")); await b; });
  expect(hook.current.of("d").results.w.data).toEqual({ kind: "text", content: "fresh" });
  expect(hook.current.of("d").running.w).toBe(false);

  await act(async () => { first.resolve(result("stale")); await a; });
  expect(hook.current.of("d").results.w.data).toEqual({ kind: "text", content: "fresh" });
  expect(hook.current.isStale("d", widget, { x: 2 })).toBe(false);
  // A changed definition (an agent's edit) needs a new run; a new size does not.
  expect(hook.current.isStale("d", { ...widget, col_span: 6 }, { x: 2 })).toBe(false);
  expect(hook.current.isStale("d", { ...widget, environment_ids: ["e"] }, { x: 2 })).toBe(true);
});

it("an earlier reply landing first does not stop the spinner of the newer run", async () => {
  const first = deferred();
  const second = deferred();
  runDashboardWidget.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
  const { result: hook } = renderHook(() => useWidgetRuns(["d"]));
  let a!: Promise<void>;
  act(() => { a = hook.current.run("d", widget, {}); void hook.current.run("d", widget, {}); });
  await act(async () => { first.resolve(result("stale")); await a; });
  expect(hook.current.of("d").running.w).toBe(true);
  expect(hook.current.of("d").results.w).toBeUndefined();
});

it("keeps results of kept dashboards and drops the others", async () => {
  const slow = deferred();
  runDashboardWidget.mockReturnValueOnce(Promise.resolve(result("from b"))).mockReturnValueOnce(slow.promise);
  const { result: hook, rerender } = renderHook(({ kept }) => useWidgetRuns(kept), { initialProps: { kept: ["b", "a"] } });
  await act(async () => { await hook.current.run("b", widget, {}); });
  let a!: Promise<void>;
  act(() => { a = hook.current.run("a", widget, {}); });
  rerender({ kept: ["b"] });
  await act(async () => { slow.resolve(result("from a")); await a; });
  expect(hook.current.of("a").results.w).toBeUndefined();
  expect(hook.current.isStale("a", widget, {})).toBe(true);
  expect(hook.current.of("b").results.w.data).toEqual({ kind: "text", content: "from b" });
});

it("runs at most RUNS_PER_ENV widgets of an environment at once, higher priority first", async () => {
  const replies = Array.from({ length: 8 }, deferred);
  const started: string[] = [];
  runDashboardWidget.mockImplementation((_id, widgetId) => { started.push(widgetId); return replies[started.length - 1].promise; });
  const { result: hook } = renderHook(() => useWidgetRuns(["d"]));
  const w = (id: string, env = "e1") => ({ ...widget, id, environment_ids: [env] });
  act(() => {
    for (let i = 0; i < 5; i++) void hook.current.run("d", w(`low${i}`), {}, 1);
    void hook.current.run("d", w("high"), {}, 0);
    void hook.current.run("d", w("other", "e2"), {}, 1);
  });
  // Four of e1 started; the high-priority one jumped the waiting low ones; e2 is not held back by e1.
  expect(started).toEqual(["low0", "low1", "low2", "low3", "other"]);
  expect(started.length - 1).toBe(RUNS_PER_ENV);
  await act(async () => { replies[0].resolve(result("x")); await Promise.resolve(); await Promise.resolve(); });
  expect(started.slice(5)).toEqual(["high"]);
});

it("a run that never answers ends in a timeout error", async () => {
  vi.useFakeTimers();
  runDashboardWidget.mockReturnValueOnce(new Promise(() => undefined));
  const { result: hook } = renderHook(() => useWidgetRuns(["d"]));
  let a!: Promise<void>;
  act(() => { a = hook.current.run("d", widget, {}); });
  await act(async () => { vi.advanceTimersByTime(RUN_TIMEOUT_MS); await a; });
  expect(hook.current.of("d").running.w).toBe(false);
  expect(hook.current.of("d").results.w.error).toBeTruthy();
});

it("a filter the widget does not use needs no new run", async () => {
  runDashboardWidget.mockResolvedValueOnce({ ...result("x"), params: ["month"] });
  const { result: hook } = renderHook(() => useWidgetRuns(["d"]));
  await act(async () => { await hook.current.run("d", widget, { month: "2026-01", team: 1 }); });
  expect(hook.current.isStale("d", widget, { month: "2026-01", team: 2 })).toBe(false);
  expect(hook.current.isStale("d", widget, { month: "2026-02", team: 1 })).toBe(true);
});

it("load more appends the next page of a table", async () => {
  const table = (ids: number[]): WidgetRunResult => ({ widget_id: "w", environments: [], duration_ms: 1, at: "", data: { kind: "table", rows: ids.map((id) => ({ id })), total_count: 4 } });
  runDashboardWidget.mockResolvedValueOnce(table([1, 2])).mockResolvedValueOnce(table([3, 4]));
  const { result: hook } = renderHook(() => useWidgetRuns(["d"]));
  await act(async () => { await hook.current.run("d", widget, {}); });
  await act(async () => { await hook.current.loadMore("d", widget, {}, 2); });
  expect(runDashboardWidget).toHaveBeenLastCalledWith("d", "w", {}, 2);
  const data = hook.current.of("d").results.w.data;
  expect(data?.kind === "table" && data.rows.map((r) => r.id)).toEqual([1, 2, 3, 4]);
});

it("forget(id) only invalidates the restored dashboard and leaves other kept dashboards fresh", async () => {
  runDashboardWidget.mockResolvedValue(result("ok"));
  const { result: hook } = renderHook(() => useWidgetRuns(["a", "b"]));
  await act(async () => {
    await hook.current.run("a", widget, {});
    await hook.current.run("b", widget, {});
  });
  expect(hook.current.isStale("a", widget, {})).toBe(false);
  expect(hook.current.isStale("b", widget, {})).toBe(false);
  act(() => { hook.current.forget("a"); });
  expect(hook.current.isStale("a", widget, {})).toBe(true);
  expect(hook.current.isStale("b", widget, {})).toBe(false);
});

it("prunes usedParams when a dashboard leaves kept", async () => {
  runDashboardWidget.mockResolvedValueOnce({ ...result("x"), params: ["month"] });
  const { result: hook, rerender } = renderHook(({ kept }) => useWidgetRuns(kept), { initialProps: { kept: ["a", "b"] } });
  await act(async () => { await hook.current.run("a", widget, { month: "2026-01", team: 1 }); });
  expect(hook.current.isStale("a", widget, { month: "2026-01", team: 2 })).toBe(false);
  // Drop "a" from kept and bring it back: usedParams for "a" was pruned.
  rerender({ kept: ["b"] });
  rerender({ kept: ["a", "b"] });
  runDashboardWidget.mockResolvedValueOnce(result("y"));
  await act(async () => { await hook.current.run("a", widget, { month: "2026-01", team: 1 }); });
  // Without stored usedParams, changing team now marks it stale again.
  expect(hook.current.isStale("a", widget, { month: "2026-01", team: 2 })).toBe(true);
});

it("routes loadMore through the RUNS_PER_ENV pool and 60s timeout", async () => {
  const replies = Array.from({ length: RUNS_PER_ENV + 1 }, deferred);
  const started: string[] = [];
  runDashboardWidget.mockImplementation((_id, widgetId) => {
    started.push(widgetId);
    return replies[started.length - 1].promise;
  });
  const w = (id: string) => ({ ...widget, id, environment_ids: ["e1"] });
  const { result: hook } = renderHook(() => useWidgetRuns(["d"]));
  act(() => {
    for (let i = 0; i < RUNS_PER_ENV; i++) void hook.current.run("d", w(`w${i}`), {});
    void hook.current.loadMore("d", w("tbl"), {}, 10);
  });
  // Pool of RUNS_PER_ENV is full, so loadMore waits until a slot frees up.
  expect(started).toEqual(["w0", "w1", "w2", "w3"]);
  await act(async () => { replies[0].resolve(result("x")); await Promise.resolve(); await Promise.resolve(); });
  expect(started).toEqual(["w0", "w1", "w2", "w3", "tbl"]);

  // Clean up remaining promises, then test timeout on loadMore.
  await act(async () => {
    for (let i = 1; i < replies.length; i++) replies[i].resolve(result("x"));
    await Promise.resolve();
  });

  vi.useFakeTimers();
  runDashboardWidget.mockReturnValueOnce(new Promise(() => undefined));
  let rejected = false;
  let p!: Promise<void>;
  act(() => { p = hook.current.loadMore("d", w("tbl"), {}, 20).catch(() => { rejected = true; }); });
  await act(async () => { vi.advanceTimersByTime(RUN_TIMEOUT_MS); await p; });
  expect(rejected).toBe(true);
});
