import { act, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { useFillIn } from "./fillIn";

it("doubles the rows drawn, so a long table takes few steps, and ends at the total", () => {
  vi.useFakeTimers();
  try {
    const counts: number[] = [];
    renderHook(() => { const [drawn] = useFillIn(10_000, 25, 25); if (counts.at(-1) !== drawn) counts.push(drawn); });
    for (let i = 0; i < 20; i++) act(() => { vi.runOnlyPendingTimers(); });
    expect(counts).toEqual([25, 50, 100, 200, 400, 800, 1600, 3200, 6400, 10_000]);
  } finally { vi.useRealTimers(); }
});
