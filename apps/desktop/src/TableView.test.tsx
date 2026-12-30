import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ShellPage from "./ShellPage";
import { ipc, type Health, type Plugin } from "./ipc";
import { envNamed, shellResult } from "./test/fixtures";
import { command, newSession, stubScroll } from "./test/terminal";
import { matchingTableViews, tableRowIds } from "./shell/TableView";

const frame = vi.hoisted(() => ({ props: null as null | { context?: unknown } }));
vi.mock("./dashboards/ArtifactFrame", async () => {
  const React = await import("react");
  return {
    ArtifactFrame: (props: { context?: unknown }) => {
      frame.props = props;
      return React.createElement("div", { "data-testid": "artifact-frame", "data-context": JSON.stringify(props.context) });
    },
  };
});
vi.mock("./ipc", async () => (await import("./test/terminal")).terminalIpc());
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));

const plugin = (id: string, table_views: Plugin["table_views"], overrides: Partial<Plugin> = {}): Plugin => ({
  id, name: id, description: "", icon: "table", html: "<p>view</p>",
  permissions: ["odoo:read"], models: (table_views ?? []).map((view) => view.model),
  placements: ["table_view"], table_views, actions: [], hosts: [], enabled: true, code_updates: false,
  author: "user", updated_at: "2026-01-01T00:00:00Z", ...overrides,
});
const envs = ["A", "B"].map((name) => envNamed(name, { write_mode: "approval" }));
const panel = () => screen.getByRole("tabpanel");
const openSession = async (env = "A") => {
  newSession(env);
  await waitFor(() => expect(panel().querySelector(".term-status .term-mode")).toBeTruthy());
};

beforeEach(() => {
  vi.resetAllMocks();
  stubScroll();
  frame.props = null;
  vi.mocked(ipc.shellHistory).mockResolvedValue([]);
  vi.mocked(ipc.shellHistoryAdd).mockResolvedValue(undefined);
  vi.mocked(ipc.check).mockImplementation(async (id) => ({ environment_id: id, status: "ok", latency_ms: 1 } as Health));
  vi.mocked(ipc.shell).mockImplementation(async (call) => {
    if (call.model === "ir.model") return shellResult([]);
    if (call.method === "fields_get") return shellResult({});
    return shellResult([{ id: 7, name: "Ada", password: "[REDACTED]", __odx_redacted_fields: ["password"] }]);
  });
});
afterEach(() => { cleanup(); vi.useRealTimers(); });

it("matches only enabled table_view plugins for the model and environment scope", () => {
  const plugins = [
    plugin("a", [{ model: "res.partner", label: "Partners" }]),
    plugin("b", [{ model: "res.partner", label: "B only" }], { environments: ["B"] }),
    plugin("c", [{ model: "sale.order", label: "Orders" }]),
    plugin("d", [{ model: "res.partner", label: "Off" }], { enabled: false }),
    plugin("e", [{ model: "res.partner", label: "Page" }], { placements: ["page"] }),
    plugin("f", [{ model: "res.partner", label: "No perm" }], { permissions: [], models: [] }),
    plugin("g", [{ model: "res.partner", label: "Other model perm" }], { models: ["sale.order"] }),
  ];
  expect(matchingTableViews(plugins, "res.partner", "A").map(({ view }) => view.label)).toEqual(["Partners"]);
  expect(matchingTableViews(plugins, "res.partner", "B").map(({ view }) => view.label)).toEqual(["Partners", "B only"]);
  expect(matchingTableViews(plugins, "sale.order", "A").map(({ view }) => view.label)).toEqual(["Orders"]);
  expect(matchingTableViews(plugins, undefined, "A")).toEqual([]);
  expect(tableRowIds({ columns: ["id", "name"], rows: [[7, "Ada"], ["x", "B"], [8, "Grace"]] })).toEqual([7, 8]);
});

it("keeps the normal Terminal table as default, toggles a matching plugin view with the redacted rows, and switches back", async () => {
  const matching = plugin("p-partners", [{ model: "res.partner", label: "Partners" }], { environments: ["A"] });
  const otherModel = plugin("p-orders", [{ model: "sale.order", label: "Orders" }]);
  const otherEnv = plugin("p-other-env", [{ model: "res.partner", label: "B only" }], { environments: ["B"] });
  render(<ShellPage envs={envs} tablePlugins={[matching, otherModel, otherEnv]} />);
  await openSession("A");
  command("search res.partner -f id,name,password");

  const table = await within(panel()).findByRole("table");
  expect(within(table).getByText("Ada")).toBeTruthy();
  expect(within(table).getByText("[REDACTED]")).toBeTruthy();
  expect(screen.queryByTestId("artifact-frame")).toBeNull();
  expect(within(panel()).getByRole("button", { name: "View with Partners" })).toBeTruthy();
  expect(within(panel()).queryByRole("button", { name: "View with Orders" })).toBeNull();
  expect(within(panel()).queryByRole("button", { name: "View with B only" })).toBeNull();

  fireEvent.click(within(panel()).getByRole("button", { name: "View with Partners" }));
  expect(await screen.findByTestId("artifact-frame")).toBeTruthy();
  expect(within(panel()).queryByRole("table")).toBeNull();
  expect(frame.props?.context).toEqual({
    surface: "table_view",
    environment: "A",
    model: "res.partner",
    rows: [[7, "Ada", "[REDACTED]"]],
    columns: ["id", "name", "password"],
    ids: [7],
  });
  expect(within(panel()).getByRole("button", { name: "View with Partners" }).getAttribute("aria-pressed")).toBe("true");

  fireEvent.click(within(panel()).getByRole("button", { name: "Table view" }));
  expect(screen.queryByTestId("artifact-frame")).toBeNull();
  const back = within(panel()).getByRole("table");
  expect(within(back).getByText("Ada")).toBeTruthy();
  expect(within(panel()).getByRole("button", { name: "View with Partners" }).getAttribute("aria-pressed")).toBe("false");
});
