import { expect, it } from "vitest";
import type { Plugin } from "./ipc";
import { bundlePlugin, environmentNames, parsePlugins, pluginKey, resolvePluginScopes, samePlugin } from "./pluginBundle";
import { envNamed, packRule, pluginFixture } from "./test/fixtures";

/** What another vault gets: exported here, written to a file and read there. */
const shared = (plugin: Plugin, envs = [envNamed("here-pro", { name: "Acme Pro" }), envNamed("here-test", { name: "Acme Test" })]) =>
  parsePlugins(JSON.parse(JSON.stringify([bundlePlugin(plugin, environmentNames(envs))])))[0];
const theirs = [envNamed("there-1", { name: "acme pro" }), envNamed("there-2", { name: "Acme Test" })];
const scoped = pluginFixture({
  permissions: ["mcp_context", "context_rules", "rules"], environments: ["here-pro", "here-test"],
  resources: [{ slug: "guide", name: "Guide", description: "", mime_type: "text/markdown", content: "text", environments: ["here-pro"] }],
  prompts: [{ name: "ask", description: "", template: "text", arguments: [] }],
  context_rules: [{ id: "lang", model: "res.partner", method: "write", set: { lang: "es_ES" }, unset: [], environments: ["here-test"] }],
  rule_packs: [{ id: "guard", name: "Guard", description: "", rules: [packRule()] }],
});

it("carries every scope by name and points it at the environments of the other vault", () => {
  const file = shared(scoped);
  expect(file.environments).toEqual(["Acme Pro", "Acme Test"]);
  const { plugin, warnings } = resolvePluginScopes(file, theirs);
  expect(warnings).toEqual([]);
  expect(plugin!.environments).toEqual(["there-1", "there-2"]);
  expect(plugin!.resources![0].environments).toEqual(["there-1"]);
  expect(plugin!.context_rules![0].environments).toEqual(["there-2"]);
  expect(plugin!.prompts![0].environments).toBeUndefined();
});

it("leaves out what is limited to an environment missing here, instead of widening it", () => {
  const { plugin, warnings } = resolvePluginScopes(shared({ ...scoped, environments: [] }), [theirs[0]]);
  expect(plugin!.environments).toEqual([]);
  expect(plugin!.resources).toHaveLength(1);
  expect(plugin!.context_rules).toBeUndefined();
  // Nothing behind it any more, and the core refuses an empty permission.
  expect(plugin!.permissions).toEqual(["mcp_context", "rules"]);
  expect(warnings).toEqual([{ plugin: "Helper", kind: "context_rule", item: "lang", names: ["Acme Test"] }]);
});

it("leaves out a whole plugin limited to a missing environment, and one with nothing left", () => {
  expect(resolvePluginScopes(shared(scoped), [theirs[0]])).toEqual({ plugin: null, warnings: [{ plugin: "Helper", kind: "plugin", item: "Helper", names: ["Acme Test"] }] });
  const onlyRule = pluginFixture({ permissions: ["context_rules"], context_rules: scoped.context_rules });
  expect(resolvePluginScopes(shared(onlyRule), []).plugin).toBeNull();
});

it("keeps a scope it cannot read or whose environment was deleted as one that matches nothing", () => {
  const file = shared({ ...scoped, environments: ["deleted"] });
  expect(file.environments).toEqual(["deleted"]);
  expect(resolvePluginScopes(file, theirs).plugin).toBeNull();
  for (const environments of [[7], "Nowhere", [null]]) {
    const [odd] = parsePlugins([{ ...bundlePlugin(scoped, new Map()), environments: [], context_rules: [{ ...scoped.context_rules![0], environments }] }]);
    expect(resolvePluginScopes(odd, theirs).plugin?.context_rules).toBeUndefined();
  }
});

it("still imports a file from an older version, warning about context rules of unknown scope", () => {
  const { environments: _, ...old } = bundlePlugin({ ...scoped, resources: [], context_rules: [{ ...scoped.context_rules![0], environments: [] }] }, new Map());
  const [file] = parsePlugins([old]);
  const { plugin, warnings } = resolvePluginScopes(file, theirs);
  expect(plugin!.context_rules).toHaveLength(1);
  expect(plugin).not.toHaveProperty("environments");
  expect(warnings).toEqual([{ plugin: "Helper", kind: "unscoped_rules" }]);
  // Without such rules there is nothing to warn about.
  expect(resolvePluginScopes({ ...file, context_rules: undefined }, theirs).warnings).toEqual([]);
  // The current format saying "all" is an answer, not a gap.
  expect(resolvePluginScopes({ ...file, environments: [] }, theirs).warnings).toEqual([]);
});

it("recognizes the same plugin imported again, and tells apart another manifest behind the same page", () => {
  const imported = resolvePluginScopes(shared(scoped), theirs).plugin!;
  const local = pluginFixture({ ...imported, id: "p-there", name: "Renamed", resources: imported.resources, links: [] });
  expect(samePlugin([local], imported)?.id).toBe("p-there");
  const html = "<p>page</p>";
  const guard = (action: "block" | "approve") => pluginFixture({ html, permissions: ["rules"], placements: ["page"], rule_packs: [{ id: "guard", name: "Guard", description: "", rules: [packRule({ action })] }] });
  expect(pluginKey(guard("block"))).not.toBe(pluginKey(guard("approve")));
  expect(pluginKey(guard("block"))).toBe(pluginKey({ ...guard("block"), name: "Other" }));
  expect(pluginKey(pluginFixture({ html, hosts: ["a.test"] }))).not.toBe(pluginKey(pluginFixture({ html })));
  // Same code limited elsewhere is another plugin, unless the file never said where.
  expect(samePlugin([{ ...local, environments: ["there-1"] }], imported)).toBeUndefined();
  const { environments: _, ...unscoped } = imported;
  expect(samePlugin([{ ...local, environments: ["there-1"] }], unscoped)?.id).toBe("p-there");
});
