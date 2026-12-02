import { useEffect, useRef } from "react";
import * as echarts from "echarts/core";
import { BarChart, LineChart, PieChart } from "echarts/charts";
import { GridComponent, LegendComponent, TooltipComponent } from "echarts/components";
import { CanvasRenderer } from "echarts/renderers";
import type { ChartPoint, ChartType } from "../ipc";
import { CHART_PALETTE, useTheme } from "./theme";

echarts.use([BarChart, LineChart, PieChart, GridComponent, TooltipComponent, LegendComponent, CanvasRenderer]);

const PALETTE = CHART_PALETTE;

function cssVar(name: string, fallback: string): string {
  if (typeof window === "undefined") return fallback;
  const val = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  return val || fallback;
}

export function ChartWidget({
  chartType,
  points,
  height = 240,
  onPointClick,
  fill = false,
}: {
  chartType: ChartType;
  points: ChartPoint[];
  height?: number;
  onPointClick?: (point: ChartPoint) => void;
  /** Take the free height of a fixed-height widget. */
  fill?: boolean;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const clickRef = useRef(onPointClick);
  clickRef.current = onPointClick;
  const pointsRef = useRef(points);
  pointsRef.current = points;
  const instanceRef = useRef<echarts.ECharts | null>(null);
  const theme = useTheme();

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
      if (point) clickRef.current?.(point);
    });
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => chart.resize()) : null;
    ro?.observe(el);

    return () => {
      ro?.disconnect();
      chart.dispose();
      instanceRef.current = null;
    };
  }, []);

  useEffect(() => {
    const chart = instanceRef.current;
    if (!chart) return;

    const fg = cssVar("--text", "#1f2937");
    const fgMuted = cssVar("--text-3", "#6b7280");
    const line = cssVar("--border", "#e5e7eb");
    const surface = cssVar("--surface", "#ffffff");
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
    };

    if (chartType === "donut") {
      chart.setOption({
        color: PALETTE,
        tooltip: { ...commonTooltip, trigger: "item", formatter: "{b}: {c} ({d}%)" },
        legend: {
          type: "scroll",
          bottom: 0,
          textStyle: { color: fgMuted, fontSize: 11 },
        },
        series: [
          {
            type: "pie",
            radius: ["45%", "72%"],
            center: ["50%", "44%"],
            itemStyle: { borderRadius: 4, borderColor: surface, borderWidth: 2 },
            label: { show: false },
            data: points.map((p) => ({ name: p.series ? `${p.series} · ${p.label}` : p.label, value: p.value })),
          },
        ],
      }, true);
      return;
    }

    const horizontal = chartType === "horizontal_bar";
    const stacked = chartType === "stacked_bar";
    chart.setOption({
      color: PALETTE,
      tooltip: { ...commonTooltip, trigger: "axis", axisPointer: { type: chartType === "line" ? "line" : "shadow" } },
      legend: seriesNames.length > 0 ? { type: "scroll", top: 0, textStyle: { color: fgMuted, fontSize: 11 } } : undefined,
      grid: { left: horizontal ? 110 : 48, right: 16, top: seriesNames.length > 0 ? 32 : 16, bottom: horizontal ? 24 : 36, containLabel: false },
      xAxis: horizontal
        ? { type: "value", axisLabel: { color: fgMuted, fontSize: 11 }, splitLine: { lineStyle: { color: line } } }
        : { type: "category", data: labels, axisLabel: { color: fgMuted, fontSize: 11, overflow: "truncate", width: 80 }, axisLine: { lineStyle: { color: line } } },
      yAxis: horizontal
        ? { type: "category", data: labels, inverse: true, axisLabel: { color: fgMuted, fontSize: 11, overflow: "truncate", width: 96 }, axisLine: { lineStyle: { color: line } } }
        : { type: "value", axisLabel: { color: fgMuted, fontSize: 11 }, splitLine: { lineStyle: { color: line } } },
      series: groups.map((g) => ({
        name: g.name,
        type: chartType === "line" ? "line" : "bar",
        data: g.data,
        smooth: chartType === "line",
        areaStyle: chartType === "line" && groups.length === 1 ? { opacity: 0.14 } : undefined,
        stack: stacked ? "total" : undefined,
        itemStyle: chartType === "line" ? undefined : { borderRadius: stacked ? 0 : horizontal ? [0, 4, 4, 0] : [4, 4, 0, 0] },
        cursor: clickRef.current ? "pointer" : "default",
        barMaxWidth: 36,
      })),
    }, true);
  }, [chartType, points, theme]);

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
