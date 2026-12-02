import type { ReactNode } from "react";
import { DndContext, KeyboardSensor, PointerSensor, closestCenter, useSensor, useSensors, type DragEndEvent } from "@dnd-kit/core";
import { SortableContext, rectSortingStrategy, sortableKeyboardCoordinates, useSortable } from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import type { DashboardWidget } from "../ipc";
import type { SortableHandle } from "./WidgetCard";

function SortableItem({ widget, render }: { widget: DashboardWidget; render: (widget: DashboardWidget, sortable: SortableHandle) => ReactNode }) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id: widget.id });
  // Translate only: a scale would stretch the card to the size of the one it passes over.
  return render(widget, {
    setNodeRef,
    handle: { ...attributes, ...listeners },
    style: { transform: CSS.Translate.toString(transform), transition, opacity: isDragging ? 0.6 : 1 },
  });
}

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
  const onDragEnd = ({ active, over }: DragEndEvent) => {
    if (over && active.id !== over.id) onMove(String(active.id), String(over.id));
  };
  return (
    <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={onDragEnd}>
      <SortableContext items={widgets.map((w) => w.id)} strategy={rectSortingStrategy}>
        <div className={className}>
          {widgets.map((widget) => <SortableItem key={widget.id} widget={widget} render={render} />)}
        </div>
      </SortableContext>
    </DndContext>
  );
}
