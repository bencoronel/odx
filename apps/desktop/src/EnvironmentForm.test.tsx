import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import EnvironmentForm, { createEnvironment } from "./EnvironmentForm";
import EnvironmentsPage from "./EnvironmentsPage";
import { useSignIns } from "./useSignIns";
import { ipc, type Health, type Plugin } from "./ipc";
import { i18n } from "./i18n";
import { envFixture } from "./test/fixtures";
vi.mock("./ipc", async () => (await import("./test/environmentIpc")).environmentIpc({ databases: vi.fn().mockResolvedValue(["prod", "staging"]), checkDraft: vi.fn() }));
vi.mock("./HealthChip", () => ({ HealthChip: () => null, HealthDot: () => null, autoCheck: () => true, checkHealth: vi.fn(), forgetHealth: vi.fn(), useHealth: () => undefined, hasConnectionProblem: () => false, useHealthChanges: () => 0 }));
afterEach(async () => { cleanup(); await i18n.changeLanguage("en"); localStorage.removeItem("odx.collapsed.connection"); });

it("creates with automatic detection without opening advanced options", async () => {
  const save = vi.fn().mockResolvedValue(undefined);
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={save} cancel={vi.fn()} />);
  expect(screen.getByRole("button", { name: /Advanced options/ }).getAttribute("aria-expanded")).toBe("false");
  for (const [label, value] of [[/^Name/, "Dev"], [/^Odoo URL/, "https://odoo.example.test"], [/^Database/, "db"], [/^User/, "user"], [/^API key or password/, "fixture-secret"]] as const) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  fireEvent.click(screen.getByRole("button", { name: "Create environment" }));
  await vi.waitFor(() => expect(save).toHaveBeenCalledOnce());
  expect(save.mock.calls[0][0]).toMatchObject({ protocol: "auto", context: {} });
});

it("creates the environment with the selected protocol", async () => {
  const save = vi.fn().mockResolvedValue(undefined);
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={save} cancel={vi.fn()} />);
  expect(screen.queryByRole("heading", { name: "Context" })).toBeNull();
  expect(screen.queryByLabelText("Environment context")).toBeNull();
  fireEvent.click(screen.getByText("Advanced options"));
  const protocol = screen.getByRole("combobox", { name: "Protocol" });
  expect(protocol.textContent).toBe("Automatic");
  fireEvent.click(protocol);
  expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["Automatic", "JSON-RPC", "XML-RPC", "JSON-2"]);
  fireEvent.keyDown(protocol, { key: "Escape" });
  for (const [label, value] of [[/^Name/, "Dev"], [/^Odoo URL/, "https://odoo.example.test"], [/^Database/, "db"], [/^User/, "user"], [/^API key or password/, "fixture-secret"]] as const) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  fireEvent.click(protocol);
  fireEvent.mouseDown(screen.getByRole("option", { name: "JSON-2" }));
  fireEvent.click(screen.getByRole("button", { name: "Create environment" }));
  await vi.waitFor(() => expect(save).toHaveBeenCalledOnce());
  expect(save.mock.calls[0][0]).toMatchObject({ name: "Dev", protocol: "json2", context: {} });
});

it("changes the protocol when editing the connection", async () => {
  localStorage.setItem("odx.collapsed.connection", "0");
  const env = envFixture();
  const update = vi.fn().mockResolvedValue(undefined);
  render(<EnvironmentsPage refresh={vi.fn().mockResolvedValue(undefined)} envs={[env]} busy={false} creating={false} setCreating={vi.fn()} save={vi.fn()} update={update} remove={vi.fn()} clone={vi.fn()} openShell={vi.fn()} changeMode={vi.fn()} />);
  const form = screen.getByRole("form", { name: "Connection" });
  fireEvent.click(within(form).getByRole("button", { name: "Edit" }));
  expect(within(form).queryByText("Advanced options")).toBeNull();
  fireEvent.click(within(form).getByRole("combobox", { name: "Protocol" }));
  fireEvent.mouseDown(screen.getByRole("option", { name: "XML-RPC" }));
  fireEvent.click(within(form).getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(update).toHaveBeenCalledOnce());
  expect(update.mock.calls[0]).toEqual(["fixture", expect.objectContaining({ protocol: "xmlrpc", secret: "" })]);
});

it("loads databases on request, tests without a name, suggests the name and saves tags", async () => {
  const save = vi.fn().mockResolvedValue(undefined);
  render(<EnvironmentForm busy={false} tagSuggestions={["Cliente A"]} save={save} cancel={vi.fn()} />);
  const url = screen.getByLabelText(/^Odoo URL/);
  expect(document.activeElement).toBe(url);
  const create = screen.getByRole("button", { name: "Create environment" }) as HTMLButtonElement;
  expect(create.disabled).toBe(true);
  fireEvent.change(url, { target: { value: "https://odoo.example.test" } });
  fireEvent.blur(url);
  // The URL proposes a name without typing it or sending anything.
  expect(screen.getByLabelText<HTMLInputElement>(/^Name/).value).toBe("");
  expect(screen.getByLabelText<HTMLInputElement>(/^Name/).placeholder).toBe("odoo.example.test");
  expect(ipc.databases).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Load databases from the server" }));
  await vi.waitFor(() => expect(ipc.databases).toHaveBeenCalledWith("https://odoo.example.test"));
  const database = screen.getByRole("combobox", { name: "Database" });
  fireEvent.focus(database);
  fireEvent.mouseDown(await screen.findByRole("option", { name: "staging" }));
  expect((database as HTMLInputElement).value).toBe("staging");
  // Free text is still accepted.
  fireEvent.change(database, { target: { value: "other-db" } });
  expect(screen.getByLabelText<HTMLInputElement>(/^Name/).placeholder).toBe("other-db");
  for (const [label, value] of [[/^User/, "user"], [/^API key or password/, "fixture-secret"]] as const) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  vi.mocked(ipc.checkDraft).mockResolvedValueOnce({ environment_id: "draft", status: "ok", server_version: "17.0", latency_ms: 42 } as Health);
  fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
  expect((await screen.findByRole("status")).textContent).toContain("Odoo 17.0 · 42 ms");
  expect(ipc.checkDraft).toHaveBeenCalledWith(expect.objectContaining({ name: "other-db", database: "other-db", secret: "fixture-secret" }), { mode: "inherit" });
  // Complete without a name: Create uses the proposed one unless one is typed.
  expect(create.disabled).toBe(false);
  fireEvent.change(screen.getByLabelText(/^Name/), { target: { value: "Dev" } });
  fireEvent.click(screen.getByRole("button", { name: /Advanced options/ }));
  const tag = screen.getByRole("combobox", { name: "Add tag" });
  fireEvent.change(tag, { target: { value: "prod" } });
  fireEvent.keyDown(tag, { key: "Enter" });
  fireEvent.focus(tag);
  fireEvent.mouseDown(screen.getByRole("option", { name: "Cliente A" }));
  fireEvent.click(create);
  await vi.waitFor(() => expect(save).toHaveBeenCalledOnce());
  expect(save.mock.calls[0][1]).toEqual(["prod", "Cliente A"]);
  expect(save.mock.calls[0][0]).toMatchObject({ name: "Dev", database: "other-db" });
});

it("ignores a database list that arrives for an older URL", async () => {
  let answer!: (names: string[]) => void;
  vi.mocked(ipc.databases).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={vi.fn()} cancel={vi.fn()} />);
  const url = screen.getByLabelText(/^Odoo URL/);
  fireEvent.change(url, { target: { value: "https://old.example.test" } });
  fireEvent.click(screen.getByRole("button", { name: "Load databases from the server" }));
  fireEvent.change(url, { target: { value: "https://new.example.test" } });
  answer(["old-db"]);
  await new Promise((resolve) => setTimeout(resolve, 0));
  fireEvent.focus(screen.getByRole("combobox", { name: "Database" }));
  expect(screen.queryByRole("option", { name: "old-db" })).toBeNull();
});

it("drops a connection test result that arrives after the values changed", async () => {
  let answer!: (report: Awaited<ReturnType<typeof ipc.checkDraft>>) => void;
  vi.mocked(ipc.checkDraft).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={vi.fn()} cancel={vi.fn()} />);
  for (const [label, value] of [[/^Odoo URL/, "https://old.example.test"], [/^Database/, "db"], [/^User/, "user"], [/^API key or password/, "secret"]] as const) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
  fireEvent.change(screen.getByLabelText(/^Odoo URL/), { target: { value: "https://new.example.test" } });
  answer({ environment_id: "draft", status: "ok", server_version: "17.0", latency_ms: 42 } as Health);
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(screen.queryByText(/Odoo 17\.0/)).toBeNull();
});

it("restores what was typed after being unmounted", () => {
  const draftRef = { current: null };
  const { unmount } = render(<EnvironmentForm busy={false} tagSuggestions={[]} save={vi.fn()} cancel={vi.fn()} draftRef={draftRef} />);
  fireEvent.change(screen.getByLabelText(/^Name/), { target: { value: "Dev" } });
  unmount();
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={vi.fn()} cancel={vi.fn()} draftRef={draftRef} />);
  expect((screen.getByLabelText(/^Name/) as HTMLInputElement).value).toBe("Dev");
});

it("prefills the user and database defaults from settings", () => {
  localStorage.setItem("odx.environmentDefaults", JSON.stringify({ login: "admin", database: "" }));
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={vi.fn()} cancel={vi.fn()} />);
  localStorage.removeItem("odx.environmentDefaults");
  expect(screen.getByLabelText<HTMLInputElement>(/^User/).value).toBe("admin");
  expect(screen.getByLabelText<HTMLInputElement>(/^Database/).value).toBe("");
});

it("creates and tests the environment through the proxy chosen in the form", async () => {
  vi.mocked(ipc.proxies).mockResolvedValueOnce({ proxies: [{ id: "vpn", name: "VPN", url: "socks5h://vpn.test:1080", username: "", password: "", environments: 0 }], default: null });
  vi.mocked(ipc.checkDraft).mockResolvedValueOnce({ environment_id: "draft", status: "ok", server_version: "17.0", latency_ms: 42 } as Health);
  const save = vi.fn().mockResolvedValue(undefined);
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={save} cancel={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: /Advanced options/ }));
  const proxy = await screen.findByRole("combobox", { name: "Environment proxy" });
  expect(proxy.textContent).toBe("Default (direct)");
  fireEvent.click(proxy);
  fireEvent.mouseDown(screen.getByRole("option", { name: "VPN" }));
  for (const [label, value] of [[/^Name/, "Dev"], [/^Odoo URL/, "https://odoo.example.test"], [/^Database/, "db"], [/^User/, "user"], [/^API key or password/, "fixture-secret"]] as const) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
  await vi.waitFor(() => expect(ipc.checkDraft).toHaveBeenLastCalledWith(expect.objectContaining({ url: "https://odoo.example.test" }), { mode: "profile", id: "vpn" }));
  fireEvent.click(screen.getByRole("button", { name: "Create environment" }));
  await vi.waitFor(() => expect(save).toHaveBeenCalledWith(expect.objectContaining({ name: "Dev" }), [], { mode: "profile", id: "vpn" }));
});

const credPlugin: Plugin = {
  id: "auth-plugin",
  name: "Example Provider",
  description: "Sign-in",
  icon: "key",
  html: "<p>Sign-in</p>",
  permissions: ["credentials"],
  models: [],
  placements: ["page"],
  actions: [],
  hosts: ["login.example.test"],
  credential_flows: [{
    id: "sign-in",
    label: "Sign-in",
    steps: [{ kind: "browser", url: "https://login.example.test/auth", match_url: "https://{env.host}/cb*", capture: { from: "query", name: "token" }, cancel_navigation: false }],
    apply: { target: "secret" },
    browser_profile: "ephemeral",
  }],
  enabled: true,
  code_updates: false,
  author: "user",
  updated_at: "2026-01-01T00:00:00Z",
};

it("creates an environment linked to a plugin credential flow without a password", async () => {
  const save = vi.fn().mockResolvedValue(undefined);
  render(<EnvironmentForm busy={false} tagSuggestions={[]} credentialPlugins={[credPlugin]} save={save} cancel={vi.fn()} />);
  for (const [label, value] of [[/^Name/, "Linked Env"], [/^Odoo URL/, "https://odoo.example.test"], [/^Database/, "db"], [/^User/, "alice@example.test"]] as const) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  const auth = screen.getByRole("combobox", { name: "Authentication" });
  fireEvent.click(auth);
  fireEvent.mouseDown(screen.getByRole("option", { name: "Example Provider · Sign-in" }));
  expect(screen.queryByLabelText(/^API key or password/)).toBeNull();
  const create = screen.getByRole("button", { name: "Create environment" }) as HTMLButtonElement;
  expect(create.disabled).toBe(false);
  fireEvent.click(create);
  await vi.waitFor(() => expect(save).toHaveBeenCalledOnce());
  expect(save.mock.calls[0][0]).toMatchObject({
    name: "Linked Env",
    secret: "",
    credential_provider: { plugin_id: "auth-plugin", flow_id: "sign-in" },
  });
});

it("shows the needs-sign-in banner and invokes signInEnvironment for linked environments", async () => {
  localStorage.setItem("odx.collapsed.connection", "0");
  const env = envFixture({
    id: "linked-1",
    name: "Linked",
    has_secret: false,
    needs_sign_in: true,
    credential_provider: { plugin_id: "auth-plugin", flow_id: "sign-in" },
  });
  vi.mocked(ipc.signInEnvironment).mockResolvedValueOnce({ environment: { ...env, has_secret: true, needs_sign_in: false } });
  const refresh = vi.fn().mockResolvedValue(undefined);
  const Page = () => { const { signIns, signIn } = useSignIns(refresh, true); return <EnvironmentsPage signIns={signIns} onSignIn={signIn} refresh={refresh} envs={[env]} plugins={[credPlugin]} busy={false} creating={false} setCreating={vi.fn()} save={vi.fn()} update={vi.fn()} remove={vi.fn()} clone={vi.fn()} openShell={vi.fn()} changeMode={vi.fn()} />; };
  render(<Page />);
  expect(screen.getByText(/needs sign-in/i)).toBeTruthy();
  const buttons = screen.getAllByRole("button", { name: "Sign in again" });
  fireEvent.click(buttons[0]);
  await vi.waitFor(() => expect(ipc.signInEnvironment).toHaveBeenCalledWith("linked-1"));
  await vi.waitFor(() => expect(refresh).toHaveBeenCalled());
});

it("does not offer a new environment the flow of a plugin limited to others", () => {
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={vi.fn()} cancel={vi.fn()} credentialPlugins={[credPlugin, { ...credPlugin, id: "other", name: "Elsewhere", environments: ["e9"] }]} />);
  fireEvent.click(screen.getByRole("combobox", { name: "Authentication" }));
  const options = screen.getAllByRole("option").map((option) => option.textContent);
  expect(options.some((option) => option?.startsWith(credPlugin.name))).toBe(true);
  expect(options.some((option) => option?.startsWith("Elsewhere"))).toBe(false);
});

it("offers to load databases again when the URL changes while a list is loading", async () => {
  vi.mocked(ipc.databases).mockReturnValueOnce(new Promise(() => undefined));
  render(<EnvironmentForm busy={false} tagSuggestions={[]} save={vi.fn()} cancel={vi.fn()} />);
  const url = screen.getByLabelText(/^Odoo URL/);
  fireEvent.change(url, { target: { value: "https://slow.example.test" } });
  const load = screen.getByRole<HTMLButtonElement>("button", { name: "Load databases from the server" });
  fireEvent.click(load);
  expect(load.disabled).toBe(true);
  fireEvent.change(url, { target: { value: "https://new.example.test" } });
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Load databases from the server" }).disabled).toBe(false);
});

it("keeps a created environment when every later part fails, and reports each one", async () => {
  const created = envFixture({ id: "new" });
  const failures = { setTags: "tags", saveEnvironmentProxy: "proxy", setOrganization: "organization", setNotes: "notes" } as const;
  Object.assign(ipc, { saveEnvironment: vi.fn().mockResolvedValue(created) }, Object.fromEntries(Object.entries(failures).map(([command, reason]) => [command, vi.fn().mockRejectedValue(reason)])));
  const partFailed = vi.fn();
  const draft = { name: "Dev", url: "https://odoo.example.test", database: "db", login: "user", secret: "fixture-secret", protocol: "auto" as const, context: {} };
  expect(await createEnvironment(draft, ["qa"], { mode: "direct" }, { project: "Acme", stage: "dev", notes: "Ask first" }, partFailed)).toBe(created);
  expect(partFailed.mock.calls).toEqual([["tags"], ["proxy"], ["organization"], ["notes"]]);
});
