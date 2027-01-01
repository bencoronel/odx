import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { describeError, logError } from "./log";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

it("keeps where an error happened and drops the data it may quote", () => {
  const parse = new SyntaxError("Unexpected token in secret@example.com");
  expect(describeError(parse)).toMatch(/^SyntaxError\n/);
  expect(describeError(parse)).not.toContain("secret");
  expect(describeError(new TypeError("x is undefined"))).toMatch(/^TypeError: x is undefined\n.*log\.test/);
  expect(describeError({ code: "upstream.remote", detail: "secret" })).toBe("upstream.remote");
  expect(describeError("secret")).toBe("string");
});

it("never fails because of the log", async () => {
  vi.mocked(invoke).mockRejectedValue(new Error("no backend"));
  logError("page", new RangeError("deep"));
  expect(invoke).toHaveBeenCalledWith("log_error", { message: expect.stringMatching(/^page: RangeError: deep/) });
  await Promise.resolve();
});
