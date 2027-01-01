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
    "apps/desktop/src/App.tsx": "a.method === \"unlink\" || b.method !== 'unlink'; c.effect === \"delete\"; verb === \"unlink\";",
    "apps/desktop/src/App.test.tsx": "a.method === \"unlink\"",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts].sort(), [["manual-effect-classification\tapps/desktop/src/App.tsx", 2], ["manual-effect-classification\tcrates/odx-core/src/shell.rs", 1],
    ["revision-bump\tcrates/odx-core/src/config.rs", 1], ["revision-bump\tcrates/odx-core/src/shell.rs", 1]]);
});

test("Odoo read caches are emptied only by forget_odoo_reads", () => {
  const files = {
    "crates/odx-core/src/execution.rs": "impl Core {\n    fn forget_odoo_reads(&self) {\n        if all {\n            self.dashboard_rpc_cache.clear();\n        }\n        self.fact_cache.forget(x);\n    }\n    fn lock(&self) {\n        self.health_check_cache.forget(x);\n    }\n}",
    "crates/odx-core/src/policy.rs": "self.dashboard_rpc_cache\n    .clear();\nself.forget_odoo_reads(All);\nself.fact_cache.get(k);\n#[cfg(test)]\nmod tests { c.fact_cache.forget(x); }",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts], [["odoo-read-caches\tcrates/odx-core/src/execution.rs", 1], ["odoo-read-caches\tcrates/odx-core/src/policy.rs", 1]]);
});

test("only entry layers use tools", () => {
  const grouped = "use crate::{\n    output::ToolError,\n    tools::{args::Args, registry::Target},\n};";
  const files = {
    "crates/odx-core/src/policy.rs": "crate::tools::args::kw(x);\nuse super::tools::registry;\n// tools are fine in a comment",
    "crates/odx-core/src/shell.rs": grouped,
    "crates/odx-core/src/undo.rs": "pub(crate) use crate::{clients, tools};",
    "crates/odx-core/src/views.rs": "use crate::{output, shell};\nlet tools = 1;\n#[cfg(test)]\nmod tests { use crate::tools::args::Args; }",
    "crates/odx-core/src/tools/read.rs": grouped,
    "crates/odx-core/src/transports/mcp.rs": grouped,
    "crates/odx-core/src/ui_limits.rs": "use crate::{shell, tools};",
    "apps/desktop/src-tauri/src/main.rs": "use crate::tools::x;",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts], [["core-uses-tools\tcrates/odx-core/src/policy.rs", 2], ["core-uses-tools\tcrates/odx-core/src/shell.rs", 1],
    ["core-uses-tools\tcrates/odx-core/src/undo.rs", 1]]);
});

test("read-method list stays in the Odoo vocabulary and big modules are flagged", () => {
  const files = {
    "crates/odx-core/src/odoo/vocabulary.rs": "READ_METHODS.contains(&m)",
    "crates/odx-core/src/shell.rs": "READ_METHODS.contains(&m)",
    "crates/odx-core/src/big.rs": "x\n".repeat(1200),
    "crates/odx-core/tests/big.rs": "x\n".repeat(1300),
    "crates/odx-core/src/small.rs": "x\n".repeat(100),
    // Only the code around the test module counts, on either side of it.
    "crates/odx-core/src/tested.rs": `${"x\n".repeat(900)}#[cfg(test)]\nmod tests {\n${"    x\n".repeat(900)}}\n`,
    "crates/odx-core/src/after.rs": `#[cfg(test)]\nmod tests {\n    x\n}\n${"x\n".repeat(1300)}`,
    "apps/desktop/src/Big.tsx": "x\n".repeat(1200),
    "apps/desktop/src/Small.tsx": "x\n".repeat(1100),
    "apps/desktop/src/Big.test.tsx": "x\n".repeat(1300),
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts].sort(), [["rust-module-size\tcrates/odx-core/src/after.rs", 1], ["rust-module-size\tcrates/odx-core/src/big.rs", 1],
    ["rust-read-methods\tcrates/odx-core/src/shell.rs", 1], ["ts-module-size\tapps/desktop/src/Big.tsx", 1]]);
});

test("counts Spanish literals in the desktop shell outside tests", () => {
  const files = {
    "apps/desktop/src-tauri/src/main.rs": "let a = \"{n} resultados ñ\"; let b = \"ok\";\n#[cfg(test)]\nmod tests { let c = \"año\"; }",
    "crates/a/src/lib.rs": "let a = \"año\";",
  };
  const counts = collect(Object.keys(files), (path) => files[path]);
  assert.deepEqual([...counts], [["rust-spanish-literal\tapps/desktop/src-tauri/src/main.rs", 1]]);
});
