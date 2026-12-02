import { useSyncExternalStore } from "react";

export type Theme = "light" | "dark";

/** Odx colour tokens shared with charts and sandboxed artifacts (names as in style.css). */
export const THEME_TOKENS = [
  "bg", "surface", "surface-2", "border", "border-strong",
  "text", "text-2", "text-3",
  "accent", "accent-fg", "accent-soft",
  "ok", "warn", "danger", "info",
] as const;

// Hue offsets from the accent, ordered so neighbouring series stay far apart.
const HUE_STEPS = [0, 140, 200, 60, 280, 100, 320, 30];

/** Series colours: the theme accent first, then hues around it at its saturation and lightness, so charts match the theme
 * in both modes. Artifacts get them as --chart-1..--chart-8. */
export function chartPalette(accent: string): string[] {
  const hex = /^#([0-9a-f]{6})$/i.exec(accent.trim())?.[1];
  const n = hex ? parseInt(hex, 16) : 0x7465ee;
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => v / 255);
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const d = max - min;
  const l = (max + min) / 2;
  const s = d === 0 ? 0 : d / (1 - Math.abs(2 * l - 1));
  const h = d === 0 ? 0 : max === r ? (((g - b) / d + 6) % 6) * 60 : max === g ? ((b - r) / d + 2) * 60 : ((r - g) / d + 4) * 60;
  return HUE_STEPS.map((step) => `hsl(${Math.round((h + step) % 360)}, ${Math.round(s * 100)}%, ${Math.round(l * 100)}%)`);
}

const SAFE_VALUE = /^[#\w\s(),.%-]+$/;

const currentTheme = (): Theme =>
  typeof document !== "undefined" && document.documentElement.dataset.theme === "light" ? "light" : "dark";

function subscribe(onChange: () => void) {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  return () => observer.disconnect();
}

/** The theme App sets on <html data-theme>, re-rendering on every switch (memoised parents included). */
export const useTheme = (): Theme => useSyncExternalStore(subscribe, currentTheme, () => "dark");

/** Current token values, read from the live stylesheet; only plain colour values pass. */
export function readThemeTokens(): Record<string, string> {
  const style = getComputedStyle(document.documentElement);
  const out: Record<string, string> = {};
  for (const name of THEME_TOKENS) {
    const value = style.getPropertyValue(`--${name}`).trim();
    if (value && SAFE_VALUE.test(value)) out[name] = value;
  }
  chartPalette(out.accent ?? "").forEach((color, i) => { out[`chart-${i + 1}`] = color; });
  return out;
}

/** A :root rule declaring the tokens as CSS variables. */
export function tokensCss(tokens: Record<string, string>): string {
  const decls = Object.entries(tokens)
    .filter(([name, value]) => /^[a-z0-9-]+$/.test(name) && SAFE_VALUE.test(value))
    .map(([name, value]) => `--${name}: ${value};`)
    .join(" ");
  return `:root { ${decls} }`;
}
