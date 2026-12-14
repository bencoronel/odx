import { expect, it } from "vitest";
import { relativeTime } from "./time";

it("switches unit at the rounded boundary, never showing 60 minutes or 24 hours", () => {
  const now = Date.parse("2026-10-16T12:00:00Z");
  const ago = (s: number) => relativeTime(new Date(now - s * 1000).toISOString(), now);
  expect(ago(59.6)).toBe("1 minute ago");
  expect(ago(59 * 60)).toBe("59 minutes ago");
  expect(ago(59.7 * 60)).toBe("1 hour ago");
  expect(ago(60 * 60)).toBe("1 hour ago");
  expect(ago(23.6 * 3600)).toBe("yesterday");
});
