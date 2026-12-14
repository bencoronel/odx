import { useState } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("../ipc", () => ({
  ipc: { dashboardParamOptions: vi.fn(async () => [{ value: "1", label: "Ana" }, { value: "2", label: "Luis" }]) },
}));

import { FilterBar, type ParamValues } from "./FilterBar";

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

it("clears a date_range with default_preset to All and resets back to default_preset", () => {
  function Harness() {
    const [values, setValues] = useState<ParamValues>({});
    return (
      <FilterBar
        dashboardId="d"
        params={[{ id: "period", label: "Period", kind: "date_range", default_preset: "this_month" }]}
        values={values}
        onChange={setValues}
      />
    );
  }
  render(<Harness />);
  const trigger = screen.getByRole("button", { name: "Period" });
  expect(trigger.textContent).toContain("This month");
  expect(screen.queryByRole("button", { name: "Reset filters" })).toBeNull();

  fireEvent.click(trigger);
  fireEvent.click(screen.getByRole("button", { name: "Clear" }));
  expect(trigger.textContent).toContain("All");
  const reset = screen.getByRole("button", { name: "Reset filters" });
  expect(reset).toBeTruthy();

  fireEvent.click(reset);
  expect(trigger.textContent).toContain("This month");
  expect(screen.queryByRole("button", { name: "Reset filters" })).toBeNull();
});
