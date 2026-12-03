import { expect, it } from "vitest";
import { chartPalette, contrastColor, seriesColors } from "./theme";

it("derives the chart palette from the accent", () => {
  const palette = chartPalette("#7465ee");
  expect(palette).toHaveLength(8);
  expect(palette[0]).toBe("hsl(247, 80%, 66%)");
  expect(new Set(palette).size).toBe(8);
  // An unreadable accent still gives a full palette.
  expect(chartPalette("var(--x)")).toHaveLength(8);
});

it("takes the series colours a theme sets and derives the rest", () => {
  const root = document.documentElement;
  root.style.setProperty("--accent", "#7465ee");
  root.style.setProperty("--chart-2", "#c41e3a");
  const colors = seriesColors();
  root.style.removeProperty("--accent");
  root.style.removeProperty("--chart-2");
  expect(colors[1]).toBe("#c41e3a");
  expect(colors[0]).toBe(chartPalette("#7465ee", "dark")[0]);
});

it("calibrates palette lightness for light and dark themes", () => {
  const light = chartPalette("#aabbff", "light");
  const dark = chartPalette("#111833", "dark");
  const lightness = (hsl: string) => Number(/,\s*\d+%,\s*(\d+)%\)/.exec(hsl)?.[1] ?? NaN);
  for (const c of light) expect(lightness(c)).toBeLessThanOrEqual(48);
  for (const c of dark) expect(lightness(c)).toBeGreaterThanOrEqual(54);
});

it("picks dark or light label foreground colour based on background luminance", () => {
  expect(contrastColor("#ffffff")).toBe("#111827");
  expect(contrastColor("#111827")).toBe("#ffffff");
  expect(contrastColor("hsl(60, 90%, 75%)")).toBe("#111827");
  expect(contrastColor("hsl(247, 80%, 40%)")).toBe("#ffffff");
});
