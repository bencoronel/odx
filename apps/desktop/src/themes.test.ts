import { afterEach, describe, expect, it } from "vitest";
import { BUILTIN_THEMES, applyTheme, cachedTheme, resolveTheme, themeFromFile, type SavedTheme } from "./themes";

const saved: SavedTheme = {
  id: "t1", name: "Sunset", base: "light", tokens: { accent: "#ff7a59", "font-sans": "\"Fira Sans\", system-ui" },
  background: { image: "linear-gradient(#fff, #fec)", opacity: 0.5, blur: 4, animation: "drift", duration: 20 },
  zone_css: { sidebar: ":scope { color: red }" },
  author: "Claude", updated_at: "2026-12-03T10:00:00Z",
};

afterEach(() => { applyTheme(BUILTIN_THEMES[0]); localStorage.clear(); });

describe("themes", () => {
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
    expect(themeFromFile({ odx: "plugin", name: "X", base: "light" })).toBeNull();
    expect(themeFromFile({ odx: "theme", name: "X", base: "sepia" })).toBeNull();
    expect(themeFromFile(null)).toBeNull();
  });
});
