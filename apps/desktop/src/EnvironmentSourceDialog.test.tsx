import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import EnvironmentSourceDialog from "./EnvironmentSourceDialog";
import { ipc, type EnvironmentSourceDraft, type SourceDiffChanged } from "./ipc";
import { sourceDiff } from "./test/fixtures";

vi.mock("./ipc", () => ({ ipc: { applyEnvironmentSource: vi.fn() } }));
afterEach(cleanup);
beforeEach(() => { vi.mocked(ipc.applyEnvironmentSource).mockReset().mockResolvedValue({ created: 1, updated: 1, removed: 0 }); });

const draft = (name: string, overrides: Partial<EnvironmentSourceDraft> = {}): EnvironmentSourceDraft => ({ external_key: name.toLowerCase(), name, url: `https://${name.toLowerCase()}.test`, database: "db", login: "user", ...overrides });
const changed = (name: string, overrides: Partial<SourceDiffChanged> = {}): SourceDiffChanged => ({ environment_id: `id-${name}`, current_name: name, draft: draft(name), changes: ["tags"], retarget: false, before: { tags: "old" }, after: { tags: "new" }, ...overrides });
const moved = changed("Moved", { retarget: true, changes: ["url", "project"], before: { url: "https://old.test", project: "" }, after: { url: "https://evil.test", project: "Acme" } });
const row = (name: string) => screen.getByText(name).closest("li")!;
const box = (name: string) => within(row(name)).getByRole<HTMLInputElement>("checkbox");
function show(diff = sourceDiff()) {
  const onClose = vi.fn();
  const onApplied = vi.fn();
  render(<EnvironmentSourceDialog diff={diff} onClose={onClose} onApplied={onApplied} />);
  return { onClose, onApplied };
}

it("shows each change before and after, and leaves environments with a new target unchecked", () => {
  show(sourceDiff({ added: [draft("Fresh")], changed: [changed("Tagged"), moved] }));
  expect(box("Fresh").checked).toBe(true);
  expect(box("Tagged").checked).toBe(true);
  expect(box("Moved").checked).toBe(false);
  expect(within(row("Moved")).getByText("Address").nextElementSibling!.textContent).toBe("https://old.test →becomes https://evil.test");
  expect(within(row("Moved")).getByText("Project").nextElementSibling!.textContent).toContain("(empty)");
  expect(row("Moved").textContent).toMatch(/deletes the saved key, sensitive headers and the rules .* returns it to read-only/);
  expect(row("Tagged").textContent).not.toContain("saved key");
});

it("applies plain changes at once, but asks before retargeting or removing", async () => {
  const { onApplied, onClose } = show(sourceDiff({ changed: [changed("Tagged"), moved], removed: [{ environment_id: "id-gone", name: "Gone", external_key: "gone" }] }));
  fireEvent.click(box("Moved"));
  fireEvent.click(box("Gone"));
  fireEvent.click(screen.getByRole("button", { name: "Apply selected (3)" }));
  const confirm = screen.getByRole("alertdialog");
  expect(confirm.textContent).toContain("Moved will point at another target");
  expect(confirm.textContent).toContain("Gone will be deleted");
  expect(ipc.applyEnvironmentSource).not.toHaveBeenCalled();
  fireEvent.click(within(confirm).getByRole("button", { name: "Back" }));
  expect(ipc.applyEnvironmentSource).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Apply selected (3)" }));
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Apply selected (3)" }));
  await waitFor(() => expect(onApplied).toHaveBeenCalledOnce());
  expect(ipc.applyEnvironmentSource).toHaveBeenCalledWith({ plugin_id: "p1", source_id: "cat", import: [changed("Tagged").draft, moved.draft], remove_ids: ["id-gone"] });
  expect(onClose).toHaveBeenCalled();
});

it("does not ask for what loses nothing", async () => {
  const { onApplied } = show(sourceDiff({ added: [draft("Fresh")], changed: [changed("Tagged")] }));
  fireEvent.click(screen.getByRole("button", { name: "Apply selected (2)" }));
  await waitFor(() => expect(onApplied).toHaveBeenCalledOnce());
  expect(screen.queryByRole("alertdialog")).toBeNull();
});

it("lists rows left out with their reason, and names already taken", () => {
  show(sourceDiff({ added: [draft("Fresh"), draft("Taken")], skipped: [{ external_key: "row-9", reason: "url is not valid" }], name_conflicts: ["taken"], unchanged: 1 }));
  expect(screen.getByText("1 row was left out:").parentElement!.textContent).toContain("row-9: url is not valid");
  expect(screen.getByText(/already has this name: Taken/)).toBeTruthy();
  expect(within(screen.getByText("Taken", { selector: "strong" }).closest("li")!).getByRole<HTMLInputElement>("checkbox").checked).toBe(false);
  expect(screen.getByText("1 environment unchanged.")).toBeTruthy();
});

it("keeps the dialog and shows why when applying fails", async () => {
  vi.mocked(ipc.applyEnvironmentSource).mockRejectedValue({ code: "app.invalid_input" });
  const { onClose } = show(sourceDiff({ changed: [moved] }));
  fireEvent.click(box("Moved"));
  fireEvent.click(screen.getByRole("button", { name: "Apply selected (1)" }));
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Apply selected (1)" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(onClose).not.toHaveBeenCalled();
});

it("takes a name back only together with the removal that frees it", async () => {
  const { onApplied } = show(sourceDiff({ added: [draft("Fresh"), draft("Reborn", { external_key: "new-key" })], removed: [{ environment_id: "id-old", name: "Reborn", external_key: "old-key" }] }));
  const [incoming, old] = screen.getAllByText("Reborn").map((name) => within(name.closest("li")!).getByRole<HTMLInputElement>("checkbox"));
  const apply = () => screen.getByRole<HTMLButtonElement>("button", { name: /^Apply selected/ });
  expect(incoming.checked).toBe(false);
  expect(apply().disabled).toBe(false);
  fireEvent.click(incoming);
  expect(screen.getByRole("alert").textContent).toContain("Reborn still exists and has this name");
  expect(apply().disabled).toBe(true);
  fireEvent.click(old);
  expect(screen.queryByRole("alert")).toBeNull();
  fireEvent.click(apply());
  fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Apply selected (3)" }));
  await waitFor(() => expect(onApplied).toHaveBeenCalledOnce());
  expect(vi.mocked(ipc.applyEnvironmentSource).mock.calls[0][0].remove_ids).toEqual(["id-old"]);
});

it("explains an environment adopted from an earlier installation, and a value the source clears", () => {
  show(sourceDiff({ changed: [changed("Adopted", { draft: draft("Adopted", { stage: "" }), changes: ["source", "stage"], before: { source: "0b1c · cat · adopted", stage: "pro" }, after: { source: "Helper · Catalog · adopted", stage: "" } })] }));
  expect(within(row("Adopted")).getByText("Syncs from").nextElementSibling!.textContent).toContain("Helper · Catalog · adopted");
  expect(within(row("Adopted")).getByText("Stage").nextElementSibling!.textContent).toContain("(empty)");
  expect(box("Adopted").checked).toBe(true);
});
