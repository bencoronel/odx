import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { BUILTIN_THEMES as CORE_THEMES } from "./bindings/limits";
import { BUILTIN_THEMES, applyTheme, cachedTheme, resolveTheme, themeFile, themeFromFile, type SavedTheme } from "./themes";

const saved: SavedTheme = {
  id: "t1", name: "Sunset", base: "light", tokens: { accent: "#ff7a59", "font-sans": "\"Fira Sans\", system-ui" },
  background: { image: "linear-gradient(#fff, #fec)", opacity: 0.5, blur: 4, animation: "drift", duration: 20 },
  zone_css: { sidebar: ":scope { color: red }" },
  author: "Claude", updated_at: "2026-12-03T10:00:00Z",
};

afterEach(() => { applyTheme(BUILTIN_THEMES[0]); localStorage.clear(); });

describe("themes", () => {
  it("has every theme the core accepts; system picks one of them", () => {
    expect(["system", ...BUILTIN_THEMES.map((theme) => theme.id)]).toEqual([...CORE_THEMES]);
  });

  it("resolves system, built-in, saved and missing themes", () => {
    expect(resolveTheme("system", [], false).id).toBe("dark");
    expect(resolveTheme("system", [], true).id).toBe("light");
    expect(resolveTheme("ocean", [], true).id).toBe("ocean");
    expect(resolveTheme("t1", [saved], false)).toMatchObject({ id: "t1", base: "light", rev: saved.updated_at });
    // Deleted: the system theme, not a stale copy.
    expect(resolveTheme("t1", [], false).id).toBe("dark");
  });

  it("applies tokens and the background on <html>, and clears them for the next theme", () => {
    const root = document.documentElement;
    applyTheme(resolveTheme("t1", [saved], false));
    expect(root.dataset.theme).toBe("light");
    expect(root.style.getPropertyValue("--accent")).toBe("#ff7a59");
    expect(root.style.getPropertyValue("--odx-bg-opacity")).toBe("0.5");
    expect(root.dataset.odxBg).toBe("drift");
    expect(root.dataset.odxTheme).toBe(`t1@${saved.updated_at}`);
    // Zone CSS reaches only its area.
    expect(document.getElementById("odx-theme-widget-css")?.textContent).toMatch(/^\[data-odx-zone="sidebar"\] \{ color: red; \}$/);
    // Before the vault answers, a saved theme comes from what was applied last.
    expect(resolveTheme("t1", null, false).id).toBe("t1");
    expect(cachedTheme()?.tokens.accent).toBe("#ff7a59");
    applyTheme(BUILTIN_THEMES[0]);
    expect(root.dataset.theme).toBe("dark");
    expect(root.style.getPropertyValue("--accent")).toBe("");
    expect(root.style.getPropertyValue("--odx-bg-image")).toBe("");
    expect(root.dataset.odxBg).toBeUndefined();
    expect(document.getElementById("odx-theme-widget-css")?.textContent).toBe("");
  });

  it("reads only theme files back", () => {
    expect(themeFromFile({ odx: "theme", name: "X", base: "light", tokens: { bg: "#fff" } })).toMatchObject({ id: null, name: "X", base: "light" });
    const { id: _id, author: _author, updated_at: _updated, ...shared } = saved;
    expect(themeFromFile(JSON.parse(themeFile(saved)))).toEqual({ id: null, widget_css: null, icons: {}, ...shared });
    expect(themeFromFile({ odx: "plugin", name: "X", base: "light" })).toBeNull();
    expect(themeFromFile({ odx: "theme", name: "X", base: "sepia" })).toBeNull();
    expect(themeFromFile(null)).toBeNull();
    // Left for the core to refuse, not dropped in silence.
    expect(themeFromFile({ odx: "theme", name: "X", base: "light", tokens: { radius: 8 }, background: "#fff" })).toMatchObject({ tokens: { radius: 8 }, background: "#fff" });
  });
});

const luminance = (hex: string) => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => { const [low, high] = [luminance(a), luminance(b)].sort((x, y) => x - y); return (high + 0.05) / (low + 0.05); };

it("keeps the faintest text readable (4.5:1) on every background of the built-in themes", () => {
  const css = readFileSync(join(import.meta.dirname, "style.css"), "utf8");
  const block = (start: string) => Object.fromEntries([...css.slice(css.indexOf(start)).split("}")[0].matchAll(/--([\w-]+): (#[0-9a-f]{6});/g)].map((m) => [m[1], m[2]]));
  const base: Record<string, Record<string, string>> = { dark: block("\n:root {"), light: block(':root[data-theme="light"] {') };
  for (const theme of BUILTIN_THEMES) {
    const tokens = { ...base[theme.base], ...theme.tokens } as Record<string, string>;
    for (const bg of ["bg", "bg-chrome", "surface", "surface-2", "hover"]) expect(contrast(tokens["text-3"], tokens[bg]), `${theme.id} on ${bg}`).toBeGreaterThanOrEqual(4.5);
  }
});
