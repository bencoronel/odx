import { useEffect, useMemo, useRef, type MutableRefObject } from "react";
import * as echarts from "echarts/core";
import { BarChart, FunnelChart, LineChart, PieChart } from "echarts/charts";
import { GridComponent, LegendComponent, TooltipComponent } from "echarts/components";
import { CanvasRenderer } from "echarts/renderers";
import type { ChartPoint, ChartType } from "../ipc";
import { formatNumber } from "../i18n/format";
import { usePageVisible } from "../pageVisibility";
import { chartPalette, useTheme } from "./theme";

echarts.use([BarChart, FunnelChart, LineChart, PieChart, GridComponent, TooltipComponent, LegendComponent, CanvasRenderer]);

const num = (value: unknown) => (typeof value === "number" ? formatNumber(value, { maximumFractionDigits: 2 }) : String(value ?? ""));

/** The theme colours a chart draws with, read from the stylesheet. */
function themeColors() {
  const style = getComputedStyle(document.documentElement);
  const read = (name: string, fallback: string) => style.getPropertyValue(name).trim() || fallback;
  return {
    fg: read("--text", "#1f2937"),
    muted: read("--text-3", "#6b7280"),
    line: read("--border", "#e5e7eb"),
    surface: read("--surface", "#ffffff"),
    palette: chartPalette(read("--accent", "#7465ee")),
  };
}

/** Lazy-loaded with echarts: the default export is what the dashboards' lazy() import picks up. */
export default function ChartWidget({
  chartType,
  points,
  height = 240,
  onPointClick,
  fill = false,
  pngRef,
}: {
  chartType: ChartType;
  points: ChartPoint[];
  height?: number;
  onPointClick?: (point: ChartPoint) => void;
  /** Take the free height of a fixed-height widget. */
  fill?: boolean;
  /** Set to a function giving the chart as a PNG data URL. */
  pngRef?: MutableRefObject<(() => string) | null>;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const clickRef = useRef(onPointClick);
  clickRef.current = onPointClick;
  const pointsRef = useRef(points);
  pointsRef.current = points;
  const instanceRef = useRef<echarts.ECharts | null>(null);
  // The clicked label stays highlighted, also when the click's filter reruns this chart.
  const selectedRef = useRef<string | null>(null);
  const theme = useTheme();
  const visible = usePageVisible();
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  // Read once per theme switch, not on every data change.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const colors = useMemo(() => (typeof window === "undefined" ? null : themeColors()), [theme]);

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
      if (!point || !clickRef.current) return;
      selectedRef.current = selectedRef.current === point.label ? null : point.label;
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
    const selected = selectedRef.current;
    // Points with a series compare environments: one series each over the shared labels.
    const labels = [...new Set(points.map((p) => p.label))];
    const seriesNames = [...new Set(points.flatMap((p) => (p.series ? [p.series] : [])))];
    const groups = seriesNames.length > 0
      ? seriesNames.map((name) => ({
          name,
          data: labels.map((label) => points.find((p) => p.series === name && p.label === label)?.value ?? 0),
        }))
      : [{ name: "", data: points.map((p) => p.value) }];

    const commonTooltip = {
      backgroundColor: surface,
      borderColor: line,
      textStyle: { color: fg, fontSize: 12 },
      valueFormatter: num,
    };
    const legendText = { color: muted, fontSize: 11 };
    const selectStyle = { itemStyle: { borderColor: fg, borderWidth: 2 } };

    if (chartType === "donut") {
      chart.setOption({
        color: palette,
        tooltip: { ...commonTooltip, trigger: "item", formatter: (p: { name: string; value: number; percent: number }) => `${p.name}: ${num(p.value)} (${num(p.percent)}%)` },
        // A plain legend wraps onto more lines instead of paging.
        legend: { type: "plain", bottom: 0, itemGap: 8, textStyle: legendText },
        series: [
          {
            type: "pie",
            radius: ["40%", "64%"],
            center: ["50%", "40%"],
            itemStyle: { borderRadius: 4, borderColor: surface, borderWidth: 2 },
            label: { show: false },
            selectedMode: clickable ? "single" : false,
            selectedOffset: 6,
            data: points.map((p) => ({ name: p.series ? `${p.series} · ${p.label}` : p.label, value: p.value, selected: p.label === selected })),
          },
        ],
      }, true);
      return;
    }

    if (chartType === "funnel") {
      chart.setOption({
        color: palette,
        tooltip: { ...commonTooltip, trigger: "item", formatter: (p: { name: string; value: number }) => `${p.name}: ${num(p.value)}` },
        legend: { type: "plain", bottom: 0, itemGap: 8, textStyle: legendText },
        series: [{
          type: "funnel",
          top: 8,
          bottom: 40,
          left: "10%",
          width: "80%",
          sort: "descending",
          gap: 2,
          label: { show: true, position: "inside", color: "#fff", fontSize: 11, formatter: (p: { name: string; value: number }) => `${p.name}: ${num(p.value)}` },
          itemStyle: { borderColor: surface, borderWidth: 1 },
          selectedMode: clickable ? "single" : false,
          select: selectStyle,
          data: points.map((p) => ({ name: p.series ? `${p.series} · ${p.label}` : p.label, value: p.value, selected: p.label === selected })),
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
      legend: seriesNames.length > 0 ? { type: "plain", top: 0, textStyle: legendText } : undefined,
      grid: { left: horizontal ? 110 : 48, right: 16, top: seriesNames.length > 0 ? 32 : 16, bottom: horizontal ? 24 : 36, containLabel: false },
      xAxis: horizontal
        ? valueAxis
        : { type: "category", data: labels, boundaryGap: !lineLike, axisLabel: { color: muted, fontSize: 11, overflow: "truncate", width: 80 }, axisLine: { lineStyle: { color: line } } },
      yAxis: horizontal
        ? { type: "category", data: labels, inverse: true, axisLabel: { color: muted, fontSize: 11, overflow: "truncate", width: 96 }, axisLine: { lineStyle: { color: line } } }
        : valueAxis,
      series: groups.map((g) => ({
        name: g.name,
        type: lineLike ? "line" : "bar",
        data: g.data.map((value, i) => ({ value, selected: (seriesNames.length ? labels[i] : points[i]?.label) === selected })),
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
  }, [chartType, points, colors]);

  return (
    <div
      ref={containerRef}
      className={fill ? "w-full flex-1 min-h-[120px]" : "w-full"}
      style={fill ? undefined : { height }}
      data-testid="dashboard-chart"
      aria-label={`Chart (${chartType})`}
    />
  );
}
