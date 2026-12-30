import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { PluginsPanel } from "./Extensions";
import Sidebar from "./Sidebar";
import type { Plugin } from "./ipc";

vi.mock("./ipc", async () => {
  const actual = await vi.importActual<typeof import("./ipc")>("./ipc");
  return {
    ...actual,
    ipc: {
      ...actual.ipc,
      environments: vi.fn().mockResolvedValue([]),
      enablePlugin: vi.fn().mockResolvedValue(undefined),
      deletePlugin: vi.fn().mockResolvedValue(undefined),
      savePlugin: vi.fn().mockResolvedValue(undefined),
      setPluginCodeUpdates: vi.fn().mockResolvedValue(undefined),
      pluginSecrets: vi.fn().mockResolvedValue([]),
      setPluginSecrets: vi.fn().mockResolvedValue([]),
      pluginRevisions: vi.fn().mockResolvedValue([]),
      clearCredentialProfile: vi.fn().mockResolvedValue(undefined),
    },
  };
});

afterEach(cleanup);
beforeEach(() => {
  vi.clearAllMocks();
});

const declarativePlugin: Plugin = {
  id: "p-decl",
  name: "Sign-in & Rules",
  description: "Declarative only",
  icon: "key",
  html: "",
  permissions: ["credentials", "rules"],
  models: [],
  placements: [],
  actions: [],
  hosts: ["login.example.test"],
  credential_flows: [{
    id: "sign-in",
    label: "Sign-in",
    browser_profile: "ephemeral",
    steps: [{
      kind: "browser",
      url: "https://login.example.test/login",
      match_url: "https://login.example.test/cb*",
      capture: { from: "query", name: "token" },
      cancel_navigation: false,
    }],
    apply: { target: "secret" },
  }],
  rule_packs: [{
    id: "guard",
    name: "Guard",
    description: "",
    rules: [{
      action: "block",
      name: "Block cron unlink",
      kind: "method",
      model: "ir.cron",
      operations: ["delete"],
      method: "unlink",
      context: {},
      max_records: 0,
    }],
  }],
  enabled: true,
  code_updates: false,
  author: "user",
  updated_at: "2026-01-01T00:00:00Z",
};

const pagePlugin: Plugin = {
  id: "p-page",
  name: "Sales Page",
  description: "Has page",
  icon: "code",
  html: "<p>page</p>",
  permissions: [],
  models: [],
  placements: ["page"],
  actions: [],
  hosts: [],
  enabled: true,
  code_updates: false,
  author: "user",
  updated_at: "2026-01-01T00:00:00Z",
};

it("shows the no-page declarative summary in PluginsPanel and omits declarative-only plugins from page/sidebar lists", () => {
  render(<PluginsPanel plugins={[declarativePlugin, pagePlugin]} reload={vi.fn()} />);
  expect(screen.getByText("No page: only provides credential flows, rule packs")).toBeTruthy();
  expect(screen.getByText("its page")).toBeTruthy();

  // Mirrors App.tsx filtering: only plugins placed as `page` appear in the sidebar.
  const enabledPlugins = [declarativePlugin, pagePlugin].filter((p) => p.enabled);
  const pagePlugins = enabledPlugins.filter((p) => p.placements.includes("page"));
  const pagedPlugins = enabledPlugins.filter((p) => p.actions.length > 0 || p.placements.some((place) => place === "page" || place === "environment"));
  expect(pagePlugins.map((p) => p.id)).toEqual(["p-page"]);
  expect(pagedPlugins.map((p) => p.id)).toEqual(["p-page"]);

  render(
    <Sidebar
      page="environments"
      setPage={vi.fn()}
      plugins={pagePlugins}
      openPlugin={vi.fn()}
      busy={false}
      lock={vi.fn()}
      openPalette={vi.fn()}
      counts={{ environments: 0, approvals: 0, viewAlerts: 0 }}
    />,
  );
  expect(screen.getByRole("button", { name: "Sales Page" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Sign-in & Rules" })).toBeNull();
});
