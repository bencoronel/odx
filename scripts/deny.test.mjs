import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

// Every advisory exception carries "Review by YYYY-MM-DD"; an overdue one must be re-evaluated or removed.
test("deny.toml review dates are not in the past", () => {
  const dates = [...readFileSync(new URL("../deny.toml", import.meta.url), "utf8").matchAll(/Review by (\d{4}-\d{2}-\d{2})/g)].map((m) => m[1]);
  assert.ok(dates.length, "deny.toml has no `Review by` dates");
  const today = new Date().toISOString().slice(0, 10);
  assert.deepEqual(dates.filter((date) => date < today), []);
});
