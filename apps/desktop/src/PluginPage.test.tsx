import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import PluginPage from "./PluginPage";
import { ipc, type Plugin } from "./ipc";
import { onReportedFact, setPendingApprovals, usePluginBadges, usePluginStatuses } from "./pluginHost";
import { PageVisibleProvider } from "./pageVisibility";
import { envFixture, sourceDiff } from "./test/fixtures";

type FrameProps = { onRequest?: (kind: string, payload: unknown) => Promise<unknown>; onLog?: (level: string, message: string) => void; events?: Record<string, unknown>; environments?: { id: string; name: string }[]; onOpenRecord?: (model: string, id: number, environment?: string) => void; onOpenUrl?: (url: string) => void };
let frame: FrameProps = {};
vi.mock("./dashboards/ArtifactFrame", () => ({ ArtifactFrame: (props: FrameProps) => { frame = props; return null; } }));
vi.mock("./ipc", () => ({
  ipc: {
    pluginWrite: vi.fn(),
    pluginWriteContext: vi.fn().mockResolvedValue(""),
    openUrl: vi.fn().mockResolvedValue(undefined),
    pluginLog: vi.fn().mockResolvedValue(undefined),
    pluginFields: vi.fn().mockResolvedValue([{ name: "name", label: "Name", type: "char", stored: true, required: true }]),
    pluginNotify: vi.fn().mockResolvedValue(undefined),
    pluginEmit: vi.fn(),
    runPluginEvent: vi.fn().mockResolvedValue(undefined),
    declinePluginEvent: vi.fn().mockResolvedValue(undefined),
    pluginCall: vi.fn().mockResolvedValue({ data: 5 }),
    pluginSaveFile: vi.fn().mockResolvedValue("/home/u/Downloads/invoice.pdf"),
    diffEnvironmentSource: vi.fn(),
    reportPluginFact: vi.fn(),
    shellExport: vi.fn().mockResolvedValue("/home/u/Downloads/partners.csv"),
  },
}));

const plugin: Plugin = {
  id: "p1", name: "Bulk", description: "", icon: "code", html: "", permissions: ["odoo:read", "odoo:write"], models: ["res.partner"],
  placements: ["page"], actions: [], hosts: [], enabled: true, code_updates: false, author: "Claude", updated_at: "2026-12-03T10:00:00Z",
};
const envs = [envFixture({ id: "e1", name: "Test", stage: "test" })];
const page = () => render(<PluginPage plugin={plugin} envs={envs} openShell={() => undefined} />);
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it("asks once for a batch of writes and runs them in order", async () => {
  vi.mocked(ipc.pluginWrite).mockResolvedValueOnce({ data: true } as never).mockResolvedValueOnce({ data: 7 } as never);
  page();
  let result: Promise<unknown> = Promise.resolve();
  act(() => {
    result = frame.onRequest!("write_batch", [
      { environment: "Test", model: "res.partner", method: "write", args: [[1], { name: "A" }] },
      { environment: "Test", model: "res.partner", method: "create", args: [{ name: "B" }] },
    ]);
  });
  fireEvent.click(await screen.findByRole("button", { name: "Run 2 writes" }));
  await expect(result).resolves.toEqual([true, 7]);
  expect(vi.mocked(ipc.pluginWrite).mock.calls.map(([, call]) => call.method)).toEqual(["write", "create"]);
});

it("stops a batch at the first failure and says how many were applied", async () => {
  vi.mocked(ipc.pluginWrite).mockResolvedValueOnce({ data: true } as never).mockRejectedValueOnce({ code: "app.invalid_input" });
  page();
  let result: Promise<unknown> = Promise.resolve();
  act(() => {
    result = frame.onRequest!("write_batch", [1, 2, 3].map((id) => ({ environment: "Test", model: "res.partner", method: "write", args: [[id], {}] })));
  });
  fireEvent.click(await screen.findByRole("button", { name: "Run 3 writes" }));
  await expect(result).rejects.toThrow(/call 2 of 3 failed: .*; the 1 before it were applied/);
  expect(ipc.pluginWrite).toHaveBeenCalledTimes(2);
});

it("refuses calls outside the plugin's models and logs why for plugin_logs", async () => {
  page();
  await expect(frame.onRequest!("write_batch", [{ environment: "Test", model: "res.users", method: "write" }])).rejects.toThrow("call 1: model must be one of the plugin's models");
  await expect(frame.onRequest!("fields", { environment: "Test", model: "res.users" })).rejects.toThrow("model must be one");
  await waitFor(() => expect(ipc.pluginLog).toHaveBeenCalledWith("p1", "warn", expect.stringContaining("write_batch: call 1")));
  frame.onLog!("log", "rows 3");
  await waitFor(() => expect(ipc.pluginLog).toHaveBeenCalledWith("p1", "log", "rows 3"));
});

it("keeps to its environments, calls read methods and hears approvals of its models", async () => {
  const other = envFixture({ id: "e2", name: "Other", stage: "pro" });
  setPendingApprovals([
    { id: "a1", client_id: null, client_label: null, environment_id: "e1", environment_name: "Test", model: "res.partner", method: "write", effect: "write", args: [[1], {}], kwargs: {}, context: {}, created_at: "", expires_at: "" },
    { id: "a2", client_id: null, client_label: null, environment_id: "e1", environment_name: "Test", model: "sale.order", method: "write", effect: "write", args: [[1], {}], kwargs: {}, context: {}, created_at: "", expires_at: "" },
    { id: "a3", client_id: null, client_label: null, environment_id: "e2", environment_name: "Other", model: "res.partner", method: "unlink", effect: "delete", args: [[1]], kwargs: {}, context: {}, created_at: "", expires_at: "" },
  ]);
  render(<PluginPage plugin={{ ...plugin, environments: ["e1"] }} envs={[...envs, other]} openShell={() => undefined} />);
  expect(frame.environments).toEqual([{ id: "e1", name: "Test" }]);
  expect(frame.events?.approvals).toEqual([{ id: "a1", environment: { id: "e1", name: "Test" }, model: "res.partner", method: "write" }]);
  await expect(frame.onRequest!("fields", { environment: "Other", model: "res.partner" })).rejects.toThrow("environment");
  await expect(frame.onRequest!("call", { environment: "Test", model: "res.partner", method: "search_count", args: [[]] })).resolves.toBe(5);
  expect(ipc.pluginCall).toHaveBeenCalledWith("p1", expect.objectContaining({ environment_id: "e1", method: "search_count" }));
  await act(() => frame.onRequest!("save_file", { name: "invoice.pdf", content: "JVBERi0=", base64: true }));
  expect(ipc.pluginSaveFile).toHaveBeenCalledWith("invoice.pdf", "JVBERi0=");
  setPendingApprovals([]);
});

it("shows the record ids and written values of a write, not raw JSON", async () => {
  page();
  act(() => { void frame.onRequest!("write", { environment: "Test", model: "res.partner", method: "write", args: [[7], { name: "Acme" }] }).catch(() => undefined); });
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText("#7")).toBeTruthy();
  expect(within(dialog).getByText("Acme")).toBeTruthy();
  expect(within(dialog).getByRole("button", { name: /raw call/i }).getAttribute("aria-expanded")).toBe("false");
});

it("shows the context plugins and settings add before asking", async () => {
  vi.mocked(ipc.pluginWriteContext).mockResolvedValueOnce('{"lang":"es_ES"} (Language/spanish)');
  page();
  act(() => { void frame.onRequest!("write", { environment: "Test", model: "res.partner", method: "write", args: [[7], { name: "Acme" }] }).catch(() => undefined); });
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText('{"lang":"es_ES"} (Language/spanish)')).toBeTruthy();
  expect(ipc.pluginWrite).not.toHaveBeenCalled();
});

it("asks one write at a time, pauses after a no, and keeps hidden frames from taking over the window", async () => {
  vi.mocked(ipc.pluginWrite).mockResolvedValue({ data: true } as never);
  page();
  const call = { environment: "Test", model: "res.partner", method: "write", args: [[1], {}] };
  let first: Promise<unknown> = Promise.resolve();
  let second: Promise<unknown> = Promise.resolve();
  act(() => { first = frame.onRequest!("write", call); second = frame.onRequest!("write", call); });
  await expect(second).rejects.toThrow("another write is waiting");
  fireEvent.click(await screen.findByRole("button", { name: "Back" }));
  await expect(first).rejects.toThrow("declined");
  await expect(frame.onRequest!("write", call)).rejects.toThrow("just declined");
  cleanup();
  render(<PluginPage plugin={plugin} envs={envs} openShell={() => undefined} context={{ background: true }} />);
  await expect(frame.onRequest!("terminal", { environment: "Test" })).rejects.toThrow("page the user sees");
});

it("hands a tool's answer to the runner and shows a status bar item", async () => {
  const onToolResult = vi.fn();
  render(<PluginPage plugin={plugin} envs={envs} openShell={() => undefined} context={{ tool: { run: 7, name: "stock", input: { args: "1" } } }} onToolResult={onToolResult} />);
  await expect(frame.onRequest!("tool_result", { run: 6, ok: true, value: 1 })).rejects.toThrow("no tool is running here");
  await frame.onRequest!("tool_result", { run: 7, ok: true, value: [{ id: 1 }] });
  expect(onToolResult).toHaveBeenCalledWith({ ok: true, value: [{ id: 1 }] });
  function Status() { return <output data-testid="status">{usePluginStatuses().p1?.text ?? "none"}</output>; }
  render(<Status />);
  await expect(frame.onRequest!("status", { text: "x".repeat(61), tone: "ok" })).rejects.toThrow("60 characters");
  await act(() => frame.onRequest!("status", { text: "Sync ok", tone: "ok" }));
  expect(screen.getByTestId("status").textContent).toBe("Sync ok");
  await act(() => frame.onRequest!("status", { text: null, tone: "neutral" }));
  expect(screen.getByTestId("status").textContent).toBe("none");
});

it("reads fields, saves files, notifies at most every 10 s and sets its badge", async () => {
  function Badge() { return <output data-testid="badge">{usePluginBadges().p1 ?? "none"}</output>; }
  page();
  render(<Badge />);
  await expect(frame.onRequest!("fields", { environment: "Test", model: "res.partner" })).resolves.toEqual([expect.objectContaining({ name: "name", required: true })]);
  expect(ipc.pluginFields).toHaveBeenCalledWith("p1", "e1", "res.partner");
  await act(() => frame.onRequest!("save_file", { name: "partners.csv", content: "id\n1" }));
  expect(ipc.shellExport).toHaveBeenCalledWith("partners.csv", "id\n1");
  await frame.onRequest!("notify", { message: "3 stuck orders" });
  await expect(frame.onRequest!("notify", { message: "again" })).rejects.toThrow("10 seconds");
  expect(ipc.pluginNotify).toHaveBeenCalledOnce();
  await act(() => frame.onRequest!("badge", { count: 3 }));
  expect(screen.getByTestId("badge").textContent).toBe("3");
  await act(() => frame.onRequest!("badge", { count: null }));
  expect(screen.getByTestId("badge").textContent).toBe("none");
});

it("submits environments only from the page on screen, not too often, and hears when the user is busy", async () => {
  const source = { ...plugin, permissions: ["environment_sources" as const] };
  const onSourceDiff = vi.fn(() => true);
  const submit = () => frame.onRequest!("environment_source", { source_id: "cat", drafts: [] });
  vi.mocked(ipc.diffEnvironmentSource).mockResolvedValue(sourceDiff({ unchanged: 2 }));
  let now = Date.now();
  const clock = vi.spyOn(Date, "now").mockImplementation(() => now);
  try {
    const shown = (visible: boolean) => <PageVisibleProvider value={visible}><PluginPage plugin={source} envs={envs} openShell={() => undefined} onSourceDiff={onSourceDiff} /></PageVisibleProvider>;
    const { rerender } = render(shown(false));
    await expect(submit()).rejects.toThrow("visible plugin page");
    expect(ipc.diffEnvironmentSource).not.toHaveBeenCalled();
    rerender(shown(true));
    await expect(submit()).resolves.toEqual({ added: 0, changed: 0, unchanged: 2, removed: 0 });
    await expect(submit()).rejects.toThrow("too often");
    now += 60_000;
    onSourceDiff.mockReturnValueOnce(false);
    await expect(submit()).rejects.toThrow("another environment sync is waiting");
    // The user left while it was being compared.
    now += 60_000;
    onSourceDiff.mockClear();
    let answer: (diff: ReturnType<typeof sourceDiff>) => void = () => undefined;
    vi.mocked(ipc.diffEnvironmentSource).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    const late = submit();
    rerender(shown(false));
    answer(sourceDiff());
    await expect(late).rejects.toThrow("visible plugin page");
    expect(onSourceDiff).not.toHaveBeenCalled();
  } finally { clock.mockRestore(); }
  cleanup();
  render(<PluginPage plugin={source} envs={envs} openShell={() => undefined} context={{ background: true }} onSourceDiff={onSourceDiff} />);
  await expect(submit()).rejects.toThrow("visible plugin page");
});

it("tells the rest of the app about a fact its page reports", async () => {
  const fact = { plugin_id: "p1", plugin_name: "Bulk", key: "branch", label: "Branch", value: "main", computed_at: "2026-12-03T10:00:00Z" };
  vi.mocked(ipc.reportPluginFact).mockResolvedValue(fact);
  const heard = vi.fn();
  const stop = onReportedFact(heard);
  page();
  await frame.onRequest!("fact", { environment: "Test", key: " branch ", value: "main" });
  stop();
  expect(ipc.reportPluginFact).toHaveBeenCalledWith("p1", "e1", "branch", "main");
  expect(heard).toHaveBeenCalledExactlyOnceWith({ environmentId: "e1", fact });
});

it("opens the Terminal, files and links only from a page on screen", async () => {
  const openShell = vi.fn();
  const shown = (visible: boolean) => <PageVisibleProvider value={visible}><PluginPage plugin={plugin} envs={envs} openShell={openShell} /></PageVisibleProvider>;
  const view = render(shown(false));
  await expect(frame.onRequest!("terminal", { environment: "Test" })).rejects.toThrow("page the user sees");
  await expect(frame.onRequest!("save_file", { name: "a.txt", content: "x" })).rejects.toThrow("page the user sees");
  act(() => frame.onOpenUrl!("https://example.test/"));
  expect(screen.queryByRole("alertdialog")).toBeNull();
  view.rerender(shown(true));
  await frame.onRequest!("terminal", { environment: "Test" });
  expect(openShell).toHaveBeenCalledOnce();
});

it("never guesses the environment of a record", () => {
  const two = [...envs, envFixture({ id: "e2", name: "Live", stage: "pro" })];
  const view = render(<PluginPage plugin={plugin} envs={two} openShell={() => undefined} />);
  frame.onOpenRecord!("res.partner", 7);
  frame.onOpenRecord!("res.partner", 7, "Gone");
  expect(ipc.openUrl).not.toHaveBeenCalled();
  frame.onOpenRecord!("res.partner", 7, "Live");
  expect(ipc.openUrl).toHaveBeenLastCalledWith("e2", { model: "res.partner", id: 7 });
  view.rerender(<PluginPage plugin={plugin} envs={two} openShell={() => undefined} context={{ environment: { id: "e1", name: "Test" } }} />);
  frame.onOpenRecord!("res.partner", 8);
  expect(ipc.openUrl).toHaveBeenLastCalledWith("e1", { model: "res.partner", id: 8 });
});

it("queues an event and runs its destination only after a yes", async () => {
  const route = { plugin_id: "p1", event: "note", program: "/home/u/notify", args: ["--order"], approved_version: null };
  const emitter = { ...plugin, events: [{ name: "note", description: "" }] };
  const open = () => render(<PluginPage plugin={emitter} envs={envs} openShell={() => undefined} />);
  const emit = (data: unknown = { order: 7 }) => frame.onRequest!("emit", { name: "note", data });
  open();
  await expect(frame.onRequest!("emit", { name: "other", data: 1 })).rejects.toThrow("one of the plugin's events");
  await expect(emit("ñ".repeat(8192))).rejects.toThrow("up to 16384 bytes of JSON, not 16386");
  expect(ipc.pluginEmit).not.toHaveBeenCalled();

  // Answers at once with its id; the program waits for the user.
  vi.mocked(ipc.pluginEmit).mockResolvedValue({ id: "ev1", route, ask: true });
  await act(async () => expect(await emit()).toBe("ev1"));
  expect(ipc.pluginEmit).toHaveBeenCalledWith("p1", "note", { order: 7 });
  const dialog = await screen.findByRole("alertdialog");
  for (const shown of ["/home/u/notify", "--order", '"order": 7']) expect(dialog.textContent).toContain(shown);
  await expect(emit()).rejects.toThrow("another question is waiting");
  expect(ipc.runPluginEvent).not.toHaveBeenCalled();
  fireEvent.click(within(dialog).getByRole("checkbox"));
  fireEvent.click(within(dialog).getByRole("button", { name: "Run the program" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(ipc.runPluginEvent).toHaveBeenCalledWith("ev1", "/home/u/notify", ["--order"], true);
  expect(ipc.declinePluginEvent).not.toHaveBeenCalled();
  await expect(emit()).rejects.toThrow("too often");

  // A no is recorded and pauses the next one.
  cleanup();
  open();
  await act(async () => { await emit(); });
  fireEvent.click(await screen.findByRole("button", { name: "Back" }));
  expect(ipc.declinePluginEvent).toHaveBeenCalledWith("ev1");
  await expect(emit()).rejects.toThrow("just declined");
  expect(ipc.runPluginEvent).toHaveBeenCalledTimes(1);

  // Already allowed: no question. Without a destination: only queued.
  cleanup();
  open();
  vi.mocked(ipc.pluginEmit).mockResolvedValue({ id: "ev2", route, ask: false });
  await act(async () => { await emit(); });
  expect(ipc.runPluginEvent).toHaveBeenLastCalledWith("ev2", "/home/u/notify", ["--order"], false);
  expect(screen.queryByRole("alertdialog")).toBeNull();
  cleanup();
  open();
  vi.mocked(ipc.pluginEmit).mockResolvedValue({ id: "ev3", route: null, ask: false });
  await act(async () => { await emit(); });
  expect(ipc.runPluginEvent).toHaveBeenCalledTimes(2);

  cleanup();
  render(<PluginPage plugin={emitter} envs={envs} openShell={() => undefined} context={{ background: true }} />);
  await expect(emit()).rejects.toThrow("page the user sees");
});
