import { Suspense, lazy, memo, type ComponentProps } from "react";
import type { DashboardWidget, WidgetRunResult } from "../ipc";
import { WidgetCard, type SortableHandle } from "./WidgetCard";

const SortableGrid = lazy(() => import("./SortableGrid"));
// Dense packing fills the holes a narrower widget leaves behind a wider one.
// Fixed 40px rows with a 12px gap: WidgetCard's ROW_PX and GAP_PX.
const GRID = "grid grid-cols-12 grid-flow-row-dense auto-rows-[40px] gap-[12px] pb-6";

type CardProps = Omit<ComponentProps<typeof WidgetCard>, "widget" | "result" | "running" | "sortable">;

/** The widget cards of one dashboard page; in edit mode they can be dragged into a new order. */
export const DashboardGrid = memo(function DashboardGrid({ widgets, results, running, onMove, ...cardProps }: CardProps & {
  widgets: DashboardWidget[];
  results: Record<string, WidgetRunResult>;
  running: Record<string, boolean>;
  onMove: (activeId: string, overId: string) => void;
}) {
  const card = (widget: DashboardWidget, sortable?: SortableHandle) => (
    <WidgetCard key={widget.id} {...cardProps} widget={widget} result={results[widget.id]} running={Boolean(running[widget.id])} sortable={sortable} />
  );
  const plain = <div className={GRID}>{widgets.map((widget) => card(widget))}</div>;
  if (!cardProps.editable) return plain;
  return (
    <Suspense fallback={plain}>
      <SortableGrid widgets={widgets} className={GRID} onMove={onMove} render={card} />
    </Suspense>
  );
});
