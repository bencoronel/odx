import { readdirSync, readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { codeKeys } from "./appError";
import en from "./i18n/locales/en.json";

// node:fs, not import.meta.glob: vite refuses to serve files outside the app root (crates/).
const rustSources = ["../../crates/odx-core/src", "src-tauri/src"].flatMap((dir) =>
  readdirSync(dir, { recursive: true, encoding: "utf8" }).filter((file) => file.endsWith(".rs")).map((file) => readFileSync(`${dir}/${file}`, "utf8")));
const ui = import.meta.glob(["./**/*.{ts,tsx}", "!./**/*.test.{ts,tsx}", "!./appError.ts"], { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const emitted = new Set(rustSources.flatMap((source) => [...source.matchAll(/"((?:validation|app|upstream|system|service)\.[a-z0-9_.]+)"/g)].map((match) => match[1])));

// Codes only the UI raises (never emitted by Rust); each must still be a codeKeys entry.
const UI_ONLY = new Set([
  "app.client_update_failed",
  "app.environment_delete_failed",
  "validation.context.json_invalid",
  "validation.context.key_required",
  "validation.headers.name_required",
  "validation.proxy.host_invalid",
  "validation.proxy.password_missing_username",
  "validation.proxy.port_invalid",
  "validation.proxy.username_invalid",
]);

const flat = (node: unknown, prefix = ""): string[] =>
  typeof node === "object" && node !== null ? Object.entries(node).flatMap(([key, value]) => flat(value, prefix ? `${prefix}.${key}` : key)) : [prefix];
const enKeys = new Set(flat(en));

it("every code Rust emits has a codeKeys entry", () => {
  expect(emitted.size).toBeGreaterThan(100);
  expect([...emitted].filter((code) => !(code in codeKeys)).sort()).toEqual([]);
});

it("every codeKeys value exists in en.json", () => {
  const missing = Object.values(codeKeys).filter((key) => !enKeys.has(key) && !enKeys.has(`${key}_one`) && !enKeys.has(`${key}_other`));
  expect(missing).toEqual([]);
});

it("every prefixed codeKeys entry is emitted by Rust or allowlisted as UI-only", () => {
  const prefixed = Object.keys(codeKeys).filter((code) => code.includes("."));
  expect(prefixed.filter((code) => !emitted.has(code) && !UI_ONLY.has(code)).sort()).toEqual([]);
  expect([...UI_ONLY].filter((code) => emitted.has(code) || !Object.values(ui).some((source) => source.includes(`"${code}"`)))).toEqual([]);
});
