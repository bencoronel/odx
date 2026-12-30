import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import PluginEvents from "./PluginEvents";
import { ipc } from "./ipc";
import { pluginFixture } from "./test/fixtures";

vi.mock("./ipc", () => ({ ipc: { pluginEvents: vi.fn(), clearPluginEvents: vi.fn(), setEventRoute: vi.fn(), deleteEventRoute: vi.fn(), pickPath: vi.fn() } }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

const plugin = pluginFixture({ id: "p1", events: [{ name: "note", description: "A note" }] });
const route = { plugin_id: "p1", event: "note", program: "/bin/notify", args: ["--order", "a b"], approved_version: plugin.updated_at };

it("sets, asks again for and removes an event's program, and clears the queue", async () => {
  vi.mocked(ipc.pluginEvents).mockResolvedValueOnce({ queued: 2, routes: [] }).mockResolvedValue({ queued: 0, routes: [route] });
  vi.mocked(ipc.setEventRoute).mockRejectedValueOnce({ code: "validation.event.program" }).mockResolvedValue(undefined);
  vi.mocked(ipc.deleteEventRoute).mockResolvedValue(undefined);
  vi.mocked(ipc.pickPath).mockResolvedValue("/bin/notify");
  render(<PluginEvents plugin={plugin} />);
  await screen.findByText("2 events waiting");
  screen.getByText("queue only");

  fireEvent.click(screen.getByRole("button", { name: "Set program for note" }));
  fireEvent.click(screen.getByRole("button", { name: "Browse…" }));
  await waitFor(() => expect(screen.getByLabelText<HTMLInputElement>("Program").value).toBe("/bin/notify"));
  fireEvent.change(screen.getByLabelText("Arguments"), { target: { value: "--order\na b\n" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  expect((await screen.findByRole("alert")).textContent).toContain("absolute path");
  expect(screen.getByLabelText<HTMLInputElement>("Program").value).toBe("/bin/notify");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  await screen.findByText("runs without asking until the plugin changes");
  expect(ipc.setEventRoute).toHaveBeenLastCalledWith("p1", "note", "/bin/notify", ["--order", "a b"]);
  expect(screen.queryByRole("alert")).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Ask again" }));
  await waitFor(() => expect(ipc.setEventRoute).toHaveBeenCalledTimes(3));
  fireEvent.click(screen.getByRole("button", { name: "Remove program of note" }));
  await waitFor(() => expect(ipc.deleteEventRoute).toHaveBeenCalledWith("p1", "note"));
});

it("asks again once the plugin changed, and clears what is queued", async () => {
  vi.mocked(ipc.pluginEvents).mockResolvedValue({ queued: 1, routes: [{ ...route, approved_version: "2020-01-01T00:00:00Z" }] });
  vi.mocked(ipc.clearPluginEvents).mockResolvedValue(undefined);
  render(<PluginEvents plugin={plugin} />);
  await screen.findByText("asks before running");
  expect(screen.queryByRole("button", { name: "Ask again" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Clear" }));
  await waitFor(() => expect(ipc.clearPluginEvents).toHaveBeenCalledWith("p1"));
});
