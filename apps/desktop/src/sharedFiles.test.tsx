// Themes, plugins and team bundles exported from one real vault and imported into another, through the app's own buttons.
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { PluginsPanel, ThemePicker } from "./Extensions";
import { ipc, type Dashboard, type Environment, type Plugin, type Rule, type Theme } from "./ipc";
import { readPendingBundleRelinksRaw } from "./prefs";
import TeamBundlePanel from "./TeamBundlePanel";

vi.mock("./ipc", () => ({ ipc: {} }));

let dir: string;
let exported: string;
const vault = (name: string) => <T,>(call: string, arg: unknown = null): T => JSON.parse(execFileSync("cargo",
  ["run", "--quiet", "--locked", "--manifest-path", "../../Cargo.toml", "-p", "odx-core", "--example", "rule_contract", "--", join(dir, `${name}.sqlite3`)],
  { input: JSON.stringify(call === "rules" ? { op: "list" } : call === "save_rule" ? { op: "save", draft: arg } : { op: "call", name: call, arg }), encoding: "utf8" })) as T;
type Vault = ReturnType<typeof vault>;

/** The app as it is with this vault open. */
const open = (db: Vault) => Object.assign(ipc, {
  environments: async () => db("environments"), themes: async () => db("themes"), saveTheme: async (draft: unknown) => db("save_theme", draft),
  plugins: async () => db("plugins"), savePlugin: async (draft: unknown) => db("save_plugin", draft),
  pluginEvents: async () => ({ queued: 0, routes: [] }),
  dashboards: async () => db("dashboards"), saveDashboard: async (draft: unknown) => db("save_dashboard", draft),
  views: async () => db("views"), rules: async () => db("rules"), saveRule: async (draft: unknown) => db("save_rule", draft),
  tagColors: async () => ({}), setTagColor: async () => undefined,
  proxies: async () => ({ proxies: [], default: null }), environmentProxy: async () => ({ mode: "inherit", id: null }),
  shellExport: async (_name: string, content: string) => { exported = content; return "/tmp/file.json"; },
});
const environment = (name: string, database: string) => ({ name, url: "https://erp.example.test", database, login: "someone", protocol: "json2", context: {}, secret: "not-exported" });
const pick = async (text: string) => {
  const input = document.querySelector<HTMLInputElement>("input[type=file]")!;
  fireEvent.change(input, { target: { files: [new File([text], "shared.json", { type: "application/json" })] } });
};

/** The complete examples of the plugin guide: every kind of contribution there is. */
const guide = () => [...readFileSync("../../docs/plugins.md", "utf8").matchAll(/```json\n([\s\S]*?)```/g)]
  .map((match) => JSON.parse(match[1]!) as Record<string, unknown>).filter((plugin) => typeof plugin.name === "string");
const theme = {
  name: "Ámbar 2", base: "light", tokens: { "--accent": "#b45309" }, widget_css: ".x{color:red}", icons: { home: "M4 4h16v16H4z" }, zone_css: { sidebar: "a{opacity:.9}" },
  background: { image: "linear-gradient(135deg, #fff 50%, #eee 50%)", opacity: 0.5, blur: 2, animation: "none", duration: 20 },
};
const withoutLocal = <T extends object>(item: T) => {
  const { id: _i, updated_at: _u, created_at: _c, author: _a, enabled: _e, code_updates: _n, ...rest } = item as Record<string, unknown>;
  return rest;
};

beforeEach(() => { dir = mkdtempSync(join(tmpdir(), "odx-shared-")); exported = ""; localStorage.clear(); });
afterEach(() => { cleanup(); rmSync(dir, { recursive: true, force: true }); });

it("brings a theme file back exactly as it was", async () => {
  const [from, to] = [vault("from"), vault("to")];
  const original = from<Theme>("save_theme", theme);
  open(from);
  render(<ThemePicker theme="system" change={vi.fn()} saved={[original]} reload={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Export.*Ámbar/ }));
  await waitFor(() => expect(exported).not.toBe(""));
  open(to);
  await pick(exported);
  await screen.findByRole("status");
  expect(withoutLocal(to<Theme[]>("themes")[0]!)).toEqual(withoutLocal(original));
}, 120_000);

it("brings every plugin of the guide back exactly as it was, turned off", async () => {
  const [from, to] = [vault("from"), vault("to")];
  open(from);
  // The environments the guide names; each vault has its own.
  const both = ["Production", "Staging"].map((name) => [from, to].map((db) => db<Environment>("save_environment", environment(name, name)).id));
  const originals = guide().map((plugin) => from<Plugin>("save_plugin", plugin));
  expect(originals.length).toBeGreaterThan(6);
  for (const plugin of originals) {
    open(from);
    exported = "";
    render(<PluginsPanel plugins={[plugin]} reload={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: `Export ${plugin.name}` }));
    await waitFor(() => expect(exported).not.toBe(""));
    open(to);
    await pick(exported);
    await waitFor(() => expect(screen.queryByRole("status") ?? screen.queryByRole("alert")).not.toBeNull());
    expect(screen.queryByRole("alert")?.textContent).toBeUndefined();
    cleanup();
  }
  const saved = to<Plugin[]>("plugins");
  for (const plugin of originals) {
    const copy = saved.find((item) => item.name === plugin.name)!;
    expect(withoutLocal(copy)).toEqual(JSON.parse(both.reduce((text, [there, here]) => text.replaceAll(there!, here!), JSON.stringify(withoutLocal(plugin)))));
    expect(copy.enabled).toBe(false);
  }
}, 240_000);

it("moves a whole team bundle to another vault", async () => {
  const [from, to] = [vault("from"), vault("to")];
  const [pro, dev] = [from<Environment>("save_environment", environment("Pro", "pro")), from<Environment>("save_environment", environment("Dev", "dev"))];
  from("save_theme", theme);
  const page = from<Plugin>("save_plugin", { name: "Panel", html: "<p>panel</p>", permissions: ["odoo:read"], models: ["res.partner"], placements: ["widget"], environments: [pro.id] });
  const safety = from<Plugin>("save_plugin", guide().find((plugin) => Array.isArray(plugin.rule_packs)));
  from("enable_plugin", { id: safety.id });
  from("enable_rule_pack", { plugin: safety.id, pack: safety.rule_packs![0]!.id });
  const rule = { scope: { kind: "global" }, environment_id: "", model: "res.partner", method: "write", kind: "method", context: {}, max_records: 5 };
  from("save_rule", { ...rule, action: "approve", name: "Lasting" });
  from("save_rule", { ...rule, action: "approve", name: "For an hour", expires_at: new Date(Date.now() + 3_600_000).toISOString() });
  from("save_rule", { ...rule, action: "approve", name: "Only in Spanish", context: { lang: "es_ES" } });
  from("save_rule", { ...rule, action: "block", name: "Never", method: "all", operations: ["delete"], model_selector: { kind: "exact", value: "res.partner" }, max_records: 0 });
  from("save_dashboard", {
    name: "Ventas", description: "Todo", monitor_widget_id: "t", tags: ["mes"], pages: [{ id: "p1", title: "Uno" }],
    params: [{ id: "who", label: "Quién", kind: "record", model: "res.users", environment_id: pro.id }, { id: "month", label: "Mes", kind: "month" }],
    widgets: [
      { id: "k", title: "Clientes", environment_ids: [pro.id, dev.id], spec: { kind: "kpi", model: "res.partner" } },
      { id: "t", title: "Tabla", environment_ids: [dev.id], spec: { kind: "table", model: "res.partner", fields: ["name"], totals: true } },
      { id: "a", title: "Panel", environment_ids: [pro.id, dev.id], spec: { kind: "artifact", html: "", plugin: page.id, height: 300, allowed_models: ["res.partner"],
        datasets: [{ name: "d", model: "res.partner", fields: ["name"], environment_id: dev.id }] } },
    ],
  });
  open(from);
  render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(exported).not.toBe(""));
  expect(exported).not.toMatch(/someone|not-exported/);
  cleanup();

  // Only one of the two environments exists here, under another id.
  const local = to<Environment>("save_environment", environment("Pro", "pro"));
  open(to);
  render(<TeamBundlePanel />);
  await pick(exported);
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  await waitFor(() => expect(screen.queryByText(/^Imported /) ?? screen.queryByRole("alert")).not.toBeNull(), { timeout: 60_000 });
  expect(screen.queryByRole("alert")?.textContent).toBeUndefined();

  expect(to<Theme[]>("themes").map((item) => item.name)).toEqual(["Ámbar 2"]);
  const plugins = to<Plugin[]>("plugins");
  expect(plugins.map((item) => [item.name, item.enabled]).sort()).toEqual([["Example Safety Rules", false], ["Panel", false]]);
  // A temporary approval, one tied to a context and a plugin's own rules do not become lasting rules of the other person.
  expect(to<Rule[]>("rules").map((item) => item.name).sort()).toEqual(["Lasting", "Never"]);
  const [dashboard] = to<Dashboard[]>("dashboards");
  expect(dashboard!.widgets.map((widget) => widget.environment_ids)).toEqual([[local.id], [], [local.id]]);
  expect(dashboard!.widgets[2]!.spec).toEqual(expect.objectContaining({ plugin: plugins.find((item) => item.name === "Panel")!.id }));
  expect(dashboard!.monitor_widget_id).toBe("t");
  expect(dashboard!.params[0]).toEqual(expect.objectContaining({ environment_id: local.id }));

  // What named the other one waits for it.
  expect((readPendingBundleRelinksRaw() as { widgetId: string; datasetName?: string }[]).map((item) => [item.widgetId, item.datasetName])).toEqual([["k", undefined], ["t", undefined], ["a", undefined], ["a", "d"]]);
}, 240_000);
