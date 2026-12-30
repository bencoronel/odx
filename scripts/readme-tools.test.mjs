import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("the README lists every MCP tool and their number", () => {
  const tools = [...read("crates/odx-core/src/tools/registry.rs").matchAll(/^ {8}name: "(\w+)",$/gm)].map((match) => match[1]).sort();
  const readme = read("README.md");
  const table = readme.split("## MCP tools")[1].split("\n\n")[1];
  assert.deepEqual([...table.matchAll(/`(\w+)`/g)].map((match) => match[1]).sort(), tools);
  assert.match(readme, new RegExp(`\\*\\*${tools.length} MCP tools:\\*\\*`));
});
