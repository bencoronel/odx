import { memo, type ComponentProps } from "react";
import type { DashboardWidget, WidgetRunResult } from "../ipc";
import { WidgetCard, type SortableHandle } from "./WidgetCard";
import SortableGrid, { type WidgetPosition } from "./SortableGrid";

// Dense packing fills the holes a narrower widget leaves behind a wider one when no row_start is set.
// Fixed 40px rows with a 12px gap: WidgetCard's ROW_PX and GAP_PX. Paint containment keeps widget CSS (a theme's or a
// widget's own) inside the grid: no transform or fixed position can draw a card over the rest of the window. The 12px
// pushed out on the sides and top (and taken back by the margin) leave room for the cards' shadows.
const GRID = "grid grid-cols-12 grid-flow-row-dense auto-rows-[40px] gap-[12px] -mx-3 -mt-3 px-3 pt-3 pb-6 [contain:paint]";

type CardProps = Omit<ComponentProps<typeof WidgetCard>, "widget" | "result" | "running" | "sortable">;

/** The widget cards of one dashboard page; keeps the same tree across edit toggles so iframes and charts never remount. */
export const DashboardGrid = memo(function DashboardGrid({ widgets, results, running, onPlace, ...cardProps }: CardProps & {
  widgets: DashboardWidget[];
  results: Record<string, WidgetRunResult>;
  running: Record<string, boolean>;
  onPlace: (positions: WidgetPosition[]) => void;
}) {
  const card = (widget: DashboardWidget, sortable?: SortableHandle) => (
    <WidgetCard key={widget.id} {...cardProps} widget={widget} result={results[widget.id]} running={Boolean(running[widget.id])} sortable={sortable} />
  );
  return <SortableGrid widgets={widgets} enabled={Boolean(cardProps.editable)} className={GRID} onPlace={onPlace} render={card} />;
});
