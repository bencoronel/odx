import { expect, it } from "vitest";
import commandList from "../src-tauri/src/command_list.rs?raw";

// Every command the window invokes must be registered (and granted) in src-tauri/src/command_list.rs.
const sources = import.meta.glob(["./**/*.{ts,tsx}", "!./**/*.test.{ts,tsx}"], { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const capabilities = import.meta.glob("../src-tauri/capabilities/*.json", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

const registered = new Set(commandList.match(/\$m! \{([\s\S]*?)\}/)![1].split(",").map((name) => name.trim()).filter(Boolean));
const invoked = new Set(Object.values(sources).flatMap((source) => [...source.matchAll(/invoke(?:<[^(]*>)?\("([a-z_]+)"/g)].map((match) => match[1])));
// Permissions are `allow-kebab-name`; plugin/core ones contain a `:` and are ignored.
const granted = new Set(Object.values(capabilities).flatMap((file) => (JSON.parse(file).permissions as unknown[]).filter((permission): permission is string => typeof permission === "string" && !permission.includes(":") && permission.startsWith("allow-")).map((permission) => permission.slice("allow-".length).replaceAll("-", "_"))));

// Registered commands the frontend never invokes by literal name: only Rust (tray, menus, windows opened by Rust) calls them.
const NOT_INVOKED_BY_FRONTEND = new Set<string>([]);

it("only invokes commands the desktop shell registers", () => {
  expect(invoked.size).toBeGreaterThan(50);
  expect([...invoked].filter((name) => !registered.has(name))).toEqual([]);
});

it("invokes every registered command from the frontend, except the allowlisted ones", () => {
  expect([...registered].filter((name) => !invoked.has(name) && !NOT_INVOKED_BY_FRONTEND.has(name))).toEqual([]);
  expect([...NOT_INVOKED_BY_FRONTEND].filter((name) => !registered.has(name) || invoked.has(name))).toEqual([]);
});

it("grants every registered command to a window and grants nothing unregistered", () => {
  expect([...registered].filter((name) => !granted.has(name))).toEqual([]);
  expect([...granted].filter((name) => !registered.has(name))).toEqual([]);
});
