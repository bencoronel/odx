import { expect, it } from "vitest";
import { formatTyped, sparklinePath } from "./NativeWidgets";

it("formats cells by their field type", () => {
  expect(formatTyped(1234.5, "monetary")).toBe("1,234.50");
  expect(formatTyped(1234.567, "float")).toBe("1,234.57");
  expect(formatTyped(false, "boolean")).toBe("✗");
  expect(formatTyped(true, "boolean")).toBe("✓");
  expect(formatTyped("2026-03-05", "date")).toBe(new Date(2026, 2, 5).toLocaleDateString("en-US", { dateStyle: "medium" }));
  // Odoo datetimes are UTC: shown in local time.
  expect(formatTyped("2026-03-05 10:00:00", "datetime"))
    .toBe(new Date(Date.UTC(2026, 2, 5, 10)).toLocaleString("en-US", { dateStyle: "medium", timeStyle: "short" }));
  expect(formatTyped([7, "Ana"], "many2one")).toBe("Ana");
  expect(formatTyped(false, undefined)).toBe("—");
});

it("draws a sparkline from the lowest to the highest value", () => {
  expect(sparklinePath([1, 3, 2])).toBe("0,26 50,2 100,14");
  expect(sparklinePath([5])).toBe("0,26");
  expect(sparklinePath([])).toBe("");
});
