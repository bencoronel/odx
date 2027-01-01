import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { CellActions, TableBlock } from "./TableBlock";
import { rowsTable, toCsv, type Link } from "./table";

afterEach(cleanup);
const clipboard = () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  return writeText;
};
/** A result table as the Terminal shows it, with the session's cell actions. */
const show = (rows: Record<string, unknown>[], model = "res.partner", follow = vi.fn<(link: Link) => void>()) => {
  render(<CellActions.Provider value={{ fields: () => undefined, follow }}>
    <TableBlock table={{ ...rowsTable(rows), model }} expanded={false} onToggle={() => undefined} />
  </CellActions.Provider>);
  return follow;
};

it("shows redaction markers without exposing their internal metadata column", () => {
  const table = rowsTable([{ id: 7, password: "[REDACTED]", __odx_redacted_fields: ["password"] }]);
  expect(table.columns).toEqual(["id", "password"]);
  expect(table.rows[0][1]).toBe("[REDACTED]");
});

it("copies tables as JSON and Markdown from the formats menu", async () => {
  const writeText = clipboard();
  show([{ id: 7, name: "Ada | Lovelace" }]);
  const more = screen.getByRole("button", { name: "More formats" });
  fireEvent.click(more);
  fireEvent.click(screen.getByRole("menuitem", { name: "Copy as JSON" }));
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(JSON.stringify([{ id: 7, name: "Ada | Lovelace" }], null, 2)));
  fireEvent.click(more);
  fireEvent.click(screen.getByRole("menuitem", { name: "Copy as Markdown" }));
  await waitFor(() => expect(writeText).toHaveBeenLastCalledWith("| id | name |\n| --- | --- |\n| 7 | Ada \\| Lovelace |"));
  fireEvent.click(more);
  fireEvent.mouseDown(document.body);
  expect(screen.queryByRole("menu")).toBeNull();
});

it("adds up numeric columns of the rows shown, with the average on hover, and not for a single row", () => {
  show([{ id: 1, name: "A", amount: 10.5, qty: 2 }, { id: 2, name: "B", amount: 4, qty: false }, { id: 3, name: "C", amount: 1.25, qty: 4 }], "sale.order");
  const table = screen.getByRole("table");
  expect([...table.querySelectorAll("tfoot td")].map((td) => td.textContent)).toEqual(["Σ", "", "", "15.75", "6"]);
  expect(table.querySelector("tfoot td:nth-child(4) span")?.getAttribute("data-tip")).toBe("Average: 5.25");
  cleanup();
  show([{ id: 3, name: "C", amount: 1.25 }], "sale.order");
  expect(screen.getByRole("table").querySelector("tfoot")).toBeNull();
});

it("selects cells, columns and rows instead of text and copies a cell as its value, more as TSV with headers", async () => {
  const writeText = clipboard();
  const follow = show([{ id: 7, name: "Ada", email: "a@x" }, { id: 8, name: "Grace", email: "g@x" }, { id: 9, name: "Hopper", email: "h@x" }]);
  const table = screen.getByRole("table");
  const scroller = document.querySelector<HTMLElement>(".term-scroll")!;
  const cell = (r: number, c: number) => table.querySelector<HTMLElement>(`[data-cell="${r}:${c}"]`)!;
  const copy = () => { fireEvent.keyDown(scroller, { key: "c", ctrlKey: true }); return writeText.mock.calls.at(-1)?.[0]; };

  fireEvent.mouseDown(cell(0, 1));
  await waitFor(() => expect(copy()).toBe("Ada"));
  // Shift extends a box from the anchor; the copy carries the headers of its columns.
  fireEvent.mouseDown(cell(1, 2), { shiftKey: true });
  await waitFor(() => expect(copy()).toBe("name\temail\nAda\ta@x\nGrace\tg@x"));
  // No cursor frame over a mouse selection; the keyboard brings it back.
  expect(table.querySelector("[data-active]")).toBeNull();
  fireEvent.keyDown(scroller, { key: "ArrowDown", shiftKey: true });
  expect(table.querySelector("[data-active]")).not.toBeNull();
  // Ctrl adds loose cells; rows and columns they skip stay blank.
  fireEvent.mouseDown(cell(0, 0));
  fireEvent.mouseDown(cell(2, 2), { ctrlKey: true });
  await waitFor(() => expect(copy()).toBe("id\temail\n7\t\n\th@x"));
  fireEvent.mouseDown(within(table).getByRole("columnheader", { name: /^email/ }));
  await waitFor(() => expect(copy()).toBe("email\na@x\ng@x\nh@x"));
  fireEvent.mouseDown(table.querySelectorAll("tbody .term-row-head")[1]);
  await waitFor(() => expect(copy()).toBe("id\tname\temail\n8\tGrace\tg@x"));
  expect(table.querySelectorAll("[data-selected]").length).toBe(4);
  // A click outside the table clears it.
  fireEvent.mouseDown(document.body);
  expect(table.querySelectorAll("[data-selected]")).toHaveLength(0);
  // A double click still acts: an id opens its record.
  fireEvent.doubleClick(within(cell(2, 0)).getByRole("button"));
  expect(follow).toHaveBeenCalledWith(expect.objectContaining({ model: "res.partner", column: "id", value: 9 }), false);
});

it("exports negative numbers as numbers and formula-like text as text", () => {
  expect(toCsv({ columns: ["amount", "note"], rows: [[-150.5, "-1+1"]] })).toBe("﻿amount,note\r\n-150.5,'-1+1");
});

it("runs plugin actions for the table's model with the ids of every row, or of the selected rows", () => {
  const run = vi.fn<(ids: number[]) => void>();
  const action = { key: "p:track", label: "Track", icon: "code" as const, model: "stock.picking", run };
  render(<CellActions.Provider value={{ fields: () => undefined, recordActions: [action, { ...action, key: "p:other", label: "Other", model: "res.partner" }] }}>
    <TableBlock table={{ ...rowsTable([{ id: 3, name: "A" }, { id: 5, name: "B" }]), model: "stock.picking" }} expanded={false} onToggle={() => undefined} />
  </CellActions.Provider>);
  expect(screen.queryByRole("button", { name: "Other" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Track" }));
  expect(run).toHaveBeenLastCalledWith([3, 5]);
  fireEvent.mouseDown(screen.getByText("B"));
  fireEvent.click(screen.getByRole("button", { name: "Track" }));
  expect(run).toHaveBeenLastCalledWith([5]);
});

it("formats amounts like the totals row, but not ids or references", async () => {
  const writeText = clipboard();
  show([{ id: 1234, partner_id: 5678, year: 2024, amount: 1290 }, { id: 1235, partner_id: 5679, year: 2025, amount: 320.5 }]);
  const cells = [...document.querySelectorAll("tbody td:not(.term-row-head)")].map((td) => td.textContent);
  // A column of whole numbers (counts, years) stays raw; one with decimals is an amount throughout.
  expect(cells).toEqual(["1234", "5678", "2024", "1,290", "1235", "5679", "2025", "320.5"]);
  expect(document.querySelector("tfoot")?.textContent).toContain("1,610.5");
  // Copying keeps the raw value.
  fireEvent.keyDown(document.querySelector(".term-scroll")!, { key: "End", ctrlKey: true });
  fireEvent.keyDown(document.querySelector(".term-scroll")!, { key: "c" });
  await waitFor(() => expect(writeText).toHaveBeenCalledWith("320.5"));
});

it("draws all its first rows at once, so the terminal that scrolled to its end stays there", () => {
  show(Array.from({ length: 80 }, (_, i) => ({ id: i + 1, name: `Row ${i + 1}` })));
  expect(document.querySelectorAll("tbody tr")).toHaveLength(50);
});
