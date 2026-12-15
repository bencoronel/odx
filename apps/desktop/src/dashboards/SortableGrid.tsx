import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import type { DashboardWidget } from "../ipc";
import type { SortableHandle } from "./WidgetCard";
import {
  GRID_COLS,
  placeWidget,
  pointerToCell,
  resolveGrid,
  rowsForHeight,
  sortVisualOrder,
  type GridRect,
} from "./gridLayout";

// Buttons, fields and the resize edges keep their own pointer; the rest of the card drags it.
const OWN_POINTER = "button:not([data-drag-handle]), a, input, select, textarea, [role=separator], [data-resize-corner]";
const DRAG_THRESHOLD_PX = 6;

export type WidgetPosition = { id: string; col_start: number; row_start: number };

type DragState = {
  id: string;
  title: string;
  baseRects: GridRect[];
  previewRects: GridRect[];
  grabX: number;
  grabY: number;
  width: number;
  height: number;
  pointerX: number;
  pointerY: number;
};

/**
 * 2D free-placement grid in edit mode: drag any card to any `(column, row)` cell—including
 * empty spaces or directly beneath another card—with live collision push-down and a drop preview.
 */
export default function SortableGrid({ widgets, enabled = true, className, onPlace, render }: {
  widgets: DashboardWidget[];
  enabled?: boolean;
  className: string;
  onPlace: (positions: WidgetPosition[]) => void;
  render: (widget: DashboardWidget, sortable?: SortableHandle) => ReactNode;
}) {
  const gridRef = useRef<HTMLDivElement>(null);
  const cardRefs = useRef<Map<string, HTMLElement>>(new Map());
  const [drag, setDrag] = useState<DragState | null>(null);
  const dragRef = useRef<DragState | null>(null);
  dragRef.current = drag;

  const measureRows = (): Record<string, number> => {
    const out: Record<string, number> = {};
    for (const [id, el] of cardRefs.current.entries()) {
      const h = el.getBoundingClientRect().height;
      if (h > 0) out[id] = rowsForHeight(h);
    }
    return out;
  };

  const commit = (rects: GridRect[]) => {
    const ordered = sortVisualOrder(rects);
    onPlace(ordered.map((r) => ({ id: r.id, col_start: r.colStart, row_start: r.rowStart })));
  };

  const startPointerDrag = (widget: DashboardWidget) => (event: ReactPointerEvent) => {
    if (event.button !== 0) return;
    if ((event.target as Element).closest(OWN_POINTER)) return;
    const cardEl = cardRefs.current.get(widget.id);
    const gridEl = gridRef.current;
    if (!cardEl || !gridEl) return;

    const startX = event.clientX;
    const startY = event.clientY;
    const cardBox = cardEl.getBoundingClientRect();
    const grabX = startX - cardBox.left;
    const grabY = startY - cardBox.top;
    let started = false;

    const onMove = (moveEvent: PointerEvent) => {
      const dx = moveEvent.clientX - startX;
      const dy = moveEvent.clientY - startY;
      if (!started) {
        if (Math.hypot(dx, dy) < DRAG_THRESHOLD_PX) return;
        started = true;
        document.body.style.userSelect = "none";
        const baseRects = resolveGrid(widgets, measureRows());
        const initial: DragState = {
          id: widget.id,
          title: widget.title,
          baseRects,
          previewRects: baseRects,
          grabX,
          grabY,
          width: cardBox.width,
          height: cardBox.height,
          pointerX: moveEvent.clientX,
          pointerY: moveEvent.clientY,
        };
        dragRef.current = initial;
        setDrag(initial);
      }
      const current = dragRef.current;
      const g = gridRef.current;
      if (!current || !g) return;
      const bounds = g.getBoundingClientRect();
      const moving = current.baseRects.find((r) => r.id === widget.id);
      if (!moving) return;
      const otherBottom = Math.max(0, ...current.baseRects.filter((r) => r.id !== widget.id).map((r) => r.rowStart + r.rowSpan - 1));
      const rawCell = pointerToCell(moveEvent.clientX, moveEvent.clientY, bounds, moving.colSpan, current.grabX, current.grabY);
      const cell = { colStart: rawCell.colStart, rowStart: Math.min(rawCell.rowStart, otherBottom + 1) };
      const prevMoving = current.previewRects.find((r) => r.id === widget.id);
      const previewRects =
        prevMoving && prevMoving.colStart === cell.colStart && prevMoving.rowStart === cell.rowStart
          ? current.previewRects
          : placeWidget(current.baseRects, widget.id, cell.colStart, cell.rowStart);
      const next: DragState = {
        ...current,
        previewRects,
        pointerX: moveEvent.clientX,
        pointerY: moveEvent.clientY,
      };
      dragRef.current = next;
      setDrag(next);
    };

    const cleanup = () => {
      document.body.style.userSelect = "";
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("keydown", onKey);
    };

    const onUp = () => {
      cleanup();
      const current = dragRef.current;
      dragRef.current = null;
      setDrag(null);
      if (started && current) commit(current.previewRects);
    };

    const onCancel = () => {
      cleanup();
      dragRef.current = null;
      setDrag(null);
    };

    const onKey = (keyEvent: KeyboardEvent) => {
      if (keyEvent.key === "Escape") onCancel();
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("keydown", onKey);
  };

  // Clear drag state if component unmounts mid-drag or leaves edit mode.
  useEffect(() => () => { dragRef.current = null; }, []);
  useEffect(() => { if (!enabled && dragRef.current) setDrag(null); }, [enabled]);

  const onHandleKeyDown = (widget: DashboardWidget) => (event: ReactKeyboardEvent) => {
    const delta: Record<string, [number, number]> = {
      ArrowLeft: [-1, 0],
      ArrowRight: [1, 0],
      ArrowUp: [0, -1],
      ArrowDown: [0, 1],
    };
    const move = delta[event.key];
    if (!move) return;
    event.preventDefault();
    const baseRects = resolveGrid(widgets, measureRows());
    const current = baseRects.find((r) => r.id === widget.id);
    if (!current) return;
    const nextCol = Math.max(1, Math.min(GRID_COLS + 1 - current.colSpan, current.colStart + move[0]));
    const nextRow = Math.max(1, current.rowStart + move[1]);
    if (nextCol === current.colStart && nextRow === current.rowStart) return;
    commit(placeWidget(baseRects, widget.id, nextCol, nextRow));
  };

  const previewMap = drag ? new Map(drag.previewRects.map((r) => [r.id, r])) : null;

  return (
    <>
      <div ref={gridRef} className={`${className} relative`}>
        {drag && (
          <div className="pointer-events-none absolute inset-x-3 top-3 bottom-6 hidden @min-[960px]:grid grid-cols-12 gap-[12px]" aria-hidden="true">
            {Array.from({ length: GRID_COLS }, (_, i) => (
              <div key={i} className="rounded-sm bg-accent/[0.04] border border-dashed border-accent/15" />
            ))}
          </div>
        )}
        {widgets.map((widget) => {
          if (!enabled) return render(widget, undefined);
          const preview = previewMap?.get(widget.id);
          const displayed: DashboardWidget = preview
            ? { ...widget, col_start: preview.colStart, row_start: preview.rowStart }
            : widget;
          return render(displayed, {
            setNodeRef: (node) => {
              if (node) cardRefs.current.set(widget.id, node);
              else cardRefs.current.delete(widget.id);
            },
            handle: {
              tabIndex: 0,
              role: "button",
              onKeyDown: onHandleKeyDown(widget),
            },
            onPointerDown: startPointerDrag(widget),
            dragging: drag?.id === widget.id,
            style: {},
          });
        })}
      </div>
      {drag && (() => {
        const activeCell = drag.previewRects.find((r) => r.id === drag.id);
        return createPortal(
          <div
            className="fixed z-1000 pointer-events-none flex items-start justify-between gap-2 px-3 py-2 rounded-md border-2 border-accent bg-surface/90 shadow-lg cursor-grabbing"
            style={{
              left: drag.pointerX - drag.grabX,
              top: drag.pointerY - drag.grabY,
              width: drag.width,
              height: Math.min(drag.height, 140),
            }}
          >
            <span className="text-sm font-semibold text-fg truncate">{drag.title}</span>
            {activeCell && (
              <span className="flex-none text-2xs mono px-1.5 py-0.5 rounded-sm bg-accent text-accent-fg">
                {activeCell.colStart},{activeCell.rowStart}
              </span>
            )}
          </div>,
          document.body,
        );
      })()}
    </>
  );
}
