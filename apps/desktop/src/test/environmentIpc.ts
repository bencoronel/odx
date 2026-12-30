import { vi } from "vitest";
import type { ipc } from "../ipc";

/** `vi.mock("./ipc", async () => (await import("./test/environmentIpc")).environmentIpc({ ...extras }))` for tests that render
 * the environment form or list: the quiet defaults they both need. Typed on `ipc`, so a rename there breaks the test. */
export const environmentIpc = (extra: Partial<typeof ipc> = {}) => ({ ipc: {
  faviconPage: vi.fn().mockResolvedValue({ url: "https://example.test/", html: "" }), faviconImage: vi.fn().mockRejectedValue(new Error("no icon")),
  headers: vi.fn().mockResolvedValue({ headers: [], inherited: [] }), context: vi.fn().mockResolvedValue({ entries: [], inherited: {} }),
  environmentProxy: vi.fn().mockResolvedValue({ mode: "inherit", id: null }), proxies: vi.fn().mockResolvedValue({ proxies: [], default: null }),
  tagColors: vi.fn().mockResolvedValue({}), setTagColor: vi.fn().mockResolvedValue(undefined), rules: vi.fn().mockResolvedValue([]),
  signInEnvironment: vi.fn(),
  environmentFactsGet: vi.fn().mockResolvedValue([]), environmentFactsCached: vi.fn().mockResolvedValue({}),
  pluginLinksResolve: vi.fn().mockResolvedValue([]), pluginLinksResolveAll: vi.fn().mockResolvedValue({}),
  ...extra,
} satisfies Partial<typeof ipc> });
