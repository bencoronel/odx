import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import TeamBundlePanel from "./TeamBundlePanel";
import { ipc } from "./ipc";
import { envFixture } from "./test/fixtures";

vi.mock("./ipc", () => ({
  ipc: {
    environments: vi.fn(),
    views: vi.fn(),
    dashboards: vi.fn(),
    rules: vi.fn(),
    tagColors: vi.fn(),
    setTagColor: vi.fn().mockResolvedValue(undefined),
    saveView: vi.fn().mockResolvedValue({}),
    saveRule: vi.fn().mockResolvedValue({}),
    shellExport: vi.fn().mockResolvedValue("/tmp/odx-team-bundle.json"),
  },
}));

beforeEach(() => {
  vi.mocked(ipc.environments).mockResolvedValue([
    envFixture({ id: "e1", name: "Acme Pro", url: "https://erp.acme.es", database: "acme_prod", login: "secret-admin@acme.es", project: "Acme", stage: "pro", tags: ["erp"] }),
  ]);
  vi.mocked(ipc.views).mockResolvedValue([
    { id: "v1", name: "Failed emails", description: "", model: "mail.mail", domain: [["state", "=", "exception"]], fields: ["id", "subject"], order: "date desc", limit: 50, created_at: "", updated_at: "" },
  ]);
  vi.mocked(ipc.dashboards).mockResolvedValue([]);
  vi.mocked(ipc.rules).mockResolvedValue([]);
  vi.mocked(ipc.tagColors).mockResolvedValue({ erp: "#14b8a6" });
  vi.mocked(ipc.shellExport).mockClear();
});
afterEach(cleanup);

it("exports a team bundle with zero users or API keys", async () => {
  render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(ipc.shellExport).toHaveBeenCalledOnce());
  const [, rawJson] = vi.mocked(ipc.shellExport).mock.calls[0];
  expect(rawJson).not.toContain("secret-admin@acme.es");
  expect(rawJson).not.toContain("\"login\"");
  expect(rawJson).not.toContain("\"secret\"");
  const parsed = JSON.parse(rawJson);
  expect(parsed.version).toBe(1);
  expect(parsed.environments).toEqual([
    { name: "Acme Pro", url: "https://erp.acme.es", database: "acme_prod", protocol: "legacy_jsonrpc", project: "Acme", stage: "pro", tags: ["erp"] },
  ]);
  expect(parsed.views).toHaveLength(1);
  expect(parsed.tag_colors).toEqual({ erp: "#14b8a6" });
});

it("exports dashboards without local environment ids and previews their artifacts on import", async () => {
  vi.mocked(ipc.dashboards).mockResolvedValue([{
    id: "d1", name: "Ops", description: "", tags: [], pages: [], created_at: "", updated_at: "",
    params: [{ id: "who", label: "Who", kind: "record", model: "res.users", environment_id: "e1", domain: [], multiple: false }],
    widgets: [{
      id: "a", title: "A", description: "", col_span: 12, environment_ids: ["e1"],
      spec: { kind: "artifact", html: "<b>x</b>", height: 200, datasets: [{ name: "p", kind: "search_count", model: "res.partner", domain: [], fields: [], groupby: [], limit: 1, environment_id: "e1" }] },
    }],
  }]);
  render(<TeamBundlePanel />);
  fireEvent.click(screen.getByRole("button", { name: "Export JSON" }));
  await waitFor(() => expect(ipc.shellExport).toHaveBeenCalledOnce());
  const rawJson = vi.mocked(ipc.shellExport).mock.calls[0][1];
  expect(rawJson).not.toContain("e1");

  const file = new File([rawJson], "bundle.json", { type: "application/json" });
  Object.defineProperty(file, "text", { value: () => Promise.resolve(rawJson) });
  fireEvent.change(document.querySelector("input[type=file]")!, { target: { files: [file] } });
  expect(await screen.findByLabelText("1 dashboards")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("1 widgets run custom code");
});
