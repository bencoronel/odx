import { invoke } from "@tauri-apps/api/core";

/** Only what the engine itself words quotes code; any other message may quote data. */
const SAFE = ["TypeError", "ReferenceError", "RangeError"];

/** An error for the diagnostic log, without the data its message could carry. */
export function describeError(error: unknown): string {
  if (error instanceof Error) {
    // V8 repeats the message above the frames; WebKit gives only frames.
    const frames = (error.stack ?? "").replace(error.message, "").split("\n").filter((line) => /^\s*at |@.*:\d+:\d+$/.test(line));
    return [SAFE.includes(error.name) ? `${error.name}: ${error.message}` : error.name, ...frames.slice(0, 12)].join("\n");
  }
  const code = typeof error === "object" && error !== null && "code" in error ? error.code : undefined;
  return typeof code === "string" ? code : typeof error;
}

export function logError(where: string, error: unknown) {
  void Promise.resolve(invoke("log_error", { message: `${where}: ${describeError(error)}` })).catch(() => undefined);
}

/** Errors nothing caught. */
export function logUncaughtErrors() {
  window.addEventListener("error", (event) => logError("error", event.error));
  window.addEventListener("unhandledrejection", (event) => logError("rejection", event.reason));
}
