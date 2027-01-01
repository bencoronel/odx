import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, expect, it } from "vitest";
import { PageVisibleProvider } from "./pageVisibility";
import { useSearchShortcut } from "./useSearchShortcut";

afterEach(cleanup);
function Box({ shiftToo }: { shiftToo?: boolean }) {
  const search = useRef<HTMLInputElement>(null);
  useSearchShortcut(search, shiftToo);
  return <><input aria-label="search" ref={search} /><input aria-label="other" /></>;
}
const focused = () => document.activeElement === screen.getByLabelText("search");

it("focuses the search only on the visible page, with no modal open and not while typing", () => {
  const page = (visible: boolean, modal = false) => <PageVisibleProvider value={visible}><Box />{modal && <div role="alertdialog" />}</PageVisibleProvider>;
  const { rerender } = render(page(false));
  fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
  expect(focused()).toBe(false);
  rerender(page(true, true));
  fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
  expect(focused()).toBe(false);
  rerender(page(true));
  fireEvent.keyDown(screen.getByLabelText("other"), { key: "/" });
  expect(focused()).toBe(false);
  fireEvent.keyDown(document.body, { key: "/", shiftKey: true });
  expect(focused()).toBe(true);
});

it("takes Ctrl+Shift+F only where the page asks for it", () => {
  const { rerender } = render(<Box />);
  fireEvent.keyDown(document.body, { key: "F", ctrlKey: true, shiftKey: true });
  expect(focused()).toBe(false);
  rerender(<Box shiftToo />);
  fireEvent.keyDown(document.body, { key: "F", ctrlKey: true, shiftKey: true });
  expect(focused()).toBe(true);
});
