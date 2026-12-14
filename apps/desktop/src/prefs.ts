// Device preferences in localStorage. Storage can be unavailable or hold junk: reads fall back, writes are best-effort.

/** `parse` returns undefined for a stored value to ignore. */
export function readPref<T>(key: string, parse: (raw: string) => T | undefined, fallback: T): T {
  try {
    const raw = localStorage.getItem(key);
    return (raw === null ? undefined : parse(raw)) ?? fallback;
  } catch { return fallback; }
}

export function writePref(key: string, value: string) {
  try { localStorage.setItem(key, value); } catch { /* Optional preference. */ }
}

/** Terminal font size in px, shared by the Terminal and Settings. */
export const SHELL_FONT = { key: "odx.shell.fontSize", min: 10, max: 24, default: 12 } as const;
export const clampShellFont = (size: number) => Math.min(SHELL_FONT.max, Math.max(SHELL_FONT.min, size));
export const isShellFont = (n: unknown): n is number => typeof n === "number" && n >= SHELL_FONT.min && n <= SHELL_FONT.max;
export const readShellFont = () => readPref(SHELL_FONT.key, (raw) => { const n = Number(raw); return isShellFont(n) ? n : undefined; }, SHELL_FONT.default);
export const writeShellFont = (size: number) => writePref(SHELL_FONT.key, String(size));

export type ShellSnippet = { id: string; name: string; command: string; builtin?: boolean };
const SNIPPETS_KEY = "odx.shell.snippets";
export const readSnippets = () => readPref(SNIPPETS_KEY, (raw): ShellSnippet[] | undefined => {
  const list: unknown = JSON.parse(raw);
  return Array.isArray(list) ? list.filter((s): s is ShellSnippet => typeof s?.id === "string" && typeof s?.name === "string" && typeof s?.command === "string") : undefined;
}, []);
export const writeSnippets = (snippets: ShellSnippet[]) => writePref(SNIPPETS_KEY, JSON.stringify(snippets));

const PENDING_BUNDLE_ENVS_KEY = "odx.bundle.pendingEnvs";
export const readPendingBundleEnvsRaw = () => readPref(PENDING_BUNDLE_ENVS_KEY, (raw): unknown[] | undefined => {
  const list: unknown = JSON.parse(raw);
  return Array.isArray(list) ? list : undefined;
}, []);
export const writePendingBundleEnvsRaw = (envs: unknown[]) => writePref(PENDING_BUNDLE_ENVS_KEY, JSON.stringify(envs));

const PENDING_BUNDLE_RELINKS_KEY = "odx.bundle.pendingRelinks";
export const readPendingBundleRelinksRaw = () => readPref(PENDING_BUNDLE_RELINKS_KEY, (raw): unknown[] | undefined => {
  const list: unknown = JSON.parse(raw);
  return Array.isArray(list) ? list : undefined;
}, []);
export const writePendingBundleRelinksRaw = (items: unknown[]) => writePref(PENDING_BUNDLE_RELINKS_KEY, JSON.stringify(items));

/** Desktop notices (tray, notifications) the user dismissed for good. */
const DISMISSED_NOTICES_KEY = "odx.dismissedNotices";
export const readDismissedNotices = () => readPref(DISMISSED_NOTICES_KEY, (raw): string[] | undefined => {
  const list: unknown = JSON.parse(raw);
  return Array.isArray(list) ? list.filter((k): k is string => typeof k === "string") : undefined;
}, []);
export const writeDismissedNotices = (keys: string[]) => writePref(DISMISSED_NOTICES_KEY, JSON.stringify(keys));
