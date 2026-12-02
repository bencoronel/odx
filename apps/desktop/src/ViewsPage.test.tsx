import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Dashboard, DashboardDraft, DashboardRevision, Environment, WidgetRunResult } from "./ipc";

const { mocks } = vi.hoisted(() => ({
  mocks: {
    dashboards: vi.fn<() => Promise<Dashboard[]>>(),
    saveDashboard: vi.fn<(draft: DashboardDraft) => Promise<Dashboard>>(),
    deleteDashboard: vi.fn<(id: string) => Promise<void>>(),
    runDashboardWidget: vi.fn<(id: string, widgetId: string, params?: Record<string, unknown>) => Promise<WidgetRunResult>>(),
    openUrl: vi.fn<() => Promise<void>>(),
    openExternal: vi.fn<(url: string) => Promise<void>>(),
    shellExport: vi.fn<() => Promise<string>>(),
    artifactDocumentUrl: vi.fn<(html: string) => Promise<string>>(),
    dashboardRevisions: vi.fn<(id: string) => Promise<DashboardRevision[]>>(),
    restoreDashboardRevision: vi.fn<(id: string, at: string) => Promise<Dashboard>>(),
  },
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => undefined)),
}));

vi.mock("./ipc", () => ({
  ipc: {
    dashboards: (...a: []) => mocks.dashboards(...a),
    saveDashboard: (draft: DashboardDraft) => mocks.saveDashboard(draft),
    deleteDashboard: (id: string) => mocks.deleteDashboard(id),
    runDashboardWidget: (id: string, widgetId: string, params?: Record<string, unknown>) => mocks.runDashboardWidget(id, widgetId, params),
    dashboardParamOptions: () => Promise.resolve([]),
    dashboardRevisions: (id: string) => mocks.dashboardRevisions(id),
    restoreDashboardRevision: (id: string, at: string) => mocks.restoreDashboardRevision(id, at),
    openUrl: () => mocks.openUrl(),
    openExternal: (url: string) => mocks.openExternal(url),
    shellExport: () => mocks.shellExport(),
    artifactDocumentUrl: (html: string) => mocks.artifactDocumentUrl(html),
  },
}));

import ViewsPage, { mergeDashboards } from "./ViewsPage";

const envs: Environment[] = [
  {
    id: "env-1",
    name: "acme-pro",
    url: "https://acme.example.com",
    database: "acme",
    login: "admin",
    protocol: "legacy_jsonrpc",
    context: {},
    write_mode: "read_only",
    write_until: null,
    has_secret: true,
    tags: [],
    project: "Acme",
    stage: "pro",
  },
];

const sampleDashboard: Dashboard = {
  id: "dash-1",
  name: "Acme Operations",
  description: "Client health dashboard",
  tags: ["acme", "ops"],
  pages: [],
  params: [],
  widgets: [
    {
      id: "kpi-1",
      title: "Draft invoices",
      description: "",
      col_span: 4,
      environment_ids: ["env-1"],
      spec: {
        kind: "kpi",
        model: "account.move",
        domain: [["state", "=", "draft"]],
        aggregate: { kind: "count" },
        format: "number",
        suffix: "",
      },
    },
    {
      id: "md-1",
      title: "Runbook",
      description: "",
      col_span: 8,
      environment_ids: [],
      spec: {
        kind: "markdown",
        content: "**Check** crons before closing month.",
      },
    },
    {
      id: "art-1",
      title: "Custom Artifact",
      description: "",
      col_span: 12,
      environment_ids: ["env-1"],
      spec: {
        kind: "artifact",
        datasets: [
          {
            name: "partners",
            kind: "search_count",
            model: "res.partner",
            domain: [],
            fields: [],
            groupby: [],
            limit: 50,
          },
        ],
        html: "<div>Hello Artifact</div>",
        height: 280,
      },
    },
  ],
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
};

describe("ViewsPage (Dashboards)", () => {
  afterEach(() => cleanup());
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.dashboards.mockResolvedValue([]);
    mocks.saveDashboard.mockImplementation(async (draft) => ({
      id: draft.id ?? "dash-new",
      name: draft.name,
      description: draft.description,
      tags: draft.tags,
      widgets: draft.widgets,
      pages: draft.pages,
      params: draft.params,
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
    }));
    mocks.deleteDashboard.mockResolvedValue(undefined);
    mocks.openUrl.mockResolvedValue(undefined);
    mocks.openExternal.mockResolvedValue(undefined);
    mocks.artifactDocumentUrl.mockResolvedValue("odx-artifact://localhost/doc-1");
  });

  it("offers dashboard templates in the empty state and creates a dashboard from a template", async () => {
    render(<ViewsPage envs={envs} />);
    await waitFor(() => expect(screen.getAllByText("Instance Health").length).toBeGreaterThan(0));

    fireEvent.click(screen.getAllByRole("button", { name: /Instance Health/i })[0]);
    await waitFor(() => expect(mocks.saveDashboard).toHaveBeenCalledTimes(1));
    const draft = mocks.saveDashboard.mock.calls[0][0];
    expect(draft.name).toBe("Instance Health");
    expect(draft.widgets.length).toBeGreaterThanOrEqual(4);
    expect(draft.widgets.some((w) => w.spec.kind === "kpi")).toBe(true);
    expect(draft.widgets.some((w) => w.spec.kind === "table")).toBe(true);
  });

  it("opens a dashboard full width, runs its widgets, and goes back to the list", async () => {
    mocks.dashboards.mockResolvedValue([sampleDashboard]);
    mocks.runDashboardWidget.mockImplementation(async (_id, widgetId) => {
      if (widgetId === "kpi-1") {
        // One widget comparing two environments: a value for each.
        return {
          widget_id: "kpi-1",
          environments: [{ id: "env-1", name: "acme-pro" }, { id: "env-2", name: "acme-pre" }],
          data: { kind: "kpi", values: [{ environment: "acme-pro", value: 42, count: 42 }, { environment: "acme-pre", value: 7, count: 7 }] },
          duration_ms: 12,
          at: "2026-01-01T00:00:00Z",
        };
      }
      return {
        widget_id: "art-1",
        environments: [{ id: "env-1", name: "acme-pro" }],
        data: { kind: "artifact", datasets: { partners: 123 }, html: "<div>Hello Artifact</div>" },
        duration_ms: 15,
        at: "2026-01-01T00:00:00Z",
      };
    });

    render(<ViewsPage envs={envs} />);
    fireEvent.click(await screen.findByRole("button", { name: /Acme Operations/i }));
    await waitFor(() => expect(screen.getByRole("heading", { name: "Acme Operations" })).toBeTruthy());
    // The list is hidden while a dashboard is open
    expect(screen.queryByRole("button", { name: /Acme Operations/i })).toBeNull();

    // Markdown renders immediately without needing a query run
    expect(screen.getByText(/crons before closing month/i)).toBeTruthy();

    // Opening runs every widget
    await waitFor(() => expect(screen.getByText("42")).toBeTruthy());
    expect(screen.getByText("7")).toBeTruthy();
    expect(screen.getByText("acme-pre")).toBeTruthy();
    expect(mocks.runDashboardWidget).toHaveBeenCalledWith(sampleDashboard.id, "kpi-1", {});

    // Sandboxed Artifact iframe must have sandbox="allow-scripts" (no allow-same-origin) and strict CSP
    const iframe = await screen.findByTestId("dashboard-artifact-frame");
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts");
    // Served from its own scheme: a srcdoc frame would inherit the app CSP and run no script.
    await waitFor(() => expect(iframe.getAttribute("src")).toBe("odx-artifact://localhost/doc-1"));
    expect(mocks.artifactDocumentUrl.mock.calls[0][0]).toContain("default-src 'none'");

    // An error in the artifact's code shows on the card, and its datasets can be inspected.
    window.dispatchEvent(new MessageEvent("message", {
      data: { type: "odx:error", message: "x is not defined", where: "line 3:7" },
      source: (iframe as HTMLIFrameElement).contentWindow,
    }));
    expect((await screen.findByRole("alert")).textContent).toContain("x is not defined (line 3:7)");
    fireEvent.click(screen.getByRole("button", { name: "Datasets (JSON)" }));
    expect(screen.getByTestId("artifact-datasets").textContent).toContain('"partners": 123');

    // An artifact asking to open a URL needs the user's confirmation, showing the whole address.
    window.dispatchEvent(new MessageEvent("message", {
      data: { type: "odx:open_url", url: "https://evil.example/?leak=42" },
      source: (iframe as HTMLIFrameElement).contentWindow,
    }));
    const confirm = await screen.findByRole("alertdialog");
    expect(confirm.textContent).toContain("evil.example");
    expect(confirm.textContent).toContain("https://evil.example/?leak=42");
    expect(mocks.openExternal).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open in browser" }));
    await waitFor(() => expect(mocks.openExternal).toHaveBeenCalledWith("https://evil.example/?leak=42"));

    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByRole("button", { name: /Acme Operations/i })).toBeTruthy();
  });

  it("hides a widget's header outside edit mode and shows it while editing", async () => {
    const headless: Dashboard = { ...sampleDashboard, widgets: [{ ...sampleDashboard.widgets[0], hide_header: true }] };
    mocks.dashboards.mockResolvedValue([headless]);
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });
    render(<ViewsPage envs={envs} />);
    fireEvent.click(await screen.findByRole("button", { name: /Acme Operations/i }));
    const card = await screen.findByTestId("widget-card-kpi-1");
    expect(within(card).queryByRole("heading", { name: "Draft invoices" })).toBeNull();
    // The refresh button still exists, floating over the card.
    expect(within(card).getByRole("button", { name: "Run widget" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    await screen.findByRole("button", { name: "Drag to reorder" });
    expect(within(screen.getByTestId("widget-card-kpi-1")).getByRole("heading", { name: "Draft invoices" })).toBeTruthy();
  });

  it("saves quick layout changes on top of each other and takes back one that fails", async () => {
    let stored: Dashboard = { ...sampleDashboard, updated_at: "v1" };
    mocks.dashboards.mockImplementation(async () => [stored]);
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });
    let release!: () => void;
    const gate = new Promise<void>((r) => { release = r; });
    mocks.saveDashboard.mockImplementation(async (draft) => {
      await gate;
      if (draft.expected_updated_at !== stored.updated_at) throw { code: "validation.dashboard.conflict" };
      stored = { ...stored, widgets: draft.widgets, updated_at: `${stored.updated_at}+` };
      return stored;
    });
    render(<ViewsPage envs={envs} />);
    fireEvent.click(await screen.findByRole("button", { name: /Acme Operations/i }));
    await screen.findByTestId("widget-card-kpi-1");
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    // Two widths changed before the first save returns: the second must not undo the first.
    fireEvent.click(screen.getByText("4/12"));
    fireEvent.click(screen.getByText("8/12"));
    expect(screen.getByText("6/12")).toBeTruthy();
    release();
    await waitFor(() => expect(mocks.saveDashboard).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(stored.widgets.map((w) => w.col_span)).toEqual([6, 12, 12]));
    expect(mocks.saveDashboard.mock.calls.map(([d]) => d.expected_updated_at)).toEqual(["v1", "v1+"]);

    // A save the store refuses is taken back on screen and its error shown.
    mocks.saveDashboard.mockRejectedValueOnce({ code: "validation.dashboard.conflict" });
    fireEvent.click(screen.getByText("6/12"));
    expect(await screen.findByText(/changed elsewhere/)).toBeTruthy();
    await waitFor(() => expect(screen.getByText("6/12")).toBeTruthy());
  });

  it("filters dashboards by tag and resizes widget width", async () => {
    const other: Dashboard = {
      ...sampleDashboard,
      id: "dash-2",
      name: "Internal Finance",
      tags: ["finance"],
      widgets: [],
    };
    mocks.dashboards.mockResolvedValue([sampleDashboard, other]);

    render(<ViewsPage envs={envs} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "finance" })).toBeTruthy());

    fireEvent.click(screen.getByRole("button", { name: "finance" }));
    expect(screen.getByText("Internal Finance")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: /^All$/ }));
    fireEvent.click(screen.getAllByText("Acme Operations")[0]);
    await waitFor(() => expect(screen.getByTestId("widget-card-kpi-1")).toBeTruthy());

    // Read mode hides the width control until Edit is pressed.
    expect(screen.queryByText("4/12")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    // Cycle width 4/12 -> 6/12
    fireEvent.click(screen.getByText("4/12"));
    await waitFor(() => expect(mocks.saveDashboard).toHaveBeenCalledTimes(1));
    const updatedKpi = mocks.saveDashboard.mock.calls[0][0].widgets.find((w) => w.id === "kpi-1");
    expect(updatedKpi?.col_span).toBe(6);
  });

  it("resizes a widget from its left and bottom edges within the minimums", async () => {
    const placed: Dashboard = {
      ...sampleDashboard,
      widgets: [{ ...sampleDashboard.widgets[0], col_start: 5, col_span: 4 }],
    };
    mocks.dashboards.mockResolvedValue([placed]);
    // The list reloads after each save: it has to return what was saved.
    mocks.saveDashboard.mockImplementation(async (draft) => {
      const saved = { ...placed, widgets: draft.widgets };
      mocks.dashboards.mockResolvedValue([saved]);
      return saved;
    });
    mocks.runDashboardWidget.mockResolvedValue({
      widget_id: "kpi-1", environments: [], duration_ms: 1, at: "2026-01-01T00:00:00Z",
      data: { kind: "kpi", values: [] },
    });
    render(<ViewsPage envs={envs} />);
    fireEvent.click(await screen.findByRole("button", { name: /Acme Operations/i }));
    await screen.findByTestId("widget-card-kpi-1");
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    // Edit mode loads the sortable grid, which mounts the cards anew.
    await screen.findByRole("button", { name: "Drag to reorder" });
    const card = screen.getByTestId("widget-card-kpi-1");
    // jsdom has no layout: a 1200px grid gives 100px columns.
    Object.defineProperty(card.parentElement, "clientWidth", { configurable: true, value: 1200 });

    fireEvent.keyDown(screen.getByRole("separator", { name: /^Left edge/ }), { key: "ArrowLeft" });
    await waitFor(() => expect(mocks.saveDashboard).toHaveBeenCalledTimes(1));
    expect(mocks.saveDashboard.mock.calls[0][0].widgets[0]).toMatchObject({ col_start: 4, col_span: 5 });

    await waitFor(() => expect(screen.getByRole("separator", { name: /^Left edge/ }).getAttribute("aria-valuenow")).toBe("5"));
    // Growing from zero height stops at the KPI minimum.
    fireEvent.keyDown(screen.getByRole("separator", { name: /^Bottom edge/ }), { key: "ArrowDown" });
    await waitFor(() => expect(mocks.saveDashboard).toHaveBeenCalledTimes(2));
        expect(mocks.saveDashboard.mock.calls[1][0].widgets[0]).toMatchObject({ col_start: 4, col_span: 5, height: 144 });
  });

  it("restores a version an agent replaced and reloads the dashboard", async () => {
    const older: Dashboard = { ...sampleDashboard, widgets: [sampleDashboard.widgets[1]] };
    mocks.dashboards.mockResolvedValue([sampleDashboard]);
    mocks.runDashboardWidget.mockResolvedValue({
      widget_id: "kpi-1", environments: [], duration_ms: 1, at: "2026-01-01T00:00:00Z",
      data: { kind: "kpi", values: [] },
    });
    mocks.dashboardRevisions.mockResolvedValue([
      { dashboard_id: "dash-1", replaced_at: "2026-12-02T10:00:00.123456789Z", replaced_by: "agent", dashboard: older },
    ]);
    mocks.restoreDashboardRevision.mockImplementation(async () => {
      const restored = { ...older, updated_at: "2026-12-02T11:00:00Z" };
      mocks.dashboards.mockResolvedValue([restored]);
      return restored;
    });
    render(<ViewsPage envs={envs} />);
    fireEvent.click(await screen.findByRole("button", { name: /Acme Operations/i }));
    await screen.findByTestId("widget-card-kpi-1");
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    fireEvent.click(screen.getByRole("button", { name: "Version history" }));
    expect(await screen.findByText(/Before an agent's change · 1 widgets, 1 pages/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Restore/ }));
    await waitFor(() => expect(screen.queryByTestId("widget-card-kpi-1")).toBeNull());
    expect(mocks.restoreDashboardRevision).toHaveBeenCalledWith("dash-1", "2026-12-02T10:00:00.123456789Z");
    expect(screen.getByTestId("widget-card-md-1")).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("shows one page at a time and a row click sets a filter and opens its page", async () => {
    const native: Dashboard = {
      ...sampleDashboard,
      id: "dash-native",
      name: "Planning",
      pages: [{ id: "team", title: "Team" }, { id: "person", title: "Person" }],
      params: [{ id: "who", label: "Person", kind: "select", multiple: false, options: [{ value: "7", label: "User A" }] }],
      widgets: [
        {
          id: "people", title: "People", description: "", col_span: 12, environment_ids: ["env-1"], page: "team",
          action: { kind: "set_param", param: "who", field: "user_id", page: "person" },
          spec: {
            kind: "table", model: "project.task", domain: [], fields: ["name", "user_id"], limit: 10,
            columns: [{ name: "pct", label: "Done", expr: "50", format: "progress", tone: "'warn'" }],
          },
        },
        {
          id: "tasks", title: "Tasks of person", description: "", col_span: 12, environment_ids: ["env-1"], page: "person",
          spec: { kind: "text", template: "", datasets: [] },
        },
      ],
    };
    mocks.dashboards.mockResolvedValue([native]);
    mocks.runDashboardWidget.mockImplementation(async (_id, widgetId) => ({
      widget_id: widgetId,
      environments: [{ id: "env-1", name: "acme-pro" }],
      warnings: [],
      duration_ms: 1,
      at: "2026-01-01T00:00:00Z",
      data: widgetId === "people"
        ? { kind: "table", rows: [{ id: 1, name: "T1", user_id: [7, "User A"], pct: 50, "_tone:pct": "warn" }], total_count: 1 }
        : { kind: "text", content: "Status summary" },
    }));

    render(<ViewsPage envs={envs} />);
    await waitFor(() => expect(screen.getByText("Planning")).toBeTruthy());
    fireEvent.click(screen.getByText("Planning"));
    await waitFor(() => expect(screen.getByText("T1")).toBeTruthy());
    expect(screen.queryByTestId("widget-card-tasks")).toBeNull();
    // The page on screen runs first; the other page's widgets run behind it.
    expect(mocks.runDashboardWidget.mock.calls[0]).toEqual(["dash-native", "people", {}]);
    expect(screen.getByText("50%")).toBeTruthy();

    fireEvent.click(screen.getByText("T1"));
    await waitFor(() => expect(screen.getByText("Status summary")).toBeTruthy());
    expect(mocks.runDashboardWidget).toHaveBeenCalledWith("dash-native", "tasks", { who: 7 });
    expect(screen.getByRole("tab", { name: "Person" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByLabelText("Person").textContent).toContain("User A");
  });
});

it("a reload keeps unchanged dashboards and never goes back to an older version", () => {
  const a = { ...sampleDashboard, id: "a", name: "A", updated_at: "2026-01-01T00:00:00Z" };
  const b = { ...sampleDashboard, id: "b", name: "B", updated_at: "2026-01-01T00:00:00Z" };
  const held: Record<string, Dashboard> = {};
  const first = mergeDashboards(held, [b, a]);
  expect(first.map((d) => d.id)).toEqual(["a", "b"]);
  // Same versions: the same objects, so nothing re-renders.
  const again = mergeDashboards(held, [{ ...a }, { ...b }]);
  expect(again[0]).toBe(a);
  expect(again[1]).toBe(b);
  // A newer b replaces it; a list fetched before that save landed does not bring the old one back.
  const newer = { ...b, updated_at: "2026-01-01T00:00:00.5Z" };
  expect(mergeDashboards(held, [a, newer])[1]).toBe(newer);
  expect(mergeDashboards(held, [a, b])[1]).toBe(newer);
});
