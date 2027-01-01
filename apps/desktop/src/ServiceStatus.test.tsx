import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ServiceStatus from "./ServiceStatus";
import App from "./App";
import { ipc, type Service, type ServiceStatus as Services, type Pending, type McpConnection } from "./ipc";

vi.mock("./ipc", () => ({ ipc: {
  status: vi.fn(), environments: vi.fn(), approvals: vi.fn(), clients: vi.fn(), serviceStatus: vi.fn(), lock: vi.fn(), decide: vi.fn(),
  activity: vi.fn(), settings: vi.fn(), proxies: vi.fn(), headers: vi.fn(), context: vi.fn(), rules: vi.fn(), views: vi.fn(), shellHistory: vi.fn(), shellSessions: vi.fn(async () => null), saveShellSessions: vi.fn(async () => undefined), check: vi.fn(), faviconPage: vi.fn(), faviconImage: vi.fn(),
} }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
vi.mock("./WindowTitleBar", () => ({ WindowTitleBar: () => null }));

const listening: Service = { state: "listening", address: "127.0.0.1:8770", error: null };
const services = (api: Service, mcp: Service = listening, connections: Services["connections"] = []): Services => ({
  api, mcp, connections, mcp_name: "odx", connector_command: "/tmp/fixture-Odx", connector_args: ["mcp-stdio"], api_url: "http://127.0.0.1:8770/api/v1",
});
const bar = () => screen.getByRole("contentinfo", { name: "Service status" });
afterEach(() => { cleanup(); vi.useRealTimers(); });

it("shows listening services as active only while the vault is unlocked", () => {
  const openMcp = vi.fn();
  render(<ServiceStatus vault="unlocked" services={services(listening, listening, [{ id: 1, client_id: "c", client_label: "Agent", since: "2026-10-16T10:00:00Z", calls: 2, cwd: "~/fixture" } as McpConnection])} pending={2} openMcp={openMcp} />);
  const mcp = within(bar()).getByRole("button", { name: /MCP active · 1 connection/ });
  expect(mcp.getAttribute("data-tip")).toMatch(/~\/fixture · since .* · 2 calls/);
  fireEvent.click(mcp);
  expect(openMcp).toHaveBeenCalled();
  expect(bar().textContent).not.toContain("API");
  expect(within(bar()).queryByRole("button", { name: /API/ })).toBeNull();
  expect(within(bar()).getByRole("button", { name: "2 pending approvals" })).toBeTruthy();
  expect(bar().textContent).not.toContain("locked");
});

it("distinguishes a stopped service from one that failed, with its error", () => {
  render(<ServiceStatus vault="unlocked" services={services({ state: "stopped" } as Service, { state: "error", address: null, error: "service.mcp_socket_failed" })} openMcp={vi.fn()} />);
  expect(bar().textContent).not.toContain("API");
  const mcp = within(bar()).getByRole("button", { name: /MCP error/ });
  expect(mcp.className).toContain("text-danger");
  expect(mcp.getAttribute("data-tip")).toContain("The local MCP connector socket could not be opened.");
  expect(bar().textContent).not.toContain("active");
});

it("hides service states until the vault is unlocked", () => {
  const { rerender } = render(<ServiceStatus vault="locked" services={services({ state: "stopped" } as Service)} openMcp={vi.fn()} />);
  expect(bar().textContent).not.toContain("Vault locked");
  expect(bar().textContent).not.toContain("MCP");
  expect(bar().textContent).not.toContain("API");
  expect(bar().textContent).toContain("Unlock Odx to access saved environments");
  expect(bar().textContent).not.toContain("active");
  expect(within(bar()).queryAllByRole("button")).toHaveLength(0);
  expect(bar().querySelector(".tone-ok")).toBeNull();
  for (const vault of ["loading", "absent"]) {
    rerender(<ServiceStatus vault={vault} services={null} />);
    expect(bar().textContent).toContain("Unlock Odx to access saved environments");
    expect(bar().textContent).not.toContain("active");
  }
});

beforeEach(() => {
  vi.resetAllMocks();
  Object.defineProperty(HTMLElement.prototype, "scrollTo", { configurable: true, value: vi.fn() });
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
  localStorage.removeItem("odx.page");
  vi.mocked(ipc.status).mockResolvedValue("unlocked");
  vi.mocked(ipc.environments).mockResolvedValue([]);
  vi.mocked(ipc.approvals).mockResolvedValue([]);
  vi.mocked(ipc.clients).mockResolvedValue([]);
  vi.mocked(ipc.serviceStatus).mockResolvedValue(services({ state: "stopped" } as Service));
  vi.mocked(ipc.activity).mockResolvedValue({ events: [], next_cursor: null });
  vi.mocked(ipc.headers).mockResolvedValue({ headers: [], inherited: [] });
  vi.mocked(ipc.context).mockResolvedValue({ entries: [], inherited: {} });
  vi.mocked(ipc.shellHistory).mockResolvedValue([]);
  vi.mocked(ipc.settings).mockRejectedValue("no settings in this test");
  vi.mocked(ipc.proxies).mockResolvedValue({ proxies: [], default: null });
  vi.mocked(ipc.rules).mockResolvedValue([]);
  vi.mocked(ipc.views).mockResolvedValue([]);
});

it("keeps the sidebar and service status across pages without refetching on navigation", async () => {
  render(<App />);
  await within(await screen.findByRole("contentinfo", { name: "Service status" })).findByText(/MCP active/);
  const nav = within(screen.getByRole("navigation", { name: "Main navigation" }));
  expect(nav.getByRole("button", { name: "MCP" })).toBeTruthy();
  expect(nav.queryByRole("button", { name: "API" })).toBeNull();
  expect(nav.getByRole("button", { name: "Environments" }).getAttribute("aria-current")).toBe("page");
  const calls = vi.mocked(ipc.serviceStatus).mock.calls.length;
  const before = bar().textContent;
  for (const name of ["MCP", "Activity", "Settings", "Terminal", "Approvals", "Environments"]) {
    fireEvent.click(within(screen.getByRole("navigation", { name: "Main navigation" })).getByRole("button", { name }));
    expect(screen.getByRole("button", { name }).getAttribute("aria-current")).toBe("page");
    expect(bar().textContent).toBe(before);
  }
  fireEvent.click(screen.getByRole("button", { name: "Activity" }));
  expect(localStorage.getItem("odx.page")).toBe("activity");
  expect(vi.mocked(ipc.serviceStatus).mock.calls.length).toBe(calls);
});

it("starts locked without announcing services as ready", async () => {
  vi.mocked(ipc.status).mockResolvedValue("locked");
  vi.mocked(ipc.serviceStatus).mockResolvedValue(services({ state: "stopped" } as Service));
  render(<App />);
  await within(await screen.findByRole("contentinfo", { name: "Service status" })).findByText("Unlock Odx to access saved environments");
  expect(bar().textContent).not.toContain("Vault locked");
  expect(bar().textContent).not.toContain("MCP");
  expect(bar().textContent).not.toContain("API");
  expect(bar().textContent).not.toContain("active");
  expect(screen.queryByRole("navigation", { name: "Main navigation" })).toBeNull();
  expect(ipc.environments).not.toHaveBeenCalled();
});

it("drops the active status when the vault is locked outside the window", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  render(<App />);
  await within(await screen.findByRole("contentinfo", { name: "Service status" })).findByText(/MCP active/);
  vi.mocked(ipc.status).mockResolvedValue("locked");
  vi.mocked(ipc.serviceStatus).mockResolvedValue(services({ state: "stopped" } as Service));
  await act(async () => { await vi.advanceTimersByTimeAsync(6100); });
  await waitFor(() => expect(bar().textContent).not.toContain("Vault locked"));
  expect(bar().textContent).not.toContain("active");
  expect(screen.getByRole("heading", { name: "Vault locked" })).toBeTruthy();
});

it("locking from the sidebar drops pending work and navigation and shows the unlock screen", async () => {
  vi.mocked(ipc.approvals).mockResolvedValue([{ id: "p1", environment_id: "e", environment_name: "A", model: "res.partner", method: "write", effect: "write", args: [], kwargs: {}, context: {}, created_at: "2026-10-16T00:00:00Z", expires_at: "2026-10-16T10:05:00Z" } as Pending]);
  render(<App />);
  await within(await screen.findByRole("contentinfo", { name: "Service status" })).findByRole("button", { name: "1 pending approval" });
  vi.mocked(ipc.lock).mockImplementation(async () => {
    vi.mocked(ipc.status).mockResolvedValue("locked");
    vi.mocked(ipc.serviceStatus).mockResolvedValue(services({ state: "stopped" } as Service));
  });
  fireEvent.click(screen.getByRole("button", { name: "Lock vault" }));
  // Pending approvals would be revoked: locking asks first.
  expect(ipc.lock).not.toHaveBeenCalled();
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Lock" }));
  await screen.findByRole("heading", { name: "Vault locked" });
  expect(ipc.lock).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole("navigation", { name: "Main navigation" })).toBeNull();
  expect(bar().textContent).not.toContain("pending");
  expect(bar().textContent).not.toContain("active");
});

it("moves between sections with Ctrl+1…6 keeping the service status", async () => {
  render(<App />);
  await within(await screen.findByRole("contentinfo", { name: "Service status" })).findByText(/MCP active/);
  const before = bar().textContent;
  for (const [key, name] of [["4", "Dashboards"], ["5", "MCP"], ["2", "Approvals"], ["7", "Settings"], ["6", "Activity"], ["1", "Environments"]]) {
    fireEvent.keyDown(window, { key, ctrlKey: true });
    await waitFor(() => expect(screen.getByRole("button", { name }).getAttribute("aria-current")).toBe("page"));
    expect(bar().textContent).toBe(before);
  }
  // Other modifiers preserve system and Shell shortcuts.
  fireEvent.keyDown(window, { key: "2", ctrlKey: true, shiftKey: true });
  expect(screen.getByRole("button", { name: "Environments" }).getAttribute("aria-current")).toBe("page");
});

it("keeps page and environment shortcuts from acting behind the command palette", async () => {
  render(<App />);
  await within(await screen.findByRole("contentinfo", { name: "Service status" })).findByText(/MCP active/);
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  const input = screen.getByRole("combobox");
  fireEvent.keyDown(input, { key: "2", ctrlKey: true });
  fireEvent.keyDown(input, { key: "n", ctrlKey: true });
  // The modal palette hides the page from the accessibility tree.
  expect(screen.getByRole("button", { name: "Environments", hidden: true }).getAttribute("aria-current")).toBe("page");
  expect(screen.queryByRole("heading", { name: "New environment", hidden: true })).toBeNull();
  fireEvent.keyDown(input, { key: "k", ctrlKey: true });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.keyDown(window, { key: "2", ctrlKey: true });
  await waitFor(() => expect(screen.getByRole("button", { name: "Approvals" }).getAttribute("aria-current")).toBe("page"));
});

it("opens the command palette only while unlocked and loads the chosen page on demand", async () => {
  vi.mocked(ipc.status).mockResolvedValue("locked");
  const { unmount } = render(<App />);
  await screen.findByRole("heading", { name: "Vault locked" });
  fireEvent.keyDown(window, { key: "k", ctrlKey: true });
  expect(screen.queryByRole("dialog")).toBeNull();
  unmount();
  vi.mocked(ipc.status).mockResolvedValue("unlocked");
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Command palette" }));
  const input = screen.getByRole("combobox");
  fireEvent.change(input, { target: { value: "settings" } });
  fireEvent.keyDown(input, { key: "Enter" });
  expect(await screen.findByRole("heading", { name: "Language and appearance" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Settings" }).getAttribute("aria-current")).toBe("page");
});

it("follows the system theme live by default and keeps an explicit choice", async () => {
  let listener: (() => void) | undefined;
  const query = { matches: false, addEventListener: (_: string, f: () => void) => { listener = f; }, removeEventListener: vi.fn() };
  const matchMedia = vi.fn(() => query);
  vi.stubGlobal("matchMedia", matchMedia);
  localStorage.removeItem("odx.theme");
  localStorage.setItem("odx.page", "settings");
  try {
    render(<App />);
    const system = await screen.findByRole("button", { name: "System" });
    expect(system.getAttribute("aria-pressed")).toBe("true");
    expect(document.documentElement.dataset.theme).toBe("dark");
    query.matches = true;
    act(() => listener?.());
    expect(document.documentElement.dataset.theme).toBe("light");
    fireEvent.click(screen.getByRole("button", { name: "Dark" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(localStorage.getItem("odx.theme")).toBe("dark");
  } finally { vi.unstubAllGlobals(); localStorage.removeItem("odx.theme"); }
});

it("approves a write in place and reports a refresh failure without blocking", async () => {
  vi.mocked(ipc.approvals).mockResolvedValue([{ id: "p1", environment_id: "e", environment_name: "A", model: "res.partner", method: "write", effect: "write", args: [], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() } as Pending]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  const approve = await screen.findByRole("button", { name: "Approve" });
  vi.mocked(ipc.decide).mockResolvedValue(undefined);
  vi.mocked(ipc.clients).mockRejectedValue({ code: "app.persistence" });
  fireEvent.click(approve);
  expect(screen.queryByRole("alertdialog")).toBeNull();
  await waitFor(() => expect(ipc.decide).toHaveBeenCalledWith("p1", true));
});

it("confirms an unlink approval and closes the dialog at once", async () => {
  vi.mocked(ipc.approvals).mockResolvedValue([{ id: "p1", environment_id: "e", environment_name: "A", model: "res.partner", method: "unlink", effect: "delete", args: [[1]], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() } as Pending]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  vi.mocked(ipc.decide).mockReturnValue(new Promise(() => undefined));
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  fireEvent.click(await screen.findByRole("button", { name: "Confirm send" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(ipc.decide).toHaveBeenCalledWith("p1", true);
  // Only the request in flight is locked.
  expect((screen.getByRole("button", { name: "Processing…" }) as HTMLButtonElement).disabled).toBe(true);
});

it("asks before approving a write that deletes through a relation", async () => {
  vi.mocked(ipc.approvals).mockResolvedValue([{ id: "p1", client_id: null, client_label: null, environment_id: "e", environment_name: "A", model: "res.partner", method: "write", effect: "delete", args: [[1], { line_ids: [[2, 9]] }], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() }]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  vi.mocked(ipc.decide).mockResolvedValue(undefined);
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(ipc.decide).not.toHaveBeenCalled();
  const confirm = within(dialog).getByRole("button", { name: "Confirm send" });
  expect(confirm.className).toContain("bg-danger");
  fireEvent.click(confirm);
  await waitFor(() => expect(ipc.decide).toHaveBeenCalledWith("p1", true));
});

it("asks before approving a write on a production environment", async () => {
  vi.mocked(ipc.environments).mockResolvedValue([{ id: "e", name: "A", url: "https://a.test", database: "a", login: "u", protocol: "auto", context: {}, write_mode: "approval", write_until: null, has_secret: true, needs_sign_in: false, notes: "", tags: [], stage: "pro" }]);
  vi.mocked(ipc.approvals).mockResolvedValue([{ id: "p1", environment_id: "e", environment_name: "A", model: "res.partner", method: "write", effect: "write", args: [[1], { x: 1 }], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() } as Pending]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  vi.mocked(ipc.decide).mockResolvedValue(undefined);
  fireEvent.click(await screen.findByRole("button", { name: "Approve" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(ipc.decide).not.toHaveBeenCalled();
  expect(dialog.textContent).toContain("Production environment (PRO)");
  fireEvent.click(within(dialog).getByRole("button", { name: "Confirm send" }));
  await waitFor(() => expect(ipc.decide).toHaveBeenCalledWith("p1", true));
});

it("rejects a selected batch after one confirmation, with a reason for the agent", async () => {
  const write = (id: string): Pending => ({ id, client_id: null, client_label: null, environment_id: "e", environment_name: "A", model: "res.partner", method: "write", effect: "write", args: [[1], { x: 1 }], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() });
  vi.mocked(ipc.approvals).mockResolvedValue([write("a"), write("b")]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  vi.mocked(ipc.decide).mockResolvedValue(undefined);
  const options = await screen.findAllByRole("option");
  fireEvent.click(options[1], { shiftKey: true, detail: 1 });
  fireEvent.click(screen.getByRole("button", { name: "Reject 2" }));
  expect(ipc.decide).not.toHaveBeenCalled();
  const dialog = await screen.findByRole("alertdialog");
  fireEvent.change(within(dialog).getByRole("textbox", { name: "Rejection reason" }), { target: { value: "duplicated" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Reject 2" }));
  await waitFor(() => expect(screen.getByText("2 requests rejected")).toBeTruthy());
  expect(vi.mocked(ipc.decide).mock.calls).toEqual([["a", false, "duplicated"], ["b", false, "duplicated"]]);
});

it("counts only unlinks as deletions that cannot be undone when approving a batch", async () => {
  const pending = (id: string, method: string, effect: Pending["effect"]): Pending => ({ id, client_id: null, client_label: null, environment_id: "e", environment_name: "A", model: "res.partner", method, effect, args: [[1], { line_ids: [[2, 9]] }], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() });
  vi.mocked(ipc.approvals).mockResolvedValue([pending("a", "unlink", "delete"), pending("b", "write", "delete")]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  fireEvent.click((await screen.findAllByRole("option"))[1], { shiftKey: true, detail: 1 });
  fireEvent.click(screen.getByRole("button", { name: "Approve 2" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText("Includes 1 deletion that cannot be undone.")).toBeTruthy();
  expect(within(dialog).getByText("May delete linked records.")).toBeTruthy();
});

it("starts a batch rejection in the reason field, so Enter rejects", async () => {
  const write = (id: string): Pending => ({ id, client_id: null, client_label: null, environment_id: "e", environment_name: "A", model: "res.partner", method: "write", effect: "write", args: [[1], { x: 1 }], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() });
  vi.mocked(ipc.approvals).mockResolvedValue([write("a"), write("b")]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  vi.mocked(ipc.decide).mockResolvedValue(undefined);
  fireEvent.click((await screen.findAllByRole("option"))[1], { shiftKey: true, detail: 1 });
  fireEvent.keyDown(document.body, { key: "r" });
  const input = within(await screen.findByRole("alertdialog")).getByRole("textbox", { name: "Rejection reason" });
  await waitFor(() => expect(document.activeElement).toBe(input));
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(vi.mocked(ipc.decide).mock.calls).toEqual([["a", false, ""], ["b", false, ""]]);
});

it("keeps the approvals filter when switching pages", async () => {
  vi.mocked(ipc.approvals).mockResolvedValue([{ id: "p1", environment_id: "e", environment_name: "A", model: "res.partner", method: "write", effect: "write", args: [], kwargs: {}, context: {}, created_at: new Date().toISOString(), expires_at: new Date(Date.now() + 300_000).toISOString() } as Pending]);
  localStorage.setItem("odx.page", "approvals");
  render(<App />);
  fireEvent.change(await screen.findByRole("searchbox", { name: "Filter requests" }), { target: { value: "partner" } });
  fireEvent.click(screen.getByRole("button", { name: "Environments" }));
  fireEvent.click(await screen.findByRole("button", { name: /^Approvals/ }));
  expect((await screen.findByRole("searchbox", { name: "Filter requests" }) as HTMLInputElement).value).toBe("partner");
});

it("keeps the environment draft across pages and drops it on cancel", async () => {
  localStorage.setItem("odx.page", "environments");
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Create environment" }));
  fireEvent.change(screen.getByLabelText(/^Name/), { target: { value: "Dev" } });
  fireEvent.click(screen.getByRole("button", { name: "Activity" }));
  fireEvent.click(screen.getByRole("button", { name: "Environments" }));
  const name = () => screen.getByLabelText(/^Name/) as HTMLInputElement;
  expect((await screen.findByLabelText(/^Name/) as HTMLInputElement).value).toBe("Dev");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.click(await screen.findByRole("button", { name: "Create environment" }));
  expect(name().value).toBe("");
});
