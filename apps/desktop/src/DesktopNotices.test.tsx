import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { DesktopNoticeList } from "./DesktopNotices";
afterEach(() => { cleanup(); localStorage.clear(); });

it("shows nothing when tray and notifications work", () => {
  const { container } = render(<DesktopNoticeList status={{ tray: true, tray_error: null, notifications_error: null }} />);
  expect(container.textContent).toBe("");
});

it("warns visibly without a usable tray and when notifications are unavailable", () => {
  render(<DesktopNoticeList status={{ tray: false, tray_error: "no StatusNotifierWatcher", notifications_error: "no server" }} />);
  const notices = screen.getAllByRole("status").map((n) => n.textContent);
  expect(notices[0]).toContain("Closing the window locks the vault and stops Odx");
  expect(notices[0]).not.toContain("no StatusNotifierWatcher");
  expect(notices[1]).toContain("appear only in Approvals and the status bar");
  expect(notices[1]).not.toContain("no server");
});

it("hides a dismissed notice, also on the next launch", () => {
  const status = { tray: false, tray_error: null, notifications_error: null };
  render(<DesktopNoticeList status={status} />);
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("status")).toBeNull();
  cleanup();
  render(<DesktopNoticeList status={status} />);
  expect(screen.queryByRole("status")).toBeNull();
});
