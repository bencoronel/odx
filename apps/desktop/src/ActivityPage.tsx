import { memo, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { ListResizer, useListWidth } from "./ListResizer";
import CopyButton from "./CopyButton";
import { jsonNodes, jsonTextNodes } from "./json";
import { rowsTable, saveTable, type ExportFormat } from "./table";
import { ipc, type AuditDetails, type AuditPayload, type ActivityCursor, type ActivityEvent, type ActivityFilter, type ActivityPage as Page, type Environment, type Client, type Stage } from "./ipc";
import { Icon } from "./Icon";
import { RuleDialog, fromActivity } from "./RulesPanel";
import SearchField from "./SearchField";
import UndoDialog from "./UndoDialog";
import { STAGES, StageBadge, stageShortLabel } from "./StageBadge";
import { MoreMenu } from "./Menu";
import { useTranslation } from "react-i18next";
import { formatDateTime } from "./i18n/format";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { isRecord, shellCommand } from "./shell/commands";
import { relativeTime, useNow } from "./time";
import { usePageVisible, useOnShow } from "./pageVisibility";
import { useFillIn } from "./fillIn";
import { useDismiss } from "./ContextMenu";
import { modalOpen } from "./modal";
import { Banner, Button, Chip, StatusDot, cx, detail as detailClass, detailHeader, detailPane, empty, emptyIcon, envList, filterBadge, filterHeading, filterOption, filterOptions, filterPanel, filterSection, iconButton, listEmpty, listEmptyIcon, listPane, listToolbar, method, methodColumn, methodTone, outcomes, split, tones } from "./ui";

/** Ten core pages; past this, narrow the filters instead of growing an unvirtualized list. */
const MAX_EVENTS = 1000;

function parts(operation: string) {
  const [method, model] = operation.split(":");
  return { method, model };
}
const keyOf = (event: ActivityEvent, index: number) => event.request_id ?? `${event.at}-${index}`;
const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString();
const filtered = (filter: ActivityFilter & { period?: string; stage?: Stage }) => !!(filter.q || filter.environment_id || filter.client_id || filter.period || filter.stage || filter.writes_only || filter.errors_only);

/** The recorded call as a Terminal command: reads only, and only when the core kept it whole and unredacted. */
export function replayCommand(event: ActivityEvent, request: AuditPayload | null | undefined): string | null {
  if (event.write || !request || request.truncated || request.text.includes("[redacted]")) return null;
  try {
    const call = JSON.parse(request.text);
    return typeof call?.model === "string" && typeof call?.method === "string" ? shellCommand(call) : null;
  } catch { return null; }
}

/** Table columns shared by the header and every row: time, operation, environment, client, outcome. */
// Narrow windows drop the client column (cells marked CLIENT_CELL) so the rest keeps readable widths.
const COLUMNS = "grid grid-cols-[92px_minmax(0,2fr)_minmax(0,1.2fr)_minmax(0,1fr)_112px] max-md:grid-cols-[72px_minmax(0,2fr)_minmax(0,1.2fr)_96px] gap-2.5";
const CLIENT_CELL = "max-md:hidden";
/** An icon beside the tone, so outcomes do not rely on color alone. */
const OUTCOME_ICONS: Partial<Record<string, "check" | "x" | "alert" | "clock" | "spinner">> = { succeeded: "check", attempted: "spinner", pending: "clock", failed: "alert", uncertain: "alert", rejected: "x", denied: "x", expired: "clock" };

const PAYLOAD_CODE = "code max-h-[420px] overflow-auto px-3 py-2.5 bg-surface-2 text-fg text-sm leading-[1.55] whitespace-pre-wrap wrap-anywhere border border-line";
const CELL_LINK = "cursor-pointer underline decoration-dotted decoration-transparent underline-offset-3 hover:text-accent-text hover:decoration-current";

/** `tableTitle`: a list of records also opens in a table window, like a Terminal result. */
function Payload({ title, payload, tableTitle }: { title: string; payload: AuditPayload; tableTitle?: string }) {
  const { t } = useTranslation();
  // Parsed once per payload, not on every list refresh.
  const [body, records] = useMemo((): [ReactNode, Record<string, unknown>[] | null] => {
    if (!payload.truncated) try {
      const value: unknown = JSON.parse(payload.text);
      return [jsonNodes(value), tableTitle && Array.isArray(value) && value.length && value.every(isRecord) ? value : null];
    } catch { /* Not JSON: shown as recorded. */ }
    return [payload.truncated && /^\s*[[{]/.test(payload.text) ? jsonTextNodes(payload.text) : payload.text, null];
  }, [payload, tableTitle]);
  return <section><h4 className="flex items-center gap-1.5 mb-2 text-sm">{title}<CopyButton text={payload.text} className={iconButton("sm")} tip={t("common.copy")} ariaLabel={t("common.copy")} iconOnly />
    {records && <Button size="sm" onClick={() => void ipc.openTableWindow({ table: rowsTable(records), title: tableTitle }, tableTitle!).catch(() => undefined)}><Icon name="table" />{t("activity.openTable")}</Button>}</h4>
    <pre className={PAYLOAD_CODE}>{body}</pre>
    {payload.truncated && <p className="text-fg-3 text-sm">{t("activity.truncated")}</p>}
  </section>;
}

/** Unwrap JSON-quoted error strings stored by AuditPayload so plain error text renders without outer quotes. */
function plainErrorText(text: string): string {
  if (text.startsWith("\"") && text.endsWith("\"")) {
    try { const parsed = JSON.parse(text); if (typeof parsed === "string") return parsed; } catch { /* Keep raw text. */ }
  }
  return text;
}

function Detail({ event, stage, filterBy, openInShell }: {
  event: ActivityEvent;
  stage?: Stage | null;
  filterBy: (filter: ActivityFilter, clientName?: string | null) => void;
  openInShell?: (env: string, command: string) => void;
}) {
  const { t } = useTranslation();
  const { method: name, model } = parts(event.operation);
  const outcome = outcomes[event.outcome] ?? { label: event.outcome, tone: "neutral" };
  // The list carries no details; read them for the opened request, again when its outcome changes. undefined: loading.
  const [detail, setDetail] = useState<AuditDetails | null | undefined>(undefined);
  const [ruleNames, setRuleNames] = useState<Record<string, string>>({});
  const [creatingRule, setCreatingRule] = useState(false);
  const [undoing, setUndoing] = useState(false);
  useEffect(() => {
    if (!event.request_id) { setDetail(null); return; }
    let live = true;
    ipc.activityDetail(event.request_id).then((found) => {
      if (!live) return;
      setDetail(found);
      if (found?.policy_rules?.length) {
        ipc.rules(event.environment_id).then((list) => {
          if (!live) return;
          setRuleNames(Object.fromEntries(list.filter((r) => r.name).map((r) => [r.id, r.name])));
        }, () => undefined);
      }
    }, () => { if (live) setDetail(null); });
    return () => { live = false; };
  }, [event.request_id, event.outcome, event.environment_id]);
  const rules = detail?.policy_rules?.length
    ? t("activity.redactionRules", { rules: detail.policy_rules.map((rule) => [rule.name ?? ruleNames[rule.rule_id] ?? rule.rule_id, rule.pack, rule.plugin ?? `r${rule.rule_revision}`].filter(Boolean).join(" · ")).join(", ") })
    : null;
  const replay = event.environment_name && openInShell ? replayCommand(event, detail?.request) : null;
  return <section className={cx(detailClass, "max-w-[1040px]!")} aria-label={t("activity.detailsFor", { operation: event.operation })}>
    <header className={detailHeader}>
      <div className="min-w-0 flex-[1_1_220px]">
        <h2 className="flex items-center gap-2 min-w-0"><code className={method(methodTone(name, event.write))}>{name}</code>{model && <span className="mono truncate">{model}</span>}</h2>
        <p className="mt-px mb-0.5 flex flex-wrap items-center gap-1.5 text-fg-3 text-sm">
          {event.environment_name
            ? <button type="button" className={cx(CELL_LINK, "inline-flex items-center gap-1.5")} data-tip={t("activity.filterBy", { name: event.environment_name })} onClick={() => filterBy({ environment_id: event.environment_id })}><StageBadge stage={stage} compact /><span>{event.environment_name}</span></button>
            : t(event.environment_id ? "activity.deleted" : "activity.plugin")}
          <span>·</span>
          {event.client_id
            ? <button type="button" className={CELL_LINK} data-tip={t("activity.filterBy", { name: event.client_label ?? t("activity.thisClient") })} onClick={() => filterBy({ client_id: event.client_id! }, event.client_label)}>{event.client_label ?? t("activity.revoked")}</button>
            : t("approvals.local")}
          <span>·</span><span>{formatDateTime(new Date(event.at), { dateStyle: "medium", timeStyle: "medium" })}</span>
          {detail?.duration_ms != null && <><span>·</span><span>{t("activity.duration", { duration: detail.duration_ms })}</span></>}
        </p>
      </div>
      <Chip tone={outcome.tone}>{outcomes[event.outcome] ? t(outcome.label as "activity.outcomes.succeeded") : outcome.label}</Chip>
      {model && <Button size="sm" onClick={() => setCreatingRule(true)}><Icon name="shield" />{t("rules.create")}</Button>}
      {replay && <Button size="sm" onClick={() => openInShell!(event.environment_name!, replay)}><Icon name="terminal" />{t("activity.replay")}</Button>}
      {detail?.undoable && event.environment_name && <Button size="sm" onClick={() => setUndoing(true)}><Icon name="undo" />{t("activity.undo.action")}</Button>}
    </header>
    {undoing && <UndoDialog requestId={event.request_id!} close={() => setUndoing(false)} />}
    {creatingRule && <RuleDialog initial={fromActivity(event, detail?.request)} open onOpenChange={(open) => { if (!open) setCreatingRule(false); }} onSaved={() => setCreatingRule(false)} />}
    {detail === undefined ? null : !detail ? <p className="text-fg-3 text-sm">{t("activity.oldRecord")}</p> : <>
      {detail.request && <Payload title={t("activity.request")} payload={detail.request} />}
      {detail.requested && <Payload title={t("activity.requested")} payload={detail.requested} />}
      {detail.redacted_fields?.length ? <Banner tone="info" className="flex-col gap-1">
        <span className="flex items-center gap-1.5 font-medium text-fg"><Icon name="shield" className="text-info" />{t("activity.redactedFields")}</span>
        <span className="flex flex-wrap items-center gap-1.5">{detail.redacted_fields.map((f) => <code key={f} className="px-1.5 py-0.5 rounded-sm bg-surface border border-line text-fg text-xs">{f}</code>)}</span>
        {rules && <small className="text-fg-3 text-xs">{rules}</small>}
      </Banner> : rules && <p className="text-fg-3 text-sm">{rules}</p>}
      {detail.context_rules?.length ? <p className="text-fg-3 text-sm">{t("plugins.contextRules")}: {detail.context_rules.join(", ")}</p> : null}
      {detail.error_code ? <section><h4 className="flex items-center gap-1.5 mb-2 text-sm">{t("activity.error")}</h4><p>{formatAppError({ code: detail.error_code, params: detail.error_params ?? undefined })}</p>{detail.error && <pre className={PAYLOAD_CODE}>{plainErrorText(detail.error.text)}</pre>}</section>
        : detail.error ? <><p>{formatAppError({ code: "unknown" })}</p><Payload title={t("activity.error")} payload={detail.error} /></>
        : detail.response ? <Payload title={t("activity.response")} payload={detail.response} tableTitle={`${model ?? name}${event.environment_name ? ` · ${event.environment_name}` : ""}`} />
        : <p className="text-fg-3 text-sm">{event.outcome === "pending" ? t("activity.pendingExecution") : event.outcome === "attempted" ? t("activity.waitingResponse") : ["rejected", "denied", "cancelled"].includes(event.outcome) ? t("activity.notExecuted") : t("activity.noResponse")}</p>}
    </>}
  </section>;
}

type Period = "hour" | "today" | "week";
const PERIODS: Record<Period, "activity.lastHour" | "activity.today" | "activity.lastWeek"> = { hour: "activity.lastHour", today: "activity.today", week: "activity.lastWeek" };
/** The page's filter. `period` becomes `since` each time a page is asked for, so "last hour" moves with the refresh. */
type Filter = ActivityFilter & { period?: Period; stage?: Stage };
function query({ period, stage, ...rest }: Filter, envs: Environment[]): ActivityFilter {
  // The backend filters by stage too, so "Load more" and the first page look through all of Activity.
  const filter = stage ? { ...rest, environment_ids: envs.filter((env) => env.stage === stage).map((env) => env.id) } : rest;
  if (!period) return filter;
  const since = new Date();
  if (period === "today") since.setHours(0, 0, 0, 0);
  else since.setTime(since.getTime() - (period === "hour" ? 3_600_000 : 7 * 86_400_000));
  return { ...filter, since: since.toISOString() };
}

function RadioSection({ name, heading, options, value, pick }: {
  name: string; heading: string; options: { id: string; name: string }[]; value: string | undefined; pick: (id: string | undefined) => void;
}) {
  return <div className={filterSection}>
    <span className={filterHeading}>{heading}</span>
    <ul className={filterOptions} role="radiogroup" aria-label={heading}>
      {options.map((option) => <li key={option.id}><label className={filterOption}>
        <input type="radio" name={name} checked={(value ?? "") === option.id} onChange={() => pick(option.id || undefined)} />
        <span className="truncate">{option.name}</span>
      </label></li>)}
    </ul>
  </div>;
}

/** Filter button with the kind of event, period, environment and client; the active ones show as chips in the search box. */
function Filters({ envs, clients, filter, change }: { envs: Environment[]; clients: Client[]; filter: Filter; change: (filter: Filter) => void }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  useDismiss(open, () => root.current, () => setOpen(false));
  const active = [filter.environment_id, filter.client_id, filter.period, filter.stage, filter.writes_only, filter.errors_only].filter(Boolean).length;
  const hasStages = envs.some((env) => !!env.stage) || !!filter.stage;
  return <div className="flex-none" ref={root} onKeyDown={(e) => { if (e.key === "Escape" && open) { e.stopPropagation(); setOpen(false); } }}>
    <Button variant={active ? "accent" : "default"} size="sm" iconOnly className="relative" aria-expanded={open} aria-haspopup="dialog"
      aria-label={t("activity.filters")} data-tip={t("activity.filters")} onClick={() => setOpen(!open)}>
      <Icon name="filter" />{active > 0 && <span className={filterBadge} aria-hidden="true">{active}</span>}
    </Button>
    {open && <div className={filterPanel} role="dialog" aria-label={t("activity.filters")}>
      <div className={filterSection}>
        <span className={filterHeading}>{t("activity.kind")}</span>
        <ul className={filterOptions}>
          <li><label className={filterOption}><input type="checkbox" checked={!!filter.writes_only} onChange={() => change({ ...filter, writes_only: !filter.writes_only || undefined })} /><Icon name="pencil" /><span className="truncate">{t("activity.writes")}</span></label></li>
          <li><label className={filterOption}><input type="checkbox" checked={!!filter.errors_only} onChange={() => change({ ...filter, errors_only: !filter.errors_only || undefined })} /><Icon name="alert" /><span className="truncate">{t("activity.errors")}</span></label></li>
        </ul>
      </div>
      {hasStages && <RadioSection name="activity-stage" heading={t("environments.stage")} value={filter.stage} pick={(id) => change({ ...filter, stage: (id || undefined) as Stage | undefined })}
        options={[{ id: "", name: t("stage.all") }, ...STAGES.map((stage) => ({ id: stage, name: `${stageShortLabel[stage]} · ${t(`stage.${stage}` as "stage.pro")}` }))]} />}
      <RadioSection name="activity-period" heading={t("activity.period")} value={filter.period} pick={(id) => change({ ...filter, period: id as Period | undefined })}
        options={[{ id: "", name: t("activity.anyTime") }, ...(Object.keys(PERIODS) as Period[]).map((id) => ({ id, name: t(PERIODS[id]) }))]} />
      <RadioSection name="activity-environment" heading={t("common.environment")} value={filter.environment_id} pick={(id) => change({ ...filter, environment_id: id })}
        options={[{ id: "", name: t("activity.allEnvironments") }, ...envs]} />
      {clients.length > 0 && <RadioSection name="activity-client" heading={t("activity.client")} value={filter.client_id} pick={(id) => change({ ...filter, client_id: id })}
        options={[{ id: "", name: t("activity.allClients") }, ...clients.map((client) => ({ id: client.id, name: client.label }))]} />}
    </div>}
  </div>;
}

/** One list row. Memoized: typing in the search box or moving the selection re-renders two rows, not thousands. */
const ActivityRow = memo(function ActivityRow({ event, index, day, selected, stage, now, select }: {
  event: ActivityEvent; index: number; day: boolean; selected: boolean; stage: Stage | null | undefined; now: number; select: (key: string) => void;
}) {
  const { t } = useTranslation();
  const { method: name, model } = parts(event.operation);
  const outcome = outcomes[event.outcome] ?? { label: event.outcome, tone: "neutral" };
  const at = new Date(event.at);
  const today = sameDay(at, new Date(now));
  const yesterday = sameDay(at, new Date(now - 86_400_000));
  return <>
    {day && <li role="presentation" className="sticky -top-1 z-1 block px-2 pt-2 pb-1 rounded-none bg-bg text-fg-3 text-xs font-semibold cursor-default">{today ? t("activity.today") : yesterday ? t("activity.yesterday") : formatDateTime(at, { day: "numeric", month: "short", year: at.getFullYear() === new Date(now).getFullYear() ? undefined : "numeric" })}</li>}
    <li role="option" data-index={index} aria-selected={selected} tabIndex={selected ? 0 : -1} className={cx("activity-item", COLUMNS)} onClick={() => select(keyOf(event, index))}>
      {/* Today reads best as elapsed time; older days already have their header. */}
      <time className="truncate text-fg-3 text-xs tabular-nums" dateTime={event.at} data-tip={formatDateTime(at, { dateStyle: "medium", timeStyle: "medium" })}>{today ? relativeTime(event.at, now) : formatDateTime(at, { hour: "2-digit", minute: "2-digit" })}</time>
      <span className="flex items-center gap-2 min-w-0"><code className={cx(method(methodTone(name, event.write)), methodColumn)} data-tip={name}><span>{name}</span></code><strong className="mono truncate font-medium text-fg">{model}</strong></span>
      <span className="flex items-center gap-1 min-w-0 text-fg-2 text-sm"><StageBadge stage={stage} compact /><span className="truncate">{event.environment_name ?? t(event.environment_id ? "activity.deleted" : "activity.plugin")}</span></span>
      <span className={cx(CLIENT_CELL, "truncate text-fg-2 text-sm")}>{event.client_id ? event.client_label ?? t("activity.revoked") : t("approvals.local")}</span>
      <span className={cx(tones[outcome.tone], "flex items-center gap-1 min-w-0 text-tone text-xs font-medium")}>{OUTCOME_ICONS[event.outcome] ? <Icon name={OUTCOME_ICONS[event.outcome]!} /> : <StatusDot tone={outcome.tone} />}<span className="truncate">{outcomes[event.outcome] ? t(outcome.label as "activity.outcomes.succeeded") : outcome.label}</span></span>
    </li>
  </>;
});

function ActivityPage({ envs, refreshKey, openInShell, initialEnvironment }: {
  envs: Environment[];
  refreshKey: number;
  /** Start filtered to this environment, e.g. from its recent activity. */
  initialEnvironment?: string | null;
  /** Repeat a recorded read in the Terminal, connected to its environment. */
  openInShell?: (env: string, command: string) => void;
}) {
  const [detailWidth, setDetailWidth] = useListWidth("odx.activity.detailWidth");
  const { t } = useTranslation();
  const [filter, setFilter] = useState<Filter>(() => initialEnvironment ? { environment_id: initialEnvironment } : {});
  const [reload, setReload] = useState(0);
  const [q, setQ] = useState("");
  const [events, setEvents] = useState<ActivityEvent[]>([]);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [next, setNext] = useState<ActivityCursor | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<ErrorState>("");
  const [clientName, setClientName] = useState<string | null>(null);
  const [clients, setClients] = useState<Client[]>([]);
  // A refreshed first page waits here while the reader is scrolled down, instead of shifting the rows under them.
  const [incoming, setIncoming] = useState<Page | null>(null);
  const [exportNote, setExportNote] = useState("");
  const [loaded, setLoaded] = useState(false);
  const list = useRef<HTMLUListElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const extra = useRef(false); // Disable automatic refresh after loading more pages.
  // Ctrl+F or / focuses the search box, matching Environments and Approvals.
  const pageVisible = usePageVisible();
  useEffect(() => {
    if (!pageVisible) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.altKey || modalOpen()) return;
      const command = event.ctrlKey || event.metaKey;
      if (command && event.shiftKey) return;
      const key = event.key.toLowerCase();
      const typing = event.target instanceof Element && event.target.closest("input, textarea, select, [contenteditable]");
      if ((command && key === "f") || (!command && key === "/" && !typing)) {
        if (!search.current) return;
        event.preventDefault();
        search.current.focus();
        search.current.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pageVisible]);
  // Discard responses requested with an earlier filter.
  const generation = useRef(0);
  const now = useNow(events.length > 0, 30_000);

  useEffect(() => {
    const timer = window.setTimeout(() => setFilter((f) => (f.q === (q.trim() || undefined) ? f : { ...f, q: q.trim() || undefined })), 250);
    return () => window.clearTimeout(timer);
  }, [q]);

  useEffect(() => { ipc.clients().then((all) => setClients(all.filter((client) => !client.revoked)), () => undefined); }, []);

  // A refresh that brings the same events keeps the objects already shown, so their rows do not re-render.
  const show = (page: Page) => { setEvents((shown) => page.events.map((event, i) => shown[i] && JSON.stringify(shown[i]) === JSON.stringify(event) ? shown[i] : event)); setNext(page.next_cursor ?? null); setIncoming(null); setLoaded(true); };

  // Refresh the first page silently every 5 s.
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (!pageVisible) return;
    const timer = window.setInterval(() => { if (!extra.current && document.visibilityState === "visible") setTick((n) => n + 1); }, 5000);
    return () => window.clearInterval(timer);
  }, [pageVisible]);
  useOnShow(() => { if (!extra.current) setTick((n) => n + 1); });
  useEffect(() => {
    if (!tick) return;
    const current = generation.current;
    ipc.activity(null, query(filter, envs))
      .then((page) => {
        if (current !== generation.current || extra.current) return;
        if ((list.current?.scrollTop ?? 0) > 4) setIncoming(page); else show(page);
      })
      .catch(() => undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tick]);
  // App refreshes reload the first page like the timer, so pages loaded with "Load more" are kept.
  const shownKey = useRef(refreshKey);
  useEffect(() => { if (shownKey.current !== refreshKey) { shownKey.current = refreshKey; if (!extra.current) setTick((n) => n + 1); } }, [refreshKey]);

  useEffect(() => {
    const current = ++generation.current;
    setLoading(true);
    setError("");
    extra.current = false;
    ipc.activity(null, query(filter, envs))
      .then((page) => { if (current === generation.current) show(page); })
      .catch((reason) => { if (current === generation.current) setError(normalizeAppError(reason)); })
      .finally(() => { if (current === generation.current) setLoading(false); });
  }, [filter, reload]);

  async function more() {
    if (next === null) return;
    const current = generation.current;
    setLoading(true);
    try {
      const page = await ipc.activity(next, query(filter, envs));
      if (current !== generation.current) return;
      extra.current = true;
      setEvents((shown) => [...shown, ...page.events]);
      setNext(page.next_cursor ?? null);
    } catch (reason) { if (current === generation.current) setError(normalizeAppError(reason)); } finally { if (current === generation.current) setLoading(false); }
  }

  const envStage = useMemo(() => new Map(envs.map((env) => [env.id, env.stage ?? null])), [envs]);
  // Long lists are drawn a screenful at a time and fill in behind; a new filter starts from the top again.
  const [drawn, setDrawn] = useFillIn(events.length, 100, 200);
  useEffect(() => setDrawn(100), [filter, reload, setDrawn]);
  const visibleKeys = useMemo(() => events.map(keyOf), [events]);
  // Where a new day starts: a header row.
  const days = useMemo(() => events.map((event, i) => i === 0 || !sameDay(new Date(event.at), new Date(events[i - 1].at))), [events]);
  const shownKeys = new Set(visibleKeys);
  const fresh = incoming ? incoming.events.filter((event, i) => !shownKeys.has(keyOf(event, i))).length : 0;
  const selectedIndex = Math.max(0, visibleKeys.indexOf(selectedKey ?? ""));
  const selected = events[selectedIndex];
  const filterBy = (change: Filter, name?: string | null) => { if (change.client_id) setClientName(name ?? null); setFilter({ ...filter, ...change }); };
  const clearFilters = () => { setQ(""); setClientName(null); setFilter({}); };
  const envName = envs.find((env) => env.id === filter.environment_id)?.name ?? events.find((event) => event.environment_id === filter.environment_id)?.environment_name;
  const chip = (key: string, label: string, icon: "server" | "clients" | "clock" | "pencil" | "alert", drop: Filter) =>
    <Chip key={key} token>{<Icon name={icon} />}{label}
      <button type="button" aria-label={t("activity.removeFilter", { name: label })} onClick={() => setFilter({ ...filter, ...drop })}><Icon name="x" /></button></Chip>;
  const chips = [
    filter.stage && chip("stage", stageShortLabel[filter.stage], "alert", { stage: undefined }),
    filter.environment_id && chip("env", envName ?? t("activity.deleted"), "server", { environment_id: undefined }),
    filter.period && chip("period", t(PERIODS[filter.period]), "clock", { period: undefined }),
    filter.client_id && chip("client", clients.find((client) => client.id === filter.client_id)?.label ?? clientName ?? t("activity.revokedClient"), "clients", { client_id: undefined }),
    filter.writes_only && chip("writes", t("activity.writes"), "pencil", { writes_only: undefined }),
    filter.errors_only && chip("errors", t("activity.errors"), "alert", { errors_only: undefined }),
  ].filter(Boolean);
  const select = (index: number) => { const key = visibleKeys[index]; if (key) setSelectedKey(key); };

  async function exportActivity(format: ExportFormat) {
    if (!events.length) return;
    const rows = events.map((ev) => ({
      at: ev.at,
      stage: envStage.get(ev.environment_id) ?? "",
      environment: ev.environment_name ?? "",
      client: ev.client_id ? ev.client_label ?? "" : t("approvals.local"),
      operation: ev.operation,
      write: ev.write,
      outcome: ev.outcome,
    }));
    const table = { ...rowsTable(rows), model: "activity" };
    try {
      const path = await saveTable(table, format);
      setExportNote(t("shell.exported", { path }));
      setTimeout(() => setExportNote(""), 5000);
    } catch (reason) {
      setError(normalizeAppError(reason));
    }
  }

  if (loaded && !filtered(filter) && !q && events.length === 0 && !error) return <div className={empty}>
    <span className={emptyIcon()}><Icon name="activity" /></span>
    <h2>{t("activity.emptyTitle")}</h2>
  </div>;

  // The list is a full-width table; the detail is a resizable side panel.
  return <div className={cx(split, "max-md:grid-cols-[minmax(0,1fr)_minmax(0,40%)]! max-sm:grid-cols-1!")} style={{ "--list-w": `calc(100% - min(${detailWidth}px, 50%))` } as CSSProperties}>
    <aside className={listPane} aria-label={t("activity.listLabel")}>
      <ListResizer detail width={detailWidth} setWidth={setDetailWidth} label={t("activity.resizeDetail")} />
      <div className={listToolbar}>
        <div className="flex items-center gap-2">
          <SearchField className="grow min-w-0" inputRef={search} value={q} onChange={setQ} label={t("activity.searchLabel")} placeholder={chips.length ? "" : t("activity.searchPlaceholder")} shortcut
            chips={chips.length ? <>{chips}</> : undefined} filtered={filtered(filter) || !!q} onClear={clearFilters} clearLabel={t("activity.clearFilters")}
            inputProps={{ "aria-keyshortcuts": "Control+F /" }} />
          <Filters envs={envs} clients={clients} filter={filter} change={setFilter} />
          <MoreMenu label={t("activity.export")} disabled={!events.length} items={[
            { label: t("shell.saveAs", { format: "CSV" }), icon: "external", run: () => void exportActivity("csv") },
            { label: t("shell.saveAs", { format: "CSV (Excel ;)" }), icon: "external", run: () => void exportActivity("csv-excel") },
            { label: t("shell.saveAs", { format: "JSON" }), icon: "external", run: () => void exportActivity("json") },
          ]} />
          <Button size="sm" iconOnly className="flex-none" aria-label={t("activity.refresh")} data-tip={t("common.refresh")} disabled={loading} onClick={() => setReload((n) => n + 1)}><Icon name="refresh" className={loading ? "animate-spin" : undefined} /></Button>
        </div>
        {error && <Banner tone="danger" compact role="alert"><Icon name="alert" />{formatAppError(error)}</Banner>}
        {exportNote && <Banner tone="ok" compact role="status"><Icon name="check" />{exportNote}</Banner>}
      </div>
      <div className={cx(COLUMNS, "px-3 py-1.5 border-b border-line text-fg-3 text-xs font-semibold")} aria-hidden="true"><span>{t("activity.time")}</span><span>{t("activity.operation")}</span><span>{t("common.environment")}</span><span className={CLIENT_CELL}>{t("activity.client")}</span><span>{t("activity.outcome")}</span></div>
      {fresh > 0 && <button type="button" className="inline-flex items-center justify-center gap-1.5 mx-2 mt-1.5 px-2.5 py-1 border border-accent rounded-full bg-accent-soft text-accent-text text-xs cursor-pointer" onClick={() => { show(incoming!); if (list.current) list.current.scrollTop = 0; }}><Icon name="caretUp" />{t("activity.newEvents", { count: fresh })}</button>}
      <ul className={cx(envList, "scroll-list")} role="listbox" aria-label={t("activity.listLabel")} ref={list}
        onScroll={(e) => { if (incoming && e.currentTarget.scrollTop <= 4) show(incoming); }}
        onKeyDown={(e) => {
          if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
          e.preventDefault();
          const to = selectedIndex + (e.key === "ArrowDown" ? 1 : -1);
          select(to);
          e.currentTarget.querySelector<HTMLElement>(`[data-index="${to}"]`)?.focus();
        }}>
        {events.slice(0, Math.max(drawn, selectedIndex + 2)).map((event, index) => <ActivityRow key={visibleKeys[index]} event={event} index={index} day={days[index]} selected={index === selectedIndex} stage={envStage.get(event.environment_id)} now={now} select={setSelectedKey} />)}
        {events.length === 0 && <li className={listEmpty}>
          <span className={listEmptyIcon}><Icon name="search" /></span>
          <strong>{t("activity.noMatches")}</strong>
          <Button size="sm" className="mt-2" onClick={clearFilters}><Icon name="x" />{t("activity.clearFilters")}</Button>
        </li>}
        {next !== null && events.length >= MAX_EVENTS && <li role="presentation" className="text-fg-3 text-sm justify-center px-2 py-2.5 text-center cursor-default hover:bg-bg">{t("activity.limitReached", { count: MAX_EVENTS })}</li>}
        {next !== null && events.length < MAX_EVENTS && <li role="presentation" className="justify-center px-2 py-2.5 text-center cursor-default hover:bg-bg"><Button size="sm" disabled={loading} onClick={() => void more()}>{loading ? t("common.loading") : t("activity.loadMore")}</Button></li>}
      </ul>
    </aside>
    <section className={detailPane}>
      {selected && <Detail key={visibleKeys[selectedIndex]} event={selected} stage={envStage.get(selected.environment_id)} filterBy={filterBy} openInShell={openInShell} />}
    </section>
  </div>;
}

export default memo(ActivityPage);
