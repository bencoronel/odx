import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import auditOutcome from "./bindings/AuditOutcome.ts?raw";
import { WRITE_MODES } from "./EnvironmentFilters";
import { STAGES } from "./StageBadge";
import type { Stage, WriteMode } from "./ipc";

// The unions come from the Rust enums (src/bindings). A Record over a union must list every member and
// nothing else (`tsc -b`), so these tables are the generated variants and the lists are compared with them.
const writeModes: Record<WriteMode, true> = { read_only: true, approval: true, temporary: true, permanent: true };
const stages: Record<Stage, true> = { dev: true, test: true, pre: true, pro: true };

it("WRITE_MODES and STAGES hold exactly the generated WriteMode and Stage variants", () => {
  expect([...WRITE_MODES].sort()).toEqual(Object.keys(writeModes).sort());
  expect([...STAGES].sort()).toEqual(Object.keys(stages).sort());
});

it("AuditOutcome's generated union matches the wire strings of AuditOutcome::as_str", () => {
  // node:fs, not ?raw: vite refuses to serve files outside the app root (crates/).
  const audit = readFileSync("../../crates/odx-core/src/audit.rs", "utf8");
  const body = audit.match(/impl AuditOutcome \{[\s\S]*?pub fn as_str[^{]*\{([\s\S]*?)\n    \}/)![1];
  const rust = [...body.matchAll(/=> "([a-z_]+)"/g)].map(([, wire]) => wire).sort();
  expect(rust.length).toBeGreaterThan(0);
  expect([...auditOutcome.matchAll(/"([a-z_]+)"/g)].map(([, wire]) => wire).sort()).toEqual(rust);
});
