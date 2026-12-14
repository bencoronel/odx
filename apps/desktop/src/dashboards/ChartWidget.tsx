import { useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import { useTranslation } from "react-i18next";
import * as echarts from "echarts/core";
import { BarChart, FunnelChart, LineChart, PieChart } from "echarts/charts";
import { GridComponent, LegendComponent, TooltipComponent } from "echarts/components";
import { CanvasRenderer } from "echarts/renderers";
import type { ChartPoint, ChartType } from "../ipc";
import { formatNumber } from "../i18n/format";
import { usePageVisible } from "../pageVisibility";
import { contrastColor, seriesColors, useTheme, useThemeKey, type Theme } from "./theme";

echarts.use([BarChart, FunnelChart, LineChart, PieChart, GridComponent, TooltipComponent, LegendComponent, CanvasRenderer]);

const num = (value: unknown) => (typeof value === "number" ? formatNumber(value, { maximumFractionDigits: 2 }) : String(value ?? ""));

/** The theme colours a chart draws with, read from the stylesheet. */
function themeColors(theme: Theme) {
  const style = getComputedStyle(document.documentElement);
  const read = (name: string, fallback: string) => style.getPropertyValue(name).trim() || fallback;
  return {
    fg: read("--text", "#1f2937"),
    muted: read("--text-3", "#6b7280"),
    line: read("--border", "#e5e7eb"),
    surface: read("--surface", "#ffffff"),
    palette: seriesColors(style, theme),
  };
}

function isPointSelected(point: ChartPoint | undefined, selected: string | number | null | undefined): boolean {
  if (!point || selected === null || selected === undefined || selected === "") return false;
  if (point.key !== undefined && point.key !== null) {
    return point.key === selected || String(point.key) === String(selected);
  }
  return point.label === selected || String(point.label) === String(selected);
}

/** Lazy-loaded with echarts: the default export is what the dashboards' lazy() import picks up. */
export default function ChartWidget({
  chartType,
  points,
  height = 240,
  onPointClick,
  onClearSelection,
  selectedValue,
  title,
  fill = false,
  pngRef,
}: {
  chartType: ChartType;
  points: ChartPoint[];
  height?: number;
  onPointClick?: (point: ChartPoint) => void;
  /** Called when an already-selected bar/slice is clicked again to clear the filter. */
  onClearSelection?: () => void;
  /** Controlled active filter value (synced with FilterBar / Reset filters). */
  selectedValue?: string | number | null;
  /** Widget title for accessible chart labelling. */
  title?: string;
  /** Take the free height of a fixed-height widget. */
  fill?: boolean;
  /** Set to a function giving the chart as a PNG data URL. */
  pngRef?: MutableRefObject<(() => string) | null>;
}) {
  const { t } = useTranslation();
  const containerRef = useRef<HTMLDivElement>(null);
  const clickRef = useRef(onPointClick);
  clickRef.current = onPointClick;
  const clearRef = useRef(onClearSelection);
  clearRef.current = onClearSelection;
  const pointsRef = useRef(points);
  pointsRef.current = points;
  const instanceRef = useRef<echarts.ECharts | null>(null);
  const [internalSelected, setInternalSelected] = useState<string | number | null>(null);
  const activeSelected = selectedValue !== undefined ? selectedValue : internalSelected;
  const selectedRef = useRef<string | number | null>(activeSelected);
  selectedRef.current = activeSelected;
  const controlledRef = useRef(selectedValue !== undefined);
  controlledRef.current = selectedValue !== undefined;

  const theme = useTheme();
  const themeKey = useThemeKey();
  const visible = usePageVisible();
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  // Read once per theme switch, not on every data change.
  // themeKey: another theme of the same base changes the tokens too.
  const colors = useMemo(() => (typeof window === "undefined" ? null : themeColors(theme)), [theme, themeKey]);

  useEffect(() => {
    const el = containerRef.current;
    if (!el || typeof window === "undefined") return;
    // jsdom has no canvas 2D context; skip ECharts init in unit tests.
    if (navigator.userAgent.includes("jsdom")) return;

    const chart = echarts.init(el);
    instanceRef.current = chart;
    chart.on("click", (event) => {
      const name = String(event.name ?? "");
      const series = event.seriesName || undefined;
      const point = pointsRef.current.find((p) => p.label === name && (!series || !p.series || p.series === series))
        ?? pointsRef.current.find((p) => `${p.series} · ${p.label}` === name);
      if (!point) return;
      const wasSelected = isPointSelected(point, selectedRef.current);
      if (wasSelected && clearRef.current) {
        if (!controlledRef.current) setInternalSelected(null);
        clearRef.current();
        return;
      }
      if (!clickRef.current) return;
      if (!controlledRef.current) {
        const nextVal = typeof point.key === "string" || typeof point.key === "number" ? point.key : point.label;
        setInternalSelected(wasSelected ? null : nextVal);
      }
      clickRef.current(point);
    });
    // One resize per frame at most, and none while hidden (a kept page): a hidden chart measures 0.
    let frame = 0;
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        if (visibleRef.current && el.clientWidth > 0) chart.resize();
      });
    }) : null;
    ro?.observe(el);

    return () => {
      ro?.disconnect();
      cancelAnimationFrame(frame);
      chart.dispose();
      instanceRef.current = null;
    };
  }, []);

  // Coming back into view picks up a size change made while hidden.
  useEffect(() => {
    const el = containerRef.current;
    if (visible && el && el.clientWidth > 0) instanceRef.current?.resize();
  }, [visible]);

  useEffect(() => {
    if (!pngRef) return;
    pngRef.current = () => instanceRef.current?.getDataURL({ type: "png", pixelRatio: 2, backgroundColor: colors?.surface }) ?? "";
    return () => { pngRef.current = null; };
  }, [pngRef, colors]);

  useEffect(() => {
    const chart = instanceRef.current;
    if (!chart || !colors) return;
    const { fg, muted, line, surface, palette } = colors;
    const clickable = Boolean(clickRef.current);

    // Points with a series compare environments: one series each over the shared labels.
    const labels: string[] = [];
    const labelSeen = new Set<string>();
    const seriesNames: string[] = [];
    const seriesSeen = new Set<string>();
    const sums = new Map<string, number>();
    const pointByKey = new Map<string, ChartPoint>();
    for (const p of points) {
      if (!labelSeen.has(p.label)) { labelSeen.add(p.label); labels.push(p.label); }
      if (p.series && !seriesSeen.has(p.series)) { seriesSeen.add(p.series); seriesNames.push(p.series); }
      const k = `${p.series ?? ""}\0${p.label}`;
      sums.set(k, (sums.get(k) ?? 0) + p.value);
      if (!pointByKey.has(k)) pointByKey.set(k, p);
    }

    const groups = seriesNames.length > 0
      ? seriesNames.map((name) => ({
          name,
          data: labels.map((label) => ({
            value: sums.get(`${name}\0${label}`) ?? 0,
            point: pointByKey.get(`${name}\0${label}`),
          })),
        }))
      : [{ name: "", data: points.map((p) => ({ value: p.value, point: p })) }];

    const commonTooltip = {
      backgroundColor: surface,
      borderColor: line,
      textStyle: { color: fg, fontSize: 12 },
      valueFormatter: num,
    };
    const legendText = { color: muted, fontSize: 11 };
    const scrollLegend = {
      type: "scroll" as const,
      bottom: 0,
      itemGap: 8,
      textStyle: legendText,
      pageIconColor: fg,
      pageIconInactiveColor: muted,
      pageTextStyle: legendText,
    };
    const selectStyle = { itemStyle: { borderColor: fg, borderWidth: 2 } };

    if (chartType === "donut") {
      chart.setOption({
        color: palette,
        tooltip: { ...commonTooltip, trigger: "item", formatter: (p: { name: string; value: number; percent: number }) => `${p.name}: ${num(p.value)} (${num(p.percent)}%)` },
        legend: scrollLegend,
        series: [
          {
            type: "pie",
            radius: ["40%", "64%"],
            center: ["50%", "44%"],
            itemStyle: { borderRadius: 4, borderColor: surface, borderWidth: 2 },
            label: { show: false },
            selectedMode: clickable ? "single" : false,
            selectedOffset: 6,
            data: points.map((p) => ({
              name: p.series ? `${p.series} · ${p.label}` : p.label,
              value: p.value,
              selected: isPointSelected(p, activeSelected),
            })),
          },
        ],
      }, true);
      return;
    }

    if (chartType === "funnel") {
      chart.setOption({
        color: palette,
        tooltip: { ...commonTooltip, trigger: "item", formatter: (p: { name: string; value: number }) => `${p.name}: ${num(p.value)}` },
        legend: scrollLegend,
        series: [{
          type: "funnel",
          top: 8,
          bottom: 40,
          left: "10%",
          width: "80%",
          sort: "descending",
          gap: 2,
          label: { show: true, position: "inside", fontSize: 11, formatter: (p: { name: string; value: number }) => `${p.name}: ${num(p.value)}` },
          itemStyle: { borderColor: surface, borderWidth: 1 },
          selectedMode: clickable ? "single" : false,
          select: selectStyle,
          data: points.map((p, i) => ({
            name: p.series ? `${p.series} · ${p.label}` : p.label,
            value: p.value,
            selected: isPointSelected(p, activeSelected),
            label: { color: contrastColor(palette[i % palette.length]) },
          })),
        }],
      }, true);
      return;
    }

    const horizontal = chartType === "horizontal_bar";
    const area = chartType === "area" || chartType === "stacked_area";
    const lineLike = chartType === "line" || area;
    const stacked = chartType === "stacked_bar" || chartType === "stacked_area";
    const valueAxis = { type: "value", axisLabel: { color: muted, fontSize: 11, formatter: num }, splitLine: { lineStyle: { color: line } } };
    chart.setOption({
      color: palette,
      tooltip: { ...commonTooltip, trigger: "axis", axisPointer: { type: lineLike ? "line" : "shadow" } },
      legend: seriesNames.length > 0 ? { type: "scroll", top: 0, textStyle: legendText, pageIconColor: fg, pageIconInactiveColor: muted, pageTextStyle: legendText } : undefined,
      grid: { left: 12, right: 16, top: seriesNames.length > 0 ? 32 : 16, bottom: 12, containLabel: true },
      xAxis: horizontal
        ? valueAxis
        : { type: "category", data: labels, boundaryGap: !lineLike, axisLabel: { color: muted, fontSize: 11, overflow: "truncate", width: 80 }, axisLine: { lineStyle: { color: line } } },
      yAxis: horizontal
        ? { type: "category", data: labels, inverse: true, axisLabel: { color: muted, fontSize: 11, overflow: "truncate", width: 96 }, axisLine: { lineStyle: { color: line } } }
        : valueAxis,
      series: groups.map((g) => ({
        name: g.name,
        type: lineLike ? "line" : "bar",
        data: g.data.map((d) => ({ value: d.value, selected: isPointSelected(d.point, activeSelected) })),
        smooth: lineLike,
        areaStyle: area ? { opacity: stacked ? 0.5 : 0.25 } : chartType === "line" && groups.length === 1 ? { opacity: 0.14 } : undefined,
        stack: stacked ? "total" : undefined,
        itemStyle: lineLike ? undefined : { borderRadius: stacked ? 0 : horizontal ? [0, 4, 4, 0] : [4, 4, 0, 0] },
        selectedMode: clickable ? "single" : false,
        select: selectStyle,
        cursor: clickable ? "pointer" : "default",
        barMaxWidth: 36,
      })),
    }, true);
  }, [chartType, points, colors, activeSelected]);

  const typeLabel = t(`dashboards.chartTypes.${chartType}`, chartType);
  const tr = t as unknown as (key: string, defaultValue: string, options?: Record<string, unknown>) => string;
  const ariaLabel = title
    ? tr("views.chartAriaLabelWithTitle", "{{title}} ({{type}} chart)", { title, type: typeLabel })
    : tr("views.chartAriaLabel", "{{type}} chart", { type: typeLabel });

  return (
    <div
      ref={containerRef}
      className={fill ? "w-full flex-1 min-h-[120px]" : "w-full"}
      style={fill ? undefined : { height }}
      data-testid="dashboard-chart"
      aria-label={ariaLabel}
    />
  );
}
