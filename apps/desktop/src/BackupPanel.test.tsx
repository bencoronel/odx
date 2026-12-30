import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import BackupPanel from "./BackupPanel";
import { ipc, type BackupView } from "./ipc";

const view = (overrides: Partial<BackupView> = {}): BackupView => ({ enabled: true, folder: "/data/backups", custom: false, files: [], ...overrides });
vi.mock("./ipc", () => ({ ipc: { backups: vi.fn(), backupNow: vi.fn(), saveBackupSettings: vi.fn(), pickPath: vi.fn() } }));
afterEach(cleanup);

it("shows the last failure, copies now and changes the folder", async () => {
  vi.mocked(ipc.backups).mockResolvedValue(view({ error: "validation.backup.folder_missing" }));
  vi.mocked(ipc.backupNow).mockResolvedValue(view({ files: [{ path: "/data/backups/a", name: "a", at: "2026-12-23T10:00:00Z", bytes: 2_097_152 }] }));
  vi.mocked(ipc.saveBackupSettings).mockImplementation(async (enabled, folder) => view({ enabled, folder: folder ?? "/data/backups", custom: folder !== null }));
  render(<BackupPanel />);
  expect((await screen.findByRole("alert")).textContent).toBe("The backup folder does not exist or cannot be used.");
  fireEvent.click(screen.getByRole("button", { name: "Back up now" }));
  expect(await screen.findByText(/· 2 MiB$/)).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();

  vi.mocked(ipc.pickPath).mockResolvedValue("/usb");
  fireEvent.click(screen.getByRole("button", { name: "Change…" }));
  expect(await screen.findByText("/usb")).toBeTruthy();
  // Turning it off keeps the chosen folder.
  fireEvent.click(screen.getByRole("checkbox", { name: "One backup a day" }));
  await waitFor(() => expect(ipc.saveBackupSettings).toHaveBeenLastCalledWith(false, "/usb"));
});
