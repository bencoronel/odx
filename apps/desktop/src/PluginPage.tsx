import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArtifactFrame } from "./dashboards/ArtifactFrame";
import { ConfirmDialog } from "./ConfirmDialog";
import { Icon, isIconName } from "./Icon";
import { ipc, type Environment, type EnvironmentSourceDiff, type EmittedEvent, type EventRoute, type Plugin, type PluginFetch, type ShellCall } from "./ipc";
import { formatAppError, normalizeAppError } from "./appError";
import { Banner, Chip, IconButton, Props, chip, cx } from "./ui";
import { CallDetails, RecordIds, ValuesTable, formatCompactValue, recordIds, writtenValues } from "./ApprovalDetails";
import { reportedFact, setPluginBadge, setPluginStatus, usePendingApprovals } from "./pluginHost";
import { usePageVisible } from "./pageVisibility";
import { applyPluginHealthCheck } from "./HealthChip";
import { tones, type Tone } from "./ui";

const NO_DATASETS: Record<string, unknown> = {};
// The page cannot prove a user click, so what leaves the app is rate-limited and links are confirmed.
const OPEN_INTERVAL_MS = 1500;
const NOTIFY_INTERVAL_MS = 10_000;
const DECLINE_PAUSE_MS = 10_000;
const EMIT_INTERVAL_MS = 1500;
/** The core checks it too; here the page is told why. */
const MAX_EVENT_BYTES = 16 * 1024;
const MAX_BATCH = 100;
const MAX_FILE_CHARS = 10_000_000;

type PlannedWrite = { call: ShellCall; env: Environment;
  /** The context it will be sent with, as one line. */
  context?: string };
/** A call in the shape ApprovalDetails reads. */
const callItem = (call: ShellCall) => ({ ...call, args: call.args ?? [], kwargs: call.kwargs ?? {}, context: call.context ?? {} });
/** Writes waiting for the user: one dialog for one write (`odx.write`) or a batch (`odx.writeBatch`). */
type WriteRequest = { writes: PlannedWrite[]; batch: boolean; resolve: (value: unknown) => void; reject: (error: Error) => void };

/** An emitted event whose destination waits for the user. */
type EventRequest = { id: string; name: string; data: unknown; route: EventRoute };

const hostOf = (url: string) => { try { return new URL(url).host; } catch { return url; } };

/** An enabled plugin as a full page: its code runs in the artifact sandbox (no network, own origin), and every bridge call
 * is checked here against its permissions and again by the core. */
/** What opened a plugin, as `odx.context`: an environment's button or tab, a table action, a Ctrl+K command, an
 * approval's panel, a tool run (hidden), the status bar's background run, or a Terminal table view. */
export type PluginContext = { action?: string; environment?: { id: string; name: string } | string | null; model?: string; ids?: number[];
  /** Terminal table view: `environment` is the environment id and `rows` are the already-redacted rows shown. */
  surface?: "table_view"; rows?: unknown[][]; columns?: string[];
  approval?: Record<string, unknown>; tool?: { run: number; name: string; input: unknown }; background?: boolean };
/** What a tool answered. */
export type ToolResult = { ok: true; value: unknown } | { ok: false; error: string };
const MAX_TOOL_RESULT = 1_000_000;

export default function PluginPage({ plugin, envs: allEnvs, context, embedded = false, fill = false, openShell, onToolResult, onSourceDiff }: {
  plugin: Plugin;
  envs: Environment[];
  context?: PluginContext;
  /** A hidden run for a tool: what the page's odx.onTool answered. */
  onToolResult?: (result: ToolResult) => void;
  /** Inside another page (an environment's tab): no header of its own. */
  embedded?: boolean;
  /** Fill the parent's height (a Terminal table view) instead of a fixed height. */
  fill?: boolean;
  openShell: (environment: string, command?: string) => void;
  /** Opens the user-reviewed diff/import dialog for bridge environment sources; false when another one is open. */
  onSourceDiff?: (diff: EnvironmentSourceDiff) => boolean;
}) {
  const { t } = useTranslation();
  // Only the environments it may use (the core checks again).
  const scope = plugin.environments ?? [];
  const envs = useMemo(() => scope.length ? allEnvs.filter((env) => scope.includes(env.id)) : allEnvs, [allEnvs, scope.join()]);
  const environments = useMemo(() => envs.map((env) => ({ id: env.id, name: env.name })), [envs]);
  const pending = usePendingApprovals();
  // What `odx.on` hears: pending approvals of its models in its environments (a count without models), and its environments.
  const events = useMemo(() => {
    const mine = (pending ?? []).filter((item) => envs.some((env) => env.id === item.environment_id));
    return {
      approvals: plugin.models.length
        ? mine.filter((item) => plugin.models.includes(item.model)).map((item) => ({ id: item.id, environment: { id: item.environment_id, name: item.environment_name }, model: item.model, method: item.method }))
        : { count: mine.length },
      environments: envs.map((env) => ({ id: env.id, name: env.name, stage: env.stage, write_mode: env.write_mode })),
    };
  }, [pending, envs, plugin.models.join()]);
  const frameContext = useMemo(() => context ?? null, [JSON.stringify(context ?? null)]);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [write, setWrite] = useState<WriteRequest | null>(null);
  const [url, setUrl] = useState<string | null>(null);
  const [rawOpen, setRawOpen] = useState(false);
  const lastOpen = useRef(0);
  const visible = useRef(true);
  visible.current = usePageVisible();
  const lastNotify = useRef(0);
  const pendingWrite = useRef<WriteRequest | null>(null);
  const lastDecline = useRef(0);
  // A frame nobody sees (status bar, tool run) must not take over the window.
  const hidden = !!(context?.background || context?.tool);
  const unseen = () => hidden || !visible.current;
  const [writing, setWriting] = useState(false);
  const [event, setEvent] = useState<EventRequest | null>(null);
  const [remember, setRemember] = useState(false);
  const [starting, setStarting] = useState(false);
  const pendingEvent = useRef(false);
  const lastEmit = useRef(0);
  const lastEventDecline = useRef(0);
  const log = (level: string, message: string) => void Promise.resolve().then(() => ipc.pluginLog(plugin.id, level, message)).catch(() => undefined);
  const envByRef = (ref: unknown) => typeof ref === "string" ? envs.find((env) => env.id === ref || env.name.toLowerCase() === ref.toLowerCase()) : undefined;
  const mayOpen = () => {
    const now = Date.now();
    if (now - lastOpen.current < OPEN_INTERVAL_MS) return false;
    lastOpen.current = now;
    return true;
  };
  const allows = (permission: Plugin["permissions"][number]) => {
    if (!plugin.permissions.includes(permission)) throw new Error(`this plugin lacks the ${permission} permission`);
  };

  const planWrite = (payload: unknown): PlannedWrite => {
    const { environment, model, method, args, kwargs } = (payload ?? {}) as Record<string, unknown>;
    const env = envByRef(environment);
    if (!env) throw new Error("environment: the id or name of an Odx environment");
    if (typeof model !== "string" || !plugin.models.includes(model)) throw new Error("model must be one of the plugin's models");
    if (typeof method !== "string" || !method) throw new Error("method is required");
    if (args !== undefined && !Array.isArray(args)) throw new Error("args must be a list");
    if (kwargs !== undefined && (typeof kwargs !== "object" || kwargs === null || Array.isArray(kwargs))) throw new Error("kwargs must be an object");
    return { env, call: { environment_id: env.id, model, method, args: (args ?? []) as unknown[], kwargs: (kwargs ?? {}) as Record<string, unknown> } };
  };
  const askWrite = (writes: PlannedWrite[], batch: boolean) => {
    // One question at a time, checked on a ref: two writes sent in one tick both saw the state from before.
    if (pendingWrite.current) throw new Error("another write is waiting for the user");
    if (pendingEvent.current) throw new Error("an event is waiting for the user");
    // After a no, a while before asking again: a page cannot bring the question back until it is answered yes.
    if (Date.now() - lastDecline.current < DECLINE_PAUSE_MS) throw new Error("the user just declined a write; ask again later");
    return new Promise((resolve, reject) => {
      const request = { writes, batch, resolve, reject };
      pendingWrite.current = request;
      // What the user confirms includes the context that settings and plugins add.
      void Promise.all(writes.map(async (planned) => ({ ...planned, context: await ipc.pluginWriteContext(plugin.id, planned.call) })))
        .then((shown) => setWrite({ ...request, writes: shown }));
    });
  };

  /** Queues the event and, when the user gave it a destination, sends it there: asking first unless they said not to. */
  const emit = async (payload: unknown): Promise<string> => {
    if (unseen()) throw new Error("emit works from a page the user sees");
    const { name, data } = (payload ?? {}) as Record<string, unknown>;
    if (typeof name !== "string" || !plugin.events?.some((declared) => declared.name === name)) throw new Error("name must be one of the plugin's events");
    const bytes = new TextEncoder().encode(JSON.stringify(data ?? null)).length;
    if (bytes > MAX_EVENT_BYTES) throw new Error(`an event's data is up to ${MAX_EVENT_BYTES} bytes of JSON, not ${bytes}`);
    if (pendingEvent.current || pendingWrite.current) throw new Error("another question is waiting for the user");
    if (Date.now() - lastEventDecline.current < DECLINE_PAUSE_MS) throw new Error("the user just declined an event; emit again later");
    if (Date.now() - lastEmit.current < EMIT_INTERVAL_MS) throw new Error("emitting too often");
    lastEmit.current = Date.now();
    pendingEvent.current = true;
    let emitted: EmittedEvent;
    try { emitted = await ipc.pluginEmit(plugin.id, name, data ?? null); } catch (reason) { pendingEvent.current = false; throw reason; }
    const { id, route, ask } = emitted;
    if (route && ask) {
      setRemember(false);
      setEvent({ id, name, data, route });
      return id;
    }
    pendingEvent.current = false;
    if (route) void ipc.runPluginEvent(id, route.program, route.args, false).then(() => setNote(t("plugins.eventSent", { event: name, program: route.program })), (reason) => setError(formatAppError(normalizeAppError(reason))));
    return id;
  };

  // Refused calls are logged too: an agent reading plugin_logs learns why the page did nothing.
  const onRequest = (kind: string, payload: unknown): Promise<unknown> => handle(kind, payload).catch((reason: unknown) => {
    log("warn", `${kind}: ${reason instanceof Error ? reason.message : formatAppError(normalizeAppError(reason))}`);
    throw reason;
  });
  const handle = async (kind: string, payload: unknown): Promise<unknown> => {
    if (kind === "storage.get") { allows("storage"); return ipc.pluginStorage(plugin.id); }
    if (kind === "storage.set") { allows("storage"); await ipc.setPluginStorage(plugin.id, payload); return true; }
    if (kind === "terminal") {
      if (unseen()) throw new Error("openTerminal works from a page the user sees");
      const { environment, command } = (payload ?? {}) as { environment?: unknown; command?: unknown };
      const env = envByRef(environment);
      if (!env) throw new Error("environment: the id or name of an Odx environment");
      if (command !== undefined && typeof command !== "string") throw new Error("command must be text");
      if (!mayOpen()) throw new Error("opening too often");
      openShell(env.name, command);
      return true;
    }
    if (kind === "fetch") {
      allows("net");
      if (!payload || typeof payload !== "object" || typeof (payload as { url?: unknown }).url !== "string") throw new Error("fetch takes {url, method?, headers?, body?}");
      return ipc.pluginFetch(plugin.id, payload as PluginFetch);
    }
    if (kind === "write") {
      allows("odoo:write");
      return askWrite([planWrite(payload)], false);
    }
    if (kind === "write_batch") {
      allows("odoo:write");
      if (!Array.isArray(payload) || payload.length === 0 || payload.length > MAX_BATCH) throw new Error(`writeBatch takes a list of 1 to ${MAX_BATCH} calls`);
      return askWrite(payload.map((call, i) => {
        try { return planWrite(call); } catch (e) { throw new Error(`call ${i + 1}: ${(e as Error).message}`); }
      }), true);
    }
    if (kind === "call") {
      allows("odoo:read");
      const { environment, model, method, args, kwargs } = (payload ?? {}) as Record<string, unknown>;
      const env = envByRef(environment);
      if (!env) throw new Error("environment: the id or name of one of the plugin's environments");
      if (typeof model !== "string" || !plugin.models.includes(model)) throw new Error("model must be one of the plugin's models");
      if (typeof method !== "string" || !method) throw new Error("method is required");
      if (args !== undefined && !Array.isArray(args)) throw new Error("args must be a list");
      if (kwargs !== undefined && (typeof kwargs !== "object" || kwargs === null || Array.isArray(kwargs))) throw new Error("kwargs must be an object");
      return (await ipc.pluginCall(plugin.id, { environment_id: env.id, model, method, args: (args ?? []) as unknown[], kwargs: (kwargs ?? {}) as Record<string, unknown> })).data;
    }
    if (kind === "fields") {
      allows("odoo:read");
      const { environment, model } = (payload ?? {}) as Record<string, unknown>;
      const env = envByRef(environment);
      if (!env) throw new Error("environment: the id or name of an Odx environment");
      if (typeof model !== "string" || !plugin.models.includes(model)) throw new Error("model must be one of the plugin's models");
      return ipc.pluginFields(plugin.id, env.id, model);
    }
    if (kind === "save_file") {
      if (unseen()) throw new Error("saveFile works from a page the user sees");
      const { name, content, base64 } = (payload ?? {}) as Record<string, unknown>;
      if (typeof name !== "string" || typeof content !== "string") throw new Error("saveFile takes a file name and text (or base64)");
      if (content.length > (base64 ? MAX_FILE_CHARS * 1.4 : MAX_FILE_CHARS)) throw new Error("a file is up to 10 MB");
      if (!mayOpen()) throw new Error("saving too often");
      const path = await (base64 ? ipc.pluginSaveFile(name, content) : ipc.shellExport(name, content)).catch(() => {
        throw new Error(base64 ? "name must end in .pdf, .png, .jpg, .xlsx, .docx, .zip, .xml, .csv, .json, .html, .txt or .md, and the content be base64" : "name must end in .csv, .json, .html, .txt or .md");
      });
      setNote(t("plugins.saved", { path }));
      return path;
    }
    if (kind === "notify") {
      const { message } = (payload ?? {}) as Record<string, unknown>;
      if (typeof message !== "string" || !message.trim()) throw new Error("notify takes a message");
      const now = Date.now();
      if (now - lastNotify.current < NOTIFY_INTERVAL_MS) throw new Error("one notification every 10 seconds");
      lastNotify.current = now;
      await ipc.pluginNotify(plugin.id, message);
      return true;
    }
    if (kind === "emit") return emit(payload);
    if (kind === "tool_result") {
      const { run, ok, value, error } = (payload ?? {}) as Record<string, unknown>;
      if (!onToolResult || run !== context?.tool?.run) throw new Error("no tool is running here");
      if (!ok) { onToolResult({ ok: false, error: typeof error === "string" ? error.slice(0, 2000) : "the tool failed" }); return true; }
      let size = 0;
      try { size = JSON.stringify(value ?? null).length; } catch { onToolResult({ ok: false, error: "the tool's answer is not JSON" }); return true; }
      if (size > MAX_TOOL_RESULT) { onToolResult({ ok: false, error: "the tool's answer is over 1 MB of JSON" }); return true; }
      onToolResult({ ok: true, value: value ?? null });
      return true;
    }
    if (kind === "status") {
      const { text, tone } = (payload ?? {}) as Record<string, unknown>;
      if (text !== null && (typeof text !== "string" || !text.trim() || text.length > 60)) throw new Error("status takes up to 60 characters of text, or null");
      if (typeof tone !== "string" || !(tone in tones)) throw new Error("tone: ok, warn, danger, info or neutral");
      setPluginStatus(plugin.id, text === null ? null : { text: text.trim(), tone: tone as Tone });
      return true;
    }
    if (kind === "badge") {
      const { count } = (payload ?? {}) as Record<string, unknown>;
      if (count !== null && (typeof count !== "number" || !Number.isInteger(count) || count < 0 || count > 9999)) throw new Error("badge takes a whole number from 0 to 9999, or null");
      setPluginBadge(plugin.id, count as number | null);
      return true;
    }
    if (kind === "health_check") {
      const { environment, check_id, status, label, detail } = (payload ?? {}) as Record<string, unknown>;
      const env = envByRef(environment);
      if (!env) throw new Error("environment: the id or name of one of the plugin's environments");
      if (typeof check_id !== "string" || !check_id.trim()) throw new Error("check_id is required");
      if (status !== "ok" && status !== "warn" && status !== "error") throw new Error("status must be ok, warn or error");
      const result = await ipc.reportPluginHealthCheck(
        plugin.id,
        env.id,
        check_id.trim(),
        status,
        typeof label === "string" ? label : undefined,
        typeof detail === "string" ? detail : undefined,
      );
      applyPluginHealthCheck(env.id, result);
      return result;
    }
    if (kind === "fact") {
      const { environment, key, value } = (payload ?? {}) as Record<string, unknown>;
      const env = envByRef(environment);
      if (!env) throw new Error("environment: the id or name of one of the plugin's environments");
      if (typeof key !== "string" || !key.trim()) throw new Error("key is required");
      if (typeof value !== "string") throw new Error("value must be text");
      const fact = await ipc.reportPluginFact(plugin.id, env.id, key.trim(), value);
      reportedFact({ environmentId: env.id, fact });
      return fact;
    }
    if (kind === "environment_source") {
      allows("environment_sources");
      const seen = () => { if (unseen() || !onSourceDiff) throw new Error("submitEnvironmentSource works from a visible plugin page"); };
      seen();
      const { source_id, drafts } = (payload ?? {}) as Record<string, unknown>;
      if (typeof source_id !== "string" || !source_id.trim()) throw new Error("source_id is required");
      if (!Array.isArray(drafts)) throw new Error("drafts must be a list");
      if (!mayOpen()) throw new Error("submitting too often");
      const diff = await ipc.diffEnvironmentSource(plugin.id, source_id.trim(), drafts);
      // Again: the user may have moved on while it was compared.
      seen();
      if (!onSourceDiff!(diff)) throw new Error("another environment sync is waiting for the user");
      return {
        added: diff.added.length,
        changed: diff.changed.length,
        unchanged: diff.unchanged,
        removed: diff.removed.length,
      };
    }
    throw new Error(`unknown request: ${kind}`);
  };

  const settle = (outcome: { value: unknown } | { error: Error }, declined = false) => {
    if (!write) return;
    if (declined) lastDecline.current = Date.now();
    if ("value" in outcome) write.resolve(outcome.value); else write.reject(outcome.error);
    pendingWrite.current = null;
    setWrite(null);
  };
  // In order, stopping at the first failure; the error says how many were applied before it.
  const runWrites = async () => {
    if (!write) return;
    const results: unknown[] = [];
    setWriting(true);
    try {
      for (const [i, planned] of write.writes.entries()) {
        try { results.push((await ipc.pluginWrite(plugin.id, planned.call)).data); }
        catch (reason) {
          const message = formatAppError(normalizeAppError(reason));
          const n = write.writes.length;
          return settle({ error: new Error(n === 1 ? message : `call ${i + 1} of ${n} failed: ${message}; the ${i} before it were applied`) });
        }
      }
      settle({ value: write.batch ? results : results[0] });
    } finally {
      setWriting(false);
    }
  };
  const writeEnvs = [...new Set(write?.writes.map((w) => w.env.name))];
  const writeContexts = [...new Set(write?.writes.flatMap((w) => w.context || []))];
  const writesPro = write?.writes.some((w) => w.env.stage === "pro") ?? false;
  const singleItem = write?.writes.length === 1 ? callItem(write.writes[0].call) : null;
  const single = singleItem && { item: singleItem, ids: recordIds(singleItem), values: writtenValues(singleItem) };
  const contextEnvironment = typeof context?.environment === "string" ? context.environment : context?.environment?.name;

  return <div className="flex-1 min-h-0 flex flex-col">
    {!embedded && <header className="flex flex-none items-center gap-2 px-6 py-2 border-b border-line max-sm:px-3">
      <Icon name={isIconName(plugin.icon) ? plugin.icon : "code"} className="text-accent-text" />
      <h2 className="truncate">{plugin.name}</h2>
      {plugin.description && <span className="truncate text-fg-3 text-sm">{plugin.description}</span>}
      {contextEnvironment && <Chip className="flex-none"><Icon name="server" />{contextEnvironment}</Chip>}
      {context?.model && <Chip className="flex-none mono">{context.model}{context.ids ? ` · ${context.ids.length}` : ""}</Chip>}
      <Chip className="ml-auto flex-none">{t("plugins.by", { author: plugin.author })}</Chip>
    </header>}
    {error && <Banner tone="danger" page role="alert"><Icon name="alert" /><span className="grow">{error}</span>
      <IconButton size="sm" aria-label={t("common.dismissError")} onClick={() => setError("")}><Icon name="x" /></IconButton></Banner>}
    {note && <Banner tone="info" page role="status"><Icon name="check" /><span className="grow">{note}</span>
      <IconButton size="sm" aria-label={t("common.close")} onClick={() => setNote("")}><Icon name="x" /></IconButton></Banner>}
    <div className={fill ? "flex-1 min-h-0 flex flex-col" : embedded ? "min-w-0" : "flex-1 min-h-0 p-2"}>
      <ArtifactFrame html={plugin.html} datasets={NO_DATASETS} environments={environments} title={plugin.name} height={600} fill={fill || !embedded}
        onQuery={(query) => ipc.pluginQuery(plugin.id, query)}
        onCopy={(text) => navigator.clipboard.writeText(text).then(() => setNote(t("plugins.copied")))}
        onOpenRecord={(model, id, environment) => {
          // Never a guess: the environment named, else the page's own, else the only one it may use.
          const own = typeof context?.environment === "string" ? context.environment : context?.environment?.id;
          const env = envByRef(environment ?? own) ?? (environment === undefined && !own && envs.length === 1 ? envs[0] : undefined);
          if (env) void ipc.openUrl(env.id, { model, id }); else log("warn", "openRecord: name one of the plugin's environments");
        }}
        onOpenUrl={(next) => { if (unseen()) log("warn", "openUrl works from a page the user sees"); else setUrl((current) => current ?? next); }}
        onError={(message) => { setError(message); log("error", message); }}
        onLog={log}
        onRequest={onRequest}
        context={frameContext}
        events={events}
        loadDocument={ipc.artifactDocumentUrl} />
    </div>
    <ConfirmDialog open={write !== null} busy={writing}
      tone={writesPro ? "danger" : "warn"}
      title={t("plugins.writeTitle", { name: plugin.name })}
      description={write?.batch ? t("plugins.writeBatchDescription", { count: write.writes.length }) : t("plugins.writeDescription")}
      confirmLabel={write?.batch ? t("plugins.writeBatchConfirm", { count: write.writes.length }) : t("plugins.writeConfirm")}
      onOpenChange={(open) => { if (!open && !writing) settle({ error: new Error("the user declined the write") }, true); }}
      onConfirm={runWrites}>
      {writesPro && <Banner tone="danger" compact><Icon name="alert" />{t("stage.proWriteWarning")}</Banner>}
      {write && <Props compact>
        <div><dt>{t("common.environment")}</dt><dd>{writeEnvs.join(", ")}</dd></div>
        {write.writes.length === 1 ? <>
          <div><dt>{t("plugins.call")}</dt><dd className="mono">{write.writes[0].call.model}.{write.writes[0].call.method}</dd></div>
          {single?.ids && <div><dt>{t("approvals.records", { count: single.ids.length })}</dt><dd className="flex flex-wrap items-center gap-1.5"><strong>{single.ids.length}</strong><RecordIds ids={single.ids} /></dd></div>}
        </> : <div><dt>{t("plugins.calls")}</dt><dd><ol className="max-h-[260px] overflow-auto grid gap-1">{write.writes.map(({ call, env }, i) => {
          const ids = recordIds(callItem(call));
          const values = writtenValues(callItem(call));
          return <li key={i} className="flex flex-wrap items-center gap-1.5">
            <span className="mono">{i + 1}. {writeEnvs.length > 1 ? `[${env.name}] ` : ""}{call.model}.{call.method}</span>
            {ids && <RecordIds ids={ids} limit={5} />}
            {values && Object.entries(values[0]).slice(0, 4).map(([field, value]) => <span key={field} className={cx(chip(), "max-w-[210px]")} title={`${field} = ${JSON.stringify(value)}`}>
              <span className="mono text-fg-3">{field}</span><span>=</span><span className="mono truncate">{formatCompactValue(value)}</span>
            </span>)}
          </li>;
        })}</ol></dd></div>}
        {writeContexts.length > 0 && <div><dt>{t("approvals.context")}</dt><dd className="mono wrap-anywhere">{writeContexts.map((line) => <div key={line}>{line}</div>)}</dd></div>}
      </Props>}
      {single && <div className="max-h-[260px] overflow-auto">
        {single.values && <ValuesTable values={single.values} />}
        {single.values ? <div className="border-t border-line">
          <button type="button" className="w-full flex items-center gap-1.5 px-3 py-1.5 bg-transparent border-0 text-fg-3 text-xs text-left cursor-pointer hover:text-fg hover:bg-hover/60 transition-colors"
            aria-expanded={rawOpen} onClick={() => setRawOpen((o) => !o)}>
            <Icon name="chevron" className={cx("size-3 transition-transform duration-150", rawOpen && "rotate-90")} />
            <span>{t("approvals.rawCall")}</span>
          </button>
          <div hidden={!rawOpen}><CallDetails item={single.item} /></div>
        </div> : <CallDetails item={single.item} />}
      </div>}
    </ConfirmDialog>
    <ConfirmDialog open={event !== null} busy={starting} tone="warn"
      title={t("plugins.eventTitle", { name: plugin.name })}
      description={t("plugins.eventDescription")}
      confirmLabel={t("plugins.eventConfirm")}
      onOpenChange={(open) => {
        if (open || starting) return;
        if (pendingEvent.current && event) {
          lastEventDecline.current = Date.now();
          void ipc.declinePluginEvent(event.id).catch((reason) => setError(formatAppError(normalizeAppError(reason))));
        }
        pendingEvent.current = false;
        setEvent(null);
      }}
      onConfirm={async () => {
        setStarting(true);
        try {
          await ipc.runPluginEvent(event!.id, event!.route.program, event!.route.args, remember);
          pendingEvent.current = false;
        } finally { setStarting(false); }
      }}>
      {event && <Props compact>
        <div><dt>{t("plugins.event")}</dt><dd className="mono">{event.name}</dd></div>
        <div><dt>{t("plugins.eventProgram")}</dt><dd className="mono wrap-anywhere">{event.route.program}</dd></div>
        {event.route.args.length > 0 && <div><dt>{t("plugins.eventArgs")}</dt><dd className="mono wrap-anywhere"><ol>{event.route.args.map((arg, i) => <li key={i}>{arg}</li>)}</ol></dd></div>}
        <div><dt>{t("plugins.eventData")}</dt><dd><pre className="max-h-60 overflow-auto font-mono text-xs whitespace-pre-wrap wrap-anywhere">{JSON.stringify(event.data, null, 2)}</pre></dd></div>
      </Props>}
      <label className="flex items-center gap-2 text-sm text-fg-2 cursor-pointer">
        <input type="checkbox" className="accent-[var(--accent)]" checked={remember} onChange={(change) => setRemember(change.target.checked)} />
        {t("plugins.eventRemember")}
      </label>
    </ConfirmDialog>
    {url && <ConfirmDialog open busy={false} tone="warn"
      title={t("dashboards.openUrlTitle")}
      description={t("plugins.openUrlBody", { name: plugin.name, host: hostOf(url), url })}
      confirmLabel={t("dashboards.openUrlConfirm")}
      onConfirm={() => ipc.openExternal(url)}
      onOpenChange={(open) => { if (!open) setUrl(null); }} />}
  </div>;
}
