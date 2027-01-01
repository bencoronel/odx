import type { DashboardWidget } from "../ipc";

export const GRID_COLS = 12;
/** Keep in sync with DashboardGrid's GRID classes. */
export const ROW_PX = 40;
export const GAP_PX = 12;
export const ROW_STEP = ROW_PX + GAP_PX;
export const MAX_ROW_START = 500;
/** Padding on DashboardGrid's GRID (`px-3 pt-3` = 12px) that leaves room for card shadows. */
export const GRID_PAD_PX = 12;

export type GridRect = {
  id: string;
  colStart: number;
  colSpan: number;
  rowStart: number;
  rowSpan: number;
};

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value));

export function rowsForHeight(height: number): number {
  return Math.max(1, Math.round((height + GAP_PX) / ROW_STEP));
}

export function defaultRowSpan(widget: DashboardWidget, measuredRows?: Record<string, number>): number {
  if (widget.height != null) return rowsForHeight(widget.height);
  const measured = measuredRows?.[widget.id];
  if (measured && measured > 0) return measured;
  if (widget.spec.kind === "markdown" && widget.spec.section) return 1;
  if (widget.spec.kind === "kpi") return 3;
  return 4;
}

export function rectsOverlap(a: GridRect, b: GridRect): boolean {
  return (
    a.colStart < b.colStart + b.colSpan &&
    a.colStart + a.colSpan > b.colStart &&
    a.rowStart < b.rowStart + b.rowSpan &&
    a.rowStart + a.rowSpan > b.rowStart
  );
}

function collidesAny(candidate: GridRect, placed: GridRect[]): boolean {
  return placed.some((other) => other.id !== candidate.id && rectsOverlap(candidate, other));
}

/**
 * Resolves 2D `(colStart, rowStart)` coordinates for all widgets on a dashboard page.
 * Widgets with explicit `col_start`/`row_start` keep their spot; legacy widgets without
 * coordinates pack densely like CSS `grid-flow-row-dense`.
 */
export function resolveGrid(widgets: DashboardWidget[], measuredRows?: Record<string, number>): GridRect[] {
  const placed: GridRect[] = [];
  for (const widget of widgets) {
    const colSpan = clamp(widget.col_span, 1, GRID_COLS);
    const rowSpan = defaultRowSpan(widget, measuredRows);
    const maxCol = GRID_COLS + 1 - colSpan;

    if (widget.col_start != null && widget.row_start != null) {
      const candidate: GridRect = {
        id: widget.id,
        colStart: clamp(widget.col_start, 1, maxCol),
        colSpan,
        rowStart: clamp(widget.row_start, 1, MAX_ROW_START),
        rowSpan,
      };
      while (collidesAny(candidate, placed) && candidate.rowStart < MAX_ROW_START) {
        candidate.rowStart += 1;
      }
      placed.push(candidate);
      continue;
    }

    if (widget.col_start != null) {
      const colStart = clamp(widget.col_start, 1, maxCol);
      let rowStart = 1;
      const candidate: GridRect = { id: widget.id, colStart, colSpan, rowStart, rowSpan };
      while (collidesAny(candidate, placed) && rowStart < MAX_ROW_START) {
        rowStart += 1;
        candidate.rowStart = rowStart;
      }
      placed.push(candidate);
      continue;
    }

    // Legacy dense auto-flow: first (row, col) slot where the widget fits without overlapping.
    let found: GridRect | null = null;
    for (let r = 1; r <= MAX_ROW_START && !found; r++) {
      for (let c = 1; c <= maxCol; c++) {
        const candidate: GridRect = { id: widget.id, colStart: c, colSpan, rowStart: r, rowSpan };
        if (!collidesAny(candidate, placed)) {
          found = candidate;
          break;
        }
      }
    }
    placed.push(found ?? { id: widget.id, colStart: 1, colSpan, rowStart: MAX_ROW_START, rowSpan });
  }
  return placed;
}

/**
 * Places `movingId` at `(targetCol, targetRow)`.
 * - If it lands on a single peer card that fits cleanly in `moving`'s original spot (e.g. swapping two
 *   cards on the same row), they swap places cleanly instead of pushing the peer down.
 * - Otherwise, any colliding cards are pushed downward in a clean cascade while non-colliding cards stay put.
 */
export function placeWidget(
  rects: GridRect[],
  movingId: string,
  targetCol: number,
  targetRow: number,
): GridRect[] {
  const next = rects.map((r) => ({ ...r }));
  const moving = next.find((r) => r.id === movingId);
  if (!moving) return next;

  const origCol = moving.colStart;
  const origRow = moving.rowStart;
  const destCol = clamp(targetCol, 1, GRID_COLS + 1 - moving.colSpan);
  const destRow = clamp(targetRow, 1, MAX_ROW_START);

  moving.colStart = destCol;
  moving.rowStart = destRow;

  // Smart swap: if moving collides with exactly one card and that card fits cleanly in moving's old spot.
  const directHits = next.filter((r) => r.id !== movingId && rectsOverlap(moving, r));
  if (directHits.length === 1) {
    const peer = directHits[0];
    const peerFitsOld =
      origCol + peer.colSpan - 1 <= GRID_COLS &&
      !rectsOverlap(moving, { ...peer, colStart: origCol, rowStart: origRow }) &&
      !next.some((other) => other.id !== movingId && other.id !== peer.id && rectsOverlap({ ...peer, colStart: origCol, rowStart: origRow }, other));
    if (peerFitsOld) {
      peer.colStart = origCol;
      peer.rowStart = origRow;
      return next;
    }
  }

  // Cascade collisions downward starting from the moved widget.
  const queue: GridRect[] = [moving];
  let guard = 0;
  const maxSteps = Math.max(64, next.length * next.length * 4);
  while (queue.length > 0 && guard < maxSteps) {
    guard += 1;
    const blocker = queue.shift()!;
    // Sort candidates top-to-bottom so upper collisions push lower ones in order.
    const others = next
      .filter((r) => r.id !== blocker.id && r.id !== movingId && rectsOverlap(blocker, r))
      .sort((a, b) => a.rowStart - b.rowStart || a.colStart - b.colStart);
    for (const other of others) {
      const pushedRow = clamp(blocker.rowStart + blocker.rowSpan, 1, MAX_ROW_START);
      if (pushedRow > other.rowStart) {
        other.rowStart = pushedRow;
        queue.push(other);
      }
    }
  }
  return next;
}

/**
 * Packs cards densely in visual reading order (closing vertical and horizontal gaps) and
 * widens cards on under-filled rows to fill all 12 columns without ever shrinking any card.
 */
export function compactGrid(rects: GridRect[]): GridRect[] {
  const placed: GridRect[] = [];
  for (const rect of sortVisualOrder(rects)) {
    const maxCol = GRID_COLS + 1 - rect.colSpan;
    let found: GridRect | null = null;
    for (let r = 1; r <= MAX_ROW_START && !found; r++) {
      for (let c = 1; c <= maxCol; c++) {
        const candidate: GridRect = { ...rect, colStart: c, rowStart: r };
        if (!collidesAny(candidate, placed)) {
          found = candidate;
          break;
        }
      }
    }
    placed.push(found ?? { ...rect, colStart: 1, rowStart: MAX_ROW_START });
  }

  // Expand cards into empty trailing columns on rows that have no overlapping tall cards blocking the gap.
  const rows = [...new Set(placed.map((r) => r.rowStart))].sort((a, b) => a - b);
  for (const row of rows) {
    const rowCards = placed.filter((r) => r.rowStart === row).sort((a, b) => a.colStart - b.colStart);
    if (!rowCards.length) continue;
    const minRow = row;
    const maxRowEnd = Math.max(...rowCards.map((r) => r.rowStart + r.rowSpan - 1));
    // Only widen when no other card from another row occupies this row band.
    const bandBlocked = placed.some(
      (other) => other.rowStart !== row && other.rowStart <= maxRowEnd && other.rowStart + other.rowSpan - 1 >= minRow,
    );
    if (bandBlocked) continue;
    const usedCols = rowCards.reduce((sum, r) => sum + r.colSpan, 0);
    if (usedCols >= GRID_COLS) continue;
    let extra = GRID_COLS - usedCols;
    // Distribute extra columns round-robin across the row's cards so widths stay balanced.
    let i = 0;
    while (extra > 0) {
      rowCards[i % rowCards.length].colSpan += 1;
      extra -= 1;
      i += 1;
    }
    let cursor = 1;
    for (const card of rowCards) {
      card.colStart = cursor;
      cursor += card.colSpan;
    }
  }
  return placed;
}

/**
 * Converts pointer coordinates (minus grab offset inside the card) into a 1-based
 * `(colStart, rowStart)` cell on the 12-column × 40px-row grid.
 */
export function pointerToCell(
  clientX: number,
  clientY: number,
  gridBounds: { left: number; top: number; width: number },
  colSpan: number,
  grabOffsetX: number,
  grabOffsetY: number,
): { colStart: number; rowStart: number } {
  const innerWidth = Math.max(1, gridBounds.width - GRID_PAD_PX * 2);
  const colStep = (innerWidth + GAP_PX) / GRID_COLS;
  const relX = clientX - grabOffsetX - (gridBounds.left + GRID_PAD_PX);
  const relY = clientY - grabOffsetY - (gridBounds.top + GRID_PAD_PX);
  const maxCol = GRID_COLS + 1 - clamp(colSpan, 1, GRID_COLS);
  return {
    colStart: clamp(Math.round(relX / colStep) + 1, 1, maxCol),
    rowStart: clamp(Math.round(relY / ROW_STEP) + 1, 1, MAX_ROW_START),
  };
}

/** Sorts widget IDs in visual reading order (top-to-bottom, left-to-right) for keyboard/narrow-screen order. */
export function sortVisualOrder(rects: GridRect[]): GridRect[] {
  return [...rects].sort((a, b) => a.rowStart - b.rowStart || a.colStart - b.colStart);
}
