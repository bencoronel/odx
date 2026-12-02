import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DatePicker, DateRangePicker, MonthPicker, orderedRange } from "./DatePickers";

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

  it("orders a custom range", () => {
    expect(orderedRange("2026-03-10", "2026-03-01")).toEqual({ from: "2026-03-01", to: "2026-03-10" });
  });
});
