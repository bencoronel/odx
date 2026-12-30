import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import BatchSignInDialog, { type BatchSignInState } from "./BatchSignInDialog";

afterEach(cleanup);
const running: BatchSignInState = { running: true, cancelling: false, report: null, error: "", progress: { index: 1, total: 4, environment_id: "b", environment_name: "Beta" } };

it("announces the environment in progress and fills the bar only with the finished ones", () => {
  const onCancel = vi.fn();
  render(<BatchSignInDialog state={running} onCancel={onCancel} onClose={vi.fn()} />);
  expect(screen.getByRole("status").textContent).toBe("Signing in 2 of 4: Beta");
  const bar = screen.getByRole("progressbar", { name: "Sign in to environments" });
  expect([bar.getAttribute("aria-valuemin"), bar.getAttribute("aria-valuenow"), bar.getAttribute("aria-valuemax")]).toEqual(["0", "1", "4"]);
  expect((bar.firstElementChild as HTMLElement).style.width).toBe("25%");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(onCancel).toHaveBeenCalledOnce();
});

it("cannot be cancelled twice, and starts with an empty bar", () => {
  render(<BatchSignInDialog state={{ ...running, cancelling: true, progress: null }} onCancel={vi.fn()} onClose={vi.fn()} />);
  expect(screen.getByRole<HTMLButtonElement>("button", { name: "Cancelling…" }).disabled).toBe(true);
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("0");
});

it("lists how each environment ended and closes", () => {
  const onClose = vi.fn();
  render(<BatchSignInDialog onCancel={vi.fn()} onClose={onClose} state={{ running: false, cancelling: false, progress: null, error: "", report: { succeeded: 1, failed: 1, skipped: 0, cancelled: false, items: [
    { environment_id: "a", environment_name: "Alpha", status: "succeeded" }, { environment_id: "b", environment_name: "Beta", status: "failed", error_code: "app.invalid_input" },
  ] } }} />);
  expect(screen.getByRole("status").textContent).toContain("1 succeeded · 1 failed · 0 skipped");
  expect(screen.getByText("Alpha").closest("li")!.textContent).toContain("Signed in");
  expect(screen.getByText("Beta").closest("li")!.textContent).toContain("Failed");
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(onClose).toHaveBeenCalledOnce();
});
