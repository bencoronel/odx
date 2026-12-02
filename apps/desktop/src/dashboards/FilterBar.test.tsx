import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("../ipc", () => ({
  ipc: { dashboardParamOptions: vi.fn(async () => [{ value: "1", label: "Ana" }, { value: "2", label: "Luis" }]) },
}));

import { FilterBar } from "./FilterBar";

afterEach(cleanup);

it("picks a record from the keyboard", async () => {
  const onChange = vi.fn();
  render(<FilterBar dashboardId="d" params={[{ id: "who", label: "Who", kind: "record", model: "res.users", environment_id: "e", domain: [], multiple: false }]} values={{}} onChange={onChange} />);
  const input = screen.getByRole("combobox", { name: "Who" });
  fireEvent.focus(input);
  expect(await screen.findByRole("option", { name: "Luis" }, { timeout: 1000 })).toBeTruthy();
  fireEvent.keyDown(input, { key: "ArrowDown" });
  fireEvent.keyDown(input, { key: "ArrowDown" });
  expect(input.getAttribute("aria-activedescendant")).toBe(screen.getByRole("option", { name: "Luis" }).id);
  fireEvent.keyDown(input, { key: "Enter" });
  expect(onChange).toHaveBeenCalledWith({ who: 2 });
  fireEvent.focus(input);
  fireEvent.keyDown(input, { key: "Escape" });
  expect(screen.queryByRole("listbox")).toBeNull();
});
