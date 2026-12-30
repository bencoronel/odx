import type { Environment, EnvironmentSourceDiff, HealthCheckResult, Plugin, PluginRuleSpec, ShellResult } from "../ipc";

/** An Odoo environment for tests; `overrides` set what a test cares about. */
export const envFixture = (overrides: Partial<Environment> = {}): Environment => ({
  id: "fixture", name: "Fixture", url: "https://example.test", database: "fixture-db", login: "fixture-user",
  protocol: "legacy_jsonrpc", context: {}, write_mode: "read_only", write_until: null, has_secret: true, needs_sign_in: false, tags: [], notes: "", ...overrides,
});
/** An environment named after its database, at https://<name>.test. */
export const envNamed = (name: string, overrides: Partial<Environment> = {}) =>
  envFixture({ id: name, name, url: `https://${name}.test`, database: name, login: "fixture", ...overrides });
/** What the core answers to a Terminal call. */
export const shellResult = (data: unknown, write = false): ShellResult => ({ data, write, upstream_ms: 1, upstream_bytes: 2 });
/** A turned-on plugin that declares nothing yet. */
export const pluginFixture = (overrides: Partial<Plugin> = {}): Plugin => ({
  id: "p1", name: "Helper", description: "", icon: "code", html: "", permissions: [], models: [], placements: [], actions: [], hosts: [],
  enabled: true, code_updates: false, author: "Agent", updated_at: "2026-12-01T10:00:00Z", ...overrides,
});
/** A rule inside a plugin's pack. */
export const packRule = (overrides: Partial<PluginRuleSpec> = {}): PluginRuleSpec => ({
  action: "block", name: "", kind: "method", model: "res.partner", model_selector: { kind: "exact", value: "res.partner" }, operations: ["delete"], method: "unlink", context: {}, max_records: 1, ...overrides,
});
export const checkResult = (overrides: Partial<HealthCheckResult> = {}): HealthCheckResult => ({
  plugin_id: "p1", plugin_name: "Helper", check_id: "queue", label: "Queue", status: "error", checked_at: "2026-12-01T10:00:00Z", ...overrides,
});
/** What a source sync would change; nothing by default. */
export const sourceDiff = (overrides: Partial<EnvironmentSourceDiff> = {}): EnvironmentSourceDiff => ({
  plugin_id: "p1", plugin_name: "Helper", source_id: "cat", source_label: "Catalog", added: [], changed: [], unchanged: 0, removed: [], skipped: [], name_conflicts: [], ...overrides,
});
