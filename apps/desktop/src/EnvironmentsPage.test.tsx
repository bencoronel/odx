import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import EnvironmentsPage from "./EnvironmentsPage";
import { ROOM_FOR_ACTIVITY } from "./EnvironmentActivity";
import { forgetHealth } from "./HealthChip";
import { ipc, type Environment, type ActivityEvent, type Pending } from "./ipc";
import { reportedFact } from "./pluginHost";
import { envFixture, envNamed, pluginFixture } from "./test/fixtures";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
vi.mock("./ipc", async () => (await import("./test/environmentIpc")).environmentIpc({ saveEnvironmentProxy: vi.fn().mockResolvedValue(undefined), setTags: vi.fn().mockResolvedValue(undefined), setNotes: vi.fn(), setOrganization: vi.fn().mockResolvedValue(undefined), deleteRule: vi.fn().mockResolvedValue(undefined), activity: vi.fn().mockResolvedValue({ events: [] }) }));
// Last connection check per environment id: "ok", "auth_failed" or "unreachable"; absent means unchecked.
const health = vi.hoisted(() => new Map<string, string>());
vi.mock("./HealthChip", () => ({
  autoCheck: (item: { has_secret: boolean; credential_provider?: unknown }) => item.has_secret || !!item.credential_provider,
  HealthChip: () => null, HealthDot: () => null, checkHealth: vi.fn(), forgetHealth: vi.fn(), useHealthChanges: () => 0,
  hasConnectionProblem: (env: { id: string }) => health.has(env.id) && health.get(env.id) !== "ok",
}));
afterEach(() => {
  cleanup();
  health.clear();
  for (const key of ["connection", "context", "headers", "rules"]) localStorage.removeItem(`odx.collapsed.${key}`);
  localStorage.removeItem("odx.environments.groupBy");
  localStorage.removeItem("odx.environments.pinned");
});
const env = envFixture();
function page() {
  return <EnvironmentsPage refresh={vi.fn().mockResolvedValue(undefined)} envs={[env]} busy={false} creating={false} setCreating={vi.fn()} save={vi.fn()} update={vi.fn()} remove={vi.fn()} clone={vi.fn()} openShell={vi.fn()} changeMode={vi.fn()} />;
}
it("starts with only write mode expanded and hides Edit in collapsed sections", async () => {
  render(page());
  expect(screen.getByRole("radiogroup", { name: "Environment write mode" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Expand Connection" }).getAttribute("aria-expanded")).toBe("false");
  expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Expand Connection" }));
  expect(within(screen.getByRole("form", { name: "Connection" })).getByRole("button", { name: "Edit" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Collapse Connection" }));
  expect(within(screen.getByRole("form", { name: "Connection" })).queryByRole("button", { name: "Edit" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Context & headers" }));
  for (const title of ["Context", "HTTP headers"]) {
    expect(screen.getByRole("button", { name: `Collapse ${title}` }).getAttribute("aria-expanded")).toBe("true");
  }
  await screen.findByLabelText("New context key");
  expect(within(screen.getByRole("form", { name: "Environment context" })).queryByRole("button", { name: "Edit" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Collapse Context" }));
  expect(screen.queryByLabelText("New context key")).toBeNull();
});
it("preserves an explicitly expanded preference", () => {
  localStorage.setItem("odx.collapsed.connection", "0");
  render(page());
  expect(screen.getByRole("button", { name: "Collapse Connection" })).toBeTruthy();
  expect(within(screen.getByRole("form", { name: "Connection" })).getByRole("button", { name: "Edit" })).toBeTruthy();
});

// Clone, delete and rotate credentials.
type Props = Partial<Parameters<typeof EnvironmentsPage>[0]>;
function withProps(props: Props) {
  return <EnvironmentsPage refresh={vi.fn().mockResolvedValue(undefined)} envs={[env]} busy={false} creating={false} setCreating={vi.fn()} save={vi.fn()} update={vi.fn()} remove={vi.fn()} clone={vi.fn()} openShell={vi.fn()} changeMode={vi.fn()} {...props} />;
}
const dialog = () => screen.getByRole("alertdialog");
function selectMultiple() {
  fireEvent.click(screen.getByRole("button", { name: "List actions" }));
  fireEvent.click(within(screen.getByRole("menu", { name: "List actions" })).getByRole("menuitem", { name: "Select multiple" }));
}
/** Clone and delete live in the "More actions" menu. */
function menuAction(name: string) {
  fireEvent.click(screen.getByRole("button", { name: "More actions" }));
  fireEvent.click(within(screen.getByRole("menu", { name: "More actions" })).getByRole("menuitem", { name }));
}

it("clones with a new name, starting read-only without the original's permissions", async () => {
  const other: Environment = { ...env, id: "other", name: "Fixture (copy)" };
  const clone = vi.fn(async (_id: string, name: string): Promise<Environment> => ({ ...env, id: "clone-id", name, write_mode: "read_only" }));
  render(withProps({ envs: [{ ...env, write_mode: "permanent" }, other], clone }));
  menuAction("Duplicate environment");
  const text = dialog().textContent!;
  expect(text).toContain("read-only");
  expect(text).toContain("does not inherit the original permissions");
  const name = within(dialog()).getByRole("textbox", { name: "Copy name" }) as HTMLInputElement;
  // Suggest an available name; “(copy)” already exists.
  expect(name.value).toBe("Fixture (copy 2)");
  const confirm = within(dialog()).getByRole("button", { name: "Duplicate environment" }) as HTMLButtonElement;
  fireEvent.change(name, { target: { value: "Fixture (copy)" } });
  expect(confirm.disabled).toBe(true);
  expect(dialog().textContent).toContain("An environment with this name already exists.");
  fireEvent.change(name, { target: { value: "  " } });
  expect(confirm.disabled).toBe(true);
  fireEvent.change(name, { target: { value: "  Pruebas  " } });
  fireEvent.click(confirm);
  await waitFor(() => expect(clone).toHaveBeenCalledWith("fixture", "Pruebas"));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
});

it("deletes only after explicit confirmation that warns about revoked requests", async () => {
  const remove = vi.fn().mockResolvedValue(true);
  render(withProps({ remove }));
  menuAction("Delete environment");
  expect(dialog().textContent).toContain("their pending requests will be revoked");
  expect(dialog().textContent).toContain("This cannot be undone");
  expect(dialog().textContent).toContain("fixture-db");
  fireEvent.click(within(dialog()).getByRole("button", { name: "Back" }));
  expect(remove).not.toHaveBeenCalled();
  menuAction("Delete environment");
  fireEvent.click(within(dialog()).getByRole("button", { name: "Delete environment" }));
  await waitFor(() => expect(remove).toHaveBeenCalledTimes(1));
});

it("clones and deletes from the list's context menu", async () => {
  const remove = vi.fn().mockResolvedValue(true);
  render(withProps({ remove }));
  fireEvent.contextMenu(screen.getByRole("option", { name: /Fixture/ }), { clientX: 10, clientY: 10 });
  const menu = screen.getByRole("menu", { name: "Fixture" });
  expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Open in Terminal", "Pin to top", "Duplicate environment", "Add another database", "Add another user to this DB", "Delete environment"]);
  fireEvent.click(within(menu).getByRole("menuitem", { name: "Delete environment" }));
  expect(screen.queryByRole("menu", { name: "Fixture" })).toBeNull();
  fireEvent.click(within(dialog()).getByRole("button", { name: "Delete environment" }));
  await waitFor(() => expect(remove).toHaveBeenCalledTimes(1));
  fireEvent.contextMenu(screen.getByRole("option", { name: /Fixture/ }));
  fireEvent.keyDown(window, { key: "Escape" });
  expect(screen.queryByRole("menu", { name: "Fixture" })).toBeNull();
});

it("keeps the dialog open with an error when deletion fails", async () => {
  render(withProps({ remove: vi.fn().mockResolvedValue(false) }));
  menuAction("Delete environment");
  fireEvent.click(within(dialog()).getByRole("button", { name: "Delete environment" }));
  expect((await within(dialog()).findByRole("alert")).textContent).toContain("Could not delete the environment.");
});

it("rotates the key through an empty secret field and never shows the previous one", async () => {
  const update = vi.fn().mockResolvedValue({ ...env });
  const { container } = render(withProps({ update }));
  fireEvent.click(screen.getByRole("button", { name: "Expand Connection" }));
  expect(screen.getByLabelText("Saved credential").textContent).toBe("••••••••••••");
  fireEvent.click(within(screen.getByRole("form", { name: "Connection" })).getByRole("button", { name: "Edit" }));
  const secret = screen.getByLabelText("API key or password") as HTMLInputElement;
  expect(secret.type).toBe("password");
  expect(secret.value).toBe("");
  expect(secret.autocomplete).toBe("new-password");
  // Saving revokes pending approvals and invalidates authentication.
  expect(within(screen.getByRole("form", { name: "Connection" })).getByLabelText("Save warning").textContent).toContain("Pending requests for this environment are revoked");
  fireEvent.change(secret, { target: { value: "fixture-new-key" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(update).toHaveBeenCalledTimes(1));
  expect(update.mock.calls[0][1]).toMatchObject({ secret: "fixture-new-key", name: "Fixture", database: "fixture-db" });
  // Saving removes the input and clears the new key from the page.
  await waitFor(() => expect(screen.queryByLabelText("API key or password")).toBeNull());
  expect(container.innerHTML).not.toContain("fixture-new-key");
});

it("saving other connection fields with an empty secret keeps the stored key, but a new target needs the key", async () => {
  const update = vi.fn().mockResolvedValue({ ...env });
  render(withProps({ update }));
  fireEvent.click(screen.getByRole("button", { name: "Expand Connection" }));
  fireEvent.click(within(screen.getByRole("form", { name: "Connection" })).getByRole("button", { name: "Edit" }));
  const save = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
  const secret = screen.getByLabelText("API key or password") as HTMLInputElement;
  fireEvent.change(screen.getByRole("textbox", { name: "User" }), { target: { value: "fixture-user-2" } });
  expect(secret.required).toBe(true);
  expect(secret.placeholder).toBe("API key required for the new URL, database or user");
  expect(save.disabled).toBe(true);
  fireEvent.change(screen.getByRole("textbox", { name: "User" }), { target: { value: "fixture-user" } });
  fireEvent.click(within(screen.getByRole("form", { name: "Connection" })).getByRole("combobox", { name: "Protocol" }));
  fireEvent.mouseDown(screen.getByRole("option", { name: "XML-RPC" }));
  expect(secret.required).toBe(false);
  fireEvent.click(save);
  await waitFor(() => expect(update).toHaveBeenCalledTimes(1));
  expect(update.mock.calls[0][1]).toMatchObject({ secret: "", protocol: "xmlrpc", login: "fixture-user" });
});

// Environment proxy.
const proxyForm = () => screen.getByRole("form", { name: "Connection" });
function editConnection() {
  fireEvent.click(screen.getByRole("button", { name: "Expand Connection" }));
  fireEvent.click(within(proxyForm()).getByRole("button", { name: "Edit" }));
}
function chooseOption(label: string, option: string) {
  fireEvent.click(within(proxyForm()).getByRole("combobox", { name: label }));
  fireEvent.mouseDown(screen.getByRole("option", { name: option }));
}

it("ignores unchanged submissions and disables Save again when edits are reverted", async () => {
  vi.mocked(ipc.environmentProxy).mockResolvedValue({ mode: "inherit", id: null });
  vi.mocked(ipc.saveEnvironmentProxy).mockClear();
  const update = vi.fn();
  render(withProps({ update }));
  editConnection();
  await within(proxyForm()).findByRole("combobox", { name: "Environment proxy" });
  const save = screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
  expect(save.disabled).toBe(true);
  const db = within(proxyForm()).getByRole("textbox", { name: "Database" });
  fireEvent.change(db, { target: { value: "other-db" } });
  fireEvent.change(db, { target: { value: "  fixture-db  " } });
  expect(save.disabled).toBe(true);
  chooseOption("Protocol", "XML-RPC");
  expect(save.disabled).toBe(false);
  chooseOption("Protocol", "JSON-RPC");
  expect(save.disabled).toBe(true);
  chooseOption("Environment proxy", "Direct connection");
  expect(save.disabled).toBe(false);
  chooseOption("Environment proxy", "Default (direct)");
  expect(save.disabled).toBe(true);
  fireEvent.submit(proxyForm());
  expect(update).not.toHaveBeenCalled();
  expect(ipc.saveEnvironmentProxy).not.toHaveBeenCalled();
  expect(screen.queryByRole("alertdialog")).toBeNull();
});

const office = { id: "office", name: "Office", url: "http://proxy.example.test:3128", username: "", password: "", environments: 0 };
const vpn = { id: "vpn", name: "VPN", url: "socks5h://vpn.example.test:1080", username: "••••••••••••", password: "••••••••••••", environments: 1 };

it("shows the default proxy and switches the environment to a named proxy or direct", async () => {
  vi.mocked(ipc.saveEnvironmentProxy).mockClear();
  vi.mocked(ipc.proxies).mockResolvedValue({ proxies: [office, vpn], default: "office" });
  vi.mocked(ipc.environmentProxy).mockResolvedValue({ mode: "inherit", id: null });
  const update = vi.fn().mockResolvedValue({ ...env });
  render(withProps({ update }));
  fireEvent.click(screen.getByRole("button", { name: "Expand Connection" }));
  expect(await within(proxyForm()).findByText("Default (Office)")).toBeTruthy();
  fireEvent.click(within(proxyForm()).getByRole("button", { name: "Edit" }));
  fireEvent.click(await within(proxyForm()).findByRole("combobox", { name: "Environment proxy" }));
  expect(within(screen.getByRole("listbox", { name: "Environment proxy" })).getAllByRole("option").map((o) => o.textContent)).toEqual(["Default (Office)", "Office", "VPN", "Direct connection"]);
  fireEvent.mouseDown(screen.getByRole("option", { name: "VPN" }));
  vi.mocked(ipc.environmentProxy).mockResolvedValue({ mode: "profile", id: "vpn" });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(ipc.saveEnvironmentProxy).toHaveBeenCalledWith("fixture", { mode: "profile", id: "vpn" }));
  expect(update).toHaveBeenCalledTimes(1);
  expect(await within(proxyForm()).findByText("VPN")).toBeTruthy();
  // Credentials are never part of the environment form.
  expect(within(proxyForm()).queryByLabelText("Proxy password")).toBeNull();
  vi.mocked(ipc.proxies).mockResolvedValue({ proxies: [], default: null });
});

it("only saves the proxy when it changed", async () => {
  vi.mocked(ipc.saveEnvironmentProxy).mockClear();
  vi.mocked(ipc.environmentProxy).mockResolvedValue({ mode: "inherit", id: null });
  const update = vi.fn().mockResolvedValue({ ...env });
  render(withProps({ update }));
  fireEvent.click(screen.getByRole("button", { name: "Expand Connection" }));
  expect(await within(proxyForm()).findByText("Default (direct)")).toBeTruthy();
  fireEvent.click(within(proxyForm()).getByRole("button", { name: "Edit" }));
  chooseOption("Protocol", "XML-RPC");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(update).toHaveBeenCalledTimes(1));
  expect(ipc.saveEnvironmentProxy).not.toHaveBeenCalled();
});

it("asks before saving the connection when the environment has pending requests", async () => {
  vi.mocked(ipc.environmentProxy).mockResolvedValue({ mode: "inherit", id: null });
  const update = vi.fn().mockResolvedValue({ ...env });
  const pending: Pending[] = [{ id: "p1", client_id: null, client_label: null, environment_id: "fixture", environment_name: "Fixture", model: "res.partner", method: "write", effect: "write", args: [], kwargs: {}, context: {}, created_at: "2026-10-16T00:00:00Z", expires_at: "2026-10-16T00:00:00Z" }];
  render(withProps({ update, pending }));
  editConnection();
  // Editing before the proxy loads still shows the selector when ready.
  expect(await within(proxyForm()).findByRole("combobox", { name: "Environment proxy" })).toBeTruthy();
  chooseOption("Protocol", "XML-RPC");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  const confirm = await screen.findByRole("alertdialog");
  expect(confirm.textContent).toContain("There is 1 pending approval");
  expect(update).not.toHaveBeenCalled();
  fireEvent.click(within(confirm).getByRole("button", { name: "Save and revoke" }));
  await waitFor(() => expect(update).toHaveBeenCalledTimes(1));
});

it("keeps the environment being edited when the filter excludes it", () => {
  localStorage.setItem("odx.collapsed.connection", "0");
  const other: Environment = { ...env, id: "other", name: "Other", database: "other-db" };
  render(withProps({ envs: [env, other] }));
  fireEvent.click(within(screen.getByRole("form", { name: "Connection" })).getByRole("button", { name: "Edit" }));
  fireEvent.change(screen.getByRole("textbox", { name: "Database" }), { target: { value: "renamed-db" } });
  fireEvent.change(screen.getByRole("combobox", { name: "Filter environments" }), { target: { value: "other" } });
  expect((screen.getByRole("textbox", { name: "Database" }) as HTMLInputElement).value).toBe("renamed-db");
  fireEvent.change(screen.getByRole("combobox", { name: "Filter environments" }), { target: { value: "nothing" } });
  expect(screen.getByText("No matching environments")).toBeTruthy();
  expect((screen.getByRole("textbox", { name: "Database" }) as HTMLInputElement).value).toBe("renamed-db");
});

it("filters by any of the chosen write modes and shows them as chips", () => {
  const envs: Environment[] = (["read_only", "approval", "temporary", "permanent"] as const).map((write_mode) => ({ ...env, id: write_mode, name: write_mode, write_mode }));
  render(withProps({ envs }));
  const list = screen.getByRole("listbox", { name: "Environments" });
  fireEvent.click(screen.getByRole("button", { name: "Filters" }));
  const modes = within(screen.getByRole("dialog", { name: "Filters" })).getByRole("list", { name: "Filter by write mode" });
  expect(within(modes).getAllByRole("checkbox").map((box) => box.closest("label")!.textContent)).toEqual(["Read-only1", "Approval required1", "Temporary writes1", "Permanent writes1"]);
  fireEvent.click(within(modes).getByRole("checkbox", { name: /Temporary/ }));
  fireEvent.click(within(modes).getByRole("checkbox", { name: /Permanent/ }));
  expect(within(list).getAllByRole("option").map((o) => o.querySelector("strong")!.textContent)).toEqual(["permanent", "temporary"]);
  fireEvent.click(screen.getByRole("button", { name: "Remove filter Permanent writes" }));
  expect(within(list).getAllByRole("option")).toHaveLength(1);
  fireEvent.keyDown(screen.getByRole("combobox", { name: "Filter environments" }), { key: "Backspace" });
  expect(within(list).getAllByRole("option")).toHaveLength(4);
});

it("adds tag filters from the search with # and from the list, and removes them with Backspace", () => {
  const a: Environment = { ...env, id: "a", name: "Alpha", tags: ["prod", "Cliente A"] };
  const b: Environment = { ...env, id: "b", name: "Beta", tags: ["staging", "Cliente A"] };
  render(withProps({ envs: [a, b] }));
  const list = screen.getByRole("listbox", { name: "Environments" });
  const search = screen.getByRole("combobox", { name: "Filter environments" });
  fireEvent.change(search, { target: { value: "#st" } });
  // A tag query does not filter the list by its text.
  expect(within(list).getAllByRole("option")).toHaveLength(2);
  const suggestions = screen.getByRole("listbox", { name: "Filter by tag" });
  expect(within(suggestions).getAllByRole("option").map((o) => o.textContent)).toEqual(["staging"]);
  fireEvent.keyDown(search, { key: "Enter" });
  expect((search as HTMLInputElement).value).toBe("");
  expect(screen.queryByRole("listbox", { name: "Filter by tag" })).toBeNull();
  expect(within(list).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("Beta")]);
  expect(screen.getByRole("status").textContent).toContain("1 of 2 environments");
  fireEvent.keyDown(search, { key: "Backspace" });
  expect(within(list).getAllByRole("option")).toHaveLength(2);
  // A tag in a row selects the row; it does not filter.
  fireEvent.click(within(within(list).getAllByRole("option")[1]).getByText("staging"));
  expect(within(list).getAllByRole("option")[1].getAttribute("aria-selected")).toBe("true");
  expect(screen.queryByRole("button", { name: "Remove filter staging" })).toBeNull();
  expect(within(list).getAllByRole("option")).toHaveLength(2);
});

it("says when the filters hide the selected environment and clears them from there", () => {
  const a: Environment = { ...env, id: "a", name: "Alpha" };
  const b: Environment = { ...env, id: "b", name: "Beta" };
  render(withProps({ envs: [a, b], focusId: "a" }));
  fireEvent.change(screen.getByRole("combobox", { name: "Filter environments" }), { target: { value: "beta" } });
  expect(screen.getByText("Alpha is hidden by the current filters.")).toBeTruthy();
  fireEvent.click(screen.getAllByRole("button", { name: "Clear filters" }).at(-1)!);
  expect(screen.queryByText("Alpha is hidden by the current filters.")).toBeNull();
  expect(screen.getAllByRole("option")).toHaveLength(2);
});

it("filters by tags and edits the selected environment's tags", async () => {
  const a: Environment = { ...env, id: "a", name: "Alpha", tags: ["prod", "Cliente A"] };
  const b: Environment = { ...env, id: "b", name: "Beta", tags: ["staging", "Cliente A"] };
  const refresh = vi.fn().mockResolvedValue(undefined);
  render(withProps({ envs: [a, b], refresh }));
  const list = screen.getByRole("listbox", { name: "Environments" });
  const filterButton = screen.getByRole("button", { name: "Filters" });
  fireEvent.click(filterButton);
  const panel = screen.getByRole("dialog", { name: "Filters" });
  const tagBoxes = within(within(panel).getByRole("list", { name: "Filter by tag" })).getAllByRole("checkbox");
  expect(tagBoxes.map((box) => box.closest("label")!.textContent)).toEqual(["Cliente A2", "prod1", "staging1"]);
  fireEvent.click(within(panel).getByRole("checkbox", { name: /Cliente A/ }));
  expect(within(list).getAllByRole("option")).toHaveLength(2);
  fireEvent.click(within(panel).getByRole("checkbox", { name: /staging/ }));
  expect(within(list).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("Beta")]);
  expect(filterButton.textContent).toContain("2");
  // Escape closes the panel; active filters stay removable from the toolbar.
  fireEvent.keyDown(panel, { key: "Escape" });
  expect(screen.queryByRole("dialog", { name: "Filters" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Remove filter staging" }));
  expect(within(list).getAllByRole("option")).toHaveLength(2);
  fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
  expect(within(list).getAllByRole("option")).toHaveLength(2);
  expect(screen.queryByRole("button", { name: "Remove filter Cliente A" })).toBeNull();
  // Text search also matches tags.
  fireEvent.change(screen.getByRole("combobox", { name: "Filter environments" }), { target: { value: "staging" } });
  expect(within(list).getAllByRole("option")).toHaveLength(1);

  fireEvent.click(screen.getByRole("button", { name: "Remove tag prod" }));
  await waitFor(() => expect(ipc.setTags).toHaveBeenCalledWith("a", ["Cliente A"]));
  await waitFor(() => expect(refresh).toHaveBeenCalled());
});

it("shows the row tags that fit whole and counts the rest", () => {
  const saved = HTMLElement.prototype.getBoundingClientRect;
  // Each tag is 30px wide with 3px gaps in a 70px box at x=100: two fit.
  const inTags = (el: HTMLElement) => !!el.parentElement?.classList.contains("flex-wrap") && el.parentElement.parentElement?.tagName === "SPAN";
  HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement) {
    const left = inTags(this) ? 100 + [...this.parentElement!.children].indexOf(this) * 33 : 100;
    const width = inTags(this) ? 30 : this.classList.contains("flex-wrap") ? 70 : 0;
    return { left, right: left + width, top: 0, bottom: 16, width, height: 16, x: left, y: 0, toJSON: () => ({}) } as DOMRect;
  };
  try {
    render(withProps({ envs: [{ ...env, tags: ["a", "b", "c", "d"] }] }));
    const more = within(screen.getByRole("option")).getByText("+2");
    expect(more.getAttribute("data-tip")).toBe("c, d");
  } finally {
    HTMLElement.prototype.getBoundingClientRect = saved;
  }
});

it("summarizes and clears filters, shows host and tags, and moves with arrow keys", () => {
  const envs: Environment[] = ["Gamma", "Alpha", "Beta"].map((name) => ({ ...env, id: name, name, url: `https://${name.toLowerCase()}.example.test`, tags: name === "Beta" ? ["a", "b", "c", "d"] : [] }));
  render(withProps({ envs }));
  const list = screen.getByRole("listbox", { name: "Environments" });
  const options = () => within(list).getAllByRole("option");
  expect(options().map((o) => o.querySelector("strong")!.textContent)).toEqual(["Alpha", "Beta", "Gamma"]);
  expect(options()[1].textContent).toContain("beta.example.test · fixture-db");
  expect(options()[1].textContent).toContain("abcd");
  expect(options().map((o) => o.tabIndex)).toEqual([0, -1, -1]);
  options()[0].focus();
  fireEvent.keyDown(options()[0], { key: "ArrowDown" });
  expect(document.activeElement).toBe(options()[1]);
  expect(options()[1].getAttribute("aria-selected")).toBe("true");

  const search = screen.getByRole("combobox", { name: "Filter environments" });
  fireEvent.change(search, { target: { value: "zzz" } });
  expect(screen.getByRole("status").textContent).toContain("0 of 3 environments");
  fireEvent.click(within(list).getByRole("button", { name: "Clear filters" }));
  expect((search as HTMLInputElement).value).toBe("");
  fireEvent.change(search, { target: { value: "gam" } });
  fireEvent.keyDown(search, { key: "Escape" });
  expect((search as HTMLInputElement).value).toBe("");
});

it("resizes the list with the keyboard, clamps and remembers the width", () => {
  localStorage.removeItem("odx.environments.listWidth");
  render(withProps({}));
  const handle = screen.getByRole("separator", { name: "Resize environment list" });
  expect(handle.getAttribute("aria-valuenow")).toBe("300");
  fireEvent.keyDown(handle, { key: "ArrowRight", shiftKey: true });
  expect(handle.getAttribute("aria-valuenow")).toBe("364");
  fireEvent.keyDown(handle, { key: "End" });
  expect(handle.getAttribute("aria-valuenow")).toBe("600");
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(handle.getAttribute("aria-valuenow")).toBe("600");
  expect(localStorage.getItem("odx.environments.listWidth")).toBe("600");
  cleanup();
  render(withProps({}));
  expect(screen.getByRole("separator").getAttribute("aria-valuenow")).toBe("600");
  fireEvent.doubleClick(screen.getByRole("separator"));
  expect(screen.getByRole("separator").getAttribute("aria-valuenow")).toBe("300");
  localStorage.removeItem("odx.environments.listWidth");
});

it("focuses the search with Ctrl+F or / and starts a new environment with Ctrl+N", () => {
  const setCreating = vi.fn();
  render(withProps({ setCreating }));
  const search = screen.getByRole("combobox", { name: "Filter environments" });
  fireEvent.keyDown(window, { key: "f", ctrlKey: true });
  expect(document.activeElement).toBe(search);
  search.blur();
  fireEvent.keyDown(document.body, { key: "/" });
  expect(document.activeElement).toBe(search);
  // Spanish layouts type "/" with Shift+7.
  search.blur();
  fireEvent.keyDown(document.body, { key: "/", shiftKey: true });
  expect(document.activeElement).toBe(search);
  // While typing, / is just a character.
  fireEvent.change(search, { target: { value: "a" } });
  const event = new KeyboardEvent("keydown", { key: "/", bubbles: true, cancelable: true });
  search.dispatchEvent(event);
  expect(event.defaultPrevented).toBe(false);
  fireEvent.keyDown(window, { key: "n", ctrlKey: true });
  expect(setCreating).toHaveBeenCalledWith(true);
});

it("keeps quick tag edits and treats tags differing in case as one", async () => {
  const a: Environment = { ...env, id: "a", name: "Alpha", tags: ["Prod", "x", "y"] };
  const b: Environment = { ...env, id: "b", name: "Beta", tags: ["prod"] };
  vi.mocked(ipc.setTags).mockClear();
  // Props keep the old tags (nothing refreshes them); saves go out one at a time, in order.
  vi.mocked(ipc.setTags).mockResolvedValue(undefined as never);
  render(withProps({ envs: [a, b] }));
  fireEvent.click(screen.getByRole("button", { name: "Remove tag x" }));
  fireEvent.click(screen.getByRole("button", { name: "Remove tag y" }));
  await waitFor(() => expect(vi.mocked(ipc.setTags).mock.calls).toEqual([["a", ["Prod", "y"]], ["a", ["Prod"]]]));
  fireEvent.click(screen.getByRole("button", { name: "Filters" }));
  const box = screen.getByRole("checkbox", { name: /Prod/ });
  expect(box.closest("label")!.textContent).toBe("Prod2");
  fireEvent.click(box);
  expect(within(screen.getByRole("listbox", { name: "Environments" })).getAllByRole("option")).toHaveLength(2);
  vi.mocked(ipc.setTags).mockResolvedValue(undefined as never);
});

it("opens with the requested environment selected", () => {
  const other: Environment = { ...env, id: "other", name: "Other" };
  render(withProps({ envs: [env, other], focusId: "other" }));
  expect(screen.getByRole("option", { name: /Other/ }).getAttribute("aria-selected")).toBe("true");
});

it("keeps the create form and its draft when asked to show an environment, and selects it on cancel", () => {
  const other: Environment = { ...env, id: "other", name: "Other" };
  const setCreating = vi.fn();
  const { rerender } = render(withProps({ envs: [env, other], creating: true, setCreating }));
  rerender(withProps({ envs: [env, other], creating: true, setCreating, focusId: "other" }));
  expect(screen.getByRole("status").textContent).toBe("Finish or cancel the new environment to show Other.");
  expect(screen.getByRole("heading", { name: "New environment" })).toBeTruthy();
  expect(setCreating).not.toHaveBeenCalled();
  rerender(withProps({ envs: [env, other], creating: false, setCreating, focusId: "other" }));
  expect(screen.queryByText(/Finish or cancel/)).toBeNull();
  expect(screen.getByRole("option", { name: /Other/ }).getAttribute("aria-selected")).toBe("true");
});

it("groups databases of one server and adds another with its URL, user and proxy but no API key", async () => {
  // The detail pane reads the proxy too, so a one-off mock would be spent there.
  vi.mocked(ipc.environmentProxy).mockResolvedValue({ mode: "profile", id: "vpn" });
  const sibling: Environment = { ...env, id: "sibling", name: "Sibling", database: "sibling-db", login: "other-user" };
  const lone: Environment = { ...env, id: "lone", name: "Lone", url: "https://lone.test" };
  const setCreating = vi.fn();
  const draftRef: Parameters<typeof EnvironmentsPage>[0]["draftRef"] = { current: null };
  render(withProps({ envs: [env, sibling, lone], setCreating, draftRef }));
  const group = screen.getByRole("group", { name: "example.test" });
  expect(within(group).getAllByRole("option").map((o) => o.dataset.id)).toEqual(["fixture", "sibling"]);
  expect(within(group).getByText("sibling-db · other-user")).toBeTruthy();
  expect(screen.queryByRole("group", { name: "lone.test" })).toBeNull();
  fireEvent.click(within(group).getByRole("button", { name: /example\.test/ }));
  expect(within(group).queryAllByRole("option")).toHaveLength(0);
  fireEvent.click(within(group).getByRole("button", { name: "Add another database" }));
  await waitFor(() => expect(setCreating).toHaveBeenCalledWith(true));
  expect(draftRef!.current).toEqual({ values: { name: "", url: env.url, database: "", login: env.login, secret: "", protocol: env.protocol }, tags: [], proxy: "p:vpn" });
  vi.mocked(ipc.environmentProxy).mockResolvedValue({ mode: "inherit", id: null });
});

it("acts on the focused environment with Delete, F2 and Ctrl+D", async () => {
  render(withProps({}));
  const option = () => screen.getByRole("option", { name: /Fixture/ });
  fireEvent.keyDown(option(), { key: "Delete" });
  expect(dialog().textContent).toContain("This cannot be undone");
  fireEvent.click(within(dialog()).getByRole("button", { name: "Back" }));
  fireEvent.keyDown(option(), { key: "d", ctrlKey: true });
  expect((within(dialog()).getByRole("textbox") as HTMLInputElement).value).toContain("Fixture");
  fireEvent.click(within(dialog()).getByRole("button", { name: "Back" }));
  fireEvent.keyDown(option(), { key: "F2" });
  await waitFor(() => expect(document.activeElement?.getAttribute("aria-label")).toBe("Name"));
});

it("creating the first environment leaves the list empty instead of saying nothing matches", () => {
  render(withProps({ envs: [], creating: true }));
  expect(screen.queryByText("No matches")).toBeNull();
});

it("edits a rule from the environment, keeping its target, id and current expiry", async () => {
  const { ipc } = await import("./ipc");
  const expires = new Date(Date.now() + 86_400_000).toISOString();
  const rule = { id: "r1", environment_id: "fixture", model: "res.partner", method: "write", kind: "fields", field_selectors: [{ kind: "exact", value: "name" }], context: { lang: "es_ES" },
    max_records: 5, expires_at: expires, revision: 1, created_at: "2026-10-01T00:00:00Z", expired: false };
  vi.mocked(ipc.rules).mockResolvedValue([rule] as never);
  const save = vi.fn().mockResolvedValue({});
  Object.assign(ipc, { saveRule: save });
  render(page());
  fireEvent.click(screen.getByRole("button", { name: "Rules" }));
  fireEvent.click(await screen.findByRole("button", { name: "Edit rule" }));
  expect(screen.getByRole("combobox", { name: "Scope" })).toHaveProperty("disabled", true);
  expect(screen.getByRole("combobox", { name: "Action" })).toHaveProperty("disabled", true);
  fireEvent.change(screen.getByRole("textbox", { name: /^Fields/ }), { target: { value: "name email" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(save).toHaveBeenCalledWith({ id: "r1", environment_id: "fixture", model: "res.partner", method: "write", kind: "fields",
    action: "approve", scope: { kind: "environment" }, name: "", model_selector: { kind: "exact", value: "res.partner" }, operations: ["write"],
    fields: ["name", "email"], field_selectors: [{ kind: "exact", value: "name" }, { kind: "exact", value: "email" }], values: undefined, context: { lang: "es_ES" }, max_records: 5, expires_at: expires }));
});

it("never turns an expired rule permanent on edit: it starts with a 24 h expiry", async () => {
  const rule = { id: "r2", environment_id: "fixture", model: "res.partner", method: "write", kind: "method", field_selectors: [], context: {},
    max_records: 1, expires_at: "2026-01-01T00:00:00Z", revision: 1, created_at: "2025-12-01T00:00:00Z", expired: true };
  vi.mocked(ipc.rules).mockResolvedValue([rule] as never);
  const save = vi.fn().mockResolvedValue({});
  Object.assign(ipc, { saveRule: save });
  render(page());
  fireEvent.click(screen.getByRole("button", { name: "Rules" }));
  fireEvent.click(await screen.findByRole("button", { name: "Edit rule" }));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(save).toHaveBeenCalled());
  const expires = Date.parse(save.mock.lastCall![0].expires_at);
  expect(expires - Date.now()).toBeGreaterThan(23 * 3_600_000);
  expect(expires - Date.now()).toBeLessThanOrEqual(24 * 3_600_000);
});

it("creates a global block from Rules without a pending approval", async () => {
  const { ipc } = await import("./ipc");
  const save = vi.fn().mockResolvedValue({});
  Object.assign(ipc, { saveRule: save });
  render(page());
  fireEvent.click(screen.getByRole("button", { name: "Rules" }));
  fireEvent.click(await screen.findByRole("button", { name: "Create rule" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).queryByText(/also approve this request/i)).toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Create rule" }));
  await waitFor(() => expect(save).toHaveBeenCalledWith(expect.objectContaining({
    environment_id: "fixture", action: "block", scope: { kind: "global" },
    operations: ["read"], model_selector: { kind: "all" }, method: "all",
  })));
  expect(save.mock.lastCall![0].expires_at).toBeNull();
});

it("creates and re-edits a regex through the real core rule contract", async () => {
  const dir = mkdtempSync(join(tmpdir(), "odx-rule-form-"));
  const bridge = (command: unknown) => JSON.parse(execFileSync("cargo", ["run", "--quiet", "--locked", "--manifest-path", "../../Cargo.toml", "-p", "odx-core", "--example", "rule_contract", "--", join(dir, "vault.sqlite3")], { input: JSON.stringify(command), encoding: "utf8" }));
  const save = vi.fn(async (draft) => bridge({ op: "save", draft }));
  vi.mocked(ipc.rules).mockImplementation(async () => bridge({ op: "list" }));
  Object.assign(ipc, { saveRule: save });
  try {
  render(page());
  fireEvent.click(screen.getByRole("button", { name: "Rules" }));
  fireEvent.click(await screen.findByRole("button", { name: "Create rule" }));
  let dialog = await screen.findByRole("alertdialog");
  fireEvent.click(within(dialog).getByRole("combobox", { name: "Condition" }));
  fireEvent.mouseDown(screen.getByRole("option", { name: "Only these fields" }));
  fireEvent.change(within(dialog).getByRole("textbox", { name: /^Fields/ }), { target: { value: "(?i)(token|password)" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Create rule" }));
  await waitFor(() => expect(save).toHaveBeenCalledWith(expect.objectContaining({ fields: undefined, field_selectors: [{ kind: "regex", pattern: "(?i)(token|password)" }] })));
  expect(await screen.findByText("/(?i)(token|password)/")).toBeTruthy();
  fireEvent.click(await screen.findByRole("button", { name: "Edit rule" }));
  dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByRole("textbox", { name: /^Fields/ })).toHaveProperty("value", "(?i)(token|password)");
  fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ fields: undefined, field_selectors: [{ kind: "regex", pattern: "(?i)(token|password)" }] })));
  const stored = bridge({ op: "list" });
  expect(stored[0]).toEqual(expect.objectContaining({ revision: 2, field_selectors: [{ kind: "regex", pattern: "(?i)(token|password)" }] }));
  const read = bridge({ op: "verify" });
  expect(read.fields).toEqual(["id", "name"]);
  expect(read.data[0]).toEqual(expect.objectContaining({ api_token: "[REDACTED]", password: "[REDACTED]" }));
  } finally { rmSync(dir, { recursive: true, force: true }); }
}, 120_000);

it("deletes a global rule directly from the environment rule list", async () => {
  const { ipc } = await import("./ipc");
  vi.mocked(ipc.rules).mockResolvedValue([{
    id: "global-rule", environment_id: "", model: "", method: "all", kind: "method",
    action: "block", scope: { kind: "global" }, operations: ["read"], model_selector: { kind: "all" },
    context: {}, max_records: 0, revision: 1, created_at: "2026-10-01T00:00:00Z", expired: false,
  }] as never);
  const remove = vi.fn().mockResolvedValue(undefined);
  Object.assign(ipc, { deleteRule: remove });
  render(page());
  fireEvent.click(screen.getByRole("button", { name: "Rules" }));
  fireEvent.click(await screen.findByRole("button", { name: "Delete rule" }));
  const confirm = await screen.findByRole("alertdialog");
  fireEvent.click(within(confirm).getByRole("button", { name: "Delete rule" }));
  await waitFor(() => expect(remove).toHaveBeenCalledWith("global-rule"));
});

it("groups by project ordered by stage (PRO -> PRE -> TEST -> DEV), pins environments and adds another user to the same DB", async () => {
  const pro: Environment = { ...env, id: "p", name: "Acme Pro", url: "https://erp.acme.test", project: "Acme", stage: "pro" };
  const pre: Environment = { ...env, id: "r", name: "Acme Pre", url: "https://pre.acme.test", project: "Acme", stage: "pre" };
  const test: Environment = { ...env, id: "t", name: "Acme Test", url: "https://test.acme.test", project: "Acme", stage: "test" };
  const setCreating = vi.fn();
  const draftRef: Parameters<typeof EnvironmentsPage>[0]["draftRef"] = { current: null };
  render(withProps({ envs: [test, pre, pro], setCreating, draftRef }));
  const group = screen.getByRole("group", { name: "Acme" });
  expect(within(group).getAllByRole("option").map((o) => o.dataset.id)).toEqual(["p", "r", "t"]);
  // Pin Acme Test to top.
  fireEvent.contextMenu(within(group).getByRole("option", { name: /Acme Test/ }));
  fireEvent.click(within(screen.getByRole("menu", { name: "Acme Test" })).getByRole("menuitem", { name: "Pin to top" }));
  const pinned = screen.getByRole("group", { name: "Pinned" });
  expect(within(pinned).getAllByRole("option").map((o) => o.dataset.id)).toEqual(["t"]);
  // Add another user to the same DB copies URL, database, project and stage, leaving login empty.
  fireEvent.contextMenu(within(group).getByRole("option", { name: /Acme Pro/ }));
  fireEvent.click(within(screen.getByRole("menu", { name: "Acme Pro" })).getByRole("menuitem", { name: "Add another user to this DB" }));
  await waitFor(() => expect(setCreating).toHaveBeenCalledWith(true));
  expect(draftRef!.current).toMatchObject({ values: { url: pro.url, database: pro.database, login: "", secret: "" }, project: "Acme", stage: "pro" });
});

// Open writes, write-mode dots, rejected credentials and connection errors.

it("shows open writes as a toolbar button whose menu names and selects them", () => {
  const quiet = envNamed("quiet");
  const open = envNamed("busy-test", { write_mode: "temporary" });
  const { rerender } = render(withProps({ envs: [quiet], closeOpenWrites: vi.fn().mockResolvedValue(undefined) }));
  expect(screen.queryByRole("button", { name: /open write/ })).toBeNull();
  rerender(withProps({ envs: [quiet, open], closeOpenWrites: vi.fn().mockResolvedValue(undefined) }));
  fireEvent.click(screen.getByRole("button", { name: "1 open write" }));
  const menu = screen.getByRole("menu", { name: "1 open write" });
  expect(within(menu).getByRole("menuitem", { name: /Close open writes/ })).toBeTruthy();
  fireEvent.click(within(menu).getByRole("menuitem", { name: "busy-test · Temporary writes" }));
  expect(screen.getByRole("heading", { level: 2 }).textContent).toContain("busy-test");
  // Only modes that can write carry a dot on the icon.
  const rows = screen.getAllByRole("option");
  expect(rows.find((row) => row.textContent?.includes("quiet"))!.querySelector('[data-tip="Read-only"]')).toBeNull();
  expect(rows.find((row) => row.textContent?.includes("busy-test"))!.querySelector('[data-tip="Temporary writes"]')).toBeTruthy();
});

it("filters to environments whose connection check failed", () => {
  const good = envNamed("good");
  const bad = envNamed("bad");
  health.set(good.id, "ok");
  health.set(bad.id, "unreachable");
  render(withProps({ envs: [good, bad] }));
  fireEvent.click(screen.getByRole("button", { name: "Filters" }));
  fireEvent.click(screen.getByRole("checkbox", { name: /Connection errors/ }));
  const names = screen.getAllByRole("option").map((row) => row.textContent);
  expect(names.some((n) => n?.includes("bad"))).toBe(true);
  expect(names.some((n) => n?.includes("good"))).toBe(false);
});

it("shows recent activity only when the details keep their full width and the column fits", async () => {
  expect(ROOM_FOR_ACTIVITY).toBe(1144);
  vi.mocked(ipc.activity).mockResolvedValue({ events: [
    { request_id: "r1", at: new Date().toISOString(), environment_id: env.id, client_label: "Claude", operation: "write:res.partner", outcome: "succeeded", write: true } as ActivityEvent,
  ], next_cursor: null });
  const width = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
  const observer = globalThis.ResizeObserver;
  globalThis.ResizeObserver = class { observe() {} disconnect() {} unobserve() {} } as unknown as typeof ResizeObserver;
  const paneWidth = (px: number) => Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get() { return this.classList.contains("detail-pane") ? px : 0; } });
  try {
    paneWidth(ROOM_FOR_ACTIVITY - 1);
    render(page());
    expect(screen.queryByRole("region", { name: "Recent activity" })).toBeNull();
    cleanup();
    paneWidth(ROOM_FOR_ACTIVITY);
    const openActivity = vi.fn();
    render(withProps({ openActivity }));
    const column = await screen.findByRole("region", { name: "Recent activity" });
    expect(await within(column).findByText("res.partner", { exact: false })).toBeTruthy();
    expect(vi.mocked(ipc.activity)).toHaveBeenCalledWith(null, { environment_id: env.id });
    fireEvent.click(within(column).getByRole("button", { name: "All activity" }));
    expect(openActivity).toHaveBeenCalledWith(env);
  } finally {
    if (width) Object.defineProperty(HTMLElement.prototype, "clientWidth", width);
    globalThis.ResizeObserver = observer;
  }
});

it("toggles bulk selection mode when multiple environments exist and keeps single-select uncluttered", () => {
  const { rerender } = render(withProps({ envs: [env] }));
  fireEvent.click(screen.getByRole("button", { name: "List actions" }));
  expect(screen.queryByRole("menuitem", { name: "Select multiple" })).toBeNull();
  fireEvent.keyDown(screen.getByRole("menu", { name: "List actions" }), { key: "Escape" });

  const a: Environment = { ...env, id: "a", name: "Alpha" };
  const b: Environment = { ...env, id: "b", name: "Beta" };
  const c: Environment = { ...env, id: "c", name: "Gamma" };
  rerender(withProps({ envs: [a, b, c] }));
  expect(screen.queryByRole("checkbox")).toBeNull();

  selectMultiple();
  expect(screen.getByRole("button", { name: "Select all (3)" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Cancel" })).toBeTruthy();
  expect(screen.getAllByRole("checkbox")).toHaveLength(3);
  expect(screen.getByRole("heading", { name: "Select environments" })).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Select all (3)" }));
  expect(screen.getByRole("heading", { name: "3 environments selected" })).toBeTruthy();
  expect(screen.getAllByRole("button", { name: "Clear" }).length).toBeGreaterThanOrEqual(1);

  fireEvent.click(screen.getAllByRole("button", { name: "Cancel" })[0]);
  expect(screen.queryByRole("checkbox")).toBeNull();
  expect(screen.queryByRole("heading", { name: "3 environments selected" })).toBeNull();
});

it("selects multiple environments and applies bulk tags, proxy, and credentials", async () => {
  const a: Environment = { ...env, id: "a", name: "Alpha", login: "alpha@test", tags: ["existing"] };
  const b: Environment = { ...env, id: "b", name: "Beta", login: "beta@test", tags: ["existing", "legacy"] };
  const c: Environment = { ...env, id: "c", name: "Gamma", login: "gamma@test", tags: [] };
  const refresh = vi.fn().mockResolvedValue(undefined);
  const updateEnvironment = vi.fn().mockResolvedValue(env);
  vi.mocked(ipc.proxies).mockResolvedValue({ proxies: [office, vpn], default: "office" });
  vi.mocked(ipc.setTags).mockClear();
  vi.mocked(ipc.saveEnvironmentProxy).mockClear();
  vi.mocked(forgetHealth).mockClear();
  Object.assign(ipc, { updateEnvironment });

  render(withProps({ envs: [a, b, c], refresh }));
  selectMultiple();
  fireEvent.click(screen.getByRole("checkbox", { name: "Alpha" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Beta" }));
  expect(screen.getByRole("heading", { name: "2 environments selected" })).toBeTruthy();

  // Add tag across selected environments.
  const tagInput = screen.getByRole("combobox", { name: "Add tag" });
  fireEvent.change(tagInput, { target: { value: "critical" } });
  fireEvent.click(screen.getByRole("button", { name: "Add tag" }));
  await waitFor(() => expect(ipc.setTags).toHaveBeenCalledTimes(2));
  expect(vi.mocked(ipc.setTags).mock.calls).toEqual([
    ["a", ["existing", "critical"]],
    ["b", ["existing", "legacy", "critical"]],
  ]);
  expect(forgetHealth).toHaveBeenCalledWith("a");
  expect(forgetHealth).toHaveBeenCalledWith("b");
  expect(refresh).toHaveBeenCalled();
  expect(screen.getByRole("status").textContent).toContain("Updated 2 environments");

  // Remove existing tag only from environments that have it.
  vi.mocked(ipc.setTags).mockClear();
  fireEvent.click(screen.getByRole("button", { name: "Remove tag legacy from selected" }));
  await waitFor(() => expect(ipc.setTags).toHaveBeenCalledTimes(1));
  expect(ipc.setTags).toHaveBeenCalledWith("b", ["existing"]);
  expect(screen.getByRole("status").textContent).toContain("Updated 1 environment");

  // Change proxy across selected environments.
  const proxyCombo = await screen.findByRole("combobox", { name: "Environment proxy" });
  fireEvent.click(proxyCombo);
  fireEvent.mouseDown(screen.getByRole("option", { name: "VPN" }));
  fireEvent.click(screen.getByRole("button", { name: "Apply proxy" }));
  await waitFor(() => expect(ipc.saveEnvironmentProxy).toHaveBeenCalledTimes(2));
  expect(vi.mocked(ipc.saveEnvironmentProxy).mock.calls).toEqual([
    ["a", { mode: "profile", id: "vpn" }],
    ["b", { mode: "profile", id: "vpn" }],
  ]);

  // Update credentials leaving User blank (preserves each env's login).
  const secretInput = screen.getByLabelText("API key or password") as HTMLInputElement;
  fireEvent.change(secretInput, { target: { value: "bulk-secret" } });
  fireEvent.click(screen.getByRole("button", { name: "Update credentials" }));
  await waitFor(() => expect(updateEnvironment).toHaveBeenCalledTimes(2));
  expect(updateEnvironment.mock.calls[0]).toEqual(["a", expect.objectContaining({ login: "alpha@test", secret: "bulk-secret" })]);
  expect(updateEnvironment.mock.calls[1]).toEqual(["b", expect.objectContaining({ login: "beta@test", secret: "bulk-secret" })]);
  expect(secretInput.value).toBe("");
  vi.mocked(ipc.proxies).mockResolvedValue({ proxies: [], default: null });
});

it("asks before bulk-updating credentials of environments with pending requests", async () => {
  const a: Environment = { ...env, id: "a", name: "Alpha" };
  const b: Environment = { ...env, id: "b", name: "Beta" };
  const updateEnvironment = vi.fn().mockResolvedValue(env);
  Object.assign(ipc, { updateEnvironment });
  const pending: Pending[] = [{ id: "p1", client_id: null, client_label: null, environment_id: "b", environment_name: "Beta", model: "res.partner", method: "write", effect: "write", args: [], kwargs: {}, context: {}, created_at: "2026-10-16T00:00:00Z", expires_at: "2026-10-16T00:00:00Z" }];
  render(withProps({ envs: [a, b], pending }));
  selectMultiple();
  fireEvent.click(screen.getByRole("checkbox", { name: "Alpha" }));
  fireEvent.click(screen.getByRole("checkbox", { name: "Beta" }));
  fireEvent.change(screen.getByLabelText("API key or password"), { target: { value: "bulk-secret" } });
  fireEvent.click(screen.getByRole("button", { name: "Update credentials" }));
  const confirm = await screen.findByRole("alertdialog");
  expect(confirm.textContent).toContain("There is 1 pending approval");
  expect(updateEnvironment).not.toHaveBeenCalled();
  fireEvent.click(within(confirm).getByRole("button", { name: "Save and revoke" }));
  await waitFor(() => expect(updateEnvironment).toHaveBeenCalledTimes(2));
});

it("gives each part of the page only the plugins placed there", () => {
  const plugins = [pluginFixture({ id: "b", name: "Button one", placements: ["environment"] }), pluginFixture({ id: "t", name: "Tab one", placements: ["environment_tab"] }), pluginFixture({ id: "p", name: "Page one", placements: ["page"] })];
  const openPlugin = vi.fn();
  render(withProps({ plugins, openPlugin, renderPlugin: (plugin) => <p>drawn {plugin.id}</p> }));
  fireEvent.click(screen.getByRole("button", { name: "Button one" }));
  expect(openPlugin).toHaveBeenCalledWith("b", env);
  fireEvent.click(screen.getByRole("button", { name: "Tab one" }));
  expect(screen.getByText("drawn t")).toBeTruthy();
  expect(screen.queryByText("drawn b")).toBeNull();
  expect(screen.queryByText("Page one")).toBeNull();
});

it("asks an imported environment without a key for facts only on a click", async () => {
  const plugin = pluginFixture({ environment_facts: [{ key: "version", label: "Version", kind: "server_version" }] } as unknown as Partial<ReturnType<typeof pluginFixture>>);
  vi.mocked(ipc.environmentFactsGet).mockClear().mockResolvedValue([]);
  render(withProps({ envs: [{ ...env, has_secret: false }], plugins: [plugin] }));
  const panel = within(await screen.findByRole("region", { name: "Metadata" }));
  await act(async () => { await Promise.resolve(); });
  expect(ipc.environmentFactsGet).not.toHaveBeenCalled();
  fireEvent.click(panel.getByRole("button", { name: "Refresh" }));
  await waitFor(() => expect(ipc.environmentFactsGet).toHaveBeenCalledWith(env.id, true));
});

it("loads facts when their plugin is turned on, shows a page's report at once and says when a refresh fails", async () => {
  const fact = { plugin_id: "p1", plugin_name: "Helper", key: "branch", label: "Branch", value: "main", computed_at: "2026-12-01T10:00:00Z" };
  const plugin = pluginFixture({ environment_facts: [{ key: "branch", label: "Branch", kind: "bridge" }] } as unknown as Partial<ReturnType<typeof pluginFixture>>);
  vi.mocked(ipc.environmentFactsGet).mockClear().mockResolvedValue([]);
  const { rerender } = render(withProps({}));
  await waitFor(() => expect(ipc.environmentFactsGet).toHaveBeenCalledOnce());
  expect(screen.queryByRole("region", { name: "Metadata" })).toBeNull();
  vi.mocked(ipc.environmentFactsGet).mockResolvedValue([fact]);
  vi.mocked(ipc.environmentFactsCached).mockResolvedValueOnce({ [env.id]: [fact] });
  rerender(withProps({ plugins: [plugin] }));
  const panel = within(await screen.findByRole("region", { name: "Metadata" }));
  expect(await panel.findByText("main")).toBeTruthy();
  act(() => reportedFact({ environmentId: env.id, fact: { ...fact, value: "release" } }));
  expect(panel.getByText("release")).toBeTruthy();
  expect(panel.queryByText("main")).toBeNull();
  vi.mocked(ipc.environmentFactsGet).mockRejectedValueOnce({ code: "app.invalid_input" });
  fireEvent.click(panel.getByRole("button", { name: "Refresh" }));
  expect(await panel.findByRole("alert")).toBeTruthy();
  expect(panel.getByText("release")).toBeTruthy();
  vi.mocked(ipc.environmentFactsGet).mockResolvedValue([]);
});

it("asks for the open environment's facts again when another plugin changes, since its rules may have emptied them", async () => {
  const fact = { plugin_id: "p1", plugin_name: "Helper", key: "branch", label: "Branch", value: "main", computed_at: "2026-12-01T10:00:00Z" };
  const plugin = pluginFixture({ environment_facts: [{ key: "branch", label: "Branch", kind: "server_version" }] } as unknown as Partial<ReturnType<typeof pluginFixture>>);
  const guard = pluginFixture({ id: "guard", name: "Guard" });
  vi.mocked(ipc.environmentFactsGet).mockClear().mockResolvedValue([fact]);
  vi.mocked(ipc.environmentFactsCached).mockResolvedValueOnce({ [env.id]: [fact] });
  const { rerender } = render(withProps({ plugins: [plugin, guard] }));
  const panel = within(await screen.findByRole("region", { name: "Metadata" }));
  expect(await panel.findByText("main")).toBeTruthy();
  let answer: (facts: typeof fact[]) => void = () => undefined;
  vi.mocked(ipc.environmentFactsGet).mockReturnValue(new Promise((resolve) => { answer = resolve; }));
  vi.mocked(ipc.environmentFactsCached).mockResolvedValueOnce({});
  rerender(withProps({ plugins: [plugin] }));
  await waitFor(() => expect(panel.queryByText("main")).toBeNull());
  await act(async () => answer([{ ...fact, value: "release" }]));
  expect(await panel.findByText("release")).toBeTruthy();
  vi.mocked(ipc.environmentFactsGet).mockResolvedValue([]);
});

it("asks before another environment replaces unsaved edits, and only then", () => {
  const other: Environment = { ...env, id: "other", name: "Other" };
  render(withProps({ envs: [env, other], focusId: env.id }));
  const row = (name: string) => screen.getByRole("option", { name: new RegExp(name) });
  fireEvent.click(screen.getByRole("button", { name: "Expand Connection" }));
  fireEvent.click(within(screen.getByRole("form", { name: "Connection" })).getByRole("button", { name: "Edit" }));
  const user = () => within(screen.getByRole("form", { name: "Connection" })).getByRole("textbox", { name: "User" });
  fireEvent.change(user(), { target: { value: "someone.else" } });
  fireEvent.click(row("Other"));
  expect(dialog().textContent).toContain("Discard changes?");
  fireEvent.click(within(dialog()).getByRole("button", { name: "Back" }));
  expect((user() as HTMLInputElement).value).toBe("someone.else");
  fireEvent.click(row("Other"));
  fireEvent.click(within(dialog()).getByRole("button", { name: "Discard changes" }));
  return waitFor(() => {
    expect(row("Other").getAttribute("aria-selected")).toBe("true");
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});

it("asks before dropping a new environment that was being typed", () => {
  const setCreating = vi.fn();
  render(withProps({ creating: true, setCreating }));
  fireEvent.click(screen.getByRole("option", { name: new RegExp(env.name) }));
  expect(setCreating, "nothing typed yet").toHaveBeenCalledWith(false);
  setCreating.mockClear();
  fireEvent.change(screen.getByLabelText(/^Odoo URL/), { target: { value: "https://new.example.test" } });
  fireEvent.click(screen.getByRole("option", { name: new RegExp(env.name) }));
  expect(setCreating).not.toHaveBeenCalled();
  expect(dialog()).toBeTruthy();
});

it("shows the environments with open writes also when the request is what opens the page", () => {
  const open: Environment = { ...env, id: "open", name: "Open one", write_mode: "permanent" };
  render(withProps({ envs: [env, open], openWritesSignal: 1 }));
  expect(screen.getAllByRole("option").map((option) => option.getAttribute("data-id"))).toEqual(["open"]);
});

it("saves the notes agents read and keeps what was typed when that fails", async () => {
  const refresh = vi.fn().mockResolvedValue(undefined);
  vi.mocked(ipc.setNotes).mockRejectedValueOnce({ code: "app.persistence" }).mockImplementation(async (id, notes) => ({ ...env, id, notes: notes.trim() }));
  render(withProps({ refresh }));
  const form = within(screen.getByRole("form", { name: "Notes for agents" }));
  expect(form.queryByRole("button", { name: "Save" })).toBeNull();
  const box = form.getByRole("textbox", { name: "Notes for agents" }) as HTMLTextAreaElement;
  fireEvent.change(box, { target: { value: "Ask before deleting " } });
  fireEvent.click(form.getByRole("button", { name: "Save" }));
  await form.findByRole("alert");
  expect(box.value).toBe("Ask before deleting ");
  fireEvent.click(form.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(refresh).toHaveBeenCalled());
  expect(vi.mocked(ipc.setNotes).mock.calls.at(-1)).toEqual([env.id, "Ask before deleting "]);
  expect(box.value).toBe("Ask before deleting");
});
