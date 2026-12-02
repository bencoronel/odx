import { expect, it } from "vitest";
import { chartPalette } from "./theme";

it("derives the chart palette from the accent", () => {
  const palette = chartPalette("#7465ee");
  expect(palette).toHaveLength(8);
  expect(palette[0]).toBe("hsl(247, 80%, 66%)");
  expect(new Set(palette).size).toBe(8);
  // An unreadable accent still gives a full palette.
  expect(chartPalette("var(--x)")).toHaveLength(8);
});
