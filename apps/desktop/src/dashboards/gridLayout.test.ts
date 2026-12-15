import { describe, expect, it } from "vitest";
import type { DashboardWidget } from "../ipc";
import { compactGrid, placeWidget, pointerToCell, rectsOverlap, resolveGrid, sortVisualOrder, type GridRect } from "./gridLayout";

const widget = (id: string, col_span: number, extra: Partial<DashboardWidget> = {}): DashboardWidget => ({
  id,
  title: id,
  description: "",
  col_span,
  environment_ids: [],
  spec: { kind: "markdown", content: "" },
  ...extra,
});

describe("2D dashboard gridLayout", () => {
  it("resolves legacy widgets without row_start densely across 12 columns", () => {
    const rects = resolveGrid([
      widget("a", 8, { height: 248 }), // 5 rows
      widget("b", 4, { height: 144 }), // 3 rows
      widget("c", 4, { height: 144 }), // 3 rows -> packs right under b!
    ]);
    expect(rects).toEqual([
      { id: "a", colStart: 1, colSpan: 8, rowStart: 1, rowSpan: 5 },
      { id: "b", colStart: 9, colSpan: 4, rowStart: 1, rowSpan: 3 },
      { id: "c", colStart: 9, colSpan: 4, rowStart: 4, rowSpan: 3 },
    ]);
  });

  it("places a widget freely under another component and preserves non-colliding widgets", () => {
    const initial: GridRect[] = [
      { id: "chart", colStart: 1, colSpan: 8, rowStart: 1, rowSpan: 6 },
      { id: "kpi1", colStart: 9, colSpan: 4, rowStart: 1, rowSpan: 3 },
      { id: "kpi2", colStart: 1, colSpan: 4, rowStart: 7, rowSpan: 3 },
    ];
    // Drag kpi2 directly under kpi1 at (col 9, row 4), into the empty space beside the tall chart.
    const moved = placeWidget(initial, "kpi2", 9, 4);
    expect(moved.find((r) => r.id === "kpi2")).toEqual({ id: "kpi2", colStart: 9, colSpan: 4, rowStart: 4, rowSpan: 3 });
    expect(moved.find((r) => r.id === "chart")).toEqual(initial[0]);
    expect(moved.find((r) => r.id === "kpi1")).toEqual(initial[1]);
  });

  it("cascades collisions downward when dropping onto occupied cells that cannot swap", () => {
    const initial: GridRect[] = [
      { id: "a", colStart: 1, colSpan: 8, rowStart: 1, rowSpan: 3 },
      { id: "b", colStart: 1, colSpan: 6, rowStart: 4, rowSpan: 3 },
      { id: "c", colStart: 9, colSpan: 4, rowStart: 1, rowSpan: 3 },
    ];
    // Move c (4 cols) onto a's spot (col 1, row 1): a (8 cols) cannot fit at col 9, so a pushes to row 4 and b cascades to row 7.
    const moved = placeWidget(initial, "c", 1, 1);
    expect(moved.find((r) => r.id === "c")).toMatchObject({ colStart: 1, rowStart: 1 });
    expect(moved.find((r) => r.id === "a")).toMatchObject({ colStart: 1, rowStart: 4 });
    expect(moved.find((r) => r.id === "b")).toMatchObject({ colStart: 1, rowStart: 7 });
    for (let i = 0; i < moved.length; i++) {
      for (let j = i + 1; j < moved.length; j++) {
        expect(rectsOverlap(moved[i], moved[j])).toBe(false);
      }
    }
  });

  it("swaps cleanly when dropping onto a single peer that fits in the old spot", () => {
    const initial: GridRect[] = [
      { id: "a", colStart: 1, colSpan: 4, rowStart: 1, rowSpan: 3 },
      { id: "b", colStart: 5, colSpan: 4, rowStart: 1, rowSpan: 3 },
      { id: "c", colStart: 9, colSpan: 4, rowStart: 1, rowSpan: 3 },
    ];
    const moved = placeWidget(initial, "a", 5, 1);
    expect(moved.find((r) => r.id === "a")).toMatchObject({ colStart: 5, rowStart: 1 });
    expect(moved.find((r) => r.id === "b")).toMatchObject({ colStart: 1, rowStart: 1 });
    expect(moved.find((r) => r.id === "c")).toMatchObject({ colStart: 9, rowStart: 1 });
  });

  it("compacts vertical and horizontal gaps tightly in visual order and fills under-filled rows", () => {
    const gapped: GridRect[] = [
      { id: "a", colStart: 5, colSpan: 4, rowStart: 2, rowSpan: 3 },
      { id: "b", colStart: 1, colSpan: 4, rowStart: 8, rowSpan: 3 },
      { id: "c", colStart: 9, colSpan: 4, rowStart: 5, rowSpan: 2 },
    ];
    const compacted = compactGrid(gapped);
    expect(compacted.find((r) => r.id === "a")).toMatchObject({ colStart: 1, colSpan: 4, rowStart: 1 });
    expect(compacted.find((r) => r.id === "c")).toMatchObject({ colStart: 5, colSpan: 4, rowStart: 1 });
    expect(compacted.find((r) => r.id === "b")).toMatchObject({ colStart: 9, colSpan: 4, rowStart: 1 });

    // Two 4-col cards on one row expand evenly to 6+6 to fill all 12 columns without crushing content.
    const underfilled = compactGrid([
      { id: "x", colStart: 1, colSpan: 4, rowStart: 1, rowSpan: 3 },
      { id: "y", colStart: 5, colSpan: 4, rowStart: 1, rowSpan: 3 },
    ]);
    expect(underfilled.find((r) => r.id === "x")).toMatchObject({ colStart: 1, colSpan: 6, rowStart: 1 });
    expect(underfilled.find((r) => r.id === "y")).toMatchObject({ colStart: 7, colSpan: 6, rowStart: 1 });
  });

  it("maps pointer coordinates to clamped 1-based grid cells", () => {
    // 12 cols with 12px padding and 12px gap: innerWidth = 12*88 + 11*12 = 1188, total width = 1212 -> colStep = 100px
    const bounds = { left: 100, top: 50, width: 1212 };
    expect(pointerToCell(112, 62, bounds, 4, 0, 0)).toEqual({ colStart: 1, rowStart: 1 });
    // Moving 800px right -> col 9; 156px down (3 * 52px) -> row 4
    expect(pointerToCell(112 + 800, 62 + 156, bounds, 4, 0, 0)).toEqual({ colStart: 9, rowStart: 4 });
    // Clamps to maxCol = 9 for colSpan 4
    expect(pointerToCell(112 + 1500, 62 + 156, bounds, 4, 0, 0)).toEqual({ colStart: 9, rowStart: 4 });
  });

  it("sorts rects in visual reading order", () => {
    const sorted = sortVisualOrder([
      { id: "b", colStart: 7, colSpan: 6, rowStart: 1, rowSpan: 3 },
      { id: "c", colStart: 1, colSpan: 6, rowStart: 4, rowSpan: 3 },
      { id: "a", colStart: 1, colSpan: 6, rowStart: 1, rowSpan: 3 },
    ]);
    expect(sorted.map((r) => r.id)).toEqual(["a", "b", "c"]);
  });
});
