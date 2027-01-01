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
    shellExport: vi.fn<(name: string, content: string) => Promise<string>>(),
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
    shellExport: (name: string, content: string) => mocks.shellExport(name, content),
    artifactDocumentUrl: (html: string) => mocks.artifactDocumentUrl(html),
  },
}));

import { mergeDashboards } from "./dashboards/useDashboards";
import ViewsPage, { parseImportedDashboard, portableDashboard } from "./ViewsPage";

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
    needs_sign_in: false, notes: "",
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

/** A lone dashboard opens by itself on the first load; wait for it instead of clicking a list row that is about to go. */
const openOnly = () => screen.findByRole("heading", { name: "Acme Operations" });

describe("ViewsPage (Dashboards)", () => {
  afterEach(() => cleanup());
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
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

  it("keeps a Terminal view on the environment it was read from", async () => {
    render(<ViewsPage envs={envs} initialDraft={{ name: "Partners", description: "", model: "res.partner", domain: [], fields: ["id"], limit: 50, environment_id: "env-1" }} />);
    await waitFor(() => expect(mocks.saveDashboard).toHaveBeenCalledOnce());
    expect(mocks.saveDashboard.mock.calls[0][0].widgets[0].environment_ids).toEqual(["env-1"]);
  });

  it("asks before Escape closes dashboard settings with changes", async () => {
    render(<ViewsPage envs={envs} />);
    fireEvent.click((await screen.findAllByRole("button", { name: "New dashboard" }))[0]);
    const settings = await screen.findByRole("dialog");
    fireEvent.change(within(settings).getAllByRole("textbox")[0], { target: { value: "Sales" } });
    fireEvent.keyDown(settings, { key: "Escape" });
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Discard changes" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // Unchanged: closes at once.
    fireEvent.click(screen.getAllByRole("button", { name: "New dashboard" })[0]);
    fireEvent.keyDown(await screen.findByRole("dialog"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("opens the only dashboard on the first load", async () => {
    mocks.dashboards.mockResolvedValue([sampleDashboard]);
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });
    render(<ViewsPage envs={envs} />);
    expect(await screen.findByRole("button", { name: "Back" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Acme Operations/i })).toBeNull();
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
    await openOnly();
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
    // Each document gets a frame of its own, so look the frame up again.
    await waitFor(() => expect(screen.getByTestId("dashboard-artifact-frame").getAttribute("src")).toBe("odx-artifact://localhost/doc-1"));
    expect(mocks.artifactDocumentUrl.mock.calls[0][0]).toContain("default-src 'none'");
    const frame = screen.getByTestId("dashboard-artifact-frame");

    // An error in the artifact's code shows on the card, and its datasets can be inspected.
    window.dispatchEvent(new MessageEvent("message", {
      data: { type: "odx:error", message: "x is not defined", where: "line 3:7" },
      source: (frame as HTMLIFrameElement).contentWindow,
    }));
    expect((await screen.findByRole("alert")).textContent).toContain("x is not defined (line 3:7)");
    const artifactCard = screen.getByTestId("widget-card-art-1");
    fireEvent.click(within(artifactCard).getByRole("button", { name: "Export" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Datasets (JSON)" }));
    expect(screen.getByTestId("artifact-datasets").textContent).toContain('"partners": 123');

    // An artifact asking to open a URL needs the user's confirmation, showing the whole address.
    window.dispatchEvent(new MessageEvent("message", {
      data: { type: "odx:open_url", url: "https://evil.example/?leak=42" },
      source: (frame as HTMLIFrameElement).contentWindow,
    }));
    const confirm = await screen.findByRole("alertdialog");
    expect(confirm.textContent).toContain("evil.example");
    expect(confirm.textContent).toContain("https://evil.example/?leak=42");
    expect(mocks.openExternal).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open in browser" }));
    await waitFor(() => expect(mocks.openExternal).toHaveBeenCalledWith("https://evil.example/?leak=42"));

    // An artifact can open and close a host modal above the dashboard.
    window.dispatchEvent(new MessageEvent("message", {
      data: { type: "odx:open_modal", title: "Item #42", html: "<p>Detail</p>", width: "lg" },
      source: (frame as HTMLIFrameElement).contentWindow,
    }));
    const modal = await screen.findByRole("dialog", { name: "Item #42" });
    expect(modal).toBeTruthy();
    window.dispatchEvent(new MessageEvent("message", {
      data: { type: "odx:close_modal" },
      source: (frame as HTMLIFrameElement).contentWindow,
    }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Item #42" })).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByRole("button", { name: /Acme Operations/i })).toBeTruthy();
  });

  it("keeps a hide_header widget's header hidden in edit mode while revealing floating edit controls", async () => {
    const headless: Dashboard = { ...sampleDashboard, widgets: [{ ...sampleDashboard.widgets[0], hide_header: true }] };
    mocks.dashboards.mockResolvedValue([headless]);
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });
    render(<ViewsPage envs={envs} />);
    await openOnly();
    const card = await screen.findByTestId("widget-card-kpi-1");
    expect(within(card).queryByRole("heading", { name: "Draft invoices" })).toBeNull();
    // The refresh button still exists, floating over the card.
    expect(within(card).getByRole("button", { name: "Run widget" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    await screen.findByRole("button", { name: "Drag to reorder" });
    // Header stays hidden so card height does not jump when toggling edit mode.
    expect(within(screen.getByTestId("widget-card-kpi-1")).queryByRole("heading", { name: "Draft invoices" })).toBeNull();
    expect(within(screen.getByTestId("widget-card-kpi-1")).getByRole("button", { name: "Edit" })).toBeTruthy();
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
    await openOnly();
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
    await openOnly();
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
    await openOnly();
    await screen.findByTestId("widget-card-kpi-1");
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Version history" }));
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
            kind: "table", model: "sale.order", domain: [], fields: ["name", "user_id"], limit: 10,
            columns: [{ name: "pct", label: "Done", expr: "50", format: "progress", tone: "'warn'" }],
          },
        },
        {
          id: "orders", title: "Orders of person", description: "", col_span: 12, environment_ids: ["env-1"], page: "person",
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
    expect(screen.queryByTestId("widget-card-orders")).toBeNull();
    // The page on screen runs first; the other page's widgets run behind it.
    expect(mocks.runDashboardWidget.mock.calls[0]).toEqual(["dash-native", "people", {}]);
    expect(screen.getByText("50%")).toBeTruthy();

    fireEvent.click(screen.getByText("T1"));
    await waitFor(() => expect(screen.getByText("Status summary")).toBeTruthy());
    expect(mocks.runDashboardWidget).toHaveBeenCalledWith("dash-native", "orders", { who: 7 });
    expect(screen.getByRole("tab", { name: "Person" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByLabelText("Person").textContent).toContain("User A");
  });

  it("preserves per-dashboard page, filters, and results across A -> B -> A and scopes clickedLabels per dashboard", async () => {
    const dashA: Dashboard = {
      ...sampleDashboard,
      id: "dash-a",
      name: "Dashboard A",
      pages: [{ id: "p1", title: "Page 1" }, { id: "p2", title: "Page 2" }],
      params: [{ id: "who", label: "Person", kind: "record", model: "res.users", environment_id: "env-1", domain: [], multiple: false }],
      widgets: [
        {
          id: "w-a1", title: "Team", description: "", col_span: 12, environment_ids: ["env-1"], page: "p1",
          action: { kind: "set_param", param: "who", field: "user_id", page: "p2" },
          spec: { kind: "table", model: "sale.order", domain: [], fields: ["name", "user_id"], limit: 10 },
        },
        {
          id: "w-a2", title: "Detail A", description: "", col_span: 12, environment_ids: ["env-1"], page: "p2",
          spec: { kind: "text", template: "Detail", datasets: [] },
        },
      ],
    };
    const dashB: Dashboard = {
      ...sampleDashboard,
      id: "dash-b",
      name: "Dashboard B",
      pages: [],
      params: [{ id: "who", label: "Person", kind: "record", model: "res.users", environment_id: "env-1", domain: [], multiple: false }],
      widgets: [
        {
          id: "w-b1", title: "Team B", description: "", col_span: 12, environment_ids: ["env-1"],
          action: { kind: "set_param", param: "who", field: "user_id" },
          spec: { kind: "table", model: "sale.order", domain: [], fields: ["name", "user_id"], limit: 10 },
        },
      ],
    };
    mocks.dashboards.mockResolvedValue([dashA, dashB]);
    mocks.runDashboardWidget.mockImplementation(async (_id, widgetId) => ({
      widget_id: widgetId,
      environments: [{ id: "env-1", name: "acme-pro" }],
      duration_ms: 1,
      at: "2026-01-01T00:00:00Z",
      data: widgetId === "w-a2"
        ? { kind: "text", content: "Detail" }
        : { kind: "table", rows: [{ id: 1, name: widgetId === "w-a1" ? "RowA" : "RowB", user_id: [7, widgetId === "w-a1" ? "Alice" : "Bob"] }], total_count: 1 },
    }));

    render(<ViewsPage envs={envs} />);
    const rowA = await screen.findByRole("button", { name: /Dashboard A/i });
    // Nothing is highlighted while the detail pane asks to select or create a dashboard.
    expect(rowA.getAttribute("aria-current")).toBeNull();

    fireEvent.click(rowA);
    await waitFor(() => expect(screen.getByText("RowA")).toBeTruthy());
    fireEvent.click(screen.getByText("RowA"));
    await waitFor(() => expect(screen.getByText("Detail")).toBeTruthy());
    expect(screen.getByRole("search", { name: "Filters" }).textContent).toContain("Alice");
    const runsBeforeLeaveA = mocks.runDashboardWidget.mock.calls.length;

    // Go back: row A must not stay highlighted as active.
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect((await screen.findByRole("button", { name: /Dashboard A/i })).getAttribute("aria-current")).toBeNull();

    // Open B and click RowB (same user_id 7, different label Bob): Alice must not leak into B.
    fireEvent.click(screen.getByRole("button", { name: /Dashboard B/i }));
    await waitFor(() => expect(screen.getByText("RowB")).toBeTruthy());
    expect(screen.getByRole("search", { name: "Filters" }).textContent).not.toContain("Alice");
    fireEvent.click(screen.getByText("RowB"));
    await waitFor(() => expect(screen.getByRole("search", { name: "Filters" }).textContent).toContain("Bob"));

    // Return to A: A preserves Page 2, Alice label, and does not rerun widgets.
    const runsBeforeReturnA = mocks.runDashboardWidget.mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    fireEvent.click(await screen.findByRole("button", { name: /Dashboard A/i }));
    expect(screen.getByRole("tab", { name: "Page 2" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("search", { name: "Filters" }).textContent).toContain("Alice");
    expect(mocks.runDashboardWidget).toHaveBeenCalledTimes(runsBeforeReturnA);
    expect(runsBeforeLeaveA).toBeGreaterThan(0);
  });

  it("supports keyboard shortcuts (Ctrl+R, F5, Escape) and accessible page tabs with roving focus", async () => {
    const paged: Dashboard = {
      ...sampleDashboard,
      pages: [{ id: "one", title: "One" }, { id: "two", title: "Two" }, { id: "three", title: "Three" }],
      widgets: [
        { ...sampleDashboard.widgets[0], page: "one" },
        { ...sampleDashboard.widgets[1], page: "two" },
      ],
    };
    mocks.dashboards.mockResolvedValue([paged]);
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });

    render(<ViewsPage envs={envs} />);
    await openOnly();
    await screen.findByTestId("widget-card-kpi-1");

    // Tabs have aria-controls linked to role="tabpanel" and roving focus via Arrow/Home/End.
    const tabOne = screen.getByRole("tab", { name: "One" });
    const tabTwo = screen.getByRole("tab", { name: "Two" });
    const tabThree = screen.getByRole("tab", { name: "Three" });
    expect(tabOne.getAttribute("tabindex")).toBe("0");
    expect(tabTwo.getAttribute("tabindex")).toBe("-1");
    expect(screen.getByRole("tabpanel").id).toBe(tabOne.getAttribute("aria-controls"));

    tabOne.focus();
    fireEvent.keyDown(tabOne, { key: "ArrowRight" });
    expect(document.activeElement).toBe(tabTwo);
    expect(tabTwo.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tabTwo, { key: "End" });
    expect(document.activeElement).toBe(tabThree);
    fireEvent.keyDown(tabThree, { key: "Home" });
    expect(document.activeElement).toBe(tabOne);

    // Ctrl+R and F5 refresh active dashboard widgets.
    const callsBefore = mocks.runDashboardWidget.mock.calls.length;
    fireEvent.keyDown(window, { key: "r", ctrlKey: true });
    await waitFor(() => expect(mocks.runDashboardWidget).toHaveBeenCalledTimes(callsBefore + 1));
    fireEvent.keyDown(window, { key: "F5" });
    await waitFor(() => expect(mocks.runDashboardWidget).toHaveBeenCalledTimes(callsBefore + 2));

    // Escape exits edit mode first, then returns to the list.
    fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
    expect(screen.getByRole("button", { name: /^Done$/ })).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.getByRole("button", { name: /^Edit$/ })).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(await screen.findByRole("button", { name: /Acme Operations/i })).toBeTruthy();
  });

  it("handles list search shortcuts, 0-match empty state, pinning, sorting, quick actions, and JSON export/import", async () => {
    const alpha: Dashboard = { ...sampleDashboard, id: "d-alpha", name: "Alpha", updated_at: "2026-01-01T00:00:00Z" };
    const beta: Dashboard = {
      ...sampleDashboard,
      id: "d-beta",
      name: "Beta",
      updated_at: "2026-03-01T00:00:00Z",
      schedule: { enabled: true, environment_ids: ["env-1"], interval_minutes: 30, alert_on: { kind: "any_rows" }, last_runs: [{ at: "2026-03-01T00:00:00Z", environment_id: "env-1", environment_name: "acme-pro", count: 1, triggered: true, duration_ms: 10 }] },
    };
    mocks.dashboards.mockResolvedValue([alpha, beta]);
    mocks.shellExport.mockResolvedValue("/tmp/odx-dashboard-alpha.json");
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });

    render(<ViewsPage envs={envs} />);
    await screen.findByRole("button", { name: /Alpha/i });

    // "/" focuses search input.
    const search = screen.getByRole("searchbox", { name: /Search dashboards/i });
    fireEvent.keyDown(window, { key: "/" });
    expect(document.activeElement).toBe(search);

    // 0 matches shows "No matching dashboards" + "Clear filters" instead of onboarding templates.
    const listPaneEl = search.closest("section")!;
    fireEvent.change(search, { target: { value: "does-not-exist" } });
    expect(within(listPaneEl).getByText("No matching dashboards")).toBeTruthy();
    expect(within(listPaneEl).queryByText("Instance Health")).toBeNull();
    fireEvent.click(within(listPaneEl).getByRole("button", { name: "Clear filters" }));
    expect(within(listPaneEl).getByRole("button", { name: /Alpha/i })).toBeTruthy();

    // Sort by "Recently updated" puts Beta before Alpha.
    fireEvent.click(screen.getByRole("combobox", { name: "Sort dashboards" }));
    fireEvent.mouseDown(screen.getByRole("option", { name: "Recently updated" }));
    const orderedTitles = () => screen.getAllByRole("button", { name: /Alpha|Beta/ }).map((b) => b.textContent);
    expect(orderedTitles()[0]).toContain("Beta");

    // Sort by "Alerts first" puts Beta (alerting) before Alpha.
    fireEvent.click(screen.getByRole("combobox", { name: "Sort dashboards" }));
    fireEvent.mouseDown(screen.getByRole("option", { name: "Alerts first" }));
    expect(orderedTitles()[0]).toContain("Beta");

    // Sort back to Name A-Z, then pin Beta so it floats to top and persists in localStorage.
    fireEvent.click(screen.getByRole("combobox", { name: "Sort dashboards" }));
    fireEvent.mouseDown(screen.getByRole("option", { name: "Name A–Z" }));
    expect(orderedTitles()[0]).toContain("Alpha");
    fireEvent.click(screen.getAllByRole("button", { name: "Pin dashboard" })[1]);
    expect(orderedTitles()[0]).toContain("Beta");
    expect(JSON.parse(localStorage.getItem("odx.dashboards.pinned") ?? "[]")).toEqual(["d-beta"]);

    // Per-row quick actions (duplicate, settings, delete) work from the list menu.
    fireEvent.click(screen.getAllByRole("button", { name: "More actions" })[1]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Dashboard settings" }));
    expect(await screen.findByRole("dialog")).toBeTruthy();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Export JSON strips environment_ids.
    fireEvent.click(screen.getByRole("button", { name: /Alpha/i }));
    fireEvent.click(await screen.findByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Export JSON" }));
    await waitFor(() => expect(mocks.shellExport).toHaveBeenCalledTimes(1));
    const [exportedName, exportedJson] = mocks.shellExport.mock.calls[0];
    expect(exportedName).toBe("odx-dashboard-alpha.json");
    const parsedExport = JSON.parse(exportedJson);
    expect(parsedExport.widgets[0].environment_ids).toEqual([]);
    expect(await screen.findByRole("status")).toBeTruthy();

    // Return to list and import JSON.
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    const fileInput = screen.getByLabelText("Import JSON", { selector: "input" }) as HTMLInputElement;
    const file = new File([JSON.stringify({ name: "Imported Dash", description: "", tags: [], pages: [], params: [], widgets: [{ ...alpha.widgets[0], environment_ids: ["env-1", "unknown-env"] }] })], "dash.json", { type: "application/json" });
    Object.defineProperty(file, "text", { value: async () => JSON.stringify({ name: "Imported Dash", description: "", tags: [], pages: [], params: [], widgets: [{ ...alpha.widgets[0], environment_ids: ["env-1", "unknown-env"] }] }) });
    fireEvent.change(fileInput, { target: { files: [file] } });
    await waitFor(() => expect(mocks.saveDashboard).toHaveBeenCalledTimes(1));
    expect(mocks.saveDashboard.mock.calls[0][0].name).toBe("Imported Dash");
    expect(mocks.saveDashboard.mock.calls[0][0].widgets[0].environment_ids).toEqual(["env-1"]);

    // Invalid JSON import surfaces an error banner.
    const badFile = new File(["not-json"], "bad.json", { type: "application/json" });
    Object.defineProperty(badFile, "text", { value: async () => "not-json" });
    fireEvent.change(fileInput, { target: { files: [badFile] } });
    expect(await screen.findByText("Invalid dashboard JSON file.")).toBeTruthy();
  });

  it("opens a specific dashboard via focusId from command palette", async () => {
    mocks.dashboards.mockResolvedValue([sampleDashboard]);
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });
    const onFocusConsumed = vi.fn();
    render(<ViewsPage envs={envs} focusId="dash-1" onFocusConsumed={onFocusConsumed} />);
    await waitFor(() => expect(screen.getByRole("heading", { name: "Acme Operations" })).toBeTruthy());
    expect(onFocusConsumed).toHaveBeenCalledTimes(1);
  });

  it("opens presentation mode from More actions, exits edit mode, and leaves cleanly on Escape or Exit", async () => {
    mocks.dashboards.mockResolvedValue([sampleDashboard]);
    mocks.runDashboardWidget.mockResolvedValue({ widget_id: "kpi-1", environments: [], duration_ms: 1, at: "", data: { kind: "kpi", values: [] } });
    const reqFullscreen = vi.fn().mockRejectedValue(new Error("Fullscreen disallowed"));
    const exitFullscreen = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(document.documentElement, "requestFullscreen", { configurable: true, value: reqFullscreen });
    Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exitFullscreen });

    try {
      render(<ViewsPage envs={envs} />);
      await openOnly();
      await screen.findByTestId("widget-card-kpi-1");

      // Enable 5-minute auto-refresh and enter edit mode before launching presentation mode.
      fireEvent.click(screen.getByRole("combobox", { name: "Auto-refresh" }));
      fireEvent.mouseDown(screen.getByRole("option", { name: "Every 5 min" }));
      fireEvent.click(screen.getByRole("button", { name: /^Edit$/ }));
      expect(screen.getByRole("button", { name: /^Done$/ })).toBeTruthy();

      fireEvent.click(screen.getByRole("button", { name: "More actions" }));
      fireEvent.click(screen.getByRole("menuitem", { name: "Presentation mode" }));

      const overlay = screen.getByTestId("presentation-overlay");
      expect(overlay.className).toContain("fixed inset-0 z-50");
      expect(within(overlay).getByRole("heading", { name: "Acme Operations" })).toBeTruthy();
      expect(within(overlay).getByText("Every 5 min")).toBeTruthy();
      expect(within(overlay).getByRole("button", { name: "Exit presentation" })).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Back" })).toBeNull();
      expect(screen.queryByRole("button", { name: /^Done$/ })).toBeNull();
      expect(reqFullscreen).toHaveBeenCalledTimes(1);

      // Manual refresh works inside presentation mode.
      const callsBefore = mocks.runDashboardWidget.mock.calls.length;
      fireEvent.click(within(overlay).getByRole("button", { name: "Refresh all" }));
      await waitFor(() => expect(mocks.runDashboardWidget.mock.calls.length).toBeGreaterThan(callsBefore));

      // Pressing Escape exits presentation mode cleanly without closing the dashboard.
      fireEvent.keyDown(window, { key: "Escape" });
      expect(screen.queryByTestId("presentation-overlay")).toBeNull();
      expect(screen.getByRole("heading", { name: "Acme Operations" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Back" })).toBeTruthy();
      // Edit mode was exited when entering presentation mode and stays off on return.
      expect(screen.getByRole("button", { name: /^Edit$/ })).toBeTruthy();
      expect(exitFullscreen).toHaveBeenCalledTimes(1);

      // Re-entering and clicking Exit presentation also returns cleanly to the open dashboard.
      fireEvent.click(screen.getByRole("button", { name: "More actions" }));
      fireEvent.click(screen.getByRole("menuitem", { name: "Presentation mode" }));
      expect(screen.getByTestId("presentation-overlay")).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Exit presentation" }));
      expect(screen.queryByTestId("presentation-overlay")).toBeNull();
      expect(screen.getByRole("heading", { name: "Acme Operations" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Back" })).toBeTruthy();
    } finally {
      Reflect.deleteProperty(document.documentElement, "requestFullscreen");
      Reflect.deleteProperty(document, "exitFullscreen");
    }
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

it("imports a dashboard file with its monitored widget, unless that widget is not in it", () => {
  const monitorOf = (monitor_widget_id: string) =>
    parseImportedDashboard(JSON.stringify(portableDashboard({ ...sampleDashboard, monitor_widget_id }, envs, [])), envs, [])?.monitor_widget_id;
  expect(monitorOf("kpi-1")).toBe("kpi-1");
  expect(monitorOf("gone")).toBeNull();
});
