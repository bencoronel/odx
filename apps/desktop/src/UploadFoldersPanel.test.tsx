import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import UploadFoldersPanel from "./UploadFoldersPanel";
import { ipc } from "./ipc";

vi.mock("./ipc", () => ({ ipc: { uploadFolders: vi.fn(), saveUploadFolders: vi.fn(), pickPath: vi.fn() } }));
afterEach(cleanup);

it("adds and removes the folders agents can upload from", async () => {
  vi.mocked(ipc.uploadFolders).mockResolvedValue([]);
  vi.mocked(ipc.saveUploadFolders).mockImplementation(async (folders) => folders);
  render(<UploadFoldersPanel />);
  expect(await screen.findByText("No folders: agents cannot upload files.")).toBeTruthy();
  const add = () => fireEvent.click(screen.getByRole("button", { name: "Add folder…" }));
  await waitFor(() => expect(screen.getByRole<HTMLButtonElement>("button", { name: "Add folder…" }).disabled).toBe(false));

  vi.mocked(ipc.pickPath).mockResolvedValueOnce("/invoices");
  add();
  const remove = await screen.findByRole("button", { name: "Remove /invoices" });
  // Cancelling the dialog changes nothing.
  vi.mocked(ipc.pickPath).mockResolvedValueOnce(null);
  add();
  await waitFor(() => expect(ipc.pickPath).toHaveBeenCalledTimes(2));
  expect(ipc.saveUploadFolders).toHaveBeenCalledTimes(1);

  await waitFor(() => expect(remove).toHaveProperty("disabled", false));
  fireEvent.click(remove);
  await waitFor(() => expect(ipc.saveUploadFolders).toHaveBeenLastCalledWith([]));
  expect(await screen.findByText("No folders: agents cannot upload files.")).toBeTruthy();
});

it("says why a folder was refused and keeps the list", async () => {
  vi.mocked(ipc.uploadFolders).mockResolvedValue(["/invoices"]);
  vi.mocked(ipc.saveUploadFolders).mockRejectedValue({ code: "validation.upload.folder_invalid" });
  render(<UploadFoldersPanel />);
  fireEvent.click(await screen.findByRole("button", { name: "Remove /invoices" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Choose an existing folder");
  expect(screen.getByText("/invoices")).toBeTruthy();
});
