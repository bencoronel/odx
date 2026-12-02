import { expect, it } from "vitest";
import { parseColumns, parseTarget } from "./WidgetForms";

it("reads a KPI target as a number or an expression", () => {
  expect(parseTarget(" 1000 ")).toBe(1000);
  expect(parseTarget("previous * 1.1")).toBe("previous * 1.1");
  expect(parseTarget("  ")).toBeUndefined();
});

it("reads computed columns from JSON, refusing what is not an array", () => {
  expect(parseColumns("")).toEqual([]);
  expect(parseColumns('[{"name":"a","label":"A","expr":"1","format":"number"}]')).toHaveLength(1);
  expect(parseColumns('{"name":"a"}')).toBeNull();
  expect(parseColumns("[")).toBeNull();
});
