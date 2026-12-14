import { renderHook, act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ListResizer, useListWidth } from "./ListResizer";

const key = "odx.test.listWidth";
afterEach(() => localStorage.removeItem(key));
const setWindow = (width: number) => { Object.defineProperty(window, "innerWidth", { configurable: true, value: width }); window.dispatchEvent(new Event("resize")); };

it("follows the window until the user picks a width", () => {
  setWindow(1280);
  const { result } = renderHook(() => useListWidth(key));
  expect(result.current[0]).toBe(300);
  act(() => setWindow(2000));
  expect(result.current[0]).toBe(420);
  act(() => setWindow(3000));
  expect(result.current[0]).toBe(440);
  act(() => result.current[1](360));
  act(() => setWindow(1280));
  expect(result.current[0]).toBe(360);
});

it("grows a detail panel when its handle moves left", () => {
  const setWidth = vi.fn();
  render(<ListResizer detail width={400} setWidth={setWidth} label="Resize" />);
  fireEvent.keyDown(screen.getByRole("separator", { name: "Resize" }), { key: "ArrowLeft" });
  expect(setWidth).toHaveBeenCalledWith(416);
});
