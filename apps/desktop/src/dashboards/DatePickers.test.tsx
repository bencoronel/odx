import { useState } from "react";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ALL_DATE_RANGE, DatePicker, DateRangePicker, MonthPicker, orderedRange } from "./DatePickers";

describe("date pickers", () => {
  afterEach(() => cleanup());

  it("picks a month from the year grid, moving years with the arrows", () => {
    const onChange = vi.fn();
    render(<MonthPicker label="Month" value="2026-12" onChange={onChange} />);
    fireEvent.click(screen.getByRole("button", { name: "Month" }));
    expect(screen.getByRole("dialog", { name: "Month" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Previous" }));
    expect(screen.getByText("2025")).toBeTruthy();
    fireEvent.click(screen.getAllByRole("button", { pressed: false })[2]);
    expect(onChange).toHaveBeenCalledWith("2025-03");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("guards against malformed dates in DatePicker and MonthPicker", () => {
    const onChange = vi.fn();
    render(
      <>
        <MonthPicker label="BadMonth" value="not-a-month" onChange={onChange} />
        <DatePicker label="BadDay" value="2026-02-31" onChange={onChange} />
      </>,
    );
    const monthBtn = screen.getByRole("button", { name: "BadMonth" });
    const dayBtn = screen.getByRole("button", { name: "BadDay" });
    expect(monthBtn.textContent).not.toContain("NaN");
    expect(monthBtn.textContent).not.toContain("Invalid");
    expect(dayBtn.textContent).toContain("All");
    expect(dayBtn.textContent).not.toContain("Invalid");
    fireEvent.click(monthBtn);
    expect(screen.getByRole("dialog", { name: "BadMonth" }).textContent).not.toContain("NaN");
    fireEvent.click(dayBtn);
    expect(screen.getByRole("dialog", { name: "BadDay" }).textContent).not.toContain("Invalid");
  });

  it("picks a day from a Monday-first calendar and clears it", () => {
    const onChange = vi.fn();
    render(<DatePicker label="Day" value="2026-12-02" onChange={onChange} />);
    fireEvent.click(screen.getByRole("button", { name: "Day" }));
    fireEvent.click(screen.getByRole("button", { name: "2026-12-15" }));
    expect(onChange).toHaveBeenCalledWith("2026-12-15");
    fireEvent.click(screen.getByRole("button", { name: "Day" }));
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(onChange).toHaveBeenLastCalledWith("");
  });

  it("moves focus into the calendar, walks days with the arrows and returns focus on Escape", () => {
    const onChange = vi.fn();
    render(<DatePicker label="Day" value="2026-12-02" onChange={onChange} />);
    const trigger = screen.getByRole("button", { name: "Day" });
    fireEvent.click(trigger);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "2026-12-02" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "2026-12-09" }));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "2026-12-08" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});

describe("date range picker", () => {
  afterEach(() => cleanup());

  it("picks a preset, and shows the default preset while unpicked", () => {
    const onChange = vi.fn();
    render(<DateRangePicker label="Period" value={undefined} defaultPreset="this_month" onChange={onChange} />);
    expect(screen.getByRole("button", { name: "Period" }).textContent).toContain("This month");
    fireEvent.click(screen.getByRole("button", { name: "Period" }));
    fireEvent.click(screen.getByRole("button", { name: "Last 7 days" }));
    expect(onChange).toHaveBeenCalledWith("last_7_days");
  });

  it("clears a range with a defaultPreset without snapping back to defaultPreset", () => {
    function Controlled() {
      const [val, setVal] = useState<unknown>(undefined);
      return <DateRangePicker label="Period" value={val} defaultPreset="this_month" onChange={setVal} />;
    }
    render(<Controlled />);
    const trigger = screen.getByRole("button", { name: "Period" });
    expect(trigger.textContent).toContain("This month");
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(trigger.textContent).toContain("All");
    expect(trigger.textContent).not.toContain("This month");
  });

  it("syncs local custom range state when value changes externally", () => {
    const onChange = vi.fn();
    const { rerender } = render(
      <DateRangePicker label="Period" value={{ from: "2026-03-01", to: "2026-03-10" }} onChange={onChange} />,
    );
    rerender(<DateRangePicker label="Period" value="last_7_days" onChange={onChange} />);
    fireEvent.click(screen.getByRole("button", { name: "Period" }));
    expect(screen.getByRole("button", { name: "From" }).textContent).toContain("From");
    expect(screen.getByRole("button", { name: "To" }).textContent).toContain("To");
    expect((screen.getByRole("button", { name: "Apply" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("aligns the nested To calendar to the end edge to avoid popover overflow", () => {
    render(<DateRangePicker label="Period" value={undefined} onChange={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Period" }));
    fireEvent.click(screen.getByRole("button", { name: "To" }));
    const toDialog = screen.getByRole("dialog", { name: "To" });
    expect(toDialog.className).toContain("right-0");
  });

  it("treats sentinel and empty cleared values as All", () => {
    const onChange = vi.fn();
    render(<DateRangePicker label="Period" value={ALL_DATE_RANGE} defaultPreset="this_month" onChange={onChange} />);
    expect(screen.getByRole("button", { name: "Period" }).textContent).toContain("All");
  });

  it("orders a custom range", () => {
    expect(orderedRange("2026-03-10", "2026-03-01")).toEqual({ from: "2026-03-01", to: "2026-03-10" });
  });
});
