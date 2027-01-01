import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { normalizeAppError } from "./appError";
import type { BatchSignInState } from "./BatchSignInDialog";
import { checkHealth, forgetHealth } from "./HealthChip";
import { ipc, type BatchSignInProgress, type Environment } from "./ipc";
import { useStable } from "./pageVisibility";

/** Signing in to several environments, one after another. `reload` reads the environments again once they end. */
export function useBatchSignIn(reload: () => Promise<Environment[]>, unlocked: boolean) {
  const [batchSignIn, setBatchSignIn] = useState<BatchSignInState | null>(null);
  useEffect(() => {
    if (!unlocked) { setBatchSignIn(null); return; }
    const stop = listen<BatchSignInProgress>("credential-batch-progress", ({ payload }) => {
      setBatchSignIn((cur) => cur && cur.running ? { ...cur, progress: payload } : cur);
    });
    return () => { void stop.then((unlisten) => unlisten(), () => undefined); };
  }, [unlocked]);
  const startBatchSignIn = useStable((ids: string[]) => {
    if (!ids.length) return;
    setBatchSignIn({ running: true, cancelling: false, progress: null, report: null, error: "" });
    void ipc.signInEnvironmentsBatch(ids).then(
      async (report) => {
        for (const item of report.items) {
          if (item.status === "succeeded") forgetHealth(item.environment_id);
        }
        // As just read: a sign-in changes the environment, and the state from before would check the old one.
        const latestEnvs = await reload();
        for (const item of report.items) {
          if (item.status === "succeeded") {
            const env = latestEnvs.find((e) => e.id === item.environment_id);
            if (env) void checkHealth(env);
          }
        }
        setBatchSignIn({ running: false, cancelling: false, progress: null, report, error: "" });
      },
      (reason) => {
        setBatchSignIn({ running: false, cancelling: false, progress: null, report: null, error: normalizeAppError(reason) });
      },
    );
  });
  const cancelBatchSignIn = useStable(() => {
    setBatchSignIn((cur) => cur && cur.running ? { ...cur, cancelling: true } : cur);
    void ipc.cancelBatchSignIn().catch(() => undefined);
  });
  const closeBatchSignIn = useStable(() => setBatchSignIn(null));
  return { batchSignIn, startBatchSignIn, cancelBatchSignIn, closeBatchSignIn };
}
