import { act, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { relativeTime, useClock, useExpiryClock } from "./time";

it("switches unit at the rounded boundary, never showing 60 minutes or 24 hours", () => {
  const now = Date.parse("2026-10-16T12:00:00Z");
  const ago = (s: number) => relativeTime(new Date(now - s * 1000).toISOString(), now);
  expect(ago(59.6)).toBe("1 minute ago");
  expect(ago(59 * 60)).toBe("59 minutes ago");
  expect(ago(59.7 * 60)).toBe("1 hour ago");
  expect(ago(60 * 60)).toBe("1 hour ago");
  expect(ago(23.6 * 3600)).toBe("yesterday");
});

it("ticks a deadline every 30 seconds, then every second for its last two minutes, and stops", () => {
  vi.useFakeTimers({ now: 0 });
  try {
    let renders = 0;
    const { result } = renderHook(() => { renders += 1; return useExpiryClock(300_000); });
    const during = (ms: number) => { const before = renders; act(() => { vi.advanceTimersByTime(ms); }); return renders - before; };
    renders = 0;
    for (let i = 0; i < 29; i++) expect(during(1000)).toBe(0);
    expect(during(1000)).toBe(1);
    act(() => { vi.advanceTimersByTime(150_000); });
    expect(result.current).toBe(180_000);
    expect(during(1000)).toBe(1);
    expect(during(1000)).toBe(1);
    act(() => { vi.advanceTimersByTime(200_000); });
    expect(result.current).toBeGreaterThanOrEqual(300_000);
    expect(vi.getTimerCount()).toBe(0);
  } finally { vi.useRealTimers(); }
});

it("shares one timer between clocks and renders only when the value read changes", () => {
  vi.useFakeTimers({ now: 0 });
  try {
    let renders = 0;
    const minutes = renderHook(() => { renders += 1; return useClock((now) => Math.floor(now / 60_000)); });
    const seconds = renderHook(() => useClock((now) => now / 1000));
    expect(vi.getTimerCount()).toBe(1);
    renders = 0;
    act(() => { vi.advanceTimersByTime(59_000); });
    expect([renders, minutes.result.current, seconds.result.current]).toEqual([0, 0, 59]);
    act(() => { vi.advanceTimersByTime(1000); });
    expect([renders, minutes.result.current]).toEqual([1, 1]);
    minutes.unmount();
    seconds.unmount();
    expect(vi.getTimerCount()).toBe(0);
  } finally { vi.useRealTimers(); }
});

it("gives every clock the same time within a tick", () => {
  vi.useFakeTimers({ now: 0 });
  // Each look at the system clock is a little later than the one before.
  let drift = 0;
  const system = vi.spyOn(Date, "now").mockImplementation(() => new Date().getTime() + drift++);
  try {
    const { result } = renderHook(() => [useClock((now) => now), useClock((now) => now), useClock((now) => now)]);
    for (let i = 0; i < 3; i++) {
      expect(new Set(result.current).size).toBe(1);
      act(() => { vi.advanceTimersByTime(1000); });
    }
  } finally { system.mockRestore(); vi.useRealTimers(); }
});
