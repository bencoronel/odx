import { act, cleanup, renderHook } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { checkHealth, forgetHealth } from "./HealthChip";
import { ipc, type BatchSignInReport } from "./ipc";
import { envFixture } from "./test/fixtures";
import { useBatchSignIn } from "./useBatchSignIn";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("./HealthChip", () => ({ checkHealth: vi.fn(), forgetHealth: vi.fn() }));
vi.mock("./ipc", () => ({ ipc: { signInEnvironmentsBatch: vi.fn(), cancelBatchSignIn: vi.fn() } }));

const unlisten = vi.fn();
const report: BatchSignInReport = { succeeded: 1, failed: 1, skipped: 0, cancelled: false, items: [
  { environment_id: "a", environment_name: "Alpha", status: "succeeded" }, { environment_id: "b", environment_name: "Beta", status: "failed", error_code: "app.invalid_input" },
] };
const progress = { index: 0, total: 2, environment_id: "a", environment_name: "Alpha" };
const emit = () => act(() => vi.mocked(listen).mock.calls[0][1]({ event: "credential-batch-progress", id: 1, payload: progress }));
beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(listen).mockResolvedValue(unlisten);
  vi.mocked(ipc.cancelBatchSignIn).mockResolvedValue(undefined as never);
});
afterEach(cleanup);

it("follows the progress, then checks only the signed-in environments as read afterwards", async () => {
  let end!: (value: BatchSignInReport) => void;
  vi.mocked(ipc.signInEnvironmentsBatch).mockReturnValue(new Promise((resolve) => { end = resolve; }));
  const fresh = envFixture({ id: "a", needs_sign_in: false });
  const { result } = renderHook(() => useBatchSignIn(async () => [fresh, envFixture({ id: "b" })], true));
  act(() => result.current.startBatchSignIn([]));
  expect(result.current.batchSignIn).toBeNull();
  emit();
  expect(result.current.batchSignIn).toBeNull();
  act(() => result.current.startBatchSignIn(["a", "b"]));
  emit();
  expect(result.current.batchSignIn).toMatchObject({ running: true, progress });
  act(() => result.current.cancelBatchSignIn());
  expect(result.current.batchSignIn).toMatchObject({ running: true, cancelling: true });
  expect(ipc.cancelBatchSignIn).toHaveBeenCalledOnce();
  await act(async () => end(report));
  expect(result.current.batchSignIn).toMatchObject({ running: false, cancelling: false, report });
  expect(vi.mocked(forgetHealth).mock.calls).toEqual([["a"]]);
  expect(vi.mocked(checkHealth).mock.calls).toEqual([[fresh]]);
  act(() => result.current.closeBatchSignIn());
  expect(result.current.batchSignIn).toBeNull();
});

it("shows why it failed, and a lock clears it and stops listening", async () => {
  vi.mocked(ipc.signInEnvironmentsBatch).mockRejectedValue({ code: "app.invalid_input" });
  const { result, rerender } = renderHook(({ unlocked }) => useBatchSignIn(async () => [], unlocked), { initialProps: { unlocked: true } });
  await act(async () => result.current.startBatchSignIn(["a"]));
  expect(result.current.batchSignIn).toMatchObject({ running: false, report: null, error: { code: "app.invalid_input" } });
  await act(async () => rerender({ unlocked: false }));
  expect(result.current.batchSignIn).toBeNull();
  expect(unlisten).toHaveBeenCalledOnce();
});
