import { useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import {
  DndContext, DragOverlay, KeyboardSensor, MeasuringStrategy, PointerSensor, closestCenter, pointerWithin, useSensor, useSensors,
  type CollisionDetection, type DragOverEvent, type DragStartEvent,
} from "@dnd-kit/core";
import { SortableContext, arrayMove, sortableKeyboardCoordinates, useSortable } from "@dnd-kit/sortable";
import type { DashboardWidget } from "../ipc";
import type { SortableHandle } from "./WidgetCard";

// Buttons, fields and the resize edges keep their own pointer; the rest of the card drags it.
const OWN_POINTER = "button:not([data-drag-handle]), a, input, select, textarea, [role=separator]";

function SortableItem({ widget, render }: { widget: DashboardWidget; render: (widget: DashboardWidget, sortable: SortableHandle) => ReactNode }) {
  const { attributes, listeners, setNodeRef, isDragging } = useSortable({ id: widget.id });
  const { onPointerDown, ...keys } = (listeners ?? {}) as { onPointerDown?: (event: ReactPointerEvent) => void };
  return render(widget, {
    setNodeRef,
    handle: { ...attributes, ...keys },
    onPointerDown: (event) => { if (!(event.target as Element).closest(OWN_POINTER)) onPointerDown?.(event); },
    dragging: isDragging,
    style: {},
  });
}

// The pointer picks the card under it; the keyboard, which has no pointer, the nearest one.
const collision: CollisionDetection = (args) => args.pointerCoordinates ? pointerWithin(args) : closestCenter(args);
// Cards stay where the grid puts them: the order itself changes while dragging, so the grid shows where the card lands.
const noShift = () => null;

/** The grid in edit mode: cards drag to a new place. Its own chunk, so dnd-kit loads only when editing. */
export default function SortableGrid({ widgets, className, onMove, render }: {
  widgets: DashboardWidget[];
  className: string;
  onMove: (activeId: string, overId: string) => void;
  render: (widget: DashboardWidget, sortable: SortableHandle) => ReactNode;
}) {
  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );
  const ids = widgets.map((w) => w.id);
  const [order, setOrder] = useState<string[] | null>(null);
  const [active, setActive] = useState<DashboardWidget | null>(null);
  const shown = order ? order.flatMap((id) => widgets.filter((w) => w.id === id)) : widgets;
  const onDragStart = ({ active }: DragStartEvent) => {
    setOrder(ids);
    setActive(widgets.find((w) => w.id === active.id) ?? null);
  };
  const onDragOver = ({ active, over }: DragOverEvent) => {
    if (!over || active.id === over.id) return;
    setOrder((prev) => {
      const list = prev ?? ids;
      const from = list.indexOf(String(active.id));
      const to = list.indexOf(String(over.id));
      return from < 0 || to < 0 ? list : arrayMove(list, from, to);
    });
  };
  const end = (commit: boolean) => {
    const id = active?.id;
    const to = id && order ? order.indexOf(id) : -1;
    setOrder(null);
    setActive(null);
    // Moving one card over and over is the same as one move: from its old place to the last one shown.
    if (commit && id && to >= 0 && ids[to] !== id) onMove(id, ids[to]);
  };
  return (
    <DndContext sensors={sensors} collisionDetection={collision} measuring={{ droppable: { strategy: MeasuringStrategy.Always } }}
      onDragStart={onDragStart} onDragOver={onDragOver} onDragEnd={() => end(true)} onDragCancel={() => end(false)}>
      <SortableContext items={shown.map((w) => w.id)} strategy={noShift}>
        <div className={className}>
          {shown.map((widget) => <SortableItem key={widget.id} widget={widget} render={render} />)}
        </div>
      </SortableContext>
      <DragOverlay dropAnimation={null}>
        {active && <div className="h-full w-full flex items-start gap-2 px-3 py-2 rounded-md border border-accent bg-surface/90 shadow-lg cursor-grabbing">
          <span className="text-sm font-semibold text-fg truncate">{active.title}</span>
        </div>}
      </DragOverlay>
    </DndContext>
  );
}
