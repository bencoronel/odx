import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import TeamBundlePanel from "./TeamBundlePanel";
import { bundlePlugin, parsePlugins, relinkPluginWidgets } from "./pluginBundle";
import { ipc } from "./ipc";
import { readPendingBundleRelinksRaw } from "./prefs";
import { envFixture, packRule, pluginFixture } from "./test/fixtures";

vi.mock("./ipc", () => ({
  ipc: {
    environments: vi.fn(),
    saveEnvironment: vi.fn(),
    checkDraft: vi.fn(),
    proxies: vi.fn(),
    saveEnvironmentProxy: vi.fn().mockResolvedValue(undefined),
    setTags: vi.fn().mockResolvedValue({}),
    setNotes: vi.fn().mockResolvedValue({}),
    setOrganization: vi.fn().mockResolvedValue({}),
    views: vi.fn(),
    dashboards: vi.fn(),
    saveDashboard: vi.fn().mockResolvedValue({}),
    rules: vi.fn(),
    tagColors: vi.fn(),
    setTagColor: vi.fn().mockResolvedValue(undefined),
    saveView: vi.fn().mockResolvedValue({}),
    saveRule: vi.fn().mockResolvedValue({}),
    shellExport: vi.fn().mockResolvedValue("/tmp/odx-team-bundle.json"),
    themes: vi.fn().mockResolvedValue([]),
    plugins: vi.fn().mockResolvedValue([]),
    savePlugin: vi.fn(),
  },
}));

beforeEach(() => {
  localStorage.clear();
  vi.mocked(ipc.environments).mockResolvedValue([
    envFixture({ id: "e1", name: "Acme Pro", url: "https://erp.acme.es", database: "acme_prod", login: "secret-admin@acme.es", project: "Acme", stage: "pro", tags: ["erp"], notes: "Ask before deleting" }),
  ]);
  vi.mocked(ipc.saveEnvironment).mockReset().mockImplementation(async (draft) => envFixture({ id: `new-${draft.name}`, name: draft.name, url: draft.url, database: draft.database, login: draft.login }));
  vi.mocked(ipc.checkDraft).mockReset().mockResolvedValue({ environment_id: "", status: "ok", server_version: "18.0", latency_ms: 42, error: null, http_status: 200, network_error: null });
  vi.mocked(ipc.proxies).mockReset().mockResolvedValue({
    default: null,
    proxies: [{ id: "px-1", name: "Corp VPN", url: "http://proxy.corp:8080", username: "", password: "", environments: 0 }],
  });
  vi.mocked(ipc.saveEnvironmentProxy).mockClear();
  vi.mocked(ipc.setTags).mockClear();
  vi.mocked(ipc.setOrganization).mockClear();
  vi.mocked(ipc.saveDashboard).mockClear();
  vi.mocked(ipc.saveRule).mockClear();
  vi.mocked(ipc.views).mockResolvedValue([
    { id: "v1", name: "Failed emails", description: "", model: "mail.mail", domain: [["state", "=", "exception"]], fields: ["id", "subject"], order: "date desc", limit: 50, created_at: "", updated_at: "" },
  ]);
  vi.mocked(ipc.dashboards).mockResolvedValue([]);
  vi.mocked(ipc.rules).mockResolvedValue([]);
  vi.mocked(ipc.tagColors).mockResolvedValue({ erp: "#14b8a6" });
  vi.mocked(ipc.shellExport).mockClear();
});
afterEach(cleanup);

it("exports a team bundle with zero users or API keys", async () => {
  render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(ipc.shellExport).toHaveBeenCalledOnce());
  const [, rawJson] = vi.mocked(ipc.shellExport).mock.calls[0];
  expect(rawJson).not.toContain("secret-admin@acme.es");
  expect(rawJson).not.toContain("\"login\"");
  expect(rawJson).not.toContain("\"secret\"");
  const parsed = JSON.parse(rawJson);
  expect(parsed.version).toBe(1);
  expect(parsed.environments).toEqual([
    { name: "Acme Pro", url: "https://erp.acme.es", database: "acme_prod", protocol: "legacy_jsonrpc", project: "Acme", stage: "pro", tags: ["erp"], notes: "Ask before deleting" },
  ]);
  expect(parsed.views).toHaveLength(1);
  expect(parsed.tag_colors).toEqual({ erp: "#14b8a6" });
});

it("exports dashboards without local environment ids and previews their artifacts on import", async () => {
  vi.mocked(ipc.dashboards).mockResolvedValue([{
    id: "d1", name: "Ops", description: "", tags: [], pages: [], created_at: "", updated_at: "",
    params: [{ id: "who", label: "Who", kind: "record", model: "res.users", environment_id: "e1", domain: [], multiple: false }],
    widgets: [{
      id: "a", title: "A", description: "", col_span: 12, environment_ids: ["e1"],
      spec: { kind: "artifact", html: "<b>x</b>", height: 200, datasets: [{ name: "p", kind: "search_count", model: "res.partner", domain: [], fields: [], groupby: [], limit: 1, environment_id: "e1" }] },
    }],
  }]);
  render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(ipc.shellExport).toHaveBeenCalledOnce());
  const rawJson = vi.mocked(ipc.shellExport).mock.calls[0][1];
  expect(rawJson).not.toContain("e1");

  const file = new File([rawJson], "bundle.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(rawJson) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
  expect(await screen.findByLabelText("1 dashboards")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("1 widgets run custom code");
});

it("lets users enter credentials per pending environment, save some now, and keep the rest persisted for later", async () => {
  const onEnvironmentSaved = vi.fn();
  const bundleJson = JSON.stringify({
    version: 1,
    exported_at: "2026-12-03T10:00:00Z",
    environments: [
      { name: "Beta Test", url: "https://beta.example.com", database: "beta_db", protocol: "auto", project: "Beta", stage: "test", tags: ["qa"] },
      { name: "Gamma Pro", url: "https://gamma.example.com", database: "gamma_db", protocol: "json2", project: "Gamma", stage: "pro", tags: [] },
    ],
    views: [],
    global_rules: [],
    snippets: [],
    tag_colors: {},
  });

  const { unmount } = render(<TeamBundlePanel onEnvironmentSaved={onEnvironmentSaved} />);
  const file = new File([bundleJson], "team.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(bundleJson) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));

  expect(await screen.findByText("Beta Test")).toBeTruthy();
  expect(screen.getByText("Gamma Pro")).toBeTruthy();

  // Open Quick fill and apply one corporate email to all empty pending rows.
  fireEvent.click(screen.getByRole("button", { name: "Quick fill" }));
  fireEvent.change(screen.getByLabelText("Your email for all empty rows…"), { target: { value: "user@acme.es" } });
  fireEvent.click(screen.getByRole("button", { name: "Apply to empty" }));

  // Fill API key only for Beta Test and leave Gamma Pro for later.
  fireEvent.change(screen.getByLabelText("Beta Test — API key or password"), { target: { value: "super-secret-key" } });
  fireEvent.click(screen.getByRole("button", { name: "Save configured (1)" }));

  await waitFor(() => expect(ipc.saveEnvironment).toHaveBeenCalledOnce());
  expect(ipc.saveEnvironment).toHaveBeenCalledWith({
    name: "Beta Test",
    url: "https://beta.example.com",
    database: "beta_db",
    login: "user@acme.es",
    secret: "super-secret-key",
    protocol: "auto",
    context: {},
  });
  expect(ipc.setTags).toHaveBeenCalledWith("new-Beta Test", ["qa"]);
  expect(ipc.setOrganization).toHaveBeenCalledWith("new-Beta Test", "Beta", "test");
  expect(onEnvironmentSaved).toHaveBeenCalledOnce();

  // Gamma Pro remains pending, and no secrets are stored in localStorage.
  expect(screen.queryByText("Beta Test")).toBeNull();
  expect(screen.getByText("Gamma Pro")).toBeTruthy();
  const storedRaw = localStorage.getItem("odx.bundle.pendingEnvs") ?? "";
  expect(storedRaw).toContain("Gamma Pro");
  expect(storedRaw).not.toContain("Beta Test");
  expect(storedRaw).not.toContain("super-secret-key");
  expect(storedRaw).not.toContain("user@acme.es");

  // Remounting later still shows Gamma Pro waiting to be configured.
  unmount();
  render(<TeamBundlePanel onEnvironmentSaved={onEnvironmentSaved} />);
  expect(await screen.findByText("Gamma Pro")).toBeTruthy();
});

it("deduplicates global rules, auto-relinks dashboards by url|database, and tests pending env connection", async () => {
  const existingRule = {
    id: "r1",
    action: "deny",
    scope: { kind: "global" },
    name: "Block unlink",
    model_selector: null,
    operations: [],
    field_selectors: [],
    model: "account.move",
    method: "unlink",
    kind: "method",
    values: null,
    context: {},
    max_records: null,
  };
  vi.mocked(ipc.rules).mockResolvedValue([existingRule as never]);

  const bundleJson = JSON.stringify({
    version: 1,
    exported_at: "2026-12-03T10:00:00Z",
    environments: [
      { name: "Acme Pro", url: "https://erp.acme.es", database: "acme_prod", protocol: "auto", project: "Acme", stage: "pro", tags: [] },
      { name: "Beta Test", url: "https://beta.example.com", database: "beta_db", protocol: "auto", project: "Beta", stage: "test", tags: [] },
    ],
    dashboards: [{
      name: "Sales Ops",
      description: "",
      tags: [],
      pages: [],
      params: [{ id: "who", label: "Who", kind: "record", model: "res.users", environment_id: "", domain: [], multiple: false }],
      widgets: [{
        id: "w1",
        title: "Invoices",
        description: "",
        col_span: 6,
        environment_ids: [],
        spec: { kind: "kpi", model: "account.move", domain: [], aggregate: "count", format: "number", suffix: "" },
      }],
      environment_refs: { w1: ["https://erp.acme.es|acme_prod"] },
      param_env_refs: { who: "https://erp.acme.es|acme_prod" },
    }],
    views: [],
    global_rules: [
      { action: "deny", scope: { kind: "global" }, name: "Block unlink", model_selector: null, operations: [], field_selectors: [], model: "account.move", method: "unlink", kind: "method", values: null, context: {}, max_records: null },
      { action: "deny", scope: { kind: "global" }, name: "Block write", model_selector: null, operations: [], field_selectors: [], model: "account.move", method: "write", kind: "method", values: null, context: {}, max_records: null },
    ],
    snippets: [],
    tag_colors: {},
  });

  render(<TeamBundlePanel />);
  const file = new File([bundleJson], "team.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(bundleJson) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));

  // Only the non-duplicate rule is saved.
  await waitFor(() => expect(ipc.saveRule).toHaveBeenCalledOnce());
  expect(vi.mocked(ipc.saveRule).mock.calls[0][0].method).toBe("write");

  // Dashboard widget & record param auto-relinked to local env e1 ("https://erp.acme.es|acme_prod").
  expect(ipc.saveDashboard).toHaveBeenCalledOnce();
  const savedDash = vi.mocked(ipc.saveDashboard).mock.calls[0][0];
  expect(savedDash.widgets[0].environment_ids).toEqual(["e1"]);
  expect(savedDash.params[0].kind === "record" && savedDash.params[0].environment_id).toBe("e1");

  // Test connection and save with a selected proxy profile on Beta Test.
  expect(await screen.findByText("Beta Test")).toBeTruthy();
  const proxySelect = await screen.findByLabelText("Beta Test — Proxy");
  fireEvent.click(proxySelect);
  fireEvent.mouseDown(screen.getByRole("option", { name: "Corp VPN" }));
  fireEvent.change(screen.getByLabelText("Beta Test — Email or username"), { target: { value: "user@acme.es" } });
  fireEvent.change(screen.getByLabelText("Beta Test — API key or password"), { target: { value: "key-123" } });
  fireEvent.click(screen.getByRole("button", { name: "Test" }));
  expect(await screen.findByText(/Odoo 18\.0 · 42ms/)).toBeTruthy();
  expect(ipc.checkDraft).toHaveBeenCalledWith(expect.objectContaining({ name: "Beta Test" }), { mode: "profile", id: "px-1" });

  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(ipc.saveEnvironmentProxy).toHaveBeenCalledWith("new-Beta Test", { mode: "profile", id: "px-1" }));
});

it("keeps pending relinks whose dashboard was not found when an environment is configured", async () => {
  const widget = { id: "w1", title: "Invoices", description: "", col_span: 6, environment_ids: [], spec: { kind: "kpi", model: "account.move", domain: [], aggregate: "count", format: "number", suffix: "" } };
  const dash = (name: string) => ({ name, description: "", tags: [], pages: [], params: [], widgets: [widget], environment_refs: { w1: ["https://beta.example.com|beta_db"] } });
  const bundleJson = JSON.stringify({
    version: 1, exported_at: "2026-12-03T10:00:00Z", views: [], global_rules: [], snippets: [], tag_colors: {},
    environments: [{ name: "Beta Test", url: "https://beta.example.com", database: "beta_db", protocol: "auto", project: "Beta", stage: "test", tags: [] }],
    dashboards: [dash("Found"), dash("Missing")],
  });
  render(<TeamBundlePanel />);
  const file = new File([bundleJson], "team.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(bundleJson) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  await waitFor(() => expect(ipc.saveDashboard).toHaveBeenCalledTimes(2));
  expect(readPendingBundleRelinksRaw()).toHaveLength(2);

  // Only "Found" exists when Beta Test is configured.
  vi.mocked(ipc.dashboards).mockResolvedValue([{ ...dash("Found"), id: "d1", params: [], widgets: [widget], schedule: null, created_at: "", updated_at: "" } as never]);
  vi.mocked(ipc.saveDashboard).mockClear();
  fireEvent.change(await screen.findByLabelText("Beta Test — Email or username"), { target: { value: "user@acme.es" } });
  fireEvent.change(screen.getByLabelText("Beta Test — API key or password"), { target: { value: "key-123" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(ipc.saveDashboard).toHaveBeenCalledOnce());
  expect(vi.mocked(ipc.saveDashboard).mock.calls[0][0].widgets[0].environment_ids).toEqual(["new-Beta Test"]);
  await waitFor(() => expect(readPendingBundleRelinksRaw()).toEqual([expect.objectContaining({ dashboardName: "Missing" })]));
});

it("saves bundled plugin code as a copy when a local plugin of that name runs other code", async () => {
  const local = { id: "p-local", name: "Board", description: "", icon: "", html: "<p>mine</p>", permissions: [], models: [], placements: ["widget" as const], actions: [], hosts: [], enabled: true, code_updates: false, author: "me", updated_at: "" };
  vi.mocked(ipc.plugins).mockResolvedValue([local]);
  vi.mocked(ipc.savePlugin).mockImplementation(async (draft) => ({ ...local, ...draft, id: "p-new", enabled: false }));
  const bundleJson = JSON.stringify({
    version: 1, exported_at: "2026-12-03T10:00:00Z", environments: [], views: [], global_rules: [], snippets: [], tag_colors: {},
    plugins: [{ ref: "p-theirs", name: "Board", html: "<p>theirs</p>", placements: ["widget"] }],
    dashboards: [{ name: "Ops", description: "", tags: [], pages: [], params: [], environment_refs: {}, param_env_refs: {},
      widgets: [{ id: "w", title: "W", description: "", col_span: 12, environment_ids: [], spec: { kind: "artifact", html: "", height: 300, datasets: [], plugin: "p-theirs" } }] }],
  });
  render(<TeamBundlePanel />);
  const file = new File([bundleJson], "team.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(bundleJson) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  await waitFor(() => expect(ipc.saveDashboard).toHaveBeenCalledOnce());
    expect(vi.mocked(ipc.savePlugin).mock.calls[0][0]).toMatchObject({ id: null, name: "Board (2)", html: "<p>theirs</p>" });
  const spec = vi.mocked(ipc.saveDashboard).mock.calls[0][0].widgets[0].spec;
  expect(spec.kind === "artifact" && spec.plugin).toBe("p-new");
});

it("points imported widgets at the local copy of the plugins they name", () => {
  const plugin = { id: "p-there", name: "Board", description: "", icon: "", html: "<p/>", permissions: [], models: [], placements: ["widget" as const], actions: [], hosts: [], enabled: true, code_updates: false, author: "me", updated_at: "" };
  expect(bundlePlugin(plugin, new Map())).toMatchObject({ ref: "p-there", name: "Board", placements: ["widget"] });
  expect(bundlePlugin(plugin, new Map())).not.toHaveProperty("enabled");
  const widget = (id: string, plugin?: string) => ({ id, title: id, description: "", col_span: 12, environment_ids: [],
    spec: { kind: "artifact" as const, datasets: [], html: "", height: 300, ...(plugin ? { plugin } : {}) } });
  const out = relinkPluginWidgets([widget("a", "p-there"), widget("b", "p-unknown"), widget("c")], new Map([["p-there", "p-here"]]));
  expect(out.map((w) => w.spec.kind === "artifact" ? w.spec.plugin : null)).toEqual(["p-here", "p-unknown", undefined]);
});

it("round-trips declarative-only plugins with empty placements and html", () => {
  const plugin = { id: "p-only", name: "Guard", description: "", icon: "shield", html: "", permissions: ["rules" as const], models: [], placements: [], actions: [], hosts: [], tools: [], rule_packs: [{ id: "pack", name: "Pack", description: "", rules: [] }], enabled: true, code_updates: false, author: "me", updated_at: "" };
  const exported = bundlePlugin(plugin, new Map());
  expect(exported).toMatchObject({ ref: "p-only", html: "", placements: [] });
  const [parsed] = parsePlugins([exported]);
  expect(parsed).toMatchObject({ name: "Guard", html: "", placements: [], rule_packs: plugin.rule_packs });
});

it("round-trips table_view plugins and their table_views", () => {
  const plugin = { id: "p-table", name: "Table view", description: "", icon: "table", html: "<p>view</p>", permissions: ["odoo:read" as const], models: ["res.partner"], placements: ["table_view" as const], table_views: [{ model: "res.partner", label: "Contact cards" }], actions: [], hosts: [], enabled: true, code_updates: false, author: "me", updated_at: "" };
  const exported = bundlePlugin(plugin, new Map());
  expect(exported).toMatchObject({ ref: "p-table", placements: ["table_view"], table_views: plugin.table_views });
  const [parsed] = parsePlugins([exported]);
  expect(parsed).toMatchObject({ name: "Table view", html: "<p>view</p>", placements: ["table_view"], table_views: plugin.table_views });
});

function importBundle(plugins: object[]) {
  const text = JSON.stringify({ version: 1, exported_at: "2026-12-03T10:00:00Z", environments: [], views: [], dashboards: [], global_rules: [], snippets: [], tag_colors: {}, plugins });
  const file = new File([text], "team.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(text) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
}

it("shares plugins with their scopes as names and imports them onto this vault's environments", async () => {
  const context_rules = [{ id: "lang", model: "", method: "", set: { lang: "es_ES" }, unset: [], environments: ["e1"] }];
  const plugin = pluginFixture({ permissions: ["context_rules"], environments: ["e1"], context_rules });
  vi.mocked(ipc.plugins).mockResolvedValue([plugin]);
  vi.mocked(ipc.savePlugin).mockReset().mockImplementation(async (draft) => ({ ...plugin, ...draft, id: "p-new", enabled: false }));
  render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(ipc.shellExport).toHaveBeenCalledOnce());
  const [exported] = JSON.parse(vi.mocked(ipc.shellExport).mock.calls[0][1]).plugins;
  expect([exported.environments, exported.context_rules[0].environments]).toEqual([["Acme Pro"], ["Acme Pro"]]);
  // Another vault: same names, other ids.
  vi.mocked(ipc.plugins).mockResolvedValue([]);
  vi.mocked(ipc.environments).mockResolvedValue([envFixture({ id: "z9", name: "Acme Pro" })]);
  importBundle([exported, { ...exported, name: "Far", environments: ["Elsewhere"] }]);
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Far was left out: it is limited to Elsewhere, which you do not have here.");
  expect(vi.mocked(ipc.savePlugin).mock.calls.map(([draft]) => [draft.name, draft.environments, draft.context_rules?.[0].environments])).toEqual([["Helper", ["z9"], ["z9"]]]);
});

it("saves a plugin with other rules behind the same page as a copy, and skips one it already has", async () => {
  const page = pluginFixture({ html: "<p>same</p>", placements: ["page"], permissions: ["rules"], rule_packs: [{ id: "g", name: "Guard", description: "", rules: [packRule()] }] });
  vi.mocked(ipc.plugins).mockResolvedValue([page]);
  vi.mocked(ipc.savePlugin).mockReset().mockImplementation(async (draft) => ({ ...page, ...draft, id: "p-new", enabled: false }));
  render(<TeamBundlePanel />);
  importBundle([bundlePlugin(page, new Map()), bundlePlugin({ ...page, rule_packs: [{ id: "g", name: "Guard", description: "", rules: [packRule({ action: "approve", operations: ["write"], method: "write" })] }] }, new Map())]);
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  await waitFor(() => expect(ipc.savePlugin).toHaveBeenCalledOnce());
  expect(vi.mocked(ipc.savePlugin).mock.calls[0][0]).toMatchObject({ name: "Helper (2)", rule_packs: [{ rules: [{ action: "approve" }] }] });
});

it("says which part of an imported environment was not saved", async () => {
  vi.mocked(ipc.setTags).mockRejectedValueOnce({ code: "app.persistence" });
  const bundleJson = JSON.stringify({ version: 1, exported_at: "2026-12-03T10:00:00Z", views: [], global_rules: [], snippets: [], tag_colors: {},
    environments: [{ name: "Beta Test", url: "https://beta.example.com", database: "beta_db", protocol: "auto", tags: ["qa"], notes: "Ask first" }] });
  render(<TeamBundlePanel />);
  const file = new File([bundleJson], "team.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(bundleJson) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  await screen.findByText("Beta Test");
  fireEvent.change(screen.getByLabelText("Beta Test — Email or username"), { target: { value: "someone@example.test" } });
  fireEvent.change(screen.getByLabelText("Beta Test — API key or password"), { target: { value: "fictional-key" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/^Beta Test was only partly saved: ./);
  expect(ipc.setNotes).toHaveBeenCalledWith("new-Beta Test", "Ask first");
});

it("imports the rest of a bundle when one item is refused, and names it", async () => {
  vi.mocked(ipc.saveRule).mockResolvedValue({} as never);
  vi.mocked(ipc.saveDashboard).mockRejectedValueOnce({ code: "validation.dashboard.widget_invalid", params: {} });
  const { container } = render(<TeamBundlePanel />);
  const text = JSON.stringify({
    version: 1, dashboards: [{ name: "Broken", widgets: [] }, { name: "Fine", widgets: [] }],
    global_rules: [{ action: "block", scope: { kind: "global" }, name: "Never", method: "all", model: "", kind: "method", operations: ["delete"], context: {}, max_records: 0 }],
  });
  fireEvent.change(container.querySelector("input[type=file]")!, { target: { files: [new File([text], "b.json")] } });
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/^Broken was not imported: /);
  expect(vi.mocked(ipc.saveDashboard).mock.calls.map(([draft]) => draft.name)).toEqual(["Broken", "Fine"]);
  expect(ipc.saveRule).toHaveBeenCalledTimes(1);
});

it("keeps the monitored widget of a shared dashboard, and drops one that names no widget", async () => {
  const widget = { id: "w2", title: "Orders", description: "", col_span: 6, environment_ids: [], spec: { kind: "kpi" as const, model: "sale.order", domain: [], aggregate: { kind: "count" as const }, format: "number" as const, suffix: "" } };
  const dash = { id: "d1", name: "Kept", description: "", tags: [], pages: [], params: [], widgets: [{ ...widget, id: "w1" }, widget], monitor_widget_id: "w2", created_at: "", updated_at: "" };
  vi.mocked(ipc.dashboards).mockResolvedValue([dash, { ...dash, id: "d2", name: "Gone", monitor_widget_id: "other" }]);
  const { container } = render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(ipc.shellExport).toHaveBeenCalledOnce());
  vi.mocked(ipc.dashboards).mockResolvedValue([]);
  fireEvent.change(container.querySelector("input[type=file]")!, { target: { files: [new File([vi.mocked(ipc.shellExport).mock.calls[0][1]], "b.json")] } });
  fireEvent.click(await screen.findByRole("button", { name: "Import selected" }));
  await waitFor(() => expect(ipc.saveDashboard).toHaveBeenCalledTimes(2));
  expect(vi.mocked(ipc.saveDashboard).mock.calls.map(([draft]) => [draft.name, draft.monitor_widget_id])).toEqual([["Kept", "w2"], ["Gone", null]]);
});

it("does not export a bundle with a part missing", async () => {
  vi.mocked(ipc.dashboards).mockRejectedValue({ code: "vault.locked", params: {} });
  render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await screen.findByRole("alert");
  expect(ipc.shellExport).not.toHaveBeenCalled();
});
