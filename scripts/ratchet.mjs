#!/usr/bin/env node
// Counts patterns we are phasing out, per file, against scripts/ratchet-baseline.txt.
// New code cannot add any; when old code drops some, the baseline must shrink with it.
// `node scripts/ratchet.mjs` checks; `--update` rewrites the baseline, refusing any increase; `--init` seeds it.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const baselinePath = `${root}scripts/ratchet-baseline.txt`;

// Test code may unwrap and cast freely. Cut at the test module: a lone #[cfg(test)] item can sit above production code.
const rustSource = (path, text) => path.startsWith("crates/") || path.startsWith("apps/")
  ? !/(^|\/)tests\//.test(path) && text.split(/#\[cfg\(test\)\]\s*mod\s/)[0] : false;
const tsSource = (path, text) => path.startsWith("apps/desktop/src/") && !/\.test\.tsx?$|test-setup\.ts$/.test(path) && text;

export const rules = [
  { name: "rust-unwrap", ext: ".rs", source: rustSource, pattern: /(?<!\.lock\(\)\s*)\.(?:unwrap\(\)|expect\()/g,
    // A poisoned std Mutex is already a panic elsewhere; unwrapping `.lock()` is the idiom, not a shortcut.
    fix: "return or handle the error; keep unwrap/expect for invariants in tests" },
  { name: "rust-allow", ext: ".rs", source: rustSource, pattern: /#!?\[allow\(/g,
    fix: "fix the lint, or allow it once in [workspace.lints] with the reason" },
  // The effect of a call (Delete for unlink or relational deletes) is classified once, in Effect::classify.
  { name: "manual-effect-classification", ext: ".rs",
    source: (path, text) => !/^crates\/odx-core\/src\/(?:policy|tools\/mutations)\.rs$/.test(path) && rustSource(path, text),
    pattern: /\bmethod\s*==\s*"unlink"/g,
    fix: "call policy::Effect::classify and policy::decide instead of re-deriving the effect" },
  // Environment revisions only move through VaultData::touch, so pending approvals always notice; client grant revisions are another counter.
  { name: "revision-bump", ext: ".rs",
    source: (path, text) => path !== "crates/odx-core/src/clients.rs" && rustSource(path, text),
    pattern: /\.revision\s*\+=\s*1\b/g,
    fix: "bump environment revisions through VaultData::touch" },
  { name: "ts-any", ext: ".ts", source: tsSource, pattern: /\bas any\b|:\s*any\b|<any>|@ts-ignore|@ts-nocheck/g,
    fix: "use a checked type or `unknown` with narrowing" },
  { name: "ts-as-never", ext: ".ts", source: tsSource, pattern: /\bas never\b/g,
    fix: "type the value properly instead of casting through never" },
  { name: "ts-local-storage", ext: ".ts", source: (path, text) => path !== "apps/desktop/src/prefs.ts" && tsSource(path, text), pattern: /\blocalStorage\./g,
    fix: "read and write preferences through prefs.ts" },
  // Pages are lazy-loaded by App.tsx; a static import elsewhere pulls them into the main bundle.
  { name: "ts-page-import", ext: ".ts", source: (path, text) => path !== "apps/desktop/src/App.tsx" && tsSource(path, text),
    pattern: /\bfrom\s+["']\.\/(?:Settings|Approvals|McpLocal|Activity|Shell|Views)Page["']/g,
    fix: "load pages only through the lazy() imports in App.tsx; move shared code out of the page module" },
  // The list of read methods lives in tools/registry.rs behind is_read_method.
  { name: "rust-read-methods", ext: ".rs",
    source: (path, text) => path !== "crates/odx-core/src/tools/registry.rs" && rustSource(path, text),
    pattern: /\bREAD_METHODS\.contains/g,
    fix: "call tools::registry::is_read_method" },
  // One hit per non-test Rust file over 1200 lines (tests inside the file count); split by responsibility, as tools/catalog.rs was.
  { name: "rust-module-size", ext: ".rs",
    source: (path, text) => (path.startsWith("crates/") || path.startsWith("apps/")) && !/(^|\/)tests\//.test(path) && text.split("\n").length > 1200 && text,
    pattern: /^/g,
    fix: "split the module by responsibility instead of growing it" },
  // Heuristic: a double-quoted Rust literal with a Spanish-only character (á é í ó ú ñ ¿ ¡). Shell texts go through DesktopTexts.
  { name: "rust-spanish-literal", ext: ".rs",
    source: (path, text) => path.startsWith("apps/desktop/src-tauri/src/") && rustSource(path, text),
    pattern: /"[^"\n]*[áéíóúñ¿¡][^"\n]*"/g,
    fix: "send user-facing text through DesktopTexts (translated by the window), not a Spanish literal" },
  { name: "core-layering", ext: ".rs", source: (path, text) => path === "crates/odx-core/src/lib.rs" && text,
    pattern: /\bpub mod (?:odoo|config|execution|approval|clients|environments|shell|activity)\b/g,
    fix: "keep these modules private (`mod`) and re-export only the intended API" },
];

export function count(rule, path, text) {
  const source = path.endsWith(rule.ext) || (rule.ext === ".ts" && path.endsWith(".tsx")) ? rule.source(path, text) : false;
  return source ? (source.match(rule.pattern) ?? []).length : 0;
}

/** Map of "rule\tpath" to count, skipping zeros. */
export function collect(files, read) {
  const counts = new Map();
  for (const path of files) {
    const text = read(path);
    for (const rule of rules) {
      const n = count(rule, path, text);
      if (n) counts.set(`${rule.name}\t${path}`, n);
    }
  }
  return counts;
}

export const parse = (text) => new Map(text.split("\n").filter((line) => line && !line.startsWith("#"))
  .map((line) => { const [rule, path, n] = line.split("\t"); return [`${rule}\t${path}`, Number(n)]; }));

/** Lines that grew (errors) and lines that shrank without a baseline update (stale). */
export function compare(baseline, current) {
  const grew = [], stale = [];
  for (const [key, n] of current) if (n > (baseline.get(key) ?? 0)) grew.push(`${key.replace("\t", " ")}: ${baseline.get(key) ?? 0} -> ${n}`);
  for (const [key, n] of baseline) if ((current.get(key) ?? 0) < n) stale.push(`${key.replace("\t", " ")}: ${n} -> ${current.get(key) ?? 0}`);
  return { grew, stale };
}

const format = (counts) => "# rule\tpath\tcount — may only shrink; regenerate with `node scripts/ratchet.mjs --update`.\n"
  + [...counts].sort(([a], [b]) => a.localeCompare(b)).map(([key, n]) => `${key}\t${n}\n`).join("");

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const files = execFileSync("git", ["ls-files", "--cached", "--others", "--exclude-standard"], { cwd: root, encoding: "utf8" })
    .split("\n").filter((path) => /\.(rs|tsx?)$/.test(path) && existsSync(`${root}${path}`));
  const current = collect(files, (path) => readFileSync(`${root}${path}`, "utf8"));
  const baseline = existsSync(baselinePath) ? parse(readFileSync(baselinePath, "utf8")) : new Map();
  const { grew, stale } = compare(baseline, current);
  const init = process.argv.includes("--init") && !existsSync(baselinePath);
  for (const line of init ? [] : grew) {
    const rule = rules.find((r) => line.startsWith(`${r.name} `));
    console.error(`ratchet: ${line} (${rule.fix})`);
  }
  if (init) {
    writeFileSync(baselinePath, format(current));
    console.log(`ratchet: baseline created with ${current.size} entries`);
  } else if (process.argv.includes("--update")) {
    if (grew.length) process.exit(1);
    writeFileSync(baselinePath, format(current));
    console.log(`ratchet: baseline updated (${stale.length} entries shrank)`);
  } else if (grew.length || stale.length) {
    for (const line of stale) console.error(`ratchet: ${line} — run \`node scripts/ratchet.mjs --update\` to lock in the improvement`);
    process.exit(1);
  }
}
