import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import RulesPanel from "./RulesPanel";
import { ipc, type Rule, type RulePackView } from "./ipc";
import { PageVisibleProvider } from "./pageVisibility";
import { envFixture, packRule } from "./test/fixtures";

vi.mock("./ipc", () => ({ ipc: { rules: vi.fn(), rulePacks: vi.fn(), setRulePackEnabled: vi.fn() } }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const env = envFixture({ id: "e1", name: "Acme Pro" });
const pack = (id: string, name: string, rules: RulePackView["pack"]["rules"]): RulePackView => ({ plugin_id: "p1", plugin_name: "Helper", plugin_icon: "", pack: { id, name, description: "", rules }, enabled_global: false, enabled_environments: [] });
const guard = pack("guard", "Guard", [packRule(), packRule({ operations: ["write"], method: "write" })]);
const auto = pack("auto", "Autopilot", [packRule(), packRule({ action: "approve", kind: "fields", method: "write", operations: ["write"], model_selector: { kind: "all" }, field_selectors: [{ kind: "exact", value: "comment" }], max_records: 5 })]);
let changed: () => void = () => undefined;
beforeEach(() => {
  vi.mocked(listen).mockReset().mockImplementation(async (_name, handler) => { changed = () => handler({ event: "extensions-changed", id: 1, payload: undefined }); return () => undefined; });
  vi.mocked(ipc.rules).mockReset().mockResolvedValue([]);
  vi.mocked(ipc.rulePacks).mockReset().mockResolvedValue([guard, auto]);
  vi.mocked(ipc.setRulePackEnabled).mockReset().mockResolvedValue([guard, auto]);
});
afterEach(cleanup);
const toggle = (name: RegExp) => screen.findByRole("checkbox", { name });

it("turns a pack that only blocks on at once", async () => {
  render(<RulesPanel env={env} />);
  fireEvent.click(await toggle(/Guard/));
  await waitFor(() => expect(ipc.setRulePackEnabled).toHaveBeenCalledWith("p1", "guard", true, "e1"));
  expect(screen.queryByRole("alertdialog")).toBeNull();
});

it("shows what a pack approves and waits for a yes before turning it on", async () => {
  render(<RulesPanel env={env} />);
  const box = await toggle(/Autopilot/);
  expect(box.closest("li")!.textContent).toContain("1 blocks");
  expect(box.closest("li")!.textContent).toContain("1 approves writes without asking");
  fireEvent.click(box);
  const dialog = screen.getByRole("alertdialog");
  expect(dialog.textContent).toContain("in Acme Pro, calls that match its approval rules are sent without asking you");
  expect(dialog.textContent).toContain("write All");
  expect(dialog.textContent).toContain("comment");
  fireEvent.click(within(dialog).getByRole("button", { name: "Back" }));
  expect(ipc.setRulePackEnabled).not.toHaveBeenCalled();
  fireEvent.click(await toggle(/Autopilot/));
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Turn on pack" }));
  await waitFor(() => expect(ipc.setRulePackEnabled).toHaveBeenCalledExactlyOnceWith("p1", "auto", true, "e1"));
});

it("turns an approving pack off without asking", async () => {
  vi.mocked(ipc.rulePacks).mockResolvedValue([{ ...auto, enabled_global: true }]);
  render(<RulesPanel />);
  fireEvent.click(await toggle(/Autopilot/));
  await waitFor(() => expect(ipc.setRulePackEnabled).toHaveBeenCalledWith("p1", "auto", false, undefined));
});

it("shows the method and model of a named rule", async () => {
  const rule: Rule = { ...packRule({ name: "No partner deletes" }), id: "r1", environment_id: "e1", scope: { kind: "environment" }, field_selectors: [], expired: false, expires_at: null, created_at: "2026-12-01T10:00:00Z", fields: [], values: {}, plugin_id: null } as unknown as Rule;
  vi.mocked(ipc.rules).mockResolvedValue([rule]);
  render(<RulesPanel env={env} />);
  expect((await screen.findByRole("rowheader")).textContent).toBe("No partner deletesunlink res.partner");
});

it("reloads when a plugin or a pack changes elsewhere and when its section is shown again", async () => {
  const panel = (visible: boolean) => <PageVisibleProvider value={visible}><RulesPanel env={env} /></PageVisibleProvider>;
  const { rerender } = render(panel(true));
  await toggle(/Guard/);
  vi.mocked(ipc.rulePacks).mockResolvedValue([{ ...guard, enabled_global: true }]);
  act(() => changed());
  expect(await screen.findByText("Active globally")).toBeTruthy();
  rerender(panel(false));
  vi.mocked(ipc.rulePacks).mockResolvedValue([]);
  rerender(panel(true));
  await waitFor(() => expect(screen.queryByRole("checkbox", { name: /Guard/ })).toBeNull());
});

it("still lets the user turn a pack off when the active rules cannot be read", async () => {
  vi.mocked(ipc.rules).mockRejectedValue({ code: "validation.rule.pack_unreadable", params: {} });
  vi.mocked(ipc.rulePacks).mockResolvedValue([{ ...guard, enabled_environments: ["e1"] }]);
  render(<RulesPanel env={env} />);
  expect(await screen.findByRole("alert")).toBeTruthy();
  fireEvent.click(await toggle(/Guard/));
  await waitFor(() => expect(ipc.setRulePackEnabled).toHaveBeenCalledWith("p1", "guard", false, "e1"));
});
