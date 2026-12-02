import { useSyncExternalStore } from "react";

export type Theme = "light" | "dark";

/** Odx colour tokens shared with charts and sandboxed artifacts (names as in style.css). */
export const THEME_TOKENS = [
  "bg", "surface", "surface-2", "border", "border-strong",
  "text", "text-2", "text-3",
  "accent", "accent-fg", "accent-soft",
  "ok", "warn", "danger", "info",
] as const;

/** Series colours; artifacts get them as --chart-1..--chart-8. */
export const CHART_PALETTE = ["#3b82f6", "#10b981", "#f59e0b", "#8b5cf6", "#ec4899", "#06b6d4", "#f97316", "#84cc16"];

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
  CHART_PALETTE.forEach((color, i) => { out[`chart-${i + 1}`] = color; });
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
