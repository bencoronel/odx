import { useSyncExternalStore } from "react";

export type Theme = "light" | "dark";

/** Odx tokens shared with sandboxed artifacts and plugins (names as in style.css). */
export const THEME_TOKENS = [
  "bg", "bg-chrome", "surface", "surface-2", "hover", "active", "border", "border-strong",
  "text", "text-2", "text-3",
  "accent", "accent-hover", "accent-fg", "accent-text", "accent-soft",
  "ok", "ok-soft", "warn", "warn-soft", "danger", "danger-soft", "info", "info-soft", "neutral", "neutral-soft",
  "shadow", "shadow-sm", "font-sans", "font-mono", "radius-sm", "radius-md", "radius-lg",
  "widget-bg", "widget-header", "widget-border", "widget-radius", "widget-shadow", "widget-title",
] as const;

// Hue offsets from the accent, ordered so neighbouring series stay far apart.
const HUE_STEPS = [0, 140, 200, 60, 280, 100, 320, 30];

function clamp(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v));
}

function hslToRgb(h: number, s: number, l: number): [number, number, number] {
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = l - c / 2;
  const [r, g, b] = h < 60 ? [c, x, 0]
    : h < 120 ? [x, c, 0]
      : h < 180 ? [0, c, x]
        : h < 240 ? [0, x, c]
          : h < 300 ? [x, 0, c]
            : [c, 0, x];
  return [r + m, g + m, b + m];
}

function parseColorRgb(color: string): [number, number, number] | null {
  const trimmed = color.trim();
  const hex6 = /^#([0-9a-f]{6})$/i.exec(trimmed)?.[1];
  if (hex6) {
    const n = parseInt(hex6, 16);
    return [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255];
  }
  const hex3 = /^#([0-9a-f]{3})$/i.exec(trimmed)?.[1];
  if (hex3) {
    return [parseInt(hex3[0] + hex3[0], 16) / 255, parseInt(hex3[1] + hex3[1], 16) / 255, parseInt(hex3[2] + hex3[2], 16) / 255];
  }
  const hsl = /^hsla?\(\s*([\d.]+)\s*,\s*([\d.]+)%\s*,\s*([\d.]+)%/i.exec(trimmed);
  if (hsl) {
    return hslToRgb(((Number(hsl[1]) % 360) + 360) % 360, clamp(Number(hsl[2]) / 100, 0, 1), clamp(Number(hsl[3]) / 100, 0, 1));
  }
  const rgb = /^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)/i.exec(trimmed);
  if (rgb) {
    return [clamp(Number(rgb[1]) / 255, 0, 1), clamp(Number(rgb[2]) / 255, 0, 1), clamp(Number(rgb[3]) / 255, 0, 1)];
  }
  return null;
}

/** High-contrast foreground colour (`#ffffff` or `#111827`) for text drawn on top of `bg`. */
export function contrastColor(bg: string): "#ffffff" | "#111827" {
  const rgb = parseColorRgb(bg);
  if (!rgb) return "#ffffff";
  const linear = rgb.map((v) => (v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4)));
  const lum = 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
  const whiteContrast = 1.05 / (lum + 0.05);
  const darkContrast = (lum + 0.05) / 0.058;
  return whiteContrast >= darkContrast ? "#ffffff" : "#111827";
}

/** Series colours: the theme accent first, then hues around it calibrated for contrast in light and dark modes.
 * Artifacts get them as --chart-1..--chart-8. */
export function chartPalette(accent: string, theme?: Theme): string[] {
  const hex = /^#([0-9a-f]{6})$/i.exec(accent.trim())?.[1];
  const n = hex ? parseInt(hex, 16) : 0x7465ee;
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => v / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const d = max - min;
  const l = (max + min) / 2;
  const s = d === 0 ? 0 : d / (1 - Math.abs(2 * l - 1));
  const h = d === 0 ? 0 : max === r ? (((g - b) / d + 6) % 6) * 60 : max === g ? ((b - r) / d + 2) * 60 : ((r - g) / d + 4) * 60;
  const sat = s > 0.05 ? clamp(s, 0.45, 0.88) : s;
  return HUE_STEPS.map((step) => {
    const hue = Math.round((h + step) % 360);
    let light = l;
    if (theme === "light") {
      // Yellow/green/cyan hues have higher perceived luminance; pull them slightly deeper on white surfaces.
      const brightHue = hue >= 45 && hue <= 185 ? 0.06 : 0;
      light = clamp(l - brightHue, 0.32, 0.48 - brightHue);
    } else if (theme === "dark") {
      // Blue/violet hues have lower perceived luminance; lift them slightly on dark surfaces.
      const deepHue = hue >= 215 && hue <= 275 ? 0.04 : 0;
      light = clamp(l + deepHue, 0.54 + deepHue, 0.70);
    } else {
      light = clamp(l, 0.32, 0.70);
    }
    return `hsl(${hue}, ${Math.round(sat * 100)}%, ${Math.round(light * 100)}%)`;
  });
}

// Quotes for font names; no ; { } < that could leave the declaration.
const SAFE_VALUE = /^[#\w\s(),.%"'-]+$/;

const currentTheme = (): Theme =>
  typeof document !== "undefined" && document.documentElement.dataset.theme === "light" ? "light" : "dark";

function subscribe(onChange: () => void) {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "data-odx-theme"] });
  return () => observer.disconnect();
}

/** The theme App sets on <html data-theme>, re-rendering on every switch (memoised parents included). */
export const useTheme = (): Theme => useSyncExternalStore(subscribe, currentTheme, () => "dark");

const currentKey = () => typeof document === "undefined" ? "" : `${document.documentElement.dataset.theme ?? ""}|${document.documentElement.dataset.odxTheme ?? ""}`;
/** Changes with every theme switch, also between two themes of the same base or a theme saved again: what token readers depend on. */
export const useThemeKey = (): string => useSyncExternalStore(subscribe, currentKey, () => "");

/** Current token values, read from the live stylesheet; only plain colour values pass. */
export function readThemeTokens(): Record<string, string> {
  const style = getComputedStyle(document.documentElement);
  const out: Record<string, string> = {};
  for (const name of THEME_TOKENS) {
    const value = style.getPropertyValue(`--${name}`).trim();
    if (value && SAFE_VALUE.test(value)) out[name] = value;
  }
  seriesColors(style).forEach((color, i) => { out[`chart-${i + 1}`] = color; });
  return out;
}

/** Chart series colours: the theme's chart-1..chart-8 where it sets them, else hues around its accent. */
export function seriesColors(style = getComputedStyle(document.documentElement), theme = currentTheme()): string[] {
  return chartPalette(style.getPropertyValue("--accent").trim(), theme)
    .map((derived, i) => style.getPropertyValue(`--chart-${i + 1}`).trim() || derived);
}

/** A :root rule declaring the tokens as CSS variables. */
export function tokensCss(tokens: Record<string, string>): string {
  const decls = Object.entries(tokens)
    .filter(([name, value]) => /^[a-z0-9-]+$/.test(name) && SAFE_VALUE.test(value))
    .map(([name, value]) => `--${name}: ${value};`)
    .join(" ");
  return `:root { ${decls} }`;
}
