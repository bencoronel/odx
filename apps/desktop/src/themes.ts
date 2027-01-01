// Themes: the built-in ones live here, saved ones come from the vault (ipc.themes). A theme only sets token values on
// <html> (inline custom properties, which the stylesheet, charts and artifacts already read) and the background layer's
// variables, so applying one needs no component to change.
import type { Theme as SavedTheme } from "./bindings/Theme";
import type { ThemeBackground } from "./bindings/ThemeBackground";
import type { ThemeBase } from "./bindings/ThemeBase";
import type { ThemeDraft } from "./bindings/ThemeDraft";
import { readPref, writePref } from "./prefs";
import { scopeCss } from "./dashboards/scopedCss";
import { setThemeIcons } from "./Icon";

export type { SavedTheme, ThemeBackground, ThemeBase };
export type ThemeDef = {
  id: string;
  /** An i18n key for the built-in themes, the user's text for saved ones. */
  name: string;
  base: ThemeBase;
  tokens: Record<string, string>;
  background?: ThemeBackground | null;
  /** CSS for every dashboard card, scoped to them on apply. */
  widget_css?: string | null;
  /** Icon name to SVG path, drawn instead of the built-in icon. */
  icons?: Record<string, string>;
  /** CSS per window area (sidebar, titlebar, statusbar), scoped to it on apply. */
  zone_css?: Record<string, string>;
  /** Changes on every save, so frames and charts re-read the tokens of a theme edited in place. */
  rev?: string;
  builtin?: boolean;
};

/** Ids the core accepts in theme_apply (bindings/limits.ts), except "system", which resolveTheme turns into dark or light. */
export const BUILTIN_THEMES: ThemeDef[] = [
  // Dark and light are style.css itself.
  { id: "dark", name: "settingsPage.dark", base: "dark", tokens: {}, builtin: true },
  { id: "light", name: "settingsPage.light", base: "light", tokens: {}, builtin: true },
  { id: "ocean", name: "settingsPage.themes.ocean", base: "dark", builtin: true, tokens: {
    bg: "#0b1220", "bg-chrome": "#0e1628", surface: "#111b2e", "surface-2": "#15213a", hover: "#1b2a47", active: "#213357",
    border: "#1d2b45", "border-strong": "#2a3c5e", text: "#e3ecfa", "text-2": "#9fb2cf", "text-3": "#8293af",
    accent: "#38bdf8", "accent-hover": "#5ccaf9", "accent-fg": "#04121c", "accent-text": "#7dd3fc", "accent-soft": "#38bdf826",
  } },
  { id: "forest", name: "settingsPage.themes.forest", base: "dark", builtin: true, tokens: {
    bg: "#0d1410", "bg-chrome": "#101a14", surface: "#142019", "surface-2": "#18261e", hover: "#1e2f25", active: "#25392d",
    border: "#213328", "border-strong": "#2e4537", text: "#e4efe7", "text-2": "#a2b9a9", "text-3": "#809988",
    accent: "#4ade80", "accent-hover": "#6ee39a", "accent-fg": "#052e12", "accent-text": "#86efac", "accent-soft": "#4ade8026",
  } },
  { id: "paper", name: "settingsPage.themes.paper", base: "light", builtin: true, tokens: {
    bg: "#f6f1e7", "bg-chrome": "#efe8da", surface: "#fffdf8", "surface-2": "#f8f3e9", hover: "#ede5d5", active: "#e5dbc7",
    border: "#e3d9c6", "border-strong": "#d0c3aa", text: "#2b2418", "text-2": "#62574a", "text-3": "#6e6455",
    accent: "#b4532a", "accent-hover": "#9c4421", "accent-fg": "#ffffff", "accent-text": "#a14a24", "accent-soft": "#b4532a1a",
  } },
  { id: "contrast", name: "settingsPage.themes.contrast", base: "dark", builtin: true, tokens: {
    bg: "#000000", "bg-chrome": "#000000", surface: "#0a0a0a", "surface-2": "#111111", hover: "#1f1f1f", active: "#2a2a2a",
    border: "#5c5c5c", "border-strong": "#8a8a8a", text: "#ffffff", "text-2": "#e0e0e0", "text-3": "#b0b0b0",
    accent: "#ffd60a", "accent-hover": "#ffe14d", "accent-fg": "#000000", "accent-text": "#ffd60a", "accent-soft": "#ffd60a33",
  } },
];

/** What a theme's card shows; dark and light have no tokens of their own, so their colors are style.css's. */
const BASE_SWATCH: Record<ThemeBase, { bg: string; surface: string; text: string; accent: string }> = {
  dark: { bg: "#0e1014", surface: "#16191e", text: "#e6e9ee", accent: "#7465ee" },
  light: { bg: "#f7f8fa", surface: "#ffffff", text: "#1a1e24", accent: "#5a49d6" },
};
export const swatch = (theme: ThemeDef) => {
  const base = BASE_SWATCH[theme.base];
  return { bg: theme.tokens.bg ?? base.bg, surface: theme.tokens.surface ?? base.surface, text: theme.tokens.text ?? base.text, accent: theme.tokens.accent ?? base.accent };
};

export const fromSaved = (theme: SavedTheme): ThemeDef => ({ id: theme.id, name: theme.name, base: theme.base, tokens: theme.tokens, background: theme.background, widget_css: theme.widget_css, icons: theme.icons, zone_css: theme.zone_css, rev: theme.updated_at });

const APPLIED_KEY = "odx.theme.applied";
/** The theme last applied, for the first frame and for windows that start before the vault is open. */
export const cachedTheme = () => readPref(APPLIED_KEY, (raw): ThemeDef | undefined => {
  const def: unknown = JSON.parse(raw);
  const ok = typeof def === "object" && def !== null && typeof (def as ThemeDef).id === "string"
    && ((def as ThemeDef).base === "dark" || (def as ThemeDef).base === "light") && typeof (def as ThemeDef).tokens === "object";
  return ok ? def as ThemeDef : undefined;
}, undefined);

/** The theme a preference stands for: "system", a built-in id or a saved theme's id. `saved` is null until the vault
 * answers; a saved theme then comes from the cache, and one no longer saved falls back to the system theme. */
export function resolveTheme(pref: string, saved: SavedTheme[] | null, systemLight: boolean): ThemeDef {
  const system = BUILTIN_THEMES[systemLight ? 1 : 0];
  if (pref === "system") return system;
  const builtin = BUILTIN_THEMES.find((theme) => theme.id === pref);
  if (builtin) return builtin;
  const found = saved?.find((theme) => theme.id === pref);
  if (found) return fromSaved(found);
  const cached = saved === null ? cachedTheme() : undefined;
  return cached?.id === pref ? cached : system;
}

const BACKGROUND_VARS = ["--odx-bg-image", "--odx-bg-size", "--odx-bg-position", "--odx-bg-repeat", "--odx-bg-opacity", "--odx-bg-blur", "--odx-bg-duration"];
let applied: string[] = [];

/** Puts `theme` on <html>: data-theme is its base (what CSS and charts branch on), tokens and background are inline
 * custom properties; whatever the previous theme set is removed first. */
export function applyTheme(theme: ThemeDef, root: HTMLElement = document.documentElement) {
  const style = root.style;
  for (const name of [...applied, ...BACKGROUND_VARS]) style.removeProperty(name);
  applied = [];
  for (const [token, value] of Object.entries(theme.tokens)) {
    const name = `--${token}`;
    // setProperty takes one value: an invalid one is dropped, it cannot add declarations.
    style.setProperty(name, value);
    applied.push(name);
  }
  const background = theme.background;
  if (background?.image) {
    style.setProperty("--odx-bg-image", background.image);
    if (background.size) style.setProperty("--odx-bg-size", background.size);
    if (background.position) style.setProperty("--odx-bg-position", background.position);
    if (background.repeat) style.setProperty("--odx-bg-repeat", background.repeat);
    style.setProperty("--odx-bg-opacity", String(background.opacity));
    style.setProperty("--odx-bg-blur", `${background.blur}px`);
    style.setProperty("--odx-bg-duration", `${background.duration}s`);
    root.dataset.odxBg = background.animation;
  } else delete root.dataset.odxBg;
  const sheetId = "odx-theme-widget-css";
  let sheet = root.ownerDocument.getElementById(sheetId);
  if (!sheet) {
    sheet = root.ownerDocument.createElement("style");
    sheet.id = sheetId;
    root.ownerDocument.head.append(sheet);
  }
  sheet.textContent = [
    theme.widget_css ? scopeCss(theme.widget_css, "[data-odx-widget]", "odx-tw-") : "",
    ...Object.entries(theme.zone_css ?? {}).filter(([zone]) => /^[a-z]+$/.test(zone))
      .map(([zone, css]) => scopeCss(css, `[data-odx-zone="${zone}"]`, `odx-tz-${zone}-`)),
  ].filter(Boolean).join("\n");
  setThemeIcons(theme.icons);
  root.dataset.theme = theme.base;
  style.colorScheme = theme.base;
  root.dataset.odxTheme = `${theme.id}@${theme.rev ?? ""}`;
  writePref(APPLIED_KEY, JSON.stringify(theme));
}

export type BundleTheme = Omit<ThemeDraft, "id">;
/** What is shared of a saved theme, in its own file or in a team bundle; `parseTheme` reads it back. */
export const bundleTheme = (theme: SavedTheme): BundleTheme => ({ name: theme.name, base: theme.base, tokens: theme.tokens, background: theme.background ?? null, widget_css: theme.widget_css ?? null, icons: theme.icons ?? {}, zone_css: theme.zone_css ?? {} });
const textMap = (raw: unknown) => Object.fromEntries(Object.entries(raw && typeof raw === "object" ? raw : {}).filter(([, v]) => typeof v === "string")) as Record<string, string>;
/** Shape only: the core validates tokens, images and CSS again on save. */
export const parseTheme = (raw: Record<string, unknown>): BundleTheme => ({
  name: typeof raw.name === "string" ? raw.name.trim() : "",
  base: raw.base === "light" ? "light" : "dark",
  tokens: textMap(raw.tokens),
  background: raw.background && typeof raw.background === "object" ? raw.background as ThemeBackground : null,
  widget_css: typeof raw.widget_css === "string" ? raw.widget_css : null,
  icons: textMap(raw.icons),
  zone_css: textMap(raw.zone_css),
});

/** A saved theme as a file to share; `themeFromFile` reads it back as a draft. */
export const themeFile = (theme: SavedTheme) => JSON.stringify({ odx: "theme", version: 1, ...bundleTheme(theme) }, null, 2);
export function themeFromFile(data: unknown): ThemeDraft | null {
  const file = data as Record<string, unknown> | null;
  if (!file || file.odx !== "theme" || typeof file.name !== "string" || (file.base !== "dark" && file.base !== "light")) return null;
  const draft = parseTheme(file);
  // Values of the wrong type go to the core as they are, so the import fails instead of losing part of the theme.
  const map = (raw: unknown) => (raw && typeof raw === "object" ? raw : {}) as Record<string, string>;
  return { id: null, ...draft, tokens: (file.tokens ?? {}) as Record<string, string>, background: (file.background ?? null) as ThemeBackground | null, icons: map(file.icons), zone_css: map(file.zone_css) };
}
