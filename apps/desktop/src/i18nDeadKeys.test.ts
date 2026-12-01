import { expect, it } from "vitest";
import en from "./i18n/locales/en.json";

const sources = Object.values(import.meta.glob(["./**/*.{ts,tsx}", "!./**/*.test.{ts,tsx}", "!./test/**"], { query: "?raw", import: "default", eager: true }) as Record<string, string>).join("\n");

const leaves = (node: unknown, prefix = ""): string[] =>
  typeof node === "object" && node !== null ? Object.entries(node).flatMap(([key, value]) => leaves(value, prefix ? `${prefix}.${key}` : key)) : [prefix];

// Heuristic: a key is alive if its full text, or a dotted prefix ending a template/concatenated key ("a.b." + x), appears in a
// source string. Limit: it cannot prove a prefix is really used, so a dynamic prefix keeps every sibling alive.
it("has no dead English i18n keys", () => {
  const dead = leaves(en).filter((key) => !/_(one|other|zero|few|many)$/.test(key))
    .filter((key) => !sources.includes(`"${key}"`) && !sources.includes(`'${key}'`) && !sources.includes(`\`${key}\``)
      && ![...key.matchAll(/\./g)].some(({ index }) => ["`", '"', "'"].some((quote) => sources.includes(`${quote}${key.slice(0, index! + 1)}${quote === "`" ? "$" : quote}`))));
  expect(dead).toEqual([]);
});
