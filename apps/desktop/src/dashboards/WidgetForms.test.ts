import React from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ArtifactDataset, Dashboard, DashboardPage, DashboardWidget, Environment } from "../ipc";

vi.mock("../ipc", () => ({
  ipc: {
    dashboardFields: vi.fn().mockResolvedValue([]),
    dashboardModels: vi.fn().mockResolvedValue([]),
  },
}));

import {
  ArtifactFields,
  ColumnsEditor,
  DatasetsEditor,
  DomainInput,
  MarkdownFields,
  QueryFields,
  initQuery,
  parseColumns,
  parseDomainJson,
  parseTarget,
  querySpec,
  utf8ByteLength,
  type QueryState,
} from "./WidgetForms";
import { MAX_ARTIFACT_HTML_LEN, MAX_MARKDOWN_LEN, MAX_OPTION_TEXT } from "../bindings/limits";
import { WidgetEditorDialog } from "./WidgetEditorDialog";
import { DashboardSettingsDialog } from "./DashboardSettingsDialog";

afterEach(() => {
  cleanup();
});

const envs: Environment[] = [
  {
    id: "env-1",
    name: "Production",
    url: "https://odoo.example.com",
    database: "prod",
    login: "api",
    protocol: "json2",
    context: {},
    write_mode: "read_only",
    write_until: null,
    has_secret: true,
    needs_sign_in: false, notes: "",
    tags: [],
  },
];

const pages: DashboardPage[] = [
  { id: "overview", title: "Overview" },
  { id: "details", title: "Details" },
];

describe("WidgetForms pure helpers", () => {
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

  it("parses domain JSON and distinguishes syntax errors from non-arrays", () => {
    expect(parseDomainJson("")).toEqual({ ok: true, domain: [] });
    expect(parseDomainJson("   ")).toEqual({ ok: true, domain: [] });
    expect(parseDomainJson('[["state","=","posted"]]')).toEqual({
      ok: true,
      domain: [["state", "=", "posted"]],
    });
    expect(parseDomainJson("[bad")).toEqual({ ok: false, error: "syntax" });
    expect(parseDomainJson('{"a":1}')).toEqual({ ok: false, error: "not_array" });
  });

  it("builds pivot query specs without order and hides order in QueryFields for pivot", () => {
    let seq = 1;
    const nextId = () => seq++;
    const state = initQuery(
      {
        kind: "pivot",
        model: "sale.order",
        domain: [],
        rows: "user_id",
        columns: "state",
        measure: { kind: "count" },
        limit: 25,
      },
      nextId,
    );
    expect(state.order).toBe("");
    const built = querySpec("pivot", { ...state, order: "id desc" });
    expect(built).toEqual({
      kind: "pivot",
      model: "sale.order",
      domain: [],
      rows: "user_id",
      columns: "state",
      measure: { kind: "count" },
      limit: 25,
    });
    expect("order" in (built as Record<string, unknown>)).toBe(false);

    const { rerender } = render(
      React.createElement(QueryFields, {
        kind: "pivot",
        value: state,
        onChange: () => undefined,
        columnsError: "",
        params: [],
        nextFilterId: nextId,
      }),
    );
    expect(screen.queryByLabelText("Order")).toBeNull();

    rerender(
      React.createElement(QueryFields, {
        kind: "table",
        value: state,
        onChange: () => undefined,
        columnsError: "",
        params: [],
        nextFilterId: nextId,
      }),
    );
    expect(screen.getByLabelText("Order")).toBeTruthy();
  });

  it("measures UTF-8 byte length", () => {
    expect(utf8ByteLength("abc")).toBe(3);
    expect(utf8ByteLength("€")).toBe(3);
  });
});

describe("WidgetForms interactive controls", () => {
  it("keeps dataset DomainInput state isolated via stable keys when deleting row 0", () => {
    const initial: ArtifactDataset[] = [
      { name: "first", kind: "search_read", model: "res.partner", domain: [["a", "=", 1]], fields: ["id"], groupby: [], limit: 10 },
      { name: "second", kind: "search_read", model: "sale.order", domain: [["b", "=", 2]], fields: ["id"], groupby: [], limit: 10 },
    ];
    const validitySpy = vi.fn<(valid: boolean) => void>();

    function Wrapper() {
      const [datasets, setDatasets] = React.useState(initial);
      return React.createElement(DatasetsEditor, {
        datasets,
        setDatasets,
        onValidityChange: validitySpy,
        envs,
        envIds: ["env-1"],
      });
    }

    render(React.createElement(Wrapper));
    const domainInputs = screen.getAllByLabelText("Domain (JSON)") as HTMLInputElement[];
    expect(domainInputs).toHaveLength(2);
    expect(domainInputs[0].value).toBe('[["a","=",1]]');
    expect(domainInputs[1].value).toBe('[["b","=",2]]');

    // Corrupt row 0's domain JSON, then delete row 0.
    fireEvent.change(domainInputs[0], { target: { value: "[broken" } });
    expect(screen.getByRole("alert").textContent).toContain("Invalid JSON syntax");
    expect(validitySpy).toHaveBeenLastCalledWith(false);

    const deleteBtns = screen.getAllByRole("button", { name: "Delete" });
    fireEvent.click(deleteBtns[0]);

    const remaining = screen.getAllByLabelText("Domain (JSON)") as HTMLInputElement[];
    expect(remaining).toHaveLength(1);
    expect(remaining[0].value).toBe('[["b","=",2]]');
    expect(screen.queryByRole("alert")).toBeNull();
    expect(validitySpy).toHaveBeenLastCalledWith(true);
  });

  it("surfaces DomainInput JSON errors and blocks invalid domains", () => {
    const onChange = vi.fn();
    const onValidChange = vi.fn();
    render(
      React.createElement(DomainInput, {
        label: "Domain (JSON)",
        value: [["active", "=", true]],
        onChange,
        onValidChange,
      }),
    );
    const input = screen.getByLabelText("Domain (JSON)");
    fireEvent.change(input, { target: { value: '{"not":"array"}' } });
    expect(onValidChange).toHaveBeenLastCalledWith(false);
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toContain("JSON array");

    fireEvent.change(input, { target: { value: '[["id", ">", 0]]' } });
    expect(onValidChange).toHaveBeenLastCalledWith(true);
    expect(onChange).toHaveBeenLastCalledWith([["id", ">", 0]]);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows an inline error when toggling ColumnsEditor from invalid JSON back to rows", () => {
    let seq = 1;
    const base = initQuery(undefined, () => seq++);
    function Wrapper() {
      const [q, setQ] = React.useState<QueryState>({
        ...base,
        columnsJson: true,
        columnsText: "{invalid",
      });
      return React.createElement(ColumnsEditor, {
        q,
        onChange: (patch) => setQ((prev) => ({ ...prev, ...patch })),
        error: "",
      });
    }

    render(React.createElement(Wrapper));
    fireEvent.click(screen.getByRole("button", { name: "JSON" }));
    expect(screen.getByRole("alert").textContent).toContain("JSON list");
    // Stays in JSON mode (textarea still present).
    const textarea = screen.getByLabelText("Computed columns (JSON)") as HTMLTextAreaElement;
    expect(textarea.getAttribute("aria-invalid")).toBe("true");

    fireEvent.change(textarea, { target: { value: '[{"name":"x","label":"X","expr":"1","format":"number"}]' } });
    fireEvent.click(screen.getByRole("button", { name: "JSON" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByLabelText("Computed columns (JSON)")).toBeNull();
  });

  it("shows HTML byte size indicator and error over 512 KB in ArtifactFields", () => {
    const bigHtml = "a".repeat(MAX_ARTIFACT_HTML_LEN + 1);
    render(
      React.createElement(ArtifactFields, {
        datasets: [],
        setDatasets: () => undefined,
        envs,
        envIds: ["env-1"],
        value: { html: bigHtml, height: 320, allowedModels: "", plugin: "" },
        onChange: () => undefined,
      }),
    );
    expect(screen.getByText(/512\.0 KB \/ 512 KB/)).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("512 KB");
  });

  it("counts Markdown and artifact HTML in UTF-8 bytes, accepting accents up to the exact limit", () => {
    const invalid = (label: string) => screen.getByLabelText(label).getAttribute("aria-invalid");
    for (const [extra, expected] of [["", "false"], ["a", "true"]]) {
      const markdown = "é".repeat(MAX_MARKDOWN_LEN / 2) + extra;
      render(React.createElement(MarkdownFields, { markdown, setMarkdown: () => undefined, section: false, setSection: () => undefined }));
      expect(invalid("Markdown content")).toBe(expected);
      const html = "é".repeat(MAX_ARTIFACT_HTML_LEN / 2) + extra;
      render(React.createElement(ArtifactFields, { datasets: [], setDatasets: () => undefined, envs, envIds: ["env-1"], value: { html, height: 320, allowedModels: "", plugin: "" }, onChange: () => undefined }));
      expect(invalid("HTML / JS (sandboxed)")).toBe(expected);
      cleanup();
    }
  });
});

describe("WidgetEditorDialog & DashboardSettingsDialog", () => {
  it("allows assigning pages to markdown/artifact widgets and resetting col_start to Auto-flow", async () => {
    const onSave = vi.fn<(w: DashboardWidget) => Promise<void>>().mockResolvedValue(undefined);
    const initial: DashboardWidget = {
      id: "w-md",
      title: "Notes",
      description: "",
      col_span: 4,
      col_start: 5,
      environment_ids: [],
      page: "overview",
      spec: { kind: "markdown", content: "Hello" },
    };

    render(
      React.createElement(WidgetEditorDialog, {
        initial,
        envs,
        pages,
        onSave,
        onClose: () => undefined,
      }),
    );

    // Page selector is rendered for markdown widgets.
    expect(screen.getByLabelText("Page")).toBeTruthy();
    // Auto-flow reset clears col_start without changing width (4/12).
    const autoFlowBtn = screen.getByRole("button", { name: "Auto-flow" });
    fireEvent.click(autoFlowBtn);
    expect(screen.queryByRole("button", { name: "Auto-flow" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    expect(onSave.mock.calls[0][0]).toMatchObject({
      col_span: 4,
      col_start: undefined,
      page: "overview",
    });
  });

  it("blocks WidgetEditorDialog submit when a dataset domain has invalid JSON", () => {
    const onSave = vi.fn<(w: DashboardWidget) => Promise<void>>().mockResolvedValue(undefined);
    const initial: DashboardWidget = {
      id: "w-art",
      title: "Custom",
      description: "",
      col_span: 12,
      environment_ids: ["env-1"],
      page: "details",
      spec: {
        kind: "artifact",
        datasets: [{ name: "ds", kind: "search_read", model: "res.partner", domain: [], fields: ["id"], groupby: [], limit: 10 }],
        html: "<div>hi</div>",
        height: 320,
        allowed_models: [],
      },
    };

    render(
      React.createElement(WidgetEditorDialog, {
        initial,
        envs,
        pages,
        onSave,
        onClose: () => undefined,
      }),
    );

    expect(screen.getByLabelText("Page")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Domain (JSON)"), { target: { value: "[invalid" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onSave).not.toHaveBeenCalled();
    expect(screen.getAllByRole("alert").some((el) => el.textContent?.includes("dataset domain"))).toBe(true);

    // Fix domain, then exceed 512 KB HTML limit -> still blocks save.
    fireEvent.change(screen.getByLabelText("Domain (JSON)"), { target: { value: "[]" } });
    fireEvent.change(screen.getByLabelText("HTML / JS (sandboxed)"), { target: { value: "x".repeat(MAX_ARTIFACT_HTML_LEN + 1) } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onSave).not.toHaveBeenCalled();
    expect(screen.getAllByRole("alert").some((el) => el.textContent?.includes("512 KB"))).toBe(true);
  });

  it("shows the error the core answers a broken template with beside Save, and keeps what was typed", async () => {
    const onSave = vi.fn<(w: DashboardWidget) => Promise<void>>().mockRejectedValue({ code: "validation.dashboard.template_invalid", params: { reason: "unclosed {{#each}}" }, outcome: "not_sent" });
    const initial: DashboardWidget = {
      id: "w-text", title: "Summary", description: "", col_span: 6, environment_ids: ["env-1"],
      spec: { kind: "text", template: "{{rows}}", datasets: [] },
    };
    render(React.createElement(WidgetEditorDialog, { initial, envs, onSave, onClose: () => undefined }));
    const template = () => screen.getByLabelText("Template") as HTMLTextAreaElement;
    fireEvent.change(template(), { target: { value: "{{#each rows}}{{name}}" } });
    expect(screen.queryByRole("alert")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    const alert = await screen.findByRole("alert");
    expect(onSave.mock.calls[0][0].spec).toMatchObject({ kind: "text", template: "{{#each rows}}{{name}}" });
    expect(alert.textContent).toBe("The widget template is not valid: unclosed {{#each}}");
    // Outside the scrolled form, so it shows wherever the form is scrolled to.
    expect(alert.closest(".overflow-y-auto")).toBeNull();
    expect(template().value).toBe("{{#each rows}}{{name}}");
    await waitFor(() => expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(false));
  });

  it("limits the characters of a select option's value and label", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    // An emoji is one character for the core and two UTF-16 units here.
    const longest = "😀".repeat(MAX_OPTION_TEXT);
    const initial: Dashboard = {
      id: "d-1", name: "Sales", description: "", tags: [], pages: [], widgets: [], created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z",
      params: [{ id: "stage", label: "Stage", kind: "select", options: [{ value: longest, label: longest }], multiple: false }],
    };
    render(React.createElement(DashboardSettingsDialog, { initial, envs, onSave, onClose: () => undefined }));
    for (const label of ["Value", "Label"]) {
      // The filter's own label comes first.
      const input = screen.getAllByLabelText(label).at(-1)!;
      fireEvent.change(input, { target: { value: `${longest}x` } });
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      expect(onSave).not.toHaveBeenCalled();
      expect(screen.getAllByRole("alert").some((el) => el.textContent?.includes("at most 120 characters"))).toBe(true);
      fireEvent.change(input, { target: { value: longest } });
    }
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
  });

  it("edits pages and structured params visually in DashboardSettingsDialog and validates duplicates/JSON", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const initial: Dashboard = {
      id: "d-1",
      name: "Sales",
      description: "",
      tags: [],
      pages: [{ id: "overview", title: "Overview" }],
      params: [{ id: "period", label: "Period", kind: "date_range", default_preset: "this_month" }],
      widgets: [],
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
    };

    render(
      React.createElement(DashboardSettingsDialog, {
        initial,
        envs,
        onSave,
        onClose: () => undefined,
      }),
    );

    // Add a second page with duplicate ID -> shows validation alert and blocks save.
    fireEvent.click(screen.getByRole("button", { name: "Add page" }));
    const idInputs = screen.getAllByLabelText("Page ID") as HTMLInputElement[];
    const titleInputs = screen.getAllByLabelText("Page title") as HTMLInputElement[];
    expect(idInputs).toHaveLength(2);
    fireEvent.change(idInputs[1], { target: { value: "overview" } });
    fireEvent.change(titleInputs[1], { target: { value: "Duplicate" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(onSave).not.toHaveBeenCalled();
    expect(screen.getAllByRole("alert").some((el) => el.textContent?.includes("unique"))).toBe(true);

    // Fix second page ID and reorder pages up, then verify JSON toggle error handling on params.
    fireEvent.change(idInputs[1], { target: { value: "team" } });
    fireEvent.click(screen.getAllByRole("button", { name: "Move up" })[1]);
    const jsonButtons = screen.getAllByRole("button", { name: "JSON" });
    fireEvent.click(jsonButtons[1]);
    const paramsTextarea = screen.getByLabelText("Filters") as HTMLTextAreaElement;
    fireEvent.change(paramsTextarea, { target: { value: "{bad" } });
    fireEvent.click(jsonButtons[1]);
    expect(screen.getAllByRole("alert").some((el) => el.textContent?.includes("JSON list"))).toBe(true);

    // Fix JSON with a select param and switch back to visual, then save.
    fireEvent.change(paramsTextarea, {
      target: {
        value: JSON.stringify([
          { id: "period", label: "Period", kind: "date_range", default_preset: "this_month" },
          { id: "stage", label: "Stage", kind: "select", options: [{ value: "open", label: "Open" }], multiple: true },
          { id: "partner", label: "Partner", kind: "record", model: "res.partner", environment_id: "env-1", domain: [["is_company", "=", true]], multiple: false },
        ]),
      },
    });
    fireEvent.click(jsonButtons[1]);
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    expect(onSave.mock.calls[0][0].pages).toEqual([
      { id: "team", title: "Duplicate" },
      { id: "overview", title: "Overview" },
    ]);
    expect(onSave.mock.calls[0][0].params).toEqual([
      { id: "period", label: "Period", kind: "date_range", default_preset: "this_month" },
      { id: "stage", label: "Stage", kind: "select", options: [{ value: "open", label: "Open" }], multiple: true },
      { id: "partner", label: "Partner", kind: "record", model: "res.partner", environment_id: "env-1", domain: [["is_company", "=", true]], multiple: false },
    ]);
  });
});
