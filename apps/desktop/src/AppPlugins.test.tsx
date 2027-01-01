import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { listen } from "@tauri-apps/api/event";
import App from "./App";
import { forgetHealth } from "./HealthChip";
import { ipc, type Plugin, type ServiceStatus } from "./ipc";
import { envFixture, pluginFixture, sourceDiff } from "./test/fixtures";

type FrameProps = { onRequest: (kind: string, payload: unknown) => Promise<unknown> };
let frame: FrameProps;
vi.mock("./dashboards/ArtifactFrame", () => ({ ArtifactFrame: (props: FrameProps) => { frame = props; return null; } }));
vi.mock("./WindowTitleBar", () => ({ WindowTitleBar: () => null }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(() => Promise.resolve(() => undefined)) }));
vi.mock("./ipc", async () => (await import("./test/environmentIpc")).environmentIpc({
  status: vi.fn(), environments: vi.fn(), approvals: vi.fn(), clients: vi.fn(), serviceStatus: vi.fn(), activity: vi.fn(), settings: vi.fn(), check: vi.fn(), plugins: vi.fn(), themes: vi.fn(),
  dashboards: vi.fn(), views: vi.fn(), cancelSignIn: vi.fn(), diffEnvironmentSource: vi.fn(), pluginLog: vi.fn(), environmentHealthChecks: vi.fn(),
}));

const linked = envFixture({ id: "e1", name: "Acme", has_secret: true, credential_provider: { plugin_id: "sign-in", flow_id: "main" } });
const signIn = pluginFixture({ id: "sign-in", name: "Sign-in", permissions: ["credentials"], credential_flows: [{ id: "main", label: "Main", browser_profile: "ephemeral", apply: { target: "secret" },
  steps: [{ kind: "browser", url: "https://login.example.test/login", match_url: "https://login.example.test/cb*", capture: { from: "query", name: "token" }, cancel_navigation: false }] }] } as unknown as Partial<Plugin>);
const catalog = pluginFixture({ id: "cat", name: "Catalog", html: "<p/>", placements: ["page"], permissions: ["environment_sources"], environment_sources: [{ id: "cat", label: "Catalog", kind: "bridge" }] } as unknown as Partial<Plugin>);
const services = { api: { state: "stopped" }, mcp: { state: "listening", address: "127.0.0.1:1", error: null }, connections: [], mcp_name: "odx", connector_command: "", connector_args: [], api_url: "" } as unknown as ServiceStatus;

beforeEach(() => {
  localStorage.removeItem("odx.page");
  vi.mocked(ipc.status).mockReset().mockResolvedValue("unlocked");
  vi.mocked(ipc.environments).mockReset().mockResolvedValue([linked]);
  vi.mocked(ipc.approvals).mockReset().mockResolvedValue([]);
  vi.mocked(ipc.clients).mockReset().mockResolvedValue([]);
  vi.mocked(ipc.serviceStatus).mockReset().mockResolvedValue(services);
  vi.mocked(ipc.activity).mockReset().mockResolvedValue({ events: [], next_cursor: null });
  vi.mocked(ipc.settings).mockReset().mockRejectedValue("no settings in this test");
  vi.mocked(ipc.check).mockReset().mockResolvedValue({ environment_id: "e1", status: "ok", server_version: "18.0", latency_ms: 5, error: null, http_status: 200, network_error: null });
  vi.mocked(ipc.plugins).mockReset().mockResolvedValue([signIn, catalog]);
  vi.mocked(ipc.themes).mockReset().mockResolvedValue([]);
  vi.mocked(ipc.dashboards).mockReset().mockResolvedValue([]);
  vi.mocked(ipc.views).mockReset().mockResolvedValue([]);
  vi.mocked(ipc.signInEnvironment).mockReset();
  vi.mocked(ipc.cancelSignIn).mockReset();
  vi.mocked(ipc.diffEnvironmentSource).mockReset();
  vi.mocked(ipc.pluginLog).mockReset().mockResolvedValue(undefined);
});
afterEach(() => { cleanup(); vi.useRealTimers(); forgetHealth("e1"); });

const goTo = (name: string) => fireEvent.click(within(screen.getByRole("navigation", { name: "Main navigation" })).getByRole("button", { name }));
async function startSignIn() {
  let end: { resolve: (value: Awaited<ReturnType<typeof ipc.signInEnvironment>>) => void; reject: (reason: unknown) => void } = { resolve: () => undefined, reject: () => undefined };
  vi.mocked(ipc.signInEnvironment).mockReturnValueOnce(new Promise((resolve, reject) => { end = { resolve, reject }; }));
  // Off until the lazy page, the plugins and with them the flow are loaded: slow on a busy machine.
  await waitFor(() => expect(screen.getAllByRole<HTMLButtonElement>("button", { name: "Sign in again" })[0].disabled).toBe(false), { timeout: 4000 });
  fireEvent.click(screen.getAllByRole("button", { name: "Sign in again" })[0]);
  await screen.findByText("Continue in the browser window that opened.");
  return end;
}

it("shows the unlock form before the services answer and reads the dashboards once unlocked", async () => {
  vi.mocked(ipc.status).mockResolvedValue("locked");
  vi.mocked(ipc.serviceStatus).mockReturnValue(new Promise(() => undefined));
  render(<App />);
  await waitFor(() => expect(document.querySelector("input[type=password]")).not.toBeNull());
  expect(ipc.dashboards).not.toHaveBeenCalled();
  vi.mocked(ipc.status).mockResolvedValue("unlocked");
  vi.mocked(ipc.serviceStatus).mockResolvedValue(services);
  const refresh = vi.mocked(listen).mock.calls.filter(([name]) => name === "environments-changed").at(-1)![1];
  await act(async () => refresh({} as never));
  await waitFor(() => expect(ipc.dashboards).toHaveBeenCalledOnce());
});

it("keeps a sign-in, and then its error, while the user looks at another page", async () => {
  render(<App />);
  const end = await startSignIn();
  goTo("Activity");
  goTo("Environments");
  expect(screen.getByText("Continue in the browser window that opened.")).toBeTruthy();
  expect(ipc.signInEnvironment).toHaveBeenCalledOnce();
  goTo("Activity");
  await act(async () => end.reject({ code: "upstream.credential_timeout" }));
  goTo("Environments");
  const alert = await screen.findByRole("alert");
  goTo("Activity");
  goTo("Environments");
  expect(screen.getByRole("alert").textContent).toBe(alert.textContent);
  fireEvent.click(within(alert).getByRole("button", { name: "Dismiss error" }));
  expect(screen.queryByRole("alert")).toBeNull();
});

it("cancels a sign-in without calling it an error", async () => {
  render(<App />);
  const end = await startSignIn();
  vi.mocked(ipc.cancelSignIn).mockResolvedValue(true);
  const status = screen.getByText("Continue in the browser window that opened.").closest<HTMLElement>("[role=status]")!;
  fireEvent.click(within(status).getByRole("button", { name: "Cancel" }));
  expect(ipc.cancelSignIn).toHaveBeenCalledWith("e1");
  expect(within(status).getByRole<HTMLButtonElement>("button", { name: "Cancel" }).disabled).toBe(true);
  await act(async () => end.reject({ code: "upstream.credential_cancelled" }));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getAllByRole<HTMLButtonElement>("button", { name: "Sign in again" })[0].disabled).toBe(false);
});

it("never replaces the sync the user is reviewing, and hears only the page on screen", async () => {
  const row = (name: string) => sourceDiff({ added: [{ external_key: name, name, url: "https://a.test", database: "a", login: "a" }] });
  let now = Date.now();
  const clock = vi.spyOn(Date, "now").mockImplementation(() => now);
  const submit = async () => {
    now += 60_000;
    let answer: Promise<unknown> = Promise.resolve();
    await act(async () => { answer = frame.onRequest("environment_source", { source_id: "cat", drafts: [] }); await answer.catch(() => undefined); });
    return answer;
  };
  try {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Catalog" }));
    await waitFor(() => expect(frame).toBeTruthy());
    vi.mocked(ipc.diffEnvironmentSource).mockResolvedValueOnce(row("First")).mockResolvedValueOnce(row("Second")).mockResolvedValueOnce(row("Third"));
    await expect(submit()).resolves.toMatchObject({ added: 1 });
    expect(await screen.findByText("First")).toBeTruthy();
    await expect(submit()).rejects.toThrow("another environment sync is waiting for the user");
    expect(screen.getByText("First")).toBeTruthy();
    expect(screen.queryByText("Second")).toBeNull();
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }));
    // Its page stays mounted, but is not the one on screen.
    goTo("Activity");
    await expect(submit()).rejects.toThrow("visible plugin page");
    expect(ipc.diffEnvironmentSource).toHaveBeenCalledTimes(2);
    goTo("Catalog");
    await expect(submit()).resolves.toMatchObject({ added: 1 });
    expect(await screen.findByText("Third")).toBeTruthy();
  } finally { clock.mockRestore(); }
});
