import { renderHook, act } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { useListWidth } from "./ListResizer";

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
