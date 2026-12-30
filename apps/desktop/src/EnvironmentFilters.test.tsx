import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import EnvironmentFilters, { matchesFacts } from "./EnvironmentFilters";
import type { EnvironmentFactValue } from "./ipc";
import { envNamed } from "./test/fixtures";

vi.mock("./ipc", () => ({ ipc: { tagColors: vi.fn().mockResolvedValue({}) } }));
afterEach(cleanup);
const fact = (key: string, value: string): EnvironmentFactValue => ({ plugin_id: "p1", plugin_name: "Helper", key, label: key, value, computed_at: "2026-12-01T10:00:00Z" });

it("takes values of one fact as alternatives and different facts as all required", () => {
  const facts = [fact("version", "16.0"), fact("region", "eu"), fact("query", "a=b")];
  expect(matchesFacts(facts, [])).toBe(true);
  expect(matchesFacts(facts, ["version=16.0", "version=18.0"])).toBe(true);
  expect(matchesFacts(facts, ["version=18.0", "version=16.0", "region=eu"])).toBe(true);
  expect(matchesFacts(facts, ["version=16.0", "region=us"])).toBe(false);
  expect(matchesFacts(facts, ["version=17.0", "version=18.0"])).toBe(false);
  expect(matchesFacts(facts, ["query=a=b", "query=a=c"])).toBe(true);
});

it("counts environments per value, searches them and shows only so many", () => {
  const envs = Array.from({ length: 60 }, (_, index) => envNamed(`e${index}`));
  const facts = Object.fromEntries(envs.map((env, index) => [env.id, [fact("build", `b${String(index).padStart(2, "0")}`), fact("region", index < 10 ? "eu" : "us")]]));
  const setFactFilter = vi.fn();
  render(<EnvironmentFilters envs={envs} tags={[]} setTags={vi.fn()} modes={[]} setModes={vi.fn()} facts={facts} factFilter={["region=us"]} setFactFilter={setFactFilter} />);
  fireEvent.click(screen.getByRole("button", { name: "Filters" }));
  const list = () => within(screen.getByRole("list", { name: "Filter by metadata" }));
  const box = (name: string) => list().getByRole<HTMLInputElement>("checkbox", { name });
  // The chosen value stays in sight although the cut would drop it.
  expect(box("region=us50").checked).toBe(true);
  expect(list().getAllByRole("checkbox")).toHaveLength(50);
  expect(screen.getByText("12 more values: search to find them.")).toBeTruthy();
  fireEvent.change(screen.getByRole("searchbox", { name: "Search tags and metadata" }), { target: { value: "REGION" } });
  expect(list().getAllByRole("checkbox")).toHaveLength(2);
  fireEvent.click(box("region=eu10"));
  expect(setFactFilter).toHaveBeenCalledWith(["region=us", "region=eu"]);
});
