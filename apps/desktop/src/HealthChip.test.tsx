import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HealthChip, HealthDot, applyPluginHealthCheck, applyPolledChecks, checkHealth, forgetHealth, hasConnectionProblem, pruneHealth } from "./HealthChip";
import { ipc, type Health } from "./ipc";
import { checkResult, envFixture, pluginFixture } from "./test/fixtures";

vi.mock("./ipc", () => ({ ipc: { check: vi.fn() } }));

const env = envFixture({ id: "e1" });
const report = (overrides: Partial<Health> = {}): Health => ({ environment_id: "e1", status: "ok", server_version: "16.0", latency_ms: 20, error: null, http_status: null, network_error: null, ...overrides });
/** A check whose answer the test gives when it wants. */
function heldCheck() {
  let answer: (value: Health) => void = () => undefined;
  vi.mocked(ipc.check).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
  return (value: Health) => act(async () => answer(value));
}
const chip = () => screen.getByRole("button", { name: /^Connection status/ });
beforeEach(() => { vi.mocked(ipc.check).mockReset().mockResolvedValue(report()); });
afterEach(() => { cleanup(); forgetHealth("e1"); });

it("finishes a check, and keeps what a plugin reported while it was in progress", async () => {
  const answer = heldCheck();
  render(<HealthChip env={env} />);
  await waitFor(() => expect(ipc.check).toHaveBeenCalledOnce());
  act(() => applyPluginHealthCheck("e1", checkResult({ status: "error" })));
  // The check began before the report, so its own copy of that check is the older one.
  await answer(report({ checks: [checkResult({ status: "ok" }), checkResult({ check_id: "other", label: "Other", status: "ok" })] }));
  expect(chip()).toHaveProperty("disabled", false);
  expect(chip().textContent).toContain("20 ms");
  expect(chip().textContent).toContain("1 check alert");
  expect(chip().textContent).toContain("Queue: Error");
  expect(chip().textContent).toContain("Other: OK");
  expect(hasConnectionProblem(env)).toBe(true);
  // And it can be checked again.
  fireEvent.click(chip());
  await waitFor(() => expect(ipc.check).toHaveBeenCalledTimes(2));
  await waitFor(() => expect(chip().textContent).not.toContain("check alert"));
});

it("ignores the answer of a check forgotten meanwhile", async () => {
  const answer = heldCheck();
  render(<HealthChip env={env} />);
  await waitFor(() => expect(ipc.check).toHaveBeenCalledOnce());
  act(() => forgetHealth("e1"));
  await waitFor(() => expect(ipc.check).toHaveBeenCalledTimes(2));
  await waitFor(() => expect(chip().textContent).toContain("20 ms"));
  await answer(report({ status: "auth_failed", latency_ms: 999 }));
  expect(chip().textContent).toContain("20 ms");
});

it("does not contact an environment without a key or a flow until asked to", async () => {
  const imported = envFixture({ id: "e1", has_secret: false });
  render(<HealthChip env={imported} />);
  expect(chip().textContent).toContain("Not checked");
  expect(ipc.check).not.toHaveBeenCalled();
  fireEvent.click(chip());
  await waitFor(() => expect(ipc.check).toHaveBeenCalledWith("e1"));
});

it("says in the dot's name how many plugin checks fail", async () => {
  vi.mocked(ipc.check).mockResolvedValue(report({ checks: [checkResult(), checkResult({ check_id: "disk", status: "warn" }), checkResult({ check_id: "ok", status: "ok" })] }));
  render(<HealthDot env={env} />);
  expect(await screen.findByLabelText("Connection: Connected, 20 ms, 2 check alerts")).toBeTruthy();
});

it("adds polled checks, and drops them with their plugin and with the environment", async () => {
  const plugin = pluginFixture({ health_checks: [{ id: "queue", label: "Queue", kind: "search_count", model: "mail.mail", domain: [] }] });
  await checkHealth(env);
  applyPolledChecks(env, [checkResult()]);
  expect(hasConnectionProblem(env)).toBe(true);
  pruneHealth([env], [plugin]);
  expect(hasConnectionProblem(env)).toBe(true);
  // Limited to another environment now: its result here is old news.
  pruneHealth([env], [{ ...plugin, environments: ["e2"] }]);
  expect(hasConnectionProblem(env)).toBe(false);
  applyPolledChecks(env, [checkResult()]);
  pruneHealth([env], []);
  expect(hasConnectionProblem(env)).toBe(false);
  applyPolledChecks(env, [checkResult()]);
  pruneHealth([], [plugin]);
  expect(hasConnectionProblem(env)).toBe(false);
});
