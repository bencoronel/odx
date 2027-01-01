import { Fragment, useEffect, useState } from "react";
import { ipc, type Corrections, type Pending } from "./ipc";
import { useTranslation } from "react-i18next";
import { formatNumber } from "./i18n/format";
import { Json } from "./json";
import { isRecord } from "./shell/commands";
import { chip, cx, methodTone, valuesTable, valuesTables, type Tone } from "./ui";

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

/** Tone of a pending request: a `write` can also delete, through its relational commands. */
export const requestTone = (item: Pick<Pending, "method" | "effect">): Tone => item.effect === "delete" ? "danger" : methodTone(item.method);

/** Field values a create or write sends: one map per record. */
export function writtenValues(item: Pick<Pending, "method" | "args" | "kwargs">): Record<string, unknown>[] | null {
  const values = item.method === "write" ? param(item, 1, "vals") : item.method === "create" ? param(item, 0, "vals_list") : undefined;
  const list = Array.isArray(values) ? values : [values];
  return list.length > 0 && list.every(isRecord) ? list : null;
}

/** Only plain values can be corrected: links and other commands keep the effect the request was classified with. */
export const correctable = (value: unknown) => value === null || ["string", "number", "boolean"].includes(typeof value);

/** The request as it would be sent with `corrections`. */
export function withCorrections(item: Pending, corrections: Corrections): Pending {
  const values = writtenValues(item)?.map((record, index) => ({ ...record, ...corrections[index] }));
  if (!values) return item;
  const [index, name] = item.method === "write" ? [1, "vals"] as const : [0, "vals_list"] as const;
  const sent = Array.isArray(param(item, index, name)) ? values : values[0];
  return Array.isArray(item.args) && index < item.args.length
    ? { ...item, args: item.args.map((arg, i) => i === index ? sent : arg) }
    : { ...item, kwargs: { ...item.kwargs as Record<string, unknown>, [name]: sent } };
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

/** A local file a request uploads: described here, its content is only read when it is sent. */
export function isLocalFile(value: unknown): value is { file: string; bytes: number } {
  return isRecord(value) && typeof value.file === "string" && typeof value.bytes === "number" && typeof value.sha256 === "string";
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
  if (isLocalFile(value)) return value.file.split("/").pop()!;
  if (typeof value === "string") return value.length > 28 ? `${value.slice(0, 27)}…` : value;
  const raw = JSON.stringify(value) ?? String(value);
  return raw.length > 28 ? `${raw.slice(0, 27)}…` : raw;
}

/** A target record as read now: id, display_name and the fields a write is about to change. */
export type CurrentRecord = Record<string, unknown> & { id: number };
const nameOf = (record: CurrentRecord) => typeof record.display_name === "string" && record.display_name ? record.display_name : `#${record.id}`;
/** One read per request, shared by every mount; failures are dropped so the next opening retries. A read older than
 * FRESH_MS is redone, so a request left waiting does not show values Odoo has since changed. */
const reads = new Map<string, { at: number; read: Promise<CurrentRecord[] | null> }>();
const FRESH_MS = 60_000;
const freshRead = (id: string) => { const entry = reads.get(id); return entry && Date.now() - entry.at < FRESH_MS ? entry.read : undefined; };

/**
 * Names and current values of the target records (first SHOWN_RECORDS). Read through the Terminal's
 * path, so field protection and read rules apply and the read is audited like any other; once per
 * request, and only after the cursor rests on it, so moving through the list does not read each one.
 */
export function useCurrentRecords(item: Pick<Pending, "id" | "environment_id" | "model" | "method" | "args" | "kwargs"> | undefined): CurrentRecord[] | null {
  const [state, setState] = useState<{ id: string; records: CurrentRecord[] | null } | null>(null);
  useEffect(() => {
    const ids = item && recordIds(item);
    if (!item || !ids) return;
    let live = true;
    const timer = window.setTimeout(() => {
      let read = freshRead(item.id);
      if (!read) {
        const sent = writtenValues(item)?.[0] ?? {};
        const fields = Object.keys(sent).filter((field) => !isLocalFile(sent[field]) && /^[a-z_][a-z0-9_]*$/i.test(field) && field !== "display_name");
        const call = (extra: string[]) => ipc.shell({ environment_id: item.environment_id, model: item.model, method: "read", args: [ids.slice(0, SHOWN_RECORDS), ["display_name", ...extra]], confirmed: false })
          .then((result) => Array.isArray(result.data) ? result.data as CurrentRecord[] : null);
        // A written field Odoo cannot read (such as a write-only one) must not cost the names.
        read = call(fields).catch(() => fields.length ? call([]) : null).catch(() => null);
        reads.set(item.id, { at: Date.now(), read });
        const current = read;
        void read.then((records) => { if (!records && reads.get(item.id)?.read === current) reads.delete(item.id); });
      }
      void read.then((records) => { if (live) setState({ id: item.id, records }); });
    }, freshRead(item.id) ? 0 : 250);
    return () => { live = false; window.clearTimeout(timer); };
  }, [item?.id]); // A request never changes under its id.
  return state && state.id === item?.id ? state.records : null;
}

/** Target records by name with their id; the ids alone until the names arrive. */
export function RecordNames({ ids, records, limit = 10 }: { ids: number[]; records: CurrentRecord[] | null; limit?: number }) {
  if (!records?.length) return <RecordIds ids={ids} limit={limit} />;
  return <span className="flex flex-wrap items-center gap-1 min-w-0">
    {records.slice(0, limit).map((record) => <span key={record.id} className={cx(chip(), "max-w-full")}><span className="truncate">{nameOf(record)}</span><span className="mono text-fg-3">#{record.id}</span></span>)}
    {ids.length > Math.min(limit, records.length) && <span className="text-fg-3 text-xs">+{ids.length - Math.min(limit, records.length)}</span>}
  </span>;
}

export function RecordIds({ ids, limit = 10, className }: { ids: number[]; limit?: number; className?: string }) {
  if (ids.length === 0 || ids.length > limit) return null;
  return <span className={cx("mono text-xs text-fg-2", className)}>{ids.map((id) => `#${id}`).join(", ")}</span>;
}

export function CellValue({ value }: { value: unknown }) {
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
  if (isLocalFile(value)) return <span className="wrap-anywhere">{value.file} <span className="text-fg-3">· {formatNumber(value.bytes / 1024, { maximumFractionDigits: 1 })} KiB</span></span>;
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

/** A field's value now: one value, or "varies" across the records (each one in the tooltip). */
function CurrentValue({ field, records }: { field: string; records: CurrentRecord[] }) {
  const { t } = useTranslation();
  if (!(field in records[0])) return <span className="text-fg-3">—</span>;
  const same = records.every((record) => JSON.stringify(record[field]) === JSON.stringify(records[0][field]));
  if (same) return <CellValue value={records[0][field]} />;
  return <span className={chip()} data-tip={records.map((record) => `${nameOf(record)}: ${formatCompactValue(record[field])}`).join(" · ")}>{t("approvals.varies")}</span>;
}

/** An editor for one plain value, by the type it was sent with; `null` becomes text. */
function ValueInput({ field, value, onChange }: { field: string; value: unknown; onChange: (value: unknown) => void }) {
  const { t } = useTranslation();
  const label = t("approvals.correctField", { field });
  // Kept as typed: "1." is not a number yet.
  const [text, setText] = useState(() => value === null ? "" : String(value));
  if (typeof value === "boolean") return <label className="inline-flex items-center gap-1.5"><input type="checkbox" aria-label={label} checked={value} onChange={(event) => onChange(event.target.checked)} /><code className="text-fg-3! text-xs">{String(value)}</code></label>;
  if (typeof value === "number") return <input type="number" step="any" className="w-full" aria-label={label} value={text} required
    onChange={(event) => { setText(event.target.value); if (event.target.value !== "" && Number.isFinite(event.target.valueAsNumber)) onChange(event.target.valueAsNumber); }}
    onBlur={() => setText(String(value))} />;
  return <textarea className="w-full resize-y" rows={Math.min(8, text.split("\n").length)} aria-label={label} value={text} onChange={(event) => { setText(event.target.value); onChange(event.target.value); }} />;
}

/** Values a create or write sends; with `current` (a write's target records as read now), each field shows current → new. */
export function ValuesTable({ values, current, correct }: {
  values: Record<string, unknown>[]; current?: CurrentRecord[] | null;
  /** Edit the plain values instead of only showing them. */
  correct?: (record: number, field: string, value: unknown) => void;
}) {
  const { t } = useTranslation();
  const before = current?.length ? current : null;
  return <div className={valuesTables}>
    {values.slice(0, SHOWN_RECORDS).map((record, index) => <table key={index} className={valuesTable}>
      {values.length > 1 && <caption>{t("approvals.recordNumber", { number: index + 1 })}</caption>}
      <thead><tr><th scope="col">{t("approvals.field")}</th>{before && <th scope="col">{t("approvals.currentValue")}</th>}<th scope="col">{t(before ? "approvals.newValue" : "approvals.value")}</th></tr></thead>
      <tbody>{Object.entries(record).map(([field, value]) => <tr key={field}>
        <th scope="row" className="mono">{field}</th>
        {before && <td className="text-fg-2"><CurrentValue field={field} records={before} /></td>}
        <td>{correct && correctable(value) ? <ValueInput field={field} value={value} onChange={(next) => correct(index, field, next)} /> : <CellValue value={value} />}</td>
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
