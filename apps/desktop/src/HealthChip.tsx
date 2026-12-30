import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { ipc, type Environment, type Health, type HealthCheckResult, type Plugin } from "./ipc";
import { covers } from "./pluginHost";
import { Icon } from "./Icon";
import { useTranslation } from "react-i18next";
import { formatDateTime } from "./i18n/format";
import { formatAppError, normalizeAppError, type AppError } from "./appError";
import { protocolLabels } from "./EnvironmentForm";
import { StatusDot } from "./ui";

/** `run`: the check in progress, if any. `checks`: plugin checks, kept apart from the connection's result since they also
 * arrive on their own (a plugin's page, the slow poll). `at` 0: the connection itself was never checked. */
type Entry = { report?: Health; error?: AppError; checks?: HealthCheckResult[]; at: number; run?: number; arrived?: HealthCheckResult[] };
const FRESH_MS = 60_000;
const statusKeys = { ok: "health.connected", unreachable: "health.offline", auth_failed: "health.credentialRejected" } as const;
const networkKeys = { timeout: "health.network.timeoutLabel", dns: "health.network.dnsLabel", tls: "health.network.tlsLabel", refused: "health.network.refusedLabel", unreachable: "health.network.unreachableLabel", reset: "health.network.resetLabel", network: "health.network.networkLabel" } as const;
const networkHelpKeys = { timeout: "health.network.timeout", dns: "health.network.dns", tls: "health.network.tls", refused: "health.network.refused", unreachable: "health.network.unreachable", reset: "health.network.reset", network: "health.network.network" } as const;
type HealthKey = typeof statusKeys[keyof typeof statusKeys] | "health.checking" | "health.notChecked" | "health.needsSignIn" | "health.httpStatus" | typeof networkKeys[keyof typeof networkKeys] | typeof networkHelpKeys[keyof typeof networkHelpKeys] | "health.offline";

/** Share health results between list and detail by environment and connection. */
const cache = new Map<string, Entry>();
const listeners = new Set<() => void>();
const keyOf = (env: Environment) => `${env.id}|${env.url}|${env.database}|${env.login}|${env.protocol}|${env.needs_sign_in ? "1" : "0"}|${env.credential_expires_at ?? ""}`;
const notify = () => listeners.forEach((l) => l());
let runs = 0;
const sameCheck = (a: HealthCheckResult, b: HealthCheckResult) => a.plugin_id === b.plugin_id && a.check_id === b.check_id;
/** `next` over `previous`, one result per check. */
const mergeChecks = (previous: HealthCheckResult[] = [], next: HealthCheckResult[] = []) => [...previous.filter((check) => !next.some((other) => sameCheck(check, other))), ...next];
const hasProblem = (entry: Entry) => entry.run === undefined && (checksHaveIssue(entry.checks) || (entry.report ? entry.report.status !== "ok" : !!entry.error));

/** The last check failed: Odoo unreachable, credential rejected, a plugin health check warned/errored, or the check itself errored. */
function checksHaveIssue(checks?: HealthCheckResult[]): boolean {
  return !!checks?.some((c) => c.status === "warn" || c.status === "error");
}

function worstCheckStatus(checks?: HealthCheckResult[]): "error" | "warn" | "ok" {
  if (checks?.some((c) => c.status === "error")) return "error";
  if (checks?.some((c) => c.status === "warn")) return "warn";
  return "ok";
}

export function hasConnectionProblem(env: Environment): boolean {
  if (env.needs_sign_in) return true;
  const entry = cache.get(keyOf(env));
  return !!entry && hasProblem(entry);
}

/** Re-render when the number of connection problems changes (lists filtered by connection state), not on every result:
 * hundreds of environments report one by one and each would re-filter the whole list. */
export function useHealthChanges(): number {
  return useSyncExternalStore((listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; }, problemCount);
}
function problemCount(): number {
  let count = 0;
  for (const entry of cache.values()) if (hasProblem(entry)) count++;
  return count;
}

export type PluginHealthSummary = Record<string, { warn: number; error: number }>;
let lastSummaryKey = "";
let lastSummaryValue: PluginHealthSummary = {};
function pluginHealthSummarySnapshot(): PluginHealthSummary {
  const next: PluginHealthSummary = {};
  for (const entry of cache.values()) {
    for (const check of entry.checks ?? []) {
      if (check.status === "ok") continue;
      const bucket = (next[check.plugin_id] ??= { warn: 0, error: 0 });
      if (check.status === "error") bucket.error += 1;
      else bucket.warn += 1;
    }
  }
  const key = JSON.stringify(next);
  if (key !== lastSummaryKey) {
    lastSummaryKey = key;
    lastSummaryValue = next;
  }
  return lastSummaryValue;
}

/** Live per-plugin counts of warning/error health checks across cached environments, for the status bar. */
export function usePluginHealthSummary(): PluginHealthSummary {
  return useSyncExternalStore(
    (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    pluginHealthSummarySnapshot,
  );
}

/** Merge plugin checks that arrived outside a connection check: reported by a page, or polled. One in progress keeps them. */
function applyChecks(key: string, results: HealthCheckResult[]) {
  const entry = cache.get(key) ?? { at: 0 };
  cache.set(key, { ...entry, checks: mergeChecks(entry.checks, results), ...(entry.run !== undefined ? { arrived: mergeChecks(entry.arrived, results) } : {}) });
}
export function applyPluginHealthCheck(environmentId: string, result: HealthCheckResult) {
  const keys = [...cache.keys()].filter((key) => key.startsWith(`${environmentId}|`));
  keys.forEach((key) => applyChecks(key, [result]));
  if (keys.length) notify();
}
export function applyPolledChecks(env: Environment, results: HealthCheckResult[]) {
  if (!results.length) return;
  applyChecks(keyOf(env), results);
  notify();
}

/** Drop what no longer applies: removed or changed environments, and checks of plugins turned off, removed or moved elsewhere. */
export function pruneHealth(envs: Environment[], plugins: Plugin[]) {
  const current = new Map(envs.map((env) => [keyOf(env), env]));
  let changed = false;
  for (const [key, entry] of cache) {
    const env = current.get(key);
    if (!env) { cache.delete(key); changed = true; continue; }
    const declared = (check: HealthCheckResult) => plugins.some((plugin) => plugin.id === check.plugin_id && covers(plugin, env.id) && plugin.health_checks?.some((item) => item.id === check.check_id));
    const checks = entry.checks?.filter(declared);
    if (checks?.length === entry.checks?.length) continue;
    cache.set(key, { ...entry, checks, arrived: entry.arrived?.filter(declared) });
    changed = true;
  }
  if (changed) notify();
}

/** Invalidate health results after connection changes. */
export function forgetHealth(environmentId: string) {
  for (const key of cache.keys()) if (key.startsWith(`${environmentId}|`)) cache.delete(key);
  notify();
}

export async function checkHealth(env: Environment) {
  const key = keyOf(env);
  const previous = cache.get(key);
  if (previous?.run !== undefined) return;
  // By number, not by entry: a plugin's check replaces the entry while this one is in progress.
  const run = ++runs;
  cache.set(key, { ...(previous ?? { at: 0 }), run });
  notify();
  let report: Health | undefined;
  let error: AppError | undefined;
  try { report = await ipc.check(env.id); } catch (reason) { error = normalizeAppError(reason); }
  const entry = cache.get(key);
  if (entry?.run !== run) return;
  cache.set(key, { report, error, checks: report ? mergeChecks(report.checks, entry.arrived) : entry.checks, at: Date.now() });
  notify();
}

/** Whether checking on its own is fine. Without a key or a flow it was just imported: a check would send the global
 * headers to a server nobody has confirmed yet, so it takes a click. */
export const autoCheck = (env: Environment) => !env.needs_sign_in && (env.has_secret || !!env.credential_provider);

/** With `auto`, check health unless a recent result exists. */
export function useHealth(env: Environment, auto: boolean) {
  const key = keyOf(env);
  const [entry, setEntry] = useState(() => cache.get(key));
  useEffect(() => {
    const update = () => setEntry(cache.get(key));
    listeners.add(update);
    update();
    return () => { listeners.delete(update); };
  }, [key]);
  useEffect(() => {
    if (!auto || !autoCheck(env)) return;
    const cached = cache.get(key);
    if (!cached || (cached.run === undefined && Date.now() - cached.at > FRESH_MS)) void checkHealth(env);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, auto, entry]);
  return entry;
}

/** Show latency on success or an error code on failure; `title` has full status. */
function describe(entry: Entry | undefined, auto: boolean, t: (key: HealthKey, options?: { status: number }) => string) {
  const report = entry?.report;
  const checking = entry?.run !== undefined && !report && !entry.error;
  const checks = entry?.checks ?? [];
  const worstCheck = worstCheckStatus(checks);
  // Nothing about the connection yet: about to be checked, or waiting for a click.
  const unknown = !report && !entry?.error;
  const tone = report && report.status !== "ok" ? "danger"
    : worstCheck === "error" ? "danger" : worstCheck === "warn" ? "warn" : unknown ? "neutral" : report ? "ok" : "warn";
  const title = checking || (unknown && auto) ? t("health.checking") : report ? t(statusKeys[report.status]) : t("health.notChecked");
  let label = title;
  let detail = "";
  let help = "";
  if (report?.status === "ok") {
    label = `${report.latency_ms} ms`;
    detail = report.server_version ? `Odoo ${report.server_version}` : "";
  } else if (report?.status === "unreachable") {
    const code = report.network_error as keyof typeof networkKeys | undefined;
    label = report.http_status ? `HTTP ${report.http_status}` : code && code in networkKeys ? t(networkKeys[code]) : t("health.offline");
    help = report.http_status ? t("health.httpStatus", { status: report.http_status }) : code && code in networkHelpKeys ? t(networkHelpKeys[code]) : "";
  }
  return { report, checking, tone, title, label, detail, help, checks, worstCheck };
}

/** Why the last check failed, empty when it did not. */
function errorText(entry: Entry | undefined) {
  const report = entry?.report;
  if (report?.status === "ok") return "";
  return report?.error_code
    ? formatAppError({ code: report.error_code, params: report.error_params ?? undefined, detail: report.error ?? undefined })
    : report?.error ?? (entry?.error ? formatAppError(entry.error) : "");
}

/** Compact environment health indicator; checks lazily once scrolled near the viewport. */
export function HealthDot({ env }: { env: Environment }) {
  const { t } = useTranslation();
  const ref = useRef<HTMLSpanElement>(null);
  const [seen, setSeen] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    if (seen || !ref.current || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      (entries) => { if (entries.some((e) => e.isIntersecting)) { setSeen(true); observer.disconnect(); } },
      { rootMargin: "120px" },
    );
    observer.observe(ref.current);
    return () => observer.disconnect();
  }, [seen]);
  const entry = useHealth(env, seen);
  const described = describe(entry, autoCheck(env), t);
  const tone = env.needs_sign_in ? "warn" : described.tone;
  const title = env.needs_sign_in ? t("health.needsSignIn") : described.title;
  const label = env.needs_sign_in ? t("health.needsSignIn") : described.label;
  const detail = env.needs_sign_in ? "" : described.detail;
  const checkLines = env.needs_sign_in ? [] : described.checks
    .filter((c) => c.status !== "ok")
    .map((c) => `${c.plugin_name} · ${c.label}: ${t(`health.checkStatus.${c.status}`)}${c.detail ? ` (${c.detail})` : ""}`);
  return <span ref={ref} className={`size-[7px] ml-auto flex-none rounded-full tone-${tone} ${tone === "neutral" ? "bg-line-strong" : "bg-tone"}${entry?.run !== undefined ? " pulse animate-pulse" : ""}`} data-tip={[title, [label !== title ? label : "", detail].filter(Boolean).join(" · "), ...checkLines, errorText(entry)].filter(Boolean).join("\n")} aria-label={[t("health.connectionLabel", { title, label }), checkLines.length ? t("health.checkIssues", { count: checkLines.length }) : ""].filter(Boolean).join(", ")} />;
}

export function HealthChip({ env }: { env: Environment }) {
  const { t } = useTranslation();
  const entry = useHealth(env, true);
  const described = describe(entry, autoCheck(env), t);
  const report = described.report;
  const tone = env.needs_sign_in ? "warn" : described.tone;
  const title = env.needs_sign_in ? t("health.needsSignIn") : described.title;
  const label = env.needs_sign_in ? t("health.needsSignIn") : described.label;
  const detail = env.needs_sign_in ? "" : described.detail;
  const help = env.needs_sign_in ? "" : described.help;
  const checks = env.needs_sign_in ? [] : described.checks;
  const issueCount = checks.filter((c) => c.status !== "ok").length;
  const checking = entry?.run !== undefined;
  const error = errorText(entry);
  const when = entry?.at ? formatDateTime(new Date(entry.at), { hour: "2-digit", minute: "2-digit", second: "2-digit" }) : "";

  return <button type="button" className={`tone-${tone} relative inline-flex items-center gap-1.5 h-6 px-[9px] flex-none border border-tone/35 rounded-full bg-tone-soft text-tone text-xs font-medium whitespace-nowrap cursor-pointer enabled:hover:border-tone disabled:cursor-progress`} disabled={checking} aria-describedby={`health-tip-${env.id}`} aria-label={t("health.stateLabel", { title, label, detail: detail ? `, ${detail}` : "", retry: t("health.retry") })} onClick={() => void checkHealth(env)}>
    {checking ? <Icon name="refresh" className="animate-spin size-3" /> : <StatusDot kind="small" />}
    <span>{label}</span>
    {detail && <span className="pl-1.5 border-l border-tone/35 text-fg-3 font-mono font-normal">{detail}</span>}
    {issueCount > 0 && <span className="pl-1.5 border-l border-tone/35 font-medium">{t("health.checkIssues", { count: issueCount })}</span>}
    <span className="tooltip end" role="tooltip" id={`health-tip-${env.id}`}>
      <strong>{title}</strong>
      {(label !== title || detail) && <span className="font-mono text-fg">{[label !== title ? label : "", detail].filter(Boolean).join(" · ")}</span>}
      {report?.protocol && protocolLabels[report.protocol] && <span>{t(protocolLabels[report.protocol] as "environmentForm.protocols.auto")}</span>}
      {help && <span>{help}</span>}
      {checks.length > 0 && <span className="grid gap-0.5 pt-1 mt-0.5 border-t border-line">
        <strong className="text-2xs uppercase tracking-[.04em] text-fg-3">{t("health.checks")}</strong>
        {checks.map((c) => <span key={`${c.plugin_id}:${c.check_id}`} className="text-xs text-fg-2">
          {c.plugin_name} · {c.label}: <strong>{t(`health.checkStatus.${c.status}`)}</strong>{c.detail ? ` (${c.detail})` : ""}
        </span>)}
      </span>}
      {error && <span className="font-mono text-fg-3 text-2xs wrap-anywhere">{error}</span>}
      {when && <span className="text-fg-3">{t("health.checkedAt", { time: when })}</span>}
    </span>
  </button>;
}
