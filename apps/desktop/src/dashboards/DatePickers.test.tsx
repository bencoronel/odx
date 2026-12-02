import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DatePicker, MonthPicker } from "./DatePickers";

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
});
