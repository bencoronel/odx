import type { TFunction } from "i18next";
import type { DashboardDraft, DashboardWidget } from "../ipc";
import type en from "../i18n/locales/en.json";

// Titles and descriptions come from dashboards.templates.widgets.<id>, so they follow the app language.
type TemplateWidgetId = keyof typeof en.dashboards.templates.widgets;
type TemplateWidget = Omit<DashboardWidget, "id" | "title" | "description"> & { id: TemplateWidgetId };

export type DashboardTemplate = {
  id: string;
  nameKey: "dashboards.templates.health" | "dashboards.templates.invoicing";
  descKey: "dashboards.templates.healthDesc" | "dashboards.templates.invoicingDesc";
  tags: string[];
  widgets: TemplateWidget[];
};

export const DASHBOARD_TEMPLATES: DashboardTemplate[] = [
  {
    id: "instance-health",
    nameKey: "dashboards.templates.health",
    descKey: "dashboards.templates.healthDesc",
    tags: ["ops"],
    widgets: [
      {
        id: "kpi-failed-mail",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "mail.mail",
          domain: [["state", "=", "exception"], ["date", ">=", "{{days_ago:7}}"]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
          warn_above: 0,
          err_above: 10,
        },
      },
      {
        id: "kpi-overdue-crons",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "ir.cron",
          domain: [["active", "=", true], ["nextcall", "<", "{{hours_ago:1}}"]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
          warn_above: 0,
          err_above: 3,
        },
      },
      {
        id: "kpi-pending-modules",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "ir.module.module",
          domain: [["state", "in", ["to upgrade", "to install", "to remove"]]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
          warn_above: 0,
        },
      },
      {
        id: "tbl-failed-mail",
        col_span: 12,
        environment_ids: [],
        spec: {
          kind: "table",
          model: "mail.mail",
          domain: [["state", "=", "exception"], ["date", ">=", "{{days_ago:7}}"]],
          fields: ["id", "subject", "email_to", "state", "date"],
          order: "date desc",
          limit: 50,
        },
      },
    ],
  },
  {
    id: "invoicing-overview",
    nameKey: "dashboards.templates.invoicing",
    descKey: "dashboards.templates.invoicingDesc",
    tags: ["finance"],
    widgets: [
      {
        id: "kpi-draft-inv",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "account.move",
          domain: [["state", "=", "draft"], ["move_type", "in", ["out_invoice", "out_refund"]]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
        },
      },
      {
        id: "kpi-posted-30d",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["invoice_date", ">=", "{{days_ago:30}}"]],
          aggregate: { kind: "sum", field: "amount_total" },
          format: "currency",
          suffix: "",
        },
      },
      {
        id: "kpi-unpaid",
        col_span: 4,
        environment_ids: [],
        spec: {
          kind: "kpi",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["payment_state", "in", ["not_paid", "partial"]]],
          aggregate: { kind: "count" },
          format: "number",
          suffix: "",
        },
      },
      {
        id: "chart-monthly",
        col_span: 6,
        environment_ids: [],
        spec: {
          kind: "chart",
          chart_type: "bar",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["invoice_date", ">=", "{{days_ago:365}}"]],
          groupby: "invoice_date:month",
          measure: { kind: "sum", field: "amount_total" },
          limit: 12,
        },
      },
      {
        id: "chart-payment-state",
        col_span: 6,
        environment_ids: [],
        spec: {
          kind: "chart",
          chart_type: "donut",
          model: "account.move",
          domain: [["state", "=", "posted"], ["move_type", "=", "out_invoice"], ["invoice_date", ">=", "{{days_ago:90}}"]],
          groupby: "payment_state",
          measure: { kind: "count" },
          limit: 12,
        },
      },
      {
        id: "tbl-draft-old",
        col_span: 12,
        environment_ids: [],
        spec: {
          kind: "table",
          model: "account.move",
          domain: [["state", "=", "draft"], ["move_type", "in", ["out_invoice", "out_refund"]], ["create_date", "<=", "{{days_ago:7}}"]],
          fields: ["id", "name", "partner_id", "amount_total", "create_date"],
          order: "create_date asc",
          limit: 50,
        },
      },
    ],
  },
];

/** A new dashboard from a template; its widgets read `environmentId` and can be edited to read more. */
export function templateDraft(tpl: DashboardTemplate, t: TFunction, environmentId?: string): DashboardDraft {
  return {
    id: null,
    name: t(tpl.nameKey),
    description: t(tpl.descKey),
    tags: tpl.tags,
    widgets: tpl.widgets.map((w) => ({
      ...w,
      title: t(`dashboards.templates.widgets.${w.id}.title`),
      description: t(`dashboards.templates.widgets.${w.id}.description`),
      environment_ids: environmentId ? [environmentId] : [],
    })),
    pages: [],
    params: [],
    schedule: null,
    monitor_widget_id: tpl.widgets[0]?.id ?? null,
  };
}
