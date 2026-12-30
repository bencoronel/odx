import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { PluginsPanel } from "./Extensions";
import { PermissionList } from "./PluginReview";
import { ipc, type Plugin } from "./ipc";
import { envNamed, packRule, pluginFixture } from "./test/fixtures";

vi.mock("./ipc", () => ({ ipc: { environments: vi.fn(), enablePlugin: vi.fn(), savePlugin: vi.fn(), shellExport: vi.fn(), pluginSecretNames: vi.fn().mockResolvedValue([]) } }));
beforeEach(() => {
  vi.mocked(ipc.environments).mockReset().mockResolvedValue([envNamed("e1", { name: "Acme Pro" })]);
  vi.mocked(ipc.enablePlugin).mockReset();
  vi.mocked(ipc.savePlugin).mockReset().mockImplementation(async (draft) => pluginFixture({ ...draft, id: "new" } as Partial<Plugin>));
  vi.mocked(ipc.shellExport).mockReset().mockResolvedValue("/tmp/plugin.json");
});
afterEach(cleanup);
const review = (plugin: Partial<Plugin>) => render(<PermissionList plugin={pluginFixture(plugin)} envNames={{ e1: "Acme Pro" }} open />).container;

it("lists what a plugin declares even when it asks for no permission", () => {
  const { textContent } = review({ links: [
    { id: "own", label: "Shell", icon: "", url: "{env.url}/shell" }, { id: "host", label: "Logs", icon: "", url: "https://logs.example.test/{env.name}", model: "res.partner" },
    { id: "trick", label: "Trick", icon: "", url: "https://{env.host}@evil.test/x" },
  ] });
  expect(textContent).toContain("Shell → the environment’s own server");
  expect(textContent).toContain("Logs (res.partner) → logs.example.test");
  // What comes before the @ is a user name, not the host.
  expect(textContent).toContain("Trick → evil.test");
});

it("spells out every rule of a pack and flags the ones that approve writes", () => {
  const { textContent } = review({ permissions: ["rules"], rule_packs: [{ id: "auto", name: "Autopilot", description: "Fewer questions", rules: [
    packRule({ name: "Keep partners", operations: ["delete"] }),
    packRule({ action: "approve", kind: "fields", method: "write", operations: ["write"], model_selector: { kind: "regex", pattern: "^sale\\." }, field_selectors: [{ kind: "exact", value: "note" }, { kind: "regex", pattern: "^x_" }], max_records: 20, context: { active_test: false } }),
  ] }] });
  expect(textContent).toContain("1 blocks");
  expect(textContent).toContain("1 approves writes without asking");
  expect(textContent).toContain("unlink res.partner");
  expect(textContent).toContain("Keep partners");
  expect(textContent).toContain("write /^sale\\./");
  expect(textContent).toContain("note, /^x_/");
  expect(textContent).toContain("20");
  expect(textContent).toContain("active_test");
  expect(screen.getByText("1 approves writes without asking").className).toContain("danger");
});

it("shows what context rules set and remove, and the text agents would read", () => {
  const { textContent } = review({
    permissions: ["context_rules", "mcp_context"],
    context_rules: [{ id: "lang", model: "", method: "write", set: { lang: "es_ES", tracking_disable: true }, unset: ["tz"], environments: ["e1"] }],
    resources: [{ slug: "guide", name: "Guide", description: "How we sell", mime_type: "text/markdown", content: "Always check stock first.", environments: ["e1"] }],
    prompts: [{ name: "daily", description: "Morning report", template: "Summarize {{day}}", arguments: [] }],
  });
  for (const text of ['lang = "es_ES"', "tracking_disable = true", "removes tz", "write All", "may change what Odoo does", "How we sell", "Always check stock first.", "Morning report", "Summarize {{day}}", "Environments: Acme Pro"]) expect(textContent).toContain(text);
});

it("names the hosts a sign-in flow opens, watches and calls", () => {
  const { textContent } = review({ permissions: ["credentials"], credential_flows: [{ id: "sign-in", label: "Sign-in", browser_profile: "ephemeral", apply: { target: "secret" }, steps: [
    { kind: "browser", url: "https://login.example.test/login", match_url: "https://relay.example.test/cb*", capture: { from: "query", name: "token" }, cancel_navigation: false },
    { kind: "http", method: "POST", url: "{env.url}/api/token", headers: {}, capture: {} },
  ] }] } as unknown as Partial<Plugin>);
  expect(textContent).toContain("Sign-in window opens and watches: login.example.test, relay.example.test");
  expect(textContent).toContain("Odx calls: the environment’s own server");
});

it("says what is left to do after turning a plugin on, one line per contribution", async () => {
  const plugin = pluginFixture({ enabled: false, permissions: ["rules"], rule_packs: [{ id: "g", name: "Guard", description: "", rules: [packRule()] }], environment_sources: [{ id: "cat", label: "Catalog", kind: "bridge" }] } as unknown as Partial<Plugin>);
  const { rerender } = render(<PluginsPanel plugins={[plugin]} reload={() => rerender(<PluginsPanel plugins={[{ ...plugin, enabled: true }]} reload={vi.fn()} />)} />);
  fireEvent.click(screen.getByRole("button", { name: "Review and turn on" }));
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Turn on" }));
  const next = await screen.findByRole("status");
  expect(within(next).getAllByRole("listitem").map((item) => item.textContent)).toEqual([expect.stringMatching(/^Rule packs:/), expect.stringMatching(/^Environments:/)]);
  fireEvent.click(within(next).getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("status")).toBeNull();
});

function importFile(plugin: object) {
  const text = JSON.stringify({ odx: "plugin", version: 1, ...plugin });
  const file = new File([text], "plugin.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(text) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
}

it("imports a plugin file with its scopes resolved, saying what it left out", async () => {
  render(<PluginsPanel plugins={[]} reload={vi.fn()} />);
  importFile({ name: "Ctx", permissions: ["context_rules"], environments: ["acme pro"], context_rules: [{ id: "a", model: "", method: "", set: { a: 1 }, environments: ["Acme Pro"] }, { id: "b", model: "", method: "", set: { b: 1 }, environments: ["Elsewhere"] }] });
  expect((await screen.findByRole("alert")).textContent).toContain("the context rule “b” was left out; it is limited to Elsewhere");
  await waitFor(() => expect(ipc.savePlugin).toHaveBeenCalledOnce());
  expect(vi.mocked(ipc.savePlugin).mock.calls[0][0]).toMatchObject({ id: null, environments: ["e1"], context_rules: [{ id: "a", environments: ["e1"] }] });
  vi.mocked(ipc.savePlugin).mockClear();
  importFile({ name: "Far", html: "<p/>", permissions: [], placements: ["page"], environments: ["Elsewhere"] });
  expect(await screen.findByText("Plugin Far was not imported.")).toBeTruthy();
  expect(ipc.savePlugin).not.toHaveBeenCalled();
});

it("exports scopes as environment names", async () => {
  render(<PluginsPanel plugins={[pluginFixture({ html: "<p/>", environments: ["e1"] })]} reload={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: "Export Helper" }));
  await waitFor(() => expect(ipc.shellExport).toHaveBeenCalledOnce());
  expect(JSON.parse(vi.mocked(ipc.shellExport).mock.calls[0][1]).environments).toEqual(["Acme Pro"]);
});
