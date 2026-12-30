import { useEffect, useRef, useState } from "react";
import { normalizeAppError, type ErrorState } from "./appError";
import { checkHealth, forgetHealth } from "./HealthChip";
import { ipc, type Environment } from "./ipc";
import { useStable } from "./pageVisibility";

/** One environment's sign-in: in progress, or how the last one failed. */
export type SignIn = { running: boolean; cancelling: boolean; error: ErrorState };

/** Sign-ins by environment, kept above the pages: a flow goes on in its browser window while the user looks elsewhere. */
export function useSignIns(refresh: () => Promise<unknown>, unlocked: boolean) {
  const [signIns, setSignIns] = useState<Readonly<Record<string, SignIn>>>({});
  const attempts = useRef(new Map<string, { cancelled: boolean }>());
  const set = (id: string, next: SignIn | null) => setSignIns(({ [id]: _, ...rest }) => next ? { ...rest, [id]: next } : rest);
  useEffect(() => { if (!unlocked) { attempts.current.clear(); setSignIns({}); } }, [unlocked]);

  const signIn = useStable((env: Environment) => {
    if (attempts.current.has(env.id)) return;
    const attempt = { cancelled: false };
    attempts.current.set(env.id, attempt);
    set(env.id, { running: true, cancelling: false, error: "" });
    // A lock ends it here; whatever comes later is about a vault no longer open.
    const finish = (error: ErrorState) => {
      if (attempts.current.get(env.id) !== attempt) return false;
      attempts.current.delete(env.id);
      set(env.id, error ? { running: false, cancelling: false, error } : null);
      return true;
    };
    void ipc.signInEnvironment(env.id).then(async (outcome) => {
      if (attempts.current.get(env.id) !== attempt) return;
      forgetHealth(env.id);
      await refresh().catch(() => undefined);
      if (finish("")) void checkHealth(outcome.environment);
    }, (reason) => { finish(attempt.cancelled ? "" : normalizeAppError(reason)); });
  });
  const cancelSignIn = useStable((id: string) => {
    const attempt = attempts.current.get(id);
    if (!attempt) return;
    attempt.cancelled = true;
    set(id, { running: true, cancelling: true, error: "" });
    const failed = (error: ErrorState) => {
      attempt.cancelled = false;
      if (attempts.current.get(id) === attempt) set(id, { running: true, cancelling: false, error });
    };
    void ipc.cancelSignIn(id).then((stopped) => { if (!stopped) failed(""); }, (reason) => failed(normalizeAppError(reason)));
  });
  const dismissSignIn = useStable((id: string) => { if (!attempts.current.has(id)) set(id, null); });
  return { signIns, signIn, cancelSignIn, dismissSignIn };
}
