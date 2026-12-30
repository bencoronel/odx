import { fireEvent, render, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { WindowTitleBar } from "./WindowTitleBar";

const setZoom = vi.hoisted(() => vi.fn(async () => undefined));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ setZoom }) }));
vi.mock("@tauri-apps/api/app", () => ({ getName: async () => "Odx" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => false) }));
vi.mock("@tauri-apps/api/window", () => {
  const no = async () => false;
  return { getCurrentWindow: () => ({ isMaximized: no, isFullscreen: no, isResizable: no, isFocused: no, onResized: async () => () => undefined }) };
});
beforeEach(() => { localStorage.clear(); setZoom.mockClear(); });

it("changes the scale with Ctrl +/-/0 within limits and restores it on the next start", async () => {
  const { unmount } = render(<WindowTitleBar />);
  expect(setZoom).not.toHaveBeenCalled();
  const press = (key: string, times = 1) => { for (let i = 0; i < times; i++) fireEvent.keyDown(window, { key, ctrlKey: true }); };
  press("+");
  expect(setZoom).toHaveBeenLastCalledWith(1.1);
  press("+", 20);
  expect(setZoom).toHaveBeenLastCalledWith(2);
  press("-", 30);
  expect(setZoom).toHaveBeenLastCalledWith(0.5);
  press("0");
  expect(setZoom).toHaveBeenLastCalledWith(1);
  press("=");
  const calls = setZoom.mock.calls.length;
  fireEvent.keyDown(window, { key: "+" });
  expect(setZoom).toHaveBeenCalledTimes(calls);
  unmount();
  setZoom.mockClear();
  render(<WindowTitleBar />);
  await waitFor(() => expect(setZoom.mock.calls).toEqual([[1.1]]));
});
