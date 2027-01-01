import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import "../i18n";
import { DataTable } from "./NativeWidgets";

const rows = Array.from({ length: 300 }, (_, i) => ({ id: i + 1, name: `Row ${i + 1}` }));
const drawn = () => document.querySelectorAll("tbody tr:not([aria-hidden])").length;
let scrollToEnd = () => {};

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

it("draws more rows as the end is reached, from the top again after a search, and searches every row", () => {
  vi.stubGlobal("IntersectionObserver", class {
    constructor(run: (entries: { isIntersecting: boolean }[]) => void) { scrollToEnd = () => run([{ isIntersecting: true }]); }
    observe() {}
    disconnect() {}
  });
  const open = vi.fn();
  render(<DataTable rows={rows} fields={["id", "name"]} columns={[]} environmentLabel="Environment" onRowClick={open} />);
  expect(drawn()).toBe(60);
  act(() => scrollToEnd());
  expect(drawn()).toBe(120);
  const search = screen.getByRole("textbox");
  fireEvent.change(search, { target: { value: "row 300" } });
  expect(drawn()).toBe(1);
  fireEvent.click(screen.getByText("Row 300"));
  expect(open).toHaveBeenCalledWith(rows[299]);
  fireEvent.change(search, { target: { value: "" } });
  expect(drawn()).toBe(60);
  for (let i = 0; i < 3; i++) act(() => scrollToEnd());
  expect(drawn()).toBe(300);
});
