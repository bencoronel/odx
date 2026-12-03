import { Fragment } from "react";
import type { Pending } from "./ipc";
import { useTranslation } from "react-i18next";
import { Json } from "./json";
import { isRecord } from "./shell/commands";
import { chip, cx, valuesTable, valuesTables } from "./ui";

const isEmpty = (value: unknown) => value == null || (typeof value === "object" && Object.keys(value).length === 0);

/** Positional argument `index`, or its Odoo keyword name. */
function param(item: Pick<Pending, "args" | "kwargs">, index: number, name: string): unknown {
  return Array.isArray(item.args) && index < item.args.length ? item.args[index] : isRecord(item.kwargs) ? item.kwargs[name] : undefined;
}

/** Target record ids (first argument or kwargs.ids, Odoo's convention); null for create or unknown shapes. */
export function recordIds(item: Pick<Pending, "method" | "args" | "kwargs">): number[] | null {
  if (item.method === "create") return null;
  const ids = param(item, 0, "ids");
  return Array.isArray(ids) && ids.length > 0 && ids.every(Number.isInteger) ? ids as number[] : null;
}

/** Field values a create or write sends: one map per record. */
export function writtenValues(item: Pick<Pending, "method" | "args" | "kwargs">): Record<string, unknown>[] | null {
  const values = item.method === "write" ? param(item, 1, "vals") : item.method === "create" ? param(item, 0, "vals_list") : undefined;
  const list = Array.isArray(values) ? values : [values];
  return list.length > 0 && list.every(isRecord) ? list : null;
}

/** Records shown as tables; the raw call keeps the rest. */
const SHOWN_RECORDS = 20;

type RelationText = "create" | "update" | "delete" | "unlink" | "link" | "clear" | "set";
const RELATION_TEXT: RelationText[] = ["create", "update", "delete", "unlink", "link", "clear", "set"];
/** As in odx-core's relational_delete_count: only create, update and link never remove records. */
const DANGEROUS = new Set<RelationText>(["delete", "unlink", "clear", "set"]);

/** Odoo x2many commands ([[6, 0, [3, 4]]] and so on) as plain steps; null when the value is not a command list. */
export function relationSteps(value: unknown): { kind: RelationText; id?: unknown; values?: unknown }[] | null {
  if (!Array.isArray(value) || !value.length) return null;
  if (!value.every((c) => Array.isArray(c) && Number.isInteger(c[0]) && c[0] >= 0 && c[0] <= 6)) return null;
  return (value as unknown[][]).map(([code, id, values]) => {
    const kind = RELATION_TEXT[code as number];
    return kind === "set" ? { kind, values: id === 0 || id === false ? values : id } : kind === "create" ? { kind, values } : { kind, id, values };
  });
}

function RelationSteps({ steps }: { steps: NonNullable<ReturnType<typeof relationSteps>> }) {
  const { t } = useTranslation();
  return <ul className="grid gap-0.5">{steps.map((step, index) => <li key={index} className={DANGEROUS.has(step.kind) ? "tone-danger text-tone font-medium" : undefined}>
    {t(`approvals.relation.${step.kind}`, { id: step.id, ids: Array.isArray(step.values) ? step.values.join(", ") : "" })}
    {(step.kind === "create" || step.kind === "update") && <code> <Json value={step.values} /></code>}
  </li>)}</ul>;
}

export function isMany2OneTuple(value: unknown): value is [number, string] {
  return Array.isArray(value) && value.length === 2 && Number.isInteger(value[0]) && typeof value[1] === "string";
}

export function formatCompactValue(value: unknown): string {
  const steps = relationSteps(value);
  if (steps) return `[${steps.length} rel]`;
  if (value === true) return "true";
  if (value === false) return "false";
  if (value === null) return "null";
  if (isMany2OneTuple(value)) return `${value[1]} (#${value[0]})`;
  if (typeof value === "string") return value.length > 28 ? `${value.slice(0, 27)}…` : value;
  const raw = JSON.stringify(value) ?? String(value);
  return raw.length > 28 ? `${raw.slice(0, 27)}…` : raw;
}

export function RecordIds({ ids, limit = 10, className }: { ids: number[]; limit?: number; className?: string }) {
  if (ids.length === 0 || ids.length > limit) return null;
  return <span className={cx("mono text-xs text-fg-2", className)}>{ids.map((id) => `#${id}`).join(", ")}</span>;
}

function CellValue({ value }: { value: unknown }) {
  const { t } = useTranslation();
  const tr = t as unknown as (key: string, defaultValue: string, options?: Record<string, unknown>) => string;
  const steps = relationSteps(value);
  if (steps) return <RelationSteps steps={steps} />;
  if (value === true) {
    return <span className="inline-flex items-center gap-1.5">
      <span className={chip({ tone: "ok" })}>{tr("approvals.yes", "Yes")}</span>
      <code className="text-fg-3! text-xs">true</code>
    </span>;
  }
  if (value === false) {
    return <span className="inline-flex items-center gap-1.5">
      <span className={chip({ tone: "neutral" })}>{tr("approvals.no", "No")}</span>
      <code className="text-fg-3! text-xs">false · {tr("approvals.unset", "unset")}</code>
    </span>;
  }
  if (value === null) {
    return <span className="inline-flex items-center gap-1.5">
      <span className={chip({ tone: "neutral" })}>{tr("approvals.unset", "unset")}</span>
      <code className="text-fg-3! text-xs">null</code>
    </span>;
  }
  if (isMany2OneTuple(value)) {
    return <span className="inline-flex items-center gap-1.5 flex-wrap">
      <span>{value[1]}</span>
      <code className="text-fg-3! text-xs">#{value[0]}</code>
    </span>;
  }
  if (Array.isArray(value)) {
    if (value.length === 0) return <code className="text-fg-3!">[]</code>;
    if (value.length <= 12 && value.every((v) => v === null || ["string", "number", "boolean"].includes(typeof v))) {
      return <span className="inline-flex flex-wrap items-center gap-1">
        {value.map((item, idx) => <span key={idx} className={chip()}>{item === null ? "null" : String(item)}</span>)}
      </span>;
    }
  }
  return <code>{typeof value === "string" ? value : <Json value={value} />}</code>;
}

export function ValuesTable({ values }: { values: Record<string, unknown>[] }) {
  const { t } = useTranslation();
  return <div className={valuesTables}>
    {values.slice(0, SHOWN_RECORDS).map((record, index) => <table key={index} className={valuesTable}>
      {values.length > 1 && <caption>{t("approvals.recordNumber", { number: index + 1 })}</caption>}
      <thead><tr><th scope="col">{t("approvals.field")}</th><th scope="col">{t("approvals.value")}</th></tr></thead>
      <tbody>{Object.entries(record).map(([field, value]) => <tr key={field}>
        <th scope="row" className="mono">{field}</th>
        <td><CellValue value={value} /></td>
      </tr>)}</tbody>
    </table>)}
    {values.length > SHOWN_RECORDS && <p className="text-fg-3 text-sm">{t("approvals.moreRecords", { count: values.length - SHOWN_RECORDS })}</p>}
  </div>;
}

export function CallDetails({ item }: { item: Pick<Pending, "args" | "kwargs" | "context"> }) {
  const { t } = useTranslation();
  const rows = ([["arguments", item.args], ["namedArguments", item.kwargs], ["context", item.context]] as const).filter(([, value]) => !isEmpty(value));
  if (!rows.length) return null;
  return <dl className="call grid grid-cols-[92px_minmax(0,1fr)] bg-surface-2 border-t border-line [&_:is(dt,dd)]:py-[5px] [&_:is(dt,dd)]:border-b [&_:is(dt,dd)]:border-line [&_dt]:pl-3.5 [&_dt]:text-fg-3 [&_dt]:text-xs [&_dt]:leading-[18px] [&_dd]:pr-3 [&_dt:nth-last-child(2)]:border-b-0 [&_dd:last-child]:border-b-0 [&_code]:text-sm [&_code]:text-fg [&_code]:wrap-anywhere [&_code]:whitespace-pre-wrap">
    {rows.map(([key, value]) => <Fragment key={key}><dt>{t(`approvals.${key}`)}</dt><dd><code><Json value={value} /></code></dd></Fragment>)}
  </dl>;
}
