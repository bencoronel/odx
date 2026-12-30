import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import BulkActionsPanel from "./BulkActionsPanel";
import { ipc, type Environment, type Plugin } from "./ipc";
import { envNamed, pluginFixture } from "./test/fixtures";

vi.mock("./ipc", async () => (await import("./test/environmentIpc")).environmentIpc({ updateEnvironment: vi.fn() }));
beforeEach(() => { vi.mocked(ipc.updateEnvironment).mockReset().mockImplementation(async (id) => envNamed(id)); });
afterEach(cleanup);

const signIn = pluginFixture({ id: "sign-in", name: "Sign-in", permissions: ["credentials"], credential_flows: [{ id: "main", label: "Main", browser_profile: "ephemeral", apply: { target: "secret" }, steps: [] }] } as unknown as Partial<Plugin>);
const linked = envNamed("linked", { credential_provider: { plugin_id: "sign-in", flow_id: "main" } });
const show = (envs: Environment[], credentialPlugins: Plugin[] = [signIn]) => render(<BulkActionsPanel envs={envs} pendingCount={0} allTags={[]} credentialPlugins={credentialPlugins} refresh={vi.fn().mockResolvedValue(undefined)} clear={vi.fn()} cancel={vi.fn()} />);

it("leaves environments with a sign-in flow alone when changing credentials, and says how many", async () => {
  show([envNamed("a"), linked]);
  expect(screen.getByText(/1 selected environment gets its credential from a sign-in flow/)).toBeTruthy();
  fireEvent.change(screen.getByLabelText("API key or password"), { target: { value: "new-key" } });
  fireEvent.click(screen.getByRole("button", { name: "Update credentials" }));
  await waitFor(() => expect(screen.getByRole("status").textContent).toBe("Updated 1 environment. 1 environment linked to a sign-in flow was skipped."));
  expect(vi.mocked(ipc.updateEnvironment).mock.calls).toEqual([["a", expect.objectContaining({ secret: "new-key" })]]);
});

it("links several environments to a flow after warning about the keys it deletes", async () => {
  show([envNamed("a"), envNamed("b", { has_secret: false }), linked]);
  const form = within(screen.getByRole("form", { name: "Authentication" }));
  fireEvent.click(form.getByRole("combobox", { name: "Authentication" }));
  fireEvent.mouseDown(screen.getByRole("option", { name: "Sign-in · Main" }));
  fireEvent.click(form.getByRole("button", { name: "Change authentication" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain("1 environment has a saved key: linking the flow deletes it");
  expect(ipc.updateEnvironment).not.toHaveBeenCalled();
  fireEvent.click(within(dialog).getByRole("button", { name: "Change authentication" }));
  await waitFor(() => expect(ipc.updateEnvironment).toHaveBeenCalledTimes(2));
  expect(vi.mocked(ipc.updateEnvironment).mock.calls.map(([id, draft]) => [id, draft.credential_provider])).toEqual([["a", linked.credential_provider], ["b", linked.credential_provider]]);
});

it("offers only flows that cover every selected environment", () => {
  show([envNamed("a"), envNamed("b")], [{ ...signIn, environments: ["a"] }]);
  expect(screen.queryByRole("form", { name: "Authentication" })).toBeNull();
  cleanup();
  show([envNamed("a")], [{ ...signIn, environments: ["a"] }]);
  expect(screen.getByRole("form", { name: "Authentication" })).toBeTruthy();
});
