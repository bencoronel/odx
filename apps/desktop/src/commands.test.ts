import { expect, it } from "vitest";
import commandList from "../src-tauri/src/command_list.rs?raw";

// Every command the window invokes must be registered (and granted) in src-tauri/src/command_list.rs.
const sources = import.meta.glob(["./**/*.{ts,tsx}", "!./**/*.test.{ts,tsx}"], { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const capabilities = import.meta.glob("../src-tauri/capabilities/*.json", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

const rust = Object.values(import.meta.glob("../src-tauri/src/**/*.rs", { query: "?raw", import: "default", eager: true }) as Record<string, string>).join("\n");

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

/** Parameters of each command as the window names them; `required` is false for an Option. Tauri fills in the injected
 * ones (`Services` is an alias of a State). */
const parameters = new Map([...rust.matchAll(/#\[tauri::command\]\s*(?:#\[[^\]]*\]\s*)*pub (?:async )?fn (\w+)\(([\s\S]*?)\)\s*(?:->|\{)/g)].map(([, name, params]) =>
  [name, new Map([...params.replace(/\/\/.*/g, "").matchAll(/(\w+): ([\s\S]*?)(?=,\s*\w+: |,?\s*$)/g)]
    .filter(([, , type]) => !/^(?:tauri::)?(?:State|AppHandle|Window|WebviewWindow|Services)\b/.test(type))
    .map(([, param, type]) => [param.replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase()), !type.startsWith("Option<")] as const))] as const));

/** Top-level keys of the object literal after a command's name, or null when it is not one this can read (a variable, a spread). */
function argumentKeys(rest: string): string[] | null {
  if (/^\s*\)/.test(rest)) return [];
  const literal = rest.match(/^\s*,\s*\{((?:[^{}]|\{[^{}]*\})*)\}\s*\)/);
  if (!literal) return null;
  let flat = literal[1].replace(/`[^`]*`|"[^"]*"/g, "_");
  for (let before = ""; before !== flat;) { before = flat; flat = flat.replace(/\{[^{}]*\}|\([^()]*\)|\[[^[\]]*\]/g, "_"); }
  const keys = flat.split(",").filter((part) => part.trim()).map((part) => part.match(/^\s*(\w+)\s*(?::|$)/)?.[1]);
  return keys.every((key) => key !== undefined) ? keys : null;
}

it("passes every command the arguments it takes", () => {
  expect([...registered].filter((name) => !parameters.has(name))).toEqual([]);
  const calls = Object.values(sources).flatMap((source) => [...source.matchAll(/\binvoke(?:<[^(]*>)?\((?:"([a-z_]+)")?/g)].map((match) => ({ name: match[1], keys: argumentKeys(source.slice(match.index + match[0].length)) })));
  // A call this cannot read fails here, rather than going unchecked.
  expect(calls.filter(({ name, keys }) => !name || !keys)).toEqual([]);
  const wrong = calls.flatMap(({ name, keys }) => {
    const params = parameters.get(name) ?? new Map<string, boolean>();
    return [...keys!.filter((key) => !params.has(key)).map((key) => `${name}: takes no ${key}`),
      ...[...params].filter(([param, required]) => required && !keys!.includes(param)).map(([param]) => `${name}: ${param} is missing`)];
  });
  expect(wrong).toEqual([]);
});

it("listens to exactly the events the desktop shell emits", () => {
  const names = (text: string, call: RegExp) => [...text.matchAll(call)].map((match) => match[1]);
  const emitted = names(rust, /\.emit(?:_to\(\s*"[^"]*",|\()\s*(?:"([^"]+)")?/g);
  const listened = names(Object.values(sources).join("\n"), /\blisten(?:<[^(]*>)?\(\s*(?:"([^"]+)")?/g);
  // undefined: an event whose name is not written in the call.
  expect([emitted, listened].map((events) => events.includes(undefined as never))).toEqual([false, false]);
  expect(emitted.length).toBeGreaterThan(0);
  expect([...new Set(listened)].sort()).toEqual([...new Set(emitted)].sort());
});
