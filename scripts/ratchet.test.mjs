import assert from "node:assert/strict";
import { test } from "node:test";
import { collect, compare, parse } from "./ratchet.mjs";

test("counts outside test code only", () => {
  const files = {
    "crates/a/src/lib.rs": "x.unwrap(); y.expect(\"e\"); m.lock().unwrap(); m.lock().expect(\"m\"); m\n    .lock()\n    .unwrap();\n#[cfg(test)]\nmod tests { z.unwrap(); }",
    "crates/a/tests/it.rs": "x.unwrap();",
    "crates/a/src/vault.rs": "#[cfg(test)]\nuse std::fmt;\nfn open() { f.unwrap(); }\n#[cfg(test)]\nmod tests { g.unwrap(); }",
    "apps/desktop/src/A.tsx": "const a = b as any; // @ts-ignore",
    "apps/desktop/src/A.test.tsx": "const a = b as any;",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts], [["rust-unwrap\tcrates/a/src/lib.rs", 2], ["rust-unwrap\tcrates/a/src/vault.rs", 1], ["ts-any\tapps/desktop/src/A.tsx", 2]]);
});

test("new entries and increases fail, decreases must update the baseline", () => {
  const baseline = parse("# header\nrust-unwrap\ta.rs\t2\nts-any\tb.ts\t1\n");
  const { grew, stale } = compare(baseline, new Map([["rust-unwrap\ta.rs", 3], ["rust-allow\tc.rs", 1]]));
  assert.deepEqual(grew, ["rust-unwrap a.rs: 2 -> 3", "rust-allow c.rs: 0 -> 1"]);
  assert.deepEqual(stale, ["ts-any b.ts: 1 -> 0"]);
});

test("TypeScript and layering rules", () => {
  const files = {
    "apps/desktop/src/A.tsx": "x as never; localStorage.getItem(k); import P from \"./ShellPage\";",
    "apps/desktop/src/prefs.ts": "localStorage.setItem(k, v);",
    "apps/desktop/src/App.tsx": "import P from \"./ShellPage\";",
    "apps/desktop/src/A.test.tsx": "x as never; import P from \"./ShellPage\";",
    "crates/odx-core/src/lib.rs": "pub mod odoo;\npub mod policy;\npub mod shell;",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts].sort(), [["core-layering\tcrates/odx-core/src/lib.rs", 2], ["ts-as-never\tapps/desktop/src/A.tsx", 1],
    ["ts-local-storage\tapps/desktop/src/A.tsx", 1], ["ts-page-import\tapps/desktop/src/A.tsx", 1]]);
});

test("effect classification and revision bumps stay in their homes", () => {
  const files = {
    "crates/odx-core/src/shell.rs": "if call.method == \"unlink\" { d }\nenv.revision += 1;",
    "crates/odx-core/src/policy.rs": "if method == \"unlink\" { d }",
    "crates/odx-core/src/tools/mutations.rs": "if method == \"unlink\" { d }",
    "crates/odx-core/src/clients.rs": "grant.revision += 1;",
    "crates/odx-core/src/config.rs": "env.revision += 1;",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts].sort(), [["manual-effect-classification\tcrates/odx-core/src/shell.rs", 1],
    ["revision-bump\tcrates/odx-core/src/config.rs", 1], ["revision-bump\tcrates/odx-core/src/shell.rs", 1]]);
});

test("read-method list stays in the registry and big modules are flagged", () => {
  const files = {
    "crates/odx-core/src/tools/registry.rs": "READ_METHODS.contains(&m)",
    "crates/odx-core/src/shell.rs": "READ_METHODS.contains(&m)",
    "crates/odx-core/src/big.rs": "x\n".repeat(1200),
    "crates/odx-core/tests/big.rs": "x\n".repeat(1300),
    "crates/odx-core/src/small.rs": "x\n".repeat(100),
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts].sort(), [["rust-module-size\tcrates/odx-core/src/big.rs", 1],
    ["rust-read-methods\tcrates/odx-core/src/shell.rs", 1]]);
});

test("counts Spanish literals in the desktop shell outside tests", () => {
  const files = {
    "apps/desktop/src-tauri/src/main.rs": "let a = \"{n} resultados ñ\"; let b = \"ok\";\n#[cfg(test)]\nmod tests { let c = \"año\"; }",
    "crates/a/src/lib.rs": "let a = \"año\";",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts], [["rust-spanish-literal\tapps/desktop/src-tauri/src/main.rs", 1]]);
});
