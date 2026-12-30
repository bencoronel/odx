import { act, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { relativeTime, useExpiryClock } from "./time";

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
