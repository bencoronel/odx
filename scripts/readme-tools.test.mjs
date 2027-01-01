import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

for (const [file, heading, label] of [
  ["README.md", "## MCP tools", "MCP tools"],
  ["README.es.md", "## Herramientas MCP", "herramientas MCP"],
]) test(`${file} lists every MCP tool and their number`, () => {
  const registry = read("crates/odx-core/src/tools/registry.rs");
  const retired = registry.match(/const RETIRED: &\[&str\] = &\[(.*?)\];/s)[1];
  const tools = [...registry.matchAll(/^ {8}name: "(\w+)",$/gm)].map((match) => match[1]).filter((name) => !retired.includes(`"${name}"`)).sort();
  const readme = read(file);
  const table = readme.split(heading)[1].split("\n\n")[1];
  assert.deepEqual([...table.matchAll(/`(\w+)`/g)].map((match) => match[1]).sort(), tools);
  assert.match(readme, new RegExp(`\\*\\*${tools.length} ${label}:\\*\\*`));
});
