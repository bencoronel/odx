import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { forgetHealth, hasConnectionProblem } from "./HealthChip";
import { ipc, type Environment, type Plugin } from "./ipc";
import { checkResult, envNamed, pluginFixture } from "./test/fixtures";
import { usePluginHealthPolling } from "./usePluginHealthPolling";

vi.mock("./ipc", () => ({ ipc: { environmentHealthChecks: vi.fn() } }));

const plugin = pluginFixture({ environments: ["a", "b", "expired", "needs", "bare"], health_checks: [{ id: "queue", label: "Queue", kind: "search_count", model: "mail.mail", domain: [] }] });
const envs = [envNamed("a"), envNamed("b"), envNamed("elsewhere"), envNamed("needs", { needs_sign_in: true }), envNamed("bare", { has_secret: false }), envNamed("expired", { credential_expires_at: "2020-01-01T00:00:00Z" })];
const asked = () => vi.mocked(ipc.environmentHealthChecks).mock.calls.map(([id]) => id);
const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
let hidden = false;
beforeEach(() => {
  vi.useFakeTimers();
  hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  vi.mocked(ipc.environmentHealthChecks).mockReset().mockResolvedValue([checkResult()]);
});
afterEach(() => { cleanup(); vi.useRealTimers(); Reflect.deleteProperty(document, "hidden"); envs.forEach((env) => forgetHealth(env.id)); });
const poll = (props: { envs?: Environment[]; plugins?: Plugin[]; unlocked?: boolean } = {}) =>
  renderHook(({ list, plugins, unlocked }) => usePluginHealthPolling(list, plugins, unlocked), { initialProps: { list: props.envs ?? envs, plugins: props.plugins ?? [plugin], unlocked: props.unlocked ?? true } });

it("asks one covered, signed-in environment at a time and comes back to each only after a while", async () => {
  poll();
  await pass(10_000);
  expect(asked()).toEqual(["a"]);
  await pass(10_000);
  expect(asked()).toEqual(["a", "b"]);
  expect(hasConnectionProblem(envs[0])).toBe(true);
  await pass(4 * 60_000);
  expect(asked()).toEqual(["a", "b"]);
  await pass(2 * 60_000);
  expect(asked()).toEqual(["a", "b", "a", "b"]);
});

it("stays quiet while locked, hidden, or with only checks a page reports", async () => {
  poll({ unlocked: false });
  poll({ plugins: [{ ...plugin, health_checks: [{ id: "queue", label: "Queue", kind: "bridge" }] }] });
  await pass(60_000);
  expect(ipc.environmentHealthChecks).not.toHaveBeenCalled();
  hidden = true;
  poll();
  await pass(60_000);
  expect(ipc.environmentHealthChecks).not.toHaveBeenCalled();
});

it("drops an answer that arrives after the plugin was turned off", async () => {
  let answer: (value: ReturnType<typeof checkResult>[]) => void = () => undefined;
  vi.mocked(ipc.environmentHealthChecks).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
  const { rerender } = poll();
  await pass(10_000);
  rerender({ list: envs, plugins: [], unlocked: true });
  await act(async () => answer([checkResult()]));
  expect(hasConnectionProblem(envs[0])).toBe(false);
});
