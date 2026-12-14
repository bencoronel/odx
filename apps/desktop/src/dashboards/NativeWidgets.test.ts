import { expect, it } from "vitest";
import { toCsv, toJson } from "../table";
import { formatTyped, pivotHeatStyle, pivotMaxAbs, pivotRowsTable, sortKey, sortTableRows, sparklinePath } from "./NativeWidgets";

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
  expect(formatTyped("sale", "selection", [["draft", "Quotation"], ["sale", "Sales Order"]])).toBe("Sales Order");
  expect(formatTyped("gone", "selection", [["draft", "Quotation"]])).toBe("gone");
});

it("draws a sparkline from the lowest to the highest value", () => {
  expect(sparklinePath([1, 3, 2])).toBe("0,26 50,2 100,14");
  expect(sparklinePath([5])).toBe("0,26");
  expect(sparklinePath([])).toBe("");
});

it("sorts many2one columns alphabetically by display name instead of record ID", () => {
  expect(sortKey([99, "Ana"])).toBe("ana");
  expect(sortKey([1, "Zoe"])).toBe("zoe");
  const rows = [
    { partner_id: [1, "Zoe"] },
    { partner_id: [99, "Ana"] },
    { partner_id: [5, "Luis"] },
  ];
  expect(sortTableRows(rows, "partner_id", false).map((r) => (r.partner_id as [number, string])[1])).toEqual(["Ana", "Luis", "Zoe"]);
  expect(sortTableRows(rows, "partner_id", true).map((r) => (r.partner_id as [number, string])[1])).toEqual(["Zoe", "Luis", "Ana"]);
});

it("computes pivot maxAbs safely and heat-tints negative values without negative percentages", () => {
  const rows = [
    { key: "a", label: "A", cells: [-500, 250], total: -250 },
    { key: "b", label: "B", cells: [-100, 0], total: -100 },
  ];
  const maxAbs = pivotMaxAbs(rows);
  expect(maxAbs).toBe(500);

  const neg = pivotHeatStyle(-500, maxAbs);
  expect(neg?.background).toBe("color-mix(in srgb, var(--danger) 28%, transparent)");
  const pos = pivotHeatStyle(250, maxAbs);
  expect(pos?.background).toBe("color-mix(in srgb, var(--accent) 14%, transparent)");
  expect(pivotHeatStyle(0, maxAbs)).toBeUndefined();
});

it("exports pivot tables to CSV and JSON via pivotRowsTable", () => {
  const table = pivotRowsTable({
    columns: ["Jan", "Feb"],
    rows: [
      { key: 1, label: "Sales", cells: [100, 200], total: 300 },
      { key: 2, label: "Refunds", cells: [-20, 0], total: -20 },
    ],
    columnTotals: [80, 200],
    total: 280,
    rowHeader: "Team",
    totalLabel: "Total",
    model: "sale.order",
  });
  expect(table.columns).toEqual(["Team", "Jan", "Feb", "Total"]);
  expect(table.rows).toEqual([
    ["Sales", 100, 200, 300],
    ["Refunds", -20, 0, -20],
    ["Total", 80, 200, 280],
  ]);
  const csv = toCsv(table);
  expect(csv).toContain("Team,Jan,Feb,Total");
  expect(csv).toContain("Sales,100,200,300");
  const json = JSON.parse(toJson(table));
  expect(json[0]).toEqual({ Team: "Sales", Jan: 100, Feb: 200, Total: 300 });

  const single = pivotRowsTable({
    columns: [""],
    rows: [{ key: 1, label: "Only", cells: [42], total: 42 }],
    columnTotals: [42],
    total: 42,
  });
  expect(single.columns).toEqual(["Row", "Total"]);
  expect(single.rows).toEqual([["Only", 42]]);
});
