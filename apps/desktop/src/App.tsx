import { checkHealth, forgetHealth, pruneHealth } from "./HealthChip";
import { usePluginHealthPolling } from "./usePluginHealthPolling";
import { useSignIns } from "./useSignIns";
import { lazy, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ComponentProps, type ComponentType, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ipc, type AgentRequest, type BatchSignInProgress, type Client, type Corrections, type Dashboard, type Environment, type EnvironmentSourceDiff, type Pending, type Plugin, type ResolvedPluginLink, type TerminalViewDraft, type ServiceStatus } from "./ipc";
import BatchSignInDialog, { type BatchSignInState } from "./BatchSignInDialog";
import EnvironmentSourceDialog from "./EnvironmentSourceDialog";
import { resolveCredentialFlow } from "./EnvironmentForm";
import { applyTheme, resolveTheme, type SavedTheme } from "./themes";
import { ConfirmDialog } from "./ConfirmDialog";
import { flushShellSessions } from "./shellFlush";
import CommandPalette from "./CommandPalette";
import UnlockScreen from "./UnlockScreen";
import EnvironmentsPage from "./EnvironmentsPage";
import type { FormDraft } from "./EnvironmentForm";
import { CallDetails, withCorrections } from "./ApprovalDetails";
import { PageLoadBoundary } from "./PageLoadBoundary";
import { WindowTitleBar } from "./WindowTitleBar";
import { TooltipLayer } from "./TooltipLayer";
import { Icon, isIconName } from "./Icon";
import type { PluginContext, ToolResult } from "./PluginPage";
import { useDiscardConfirm } from "./unsaved";
import { PluginRecordActions, covers, setPendingApprovals, type PluginRecordAction, type PluginRecordLink } from "./pluginHost";
import { recordIds } from "./ApprovalDetails";
import { Banner, Button, Chip, IconButton, Props, appWindow, field, toast, method, methodTone } from "./ui";
import Sidebar, { PAGE_ORDER, pages, pluginPage, type Page } from "./Sidebar";
import ServiceStatusBar from "./ServiceStatus";
import DesktopNotices from "./DesktopNotices";
import { useTranslation } from "react-i18next";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { discardRestoredWindowState, hasWindowState, storedTheme, useWindowState, usePreventUnload, useWindowLifecycle, type Theme } from "./windowState";
import { modalOpen } from "./modal";
import { PageVisibleProvider, useStable } from "./pageVisibility";

// Secondary pages load on first visit; Environments, the default page, stays in the main chunk.
/** A lazy page whose chunk may be prefetched: once loaded, new mounts render it at once instead of suspending
    (a fallback that shows even for a moment holds the page back for React's 300 ms reveal throttle). */
function lazyPage<P extends object>(load: () => Promise<{ default: ComponentType<P> }>) {
  const Lazy = lazy(load);
  let ready: ComponentType<P> | undefined;
  const prefetch = () => load().then((module) => { ready = module.default; }, () => undefined);
  // Chosen at mount: swapping the component type later would remount a visible page.
  const Page = (props: P) => { const [Component] = useState<ComponentType<P>>(() => ready ?? Lazy); return <Component {...props as P & object} />; };
  return Object.assign(Page, { prefetch });
}
const SettingsPage = lazyPage(() => import("./SettingsPage"));
const ApprovalsPage = lazyPage(() => import("./ApprovalsPage"));
const McpLocalPage = lazyPage(() => import("./McpLocalPage"));
const ActivityPage = lazyPage(() => import("./ActivityPage"));
const ShellPage = lazyPage(() => import("./ShellPage"));
const ViewsPage = lazyPage(() => import("./ViewsPage"));
const PluginPage = lazyPage(() => import("./PluginPage"));
/** A built-in page, or a turned-on plugin's. */
type AppPage = Page | ReturnType<typeof pluginPage>;
// Not Views: its chunk (dashboards) is the biggest, and most sessions never open it.
const lazyPages = [SettingsPage, ApprovalsPage, McpLocalPage, ActivityPage, ShellPage];

const BACKGROUND: PluginContext = { background: true };

/** Keep the previous value when a refresh brings nothing new, so unchanged data re-renders nothing. */
const keep = <T,>(shown: T, next: T) => JSON.stringify(shown) === JSON.stringify(next) ? shown : next;

function initialPage(): Page {
  try {
    const stored = localStorage.getItem("odx.page") as Page | "clients" | null;
    if (stored === "clients") return "mcp";
    if (stored && PAGE_ORDER.includes(stored)) return stored;
  } catch { /* Preferences are optional when storage is unavailable. */ }
  return "environments";
}

const lightQuery = () => window.matchMedia?.("(prefers-color-scheme: light)");

export default function App() {
  const { t, i18n } = useTranslation();
  const [theme, setTheme] = useState<Theme>(storedTheme);
  const [systemLight, setSystemLight] = useState(() => !!lightQuery()?.matches);
  // "System" follows the OS live.
  useEffect(() => {
    const query = lightQuery();
    if (!query) return;
    const change = () => setSystemLight(query.matches);
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, []);
  // Saved themes and plugins live in the vault: null until it answers (the theme then comes from the last one applied).
  const [savedThemes, setSavedThemes] = useState<SavedTheme[] | null>(null);
  const [plugins, setPlugins] = useState<Plugin[] | null>(null);
  const active = resolveTheme(theme, savedThemes, systemLight);
  const shown = active.base;
  const [status, setStatus] = useState("loading");
  const [error, setError] = useState<ErrorState>("");
  const [envs, setEnvs] = useState<Environment[]>([]);
  const [page, setPage] = useState<AppPage>(initialPage);
  const [shellVisited, setShellVisited] = useState(() => initialPage() === "shell" || hasWindowState("shell.tabs"));

  useEffect(() => { if (page === "shell") setShellVisited(true); }, [page]);
  // Pages stay mounted once visited (hidden when inactive) so their data, scroll and filters survive a switch.
  const visited = useRef(new Set<AppPage>());
  // Locking unmounts the pages, so the next unlock starts from the page on screen only.
  if (status === "unlocked") visited.current.add(page); else visited.current.clear();
  // Download and parse the page chunks when idle, so a first visit does not wait for them.
  useEffect(() => {
    if (status !== "unlocked") return;
    const load = () => lazyPages.forEach((page) => void page.prefetch());
    if (typeof requestIdleCallback === "function") {
      const id = requestIdleCallback(load, { timeout: 3000 });
      return () => cancelIdleCallback(id);
    }
    const id = window.setTimeout(load, 500);
    return () => window.clearTimeout(id);
  }, [status]);

  // Remember the last page on this device.
  useEffect(() => { try { localStorage.setItem("odx.page", page); } catch { /* Preferencia opcional. */ } }, [page]);

  // Ctrl+1…6 follows sidebar order.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return;
      // Not behind the palette or a confirmation.
      if (modalOpen()) return;
      const target = PAGE_ORDER[Number(event.key) - 1];
      if (!target) return;
      event.preventDefault();
      setPage(target);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const [pending, setPending] = useState<Pending[]>([]);
  const [viewAlerts, setViewAlerts] = useState(0);
  // Loaded once per views-changed and handed to the Views page, which would otherwise fetch the same list.
  const [dashboardList, setDashboardList] = useState<Dashboard[] | null>(null);
  const [dashboardFocus, setDashboardFocus] = useState<string | null>(null);
  const [clients, setClients] = useState<Client[]>([]);
  const [services, setServices] = useState<ServiceStatus | null>(null);
  const [refreshKey, setRefreshKey] = useState(0);
  const [approvalFilter, setApprovalFilter] = useWindowState("app.approvalFilter", "");
  // Environment to show when Environments opens from elsewhere (an approval).
  const [environmentFocus, setEnvironmentFocus] = useState<string | null>(null);
  const [openWritesSignal, setOpenWritesSignal] = useState(0);
  // Activity opened from an environment's recent activity starts filtered to it.
  const [activityEnv, setActivityEnv] = useState<string | null>(null);
  // Leaving Activity drops that filter, so the sidebar opens it unfiltered next time.
  useEffect(() => { if (page !== "activity") setActivityEnv(null); }, [page]);
  // Cleared once shown, so asking again for the same environment selects it again.
  useEffect(() => { if (page === "environments") setEnvironmentFocus(null); }, [page, environmentFocus]);
  // Not cleared on arrival like environmentFocus: Approvals loads lazily and would mount after the reset.
  const [approvalFocus, setApprovalFocus] = useState<string | null>(null);
  // Approvals stays mounted, so the focus must change again for the next notification to select its request.
  useEffect(() => { if (page !== "approvals") setApprovalFocus(null); }, [page]);

  // Tray and notifications are drawn by Rust; keep them in the window's language.
  // Tray and notification texts the desktop shell shows itself; it fills in the {…} parts.
  useEffect(() => {
    const texts = { open: t("desktop.open"), lock: t("desktop.lock"), quit: t("desktop.quit"),
      terminal: t("desktop.terminal"), views: t("desktop.views"), approvals: t("desktop.approvals"),
      closeOpenWrites: t("desktop.closeOpenWrites"), locked: t("desktop.locked"),
      openWritesOne: t("desktop.openWritesOne"), openWritesOther: t("desktop.openWritesOther", { n: "{n}" }),
      aClient: t("desktop.aClient"),
      pendingApproval: t("desktop.pendingApproval"), pendingApprovals: t("desktop.pendingApprovals"),
      request: t("desktop.request", { who: "{who}", method: "{method}", model: "{model}", environment: "{environment}" }),
      moreOne: t("desktop.moreOne"), moreOther: t("desktop.moreOther", { n: "{n}" }),
      viewResults: t("desktop.viewResults", { environment: "{environment}", count: "{count}" }), backupFailed: t("desktop.backupFailed") };
    void invoke("desktop_set_texts", { texts }).catch(() => undefined);
  }, [i18n.resolvedLanguage, t]);

  // Keep the native OS window title aligned with the active workspace page.
  const enabledPlugins = useMemo(() => (plugins ?? []).filter((plugin) => plugin.enabled), [plugins]);
  const pagePlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.placements.includes("page")), [enabledPlugins]);
  const envPlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.placements.includes("environment")), [enabledPlugins]);
  const tabPlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.placements.includes("environment_tab")), [enabledPlugins]);
  const approvalPlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.placements.includes("approval")), [enabledPlugins]);
  const statusPlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.placements.includes("status")), [enabledPlugins]);
  const tablePlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.placements.includes("table_view")), [enabledPlugins]);
  const credentialPlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.permissions.includes("credentials") && (plugin.credential_flows?.length ?? 0) > 0), [enabledPlugins]);
  const sourcePlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.permissions.includes("environment_sources") && (plugin.environment_sources?.length ?? 0) > 0), [enabledPlugins]);
  const factPlugins = useMemo(() => enabledPlugins.filter((plugin) => (plugin.environment_facts?.length ?? 0) > 0), [enabledPlugins]);
  const linkPlugins = useMemo(() => enabledPlugins.filter((plugin) => (plugin.links?.length ?? 0) > 0), [enabledPlugins]);
  useEffect(() => setPendingApprovals(pending), [pending]);
  const enabledRef = useRef(enabledPlugins);
  enabledRef.current = enabledPlugins;
  // Plugin tools run hidden, one frame per run, for a Terminal command or an agent's plugin_run.
  const [toolRuns, setToolRuns] = useState<{ run: number; plugin: Plugin; name: string; input: unknown }[]>([]);
  const toolSeq = useRef(0);
  const toolDone = useRef(new Map<number, (result: ToolResult) => void>());
  const finishTool = useCallback((run: number, result: ToolResult) => {
    const done = toolDone.current.get(run);
    toolDone.current.delete(run);
    done?.(result);
    setToolRuns((current) => current.filter((item) => item.run !== run));
  }, []);
  const startTool = useCallback((pluginId: string, name: string, input: unknown, done: (result: ToolResult) => void) => {
    const plugin = enabledRef.current.find((item) => item.id === pluginId && item.tools?.some((tool) => tool.name === name));
    if (!plugin) return done({ ok: false, error: "the plugin is turned off or has no such tool" });
    const run = ++toolSeq.current;
    toolDone.current.set(run, done);
    setToolRuns((current) => [...current, { run, plugin, name, input }]);
    setTimeout(() => finishTool(run, { ok: false, error: "the plugin did not answer within 170 s" }), 170_000);
  }, [finishTool]);
  // Plugins with a page to open: placed as one, or reached from an action.
  const pagedPlugins = useMemo(() => enabledPlugins.filter((plugin) => plugin.actions.length > 0 || plugin.placements.some((place) => place === "page" || place === "environment")), [enabledPlugins]);
  // What each plugin page was last opened for (an environment, a table action, a command).
  const [pluginContext, setPluginContext] = useState<Record<string, PluginContext>>({});
  const pluginId = page.startsWith("plugin:") ? page.slice("plugin:".length) : null;
  const currentPlugin = pluginId ? enabledPlugins.find((plugin) => plugin.id === pluginId) : undefined;
  useEffect(() => {
    const pageTitle = status !== "unlocked" ? "" : pluginId ? currentPlugin?.name ?? "" : t(pages[page as Page].title);
    const next = pageTitle ? `Odx — ${pageTitle}` : "Odx";
    void Promise.resolve().then(() => getCurrentWindow().setTitle?.(next)).catch(() => undefined);
  }, [page, status, i18n.resolvedLanguage, t, pluginId, currentPlugin?.name]);
  // A plugin turned off or deleted takes its page with it.
  useEffect(() => { if (pluginId && plugins !== null && !currentPlugin) setPage("environments"); }, [pluginId, plugins, currentPlugin]);

  // A clicked approval notification opens that request, also when it recreated the window.
  useEffect(() => {
    const take = () => void invoke<string | null>("desktop_take_approval").then((id) => {
      if (!id) return;
      setApprovalFocus(id);
      setPage("approvals");
    }).catch(() => undefined);
    take();
    const stop = listen("desktop-open-approval", take);
    return () => { void stop.then((unlisten) => unlisten(), () => undefined); };
  }, []);

  // Tray quick-jump items and view-alert notifications navigate straight to the target page.
  useEffect(() => {
    const apply = (target: string | null | undefined) => {
      if (target && (PAGE_ORDER as readonly string[]).includes(target)) setPage(target as Page);
      else if (target?.startsWith("plugin:")) setPage(pluginPage(target.slice("plugin:".length)));
    };
    const take = () => void invoke<string | null>("desktop_take_page").then(apply).catch(() => undefined);
    take();
    const stopPage = listen<string>("desktop-open-page", (event) => apply(event.payload));
    const stopEnvs = listen("environments-changed", () => void refresh());
    const loadViewAlerts = () => void Promise.resolve().then(() => ipc.dashboards()).then((list) => {
      if (!Array.isArray(list)) return;
      setDashboardList(list);
      setViewAlerts(list.filter((v) => v.schedule?.enabled && v.schedule.last_runs.some((r) => r.triggered || r.error)).length);
    }).catch(() => undefined);
    loadViewAlerts();
    const stopViews = listen("views-changed", loadViewAlerts);
    return () => {
      void stopPage.then((unlisten) => unlisten(), () => undefined);
      void stopEnvs.then((unlisten) => unlisten(), () => undefined);
      void stopViews.then((unlisten) => unlisten(), () => undefined);
    };
  }, []);
  // MCP agents' Terminal requests: taken on each notice and when the window (re)loads; the Terminal mounts to run them.
  const [agentRequests, setAgentRequests] = useState<AgentRequest[]>([]);
  useEffect(() => {
    if (status !== "unlocked") return;
    const take = () => void Promise.resolve().then(() => ipc.agentTake()).then((all) => {
      for (const request of all) if (request.kind === "plugintool") {
        startTool(request.plugin, request.tool, request.input, (result) => void ipc.agentReply(request.id, result.ok ? result.value : undefined, result.ok ? undefined : result.error).catch(() => undefined));
      }
      const requests = all.filter((request) => request.kind !== "plugintool");
      if (!requests.length) return;
      setShellVisited(true);
      if (requests.some((request) => request.kind === "show" || request.kind === "table")) setPage("shell");
      setAgentRequests((current) => [...current, ...requests]);
    }).catch(() => undefined);
    take();
    const stop = listen("agent-request", take);
    return () => { void stop.then((unlisten) => unlisten(), () => undefined); };
  }, [status]);
  const agentHandled = useCallback((id: number) => setAgentRequests((current) => current.filter((request) => request.id !== id)), []);
  const [paletteOpen, setPaletteOpen] = useState(false);
  // Resolved environment-level plugin links, keyed by environment id (refreshed when plugins, environments or the palette change).
  const [environmentLinks, setEnvironmentLinks] = useState<Record<string, ResolvedPluginLink[]>>({});
  const linksSignature = useMemo(() => `${enabledPlugins.map((plugin) => `${plugin.id}:${plugin.updated_at}:${plugin.enabled}`).join(",")}|${envs.map((env) => `${env.id}:${env.name}:${env.database}`).join(",")}`, [enabledPlugins, envs]);
  useEffect(() => {
    if (status !== "unlocked") { setEnvironmentLinks({}); return; }
    let live = true;
    void Promise.resolve().then(() => ipc.pluginLinksResolveAll()).then((map) => {
      if (live && map && typeof map === "object") setEnvironmentLinks(map);
    }, () => undefined);
    return () => { live = false; };
  }, [status, linksSignature, paletteOpen]);
  const [shellTarget, setShellTarget] = useState<{ env: string; command?: string } | null>(null);
  const [viewDraft, setViewDraft] = useState<TerminalViewDraft | null>(null);
  const [decision, setDecision] = useState<{ approvals: Pending[]; approve: boolean; corrections?: Corrections } | null>(null);
  const [batchReason, setBatchReason] = useState("");
  const batchReasonInput = useRef<HTMLInputElement>(null);
  const [notice, setNotice] = useState<{ text: string; activity: boolean } | null>(null);
  const [deciding, setDeciding] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [creatingEnvironment, setCreatingEnvironment] = useState(false);
  const environmentDraft = useRef<FormDraft | null>(null);
  const { leave, dialog: discardDialog } = useDiscardConfirm();
  // The draft (secret included) lives only while the form is open: cancel, save and lock drop it.
  useEffect(() => { if (!creatingEnvironment) environmentDraft.current = null; }, [creatingEnvironment]);
  const [modeDecision, setModeDecision] = useState<{ environment: Environment; mode: "temporary" | "permanent" } | null>(null);
  const [minutes, setMinutes] = useState("60");
  const [batchSignIn, setBatchSignIn] = useState<BatchSignInState | null>(null);
  const [sourceDiff, setSourceDiff] = useState<EnvironmentSourceDiff | null>(null);
  // An open one is never replaced: the user would apply rows they did not review. Read from a ref, two may arrive in one tick.
  const openDiff = useRef<EnvironmentSourceDiff | null>(null);
  const openSourceDiff = useStable((diff: EnvironmentSourceDiff) => {
    if (openDiff.current) return false;
    openDiff.current = diff;
    setSourceDiff(diff);
    return true;
  });
  const closeSourceDiff = useStable(() => { openDiff.current = null; setSourceDiff(null); });
  useEffect(() => { if (status !== "unlocked") closeSourceDiff(); }, [status, closeSourceDiff]);
  const syncEnvironmentSource = useStable((pluginId: string, sourceId: string) => {
    setBusy(true);
    setError("");
    void ipc.fetchEnvironmentSource(pluginId, sourceId).then(
      (diff) => { if (!openSourceDiff(diff)) setError(t("environments.sources.busy")); },
      (reason) => setError(normalizeAppError(reason)),
    ).finally(() => setBusy(false));
  });
  useEffect(() => {
    if (status !== "unlocked") { setBatchSignIn(null); return; }
    const stop = listen<BatchSignInProgress>("credential-batch-progress", ({ payload }) => {
      setBatchSignIn((cur) => cur && cur.running ? { ...cur, progress: payload } : cur);
    });
    return () => { void stop.then((unlisten) => unlisten(), () => undefined); };
  }, [status]);
  const startBatchSignIn = useStable((ids: string[]) => {
    if (!ids.length) return;
    setBatchSignIn({ running: true, cancelling: false, progress: null, report: null, error: "" });
    void ipc.signInEnvironmentsBatch(ids).then(
      async (report) => {
        for (const item of report.items) {
          if (item.status === "succeeded") forgetHealth(item.environment_id);
        }
        // As just read: a sign-in changes the environment, and the state from before would check the old one.
        const latestEnvs = await refresh().catch(() => undefined) ?? envsRef.current;
        for (const item of report.items) {
          if (item.status === "succeeded") {
            const env = latestEnvs.find((e) => e.id === item.environment_id);
            if (env) void checkHealth(env);
          }
        }
        setBatchSignIn({ running: false, cancelling: false, progress: null, report, error: "" });
      },
      (reason) => {
        setBatchSignIn({ running: false, cancelling: false, progress: null, report: null, error: normalizeAppError(reason) });
      },
    );
  });
  const cancelBatchSignIn = useStable(() => {
    setBatchSignIn((cur) => cur && cur.running ? { ...cur, cancelling: true } : cur);
    void ipc.cancelBatchSignIn().catch(() => undefined);
  });
  const { signIns, signIn, cancelSignIn, dismissSignIn } = useSignIns(() => refresh(), status === "unlocked");
  usePluginHealthPolling(envs, enabledPlugins, status === "unlocked");
  useEffect(() => { if (status === "unlocked" && plugins !== null) pruneHealth(envs, enabledPlugins); }, [status, plugins, envs, enabledPlugins]);
  useWindowLifecycle((error) => setError(normalizeAppError(error)));
  usePreventUnload(status === "loading" || busy || deciding.size > 0 || creatingEnvironment || decision !== null || modeDecision !== null || !!batchSignIn?.running || Object.values(signIns).some((item) => item.running));

  // Before paint, so the first frame already uses the stored theme. Built-in themes are constants; saved ones change with rev.
  // active is rebuilt each render: its id, rev and base say when it really changed.
  useLayoutEffect(() => applyTheme(active), [active.id, active.rev, active.base]);
  const loadExtensions = useStable(() => void Promise.resolve().then(() => Promise.all([ipc.themes(), ipc.plugins()])).then(([themes, list]) => {
    if (Array.isArray(themes)) setSavedThemes(themes);
    if (Array.isArray(list)) setPlugins(list);
  }).catch(() => undefined));
  useEffect(() => {
    if (status !== "unlocked") { setPlugins(null); return; }
    loadExtensions();
    const stop = listen("extensions-changed", loadExtensions);
    return () => { void stop.then((unlisten) => unlisten(), () => undefined); };
  }, [status, loadExtensions]);
  // An agent's theme_apply; the theme may have been saved a moment ago, so the list is read again.
  useEffect(() => {
    const stop = listen<string>("theme-apply", (event) => {
      if (typeof event.payload !== "string") return;
      setTheme(event.payload);
      loadExtensions();
    });
    return () => { void stop.then((unlisten) => unlisten(), () => undefined); };
  }, [loadExtensions]);
  useEffect(() => { try { localStorage.setItem("odx.theme", theme); } catch { /* Preferencia opcional. */ } }, [theme]);

  // Refreshes overlap (poll, actions, deadlines); only the latest may apply, or an old "unlocked" result could undo a lock.
  const refreshes = useRef(0);
  /** Resolves to the environments it read, also when a later refresh is the one that applies. */
  async function refresh(): Promise<Environment[] | undefined> {
    const current = ++refreshes.current;
    const next = await ipc.status();
    let read: Environment[] | undefined;
    if (next === "unlocked") {
      const [environments, approvals, clientList, serviceStatus] = await Promise.all([ipc.environments(), ipc.approvals(), ipc.clients(), ipc.serviceStatus()]);
      read = environments;
      if (current !== refreshes.current) return read;
      setEnvs((shown) => keep(shown, environments));
      setPending((shown) => keep(shown, approvals));
      setClients((shown) => keep(shown, clientList));
      setServices((shown) => keep(shown, serviceStatus));
      setRefreshKey((k) => k + 1);
    } else {
      if (current !== refreshes.current) return read;
      discardRestoredWindowState();
      setEnvs([]);
      setPending([]);
      setClients([]);
      setDecision(null);
      setPaletteOpen(false);
      setCreatingEnvironment(false);
      setOpenWritesSignal(0);
      setModeDecision(null);
      setDashboardFocus(null);
      // MCP listens while locked and rejects requests until unlock.
      const serviceStatus = await ipc.serviceStatus().catch(() => null);
      if (current !== refreshes.current) return read;
      setServices(serviceStatus);
    }
    setStatus(next);
    return read;
  }
  useEffect(() => { void refresh().catch((e) => setError(normalizeAppError(e))); }, []);

  // Receive new approval requests immediately.
  useEffect(() => {
    if (status !== "unlocked") return;
    const stop = listen("approvals-changed", () => {
      const current = refreshes.current;
      void ipc.approvals().then((approvals) => { if (current === refreshes.current) setPending(approvals); }).catch(() => undefined);
    });
    return () => { void stop.then((unlisten) => unlisten()); };
  }, [status]);

  // Poll for requests while unlocked.
  useEffect(() => {
    if (status !== "unlocked") return;
    const timer = window.setInterval(() => {
      if (document.hidden) return;
      const current = refreshes.current;
      // Keep the current state when nothing changed, so an idle poll re-renders nothing.
      const same = <T,>(next: T) => (shown: T) => JSON.stringify(shown) === JSON.stringify(next) ? shown : next;
      // Reflect locks triggered outside the window, including the tray.
      void ipc.status().then((vault) => vault === "unlocked" ? Promise.all([ipc.approvals(), ipc.serviceStatus()])
        .then(([approvals, serviceStatus]) => { if (current === refreshes.current) { setPending(same(approvals)); setServices(same<ServiceStatus | null>(serviceStatus)); } }) : refresh().then(() => undefined))
        .catch(() => { /* The next full refresh reports errors. */ });
    }, 6000);
    return () => window.clearInterval(timer);
  }, [status]);

  useEffect(() => {
    const deadlines = envs.filter((env) => env.write_mode === "temporary" && env.write_until)
      .map((env) => Date.parse(env.write_until!)).filter(Number.isFinite);
    if (!deadlines.length) return;
    const timer = window.setTimeout(() => { void refresh().catch((reason) => setError(normalizeAppError(reason))); },
      Math.min(2_147_483_647, Math.max(0, Math.min(...deadlines) - Date.now() + 50)));
    return () => window.clearTimeout(timer);
  }, [envs]);

  async function run(f?: () => Promise<unknown>): Promise<boolean> {
    setBusy(true);
    setError("");
    try {
      await f?.();
      await refresh();
      return true;
    } catch (e) {
      setError(normalizeAppError(e));
      return false;
    } finally {
      setBusy(false);
    }
  }

  // Pending Shell changes are saved first: once locked, the vault rejects them.
  const lock = useStable(() => void run(async () => { await flushShellSessions(); await ipc.lock(); }));
  // Locking revokes pending approvals: ask first when there are any.
  const [lockConfirm, setLockConfirm] = useState(false);
  const requestLock = useStable(() => { if (pending.length) setLockConfirm(true); else lock(); });

  /** Return the operation result and propagate its errors. Show refresh failures without losing the result. */
  async function mutate<T>(f: () => Promise<T>): Promise<T> {
    setBusy(true);
    setError("");
    try {
      const result = await f();
      await refresh().catch((reason) => setError(normalizeAppError(reason)));
      return result;
    } finally {
      setBusy(false);
    }
  }

  /** Lock only these requests while their decisions are sent; the rest of the app stays usable. */
  async function decideAll(approvals: Pending[], approve: boolean, reason?: string, corrections?: Corrections) {
    const ids = approvals.map((a) => a.id);
    setDeciding((current) => new Set([...current, ...ids]));
    setError("");
    try {
      const results = await Promise.allSettled(approvals.map((a) => approve ? corrections ? ipc.decide(a.id, true, undefined, corrections) : ipc.decide(a.id, true) : ipc.decide(a.id, false, reason)));
      const failed = results.find((r): r is PromiseRejectedResult => r.status === "rejected");
      if (failed) setError(normalizeAppError(failed.reason));
      const done = results.filter((r) => r.status === "fulfilled").length;
      if (done) setNotice({ text: t(approve ? "approvals.approvedNotice" : "approvals.rejectedNotice", { count: done }), activity: approve });
      // One refresh for the whole batch, and unlock only after it, so decided requests never look pending again.
      await refresh().catch((reason) => setError(normalizeAppError(reason)));
    } finally {
      setDeciding((current) => new Set([...current].filter((id) => !ids.includes(id))));
    }
  }
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 5000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  // Page props: stable identities, so the memoized pages re-render only when their data changes.
  type EnvProps = ComponentProps<typeof EnvironmentsPage>;
  type ApprovalProps = ComponentProps<typeof ApprovalsPage>;
  const refreshPage = useStable(async () => { await refresh(); });
  const openShellFor = useStable((env: string, command?: string) => { setShellTarget({ env, command }); setPage("shell"); });
  const openShellEnv = useStable((env: Environment) => openShellFor(env.name));
  const openActivity = useStable((env: Environment) => { setActivityEnv(env.id); setPage("activity"); });
  const onShellHandled = useCallback(() => setShellTarget(null), []);
  const onSaveAsView = useCallback((draft: TerminalViewDraft) => { setViewDraft(draft); setPage("views"); }, []);
  const onDraftConsumed = useCallback(() => setViewDraft(null), []);
  const onDashboardFocusConsumed = useCallback(() => setDashboardFocus(null), []);
  const openDashboard = useCallback((id: string) => { setDashboardFocus(id); setPage("views"); }, []);
  const onHeadersSaved = useStable(async () => { envs.forEach((e) => forgetHealth(e.id)); await refresh(); });
  const onConfigureEnvironment = useStable((draft: FormDraft) => leave(() => { environmentDraft.current = draft; setPage("environments"); setCreatingEnvironment(true); }));
  const changePassword = useStable(async (current: string, next: string) => { setBusy(true); setError(""); try { await ipc.changePassword(current, next); } finally { setBusy(false); } });
  const saveEnvironment: EnvProps["save"] = useStable((draft, tags, proxy, org) => mutate(async () => {
    const created = await ipc.saveEnvironment(draft);
    setCreatingEnvironment(false);
    // The environment already exists; report a tag, proxy or organization failure without reopening the form.
    if (tags.length) await ipc.setTags(created.id, tags).catch((reason) => setError(normalizeAppError(reason)));
    if (proxy.mode !== "inherit") await ipc.saveEnvironmentProxy(created.id, proxy).catch((reason) => setError(normalizeAppError(reason)));
    if (org && (org.project || org.stage)) await ipc.setOrganization(created.id, org.project, org.stage).catch((reason) => setError(normalizeAppError(reason)));
    if (org?.notes) await ipc.setNotes(created.id, org.notes).catch((reason) => setError(normalizeAppError(reason)));
    return created;
  }));
  const updateEnvironment: EnvProps["update"] = useStable((id, draft) => mutate(() => ipc.updateEnvironment(id, draft)));
  const removeEnvironment: EnvProps["remove"] = useStable((id) => run(() => ipc.deleteEnvironment(id, true)));
  const cloneEnvironment: EnvProps["clone"] = useStable((id, name) => mutate(() => ipc.cloneEnvironment(id, name)));
  const closeOpenWrites = useStable(() => run(async () => {
    const open = envs.filter((e) => e.write_mode === "temporary" || e.write_mode === "permanent");
    await Promise.all(open.map((e) => ipc.mode(e.id, "read_only")));
  }).then(() => undefined));
  const changeMode: EnvProps["changeMode"] = useStable((env, mode) => {
    if (mode === "temporary" || mode === "permanent") { setMinutes("60"); setModeDecision({ environment: env, mode }); }
    else void run(() => ipc.mode(env.id, mode));
  });
  const updateClient = useStable((id: string, label: string, ids: string[] | null, caps: Parameters<typeof ipc.updateClient>[3]) =>
    run(() => ipc.updateClient(id, label, ids, caps)).then((ok) => { if (!ok) throw { code: "app.client_update_failed" }; }));
  const onPro = (approval: Pending) => envs.find((env) => env.id === approval.environment_id)?.stage === "pro";
  const decide: ApprovalProps["decide"] = useStable((approval, approve, reason, corrections) =>
    // Irreversible deletions and writes to production still need an explicit confirmation.
    approve && (approval.method === "unlink" || onPro(approval)) ? setDecision({ approvals: [approval], approve, corrections }) : void decideAll([approval], approve, reason, corrections));
  const decideMany: ApprovalProps["decideMany"] = useStable((approvals, approve) => { setBatchReason(""); setDecision({ approvals, approve }); });
  const openApprovalInShell: ApprovalProps["openInShell"] = useStable((approval, command) => openShellFor(approval.environment_name, command));
  const openEnvironment = useStable((id: string) => { setEnvironmentFocus(id); setPage("environments"); });

  const openPlugin = useCallback((id: string, context?: PluginContext) => {
    setPluginContext(({ [id]: _, ...rest }) => context ? { ...rest, [id]: context } : rest);
    setPage(pluginPage(id));
  }, []);
  const openPluginFor = useCallback((id: string, env: Environment) => openPlugin(id, { environment: { id: env.id, name: env.name } }), [openPlugin]);
  const renderTabPlugin = useCallback((plugin: Plugin, env: Environment) =>
    <PageLoadBoundary><PluginPage plugin={plugin} envs={envs} context={{ environment: { id: env.id, name: env.name } }} embedded openShell={openShellFor} onSourceDiff={openSourceDiff} /></PageLoadBoundary>, [envs, openShellFor]);
  const shellActions = useMemo(() => enabledPlugins.flatMap((plugin) => plugin.actions.filter((action) => action.model).map((action): PluginRecordAction => ({
    key: `${plugin.id}:${action.id}`, plugin: plugin.id, action: action.id, label: action.label, icon: isIconName(plugin.icon) ? plugin.icon : "code", model: action.model!, environments: plugin.environments,
    run: ({ environment, model, ids }) => openPlugin(plugin.id, { action: action.id, model, ids, ...(environment ? { environment: { id: environment.id, name: environment.name } } : {}) }),
  }))), [enabledPlugins, openPlugin]);
  const shellLinks = useMemo(() => enabledPlugins.flatMap((plugin) => (plugin.links ?? []).filter((link) => link.model).map((link): PluginRecordLink => ({
    key: `${plugin.id}:${link.id}`, plugin: plugin.id, link: link.id, label: link.label, icon: isIconName(link.icon) ? link.icon : "external", model: link.model!, environments: plugin.environments,
    run: ({ environment, model, id }) => {
      if (!environment) return;
      setError("");
      void ipc.pluginLinksResolve(environment.id, { model, id }).then(async (links) => {
        const resolved = links.find((item) => item.plugin_id === plugin.id && item.link_id === link.id);
        if (resolved) await ipc.openExternal(resolved.url);
        else setError(t("plugins.linkUnresolved", { label: link.label }));
      }).catch((reason) => setError(normalizeAppError(reason)));
    },
  }))), [enabledPlugins, t]);
  const paletteEnvLinks = useMemo(() => envs.flatMap((env) => (environmentLinks[env.id] ?? []).filter((link) => !link.model).map((link) => ({ env, link }))), [envs, environmentLinks]);
  const paletteCommands = useMemo(() => enabledPlugins.flatMap((plugin) => plugin.actions.filter((action) => !action.model).map((action) => ({
    id: `${plugin.id}:${action.id}`, label: action.label, keywords: plugin.name, icon: isIconName(plugin.icon) ? plugin.icon : "code" as const,
    run: () => openPlugin(plugin.id, { action: action.id }),
  }))), [enabledPlugins, openPlugin]);
  const pluginCommands = useMemo(() => {
    const seen = new Set<string>();
    return enabledPlugins.flatMap((plugin) => (plugin.tools ?? []).filter((tool) => !seen.has(tool.name) && seen.add(tool.name)).map((tool) => ({
      name: tool.name, description: tool.description || plugin.name,
      run: (args: string, environment: { id: string; name: string } | null) => new Promise<ToolResult>((resolve) => startTool(plugin.id, tool.name, { args, environment }, resolve)),
    })));
  }, [enabledPlugins, startTool]);
  // Only plugins allowed on the request's environment; the call's arguments only to one that may read that model.
  const renderApprovalPlugins = useCallback((item: Pending) => approvalPlugins.filter((plugin) => (!plugin.models.length || plugin.models.includes(item.model))
    && covers(plugin, item.environment_id)).map((plugin) =>
    <section key={`${plugin.id}:${item.id}`} className="grid gap-1.5" aria-label={plugin.name}>
      <h3 className="flex items-center gap-1.5 text-fg-3 text-xs font-semibold uppercase tracking-[.06em]"><Icon name={isIconName(plugin.icon) ? plugin.icon : "code"} />{plugin.name}</h3>
      <PageLoadBoundary><PluginPage plugin={plugin} envs={envs} embedded openShell={openShellFor} context={{
        approval: { id: item.id, model: item.model, method: item.method, client: item.client_label,
          ...(plugin.permissions.includes("odoo:read") && plugin.models.includes(item.model) ? { ids: recordIds(item), args: item.args, kwargs: item.kwargs } : {}) },
        environment: { id: item.environment_id, name: item.environment_name },
      }} /></PageLoadBoundary>
    </section>), [approvalPlugins, envs, openShellFor]);
  const envsRef = useRef(envs);
  envsRef.current = envs;
  // A record action clicked in a table window.
  useEffect(() => {
    const stop = listen<{ id: string; context: { action: string; model: string; ids: number[]; environment_id?: string | null } }>("desktop-open-plugin", ({ payload }) => {
      const env = envsRef.current.find((item) => item.id === payload.context.environment_id);
      openPlugin(payload.id, { action: payload.context.action, model: payload.context.model, ids: payload.context.ids, ...(env ? { environment: { id: env.id, name: env.name } } : {}) });
    });
    return () => { void stop.then((unlisten) => unlisten(), () => undefined); };
  }, [openPlugin]);
  const pane = (id: AppPage, node: () => ReactNode) => visited.current.has(id) && <div key={id} className="flex flex-col flex-1 min-h-0 min-w-0 animate-[fade_.15s_ease-out]" hidden={page !== id}>
    <PageVisibleProvider value={page === id}><PageLoadBoundary>{node()}</PageLoadBoundary></PageVisibleProvider>
  </div>;

  const themeToggle = <IconButton aria-label={shown === "dark" ? t("app.theme.useLight") : t("app.theme.useDark")} data-tip={shown === "dark" ? t("app.theme.light") : t("app.theme.dark")} onClick={() => setTheme(shown === "dark" ? "light" : "dark")}><Icon name={shown === "dark" ? "sun" : "moon"} /></IconButton>;

  if (status !== "unlocked") {
    return <div className={appWindow}><div className="odx-theme-bg" aria-hidden="true" /><TooltipLayer /><WindowTitleBar>{themeToggle}</WindowTitleBar>
      <UnlockScreen status={status} busy={busy} error={error} retry={() => void run()} submit={(password) => run(() => status === "absent" ? ipc.create(password) : ipc.unlock(password))} reset={() => run(ipc.reset)} restore={(path, password) => run(async () => { await ipc.restoreBackup(path, password); await ipc.unlock(password); })} />
      <ServiceStatusBar vault={status} services={services} />
      <div className="fixed right-4 bottom-10 z-50 flex flex-col items-end gap-2 max-w-[calc(100%-2rem)] pointer-events-none"><DesktopNotices /></div>
    </div>;
  }


  return <div className={appWindow}><div className="odx-theme-bg" aria-hidden="true" /><TooltipLayer /><WindowTitleBar>{themeToggle}</WindowTitleBar><div className="flex flex-1 min-h-0 overflow-clip">
    <Sidebar page={page} setPage={setPage} plugins={pagePlugins} openPlugin={openPlugin} busy={busy} lock={requestLock} openPalette={() => setPaletteOpen(true)}
      counts={{ environments: envs.length, approvals: pending.length, viewAlerts }} />
    <main className="flex-1 min-w-0 min-h-0 flex flex-col" id="main-content" aria-busy={busy}>
      <div className="flex flex-col flex-1 min-h-0 min-w-0 animate-[fade_.15s_ease-out]" hidden={page !== "shell"}>
        {shellVisited && <PageVisibleProvider value={page === "shell"}><PageLoadBoundary>
          <ShellPage envs={envs} visible={page === "shell"} connectTo={shellTarget?.env} command={shellTarget?.command} onConnectHandled={onShellHandled}
            agentRequests={agentRequests} onAgentHandled={agentHandled}
            onSaveAsView={onSaveAsView} recordActions={shellActions} recordLinks={shellLinks} pluginCommands={pluginCommands} tablePlugins={tablePlugins} />
        </PageLoadBoundary></PageVisibleProvider>}
      </div>
      {pane("settings", () => <SettingsPage theme={theme} setTheme={setTheme} savedThemes={savedThemes} plugins={plugins} reloadExtensions={loadExtensions} busy={busy} pendingCount={pending.length}
        onContextSaved={refreshPage} onHeadersSaved={onHeadersSaved} onConfigureEnvironment={onConfigureEnvironment}
        onEnvironmentSaved={refreshPage}
        lock={requestLock} changePassword={changePassword} />)}
      {pane("environments", () => <EnvironmentsPage
        envs={envs} pending={pending} focusId={environmentFocus} openWritesSignal={openWritesSignal} refresh={refreshPage} busy={busy}
        creating={creatingEnvironment} setCreating={setCreatingEnvironment} draftRef={environmentDraft}
        save={saveEnvironment} update={updateEnvironment} remove={removeEnvironment} clone={cloneEnvironment}
        openShell={openShellEnv} openActivity={openActivity} closeOpenWrites={closeOpenWrites} changeMode={changeMode}
        plugins={envPlugins} openPlugin={openPluginFor} tabPlugins={tabPlugins} renderPlugin={renderTabPlugin} credentialPlugins={credentialPlugins} sourcePlugins={sourcePlugins} factPlugins={factPlugins} linkPlugins={linkPlugins} onSyncSource={syncEnvironmentSource} onBatchSignIn={startBatchSignIn}
        signIns={signIns} onSignIn={signIn} onCancelSignIn={cancelSignIn} onDismissSignIn={dismissSignIn}
      />)}
      {pane("views", () => <PluginRecordActions.Provider value={shellActions}><ViewsPage envs={envs} listed={dashboardList} initialDraft={viewDraft} onDraftConsumed={onDraftConsumed} focusId={dashboardFocus} onFocusConsumed={onDashboardFocusConsumed} openInShell={openShellFor} /></PluginRecordActions.Provider>)}
      {pane("activity", () => <ActivityPage key={activityEnv ?? ""} envs={envs} refreshKey={refreshKey} initialEnvironment={activityEnv} openInShell={openShellFor} />)}
      {pane("mcp", () => <McpLocalPage clients={clients} services={services} envs={envs} busy={busy} update={updateClient} openEnvironment={openEnvironment} />)}
      {pane("approvals", () => <ApprovalsPage pending={pending} envs={envs} deciding={deciding} focusId={approvalFocus}
        decide={decide} decideMany={decideMany} openInShell={openApprovalInShell} openEnvironment={openEnvironment}
        filter={approvalFilter} setFilter={setApprovalFilter} renderPlugins={approvalPlugins.length ? renderApprovalPlugins : undefined} />)}
      {pagedPlugins.map((plugin) => pane(pluginPage(plugin.id), () =>
        <PluginPage plugin={plugin} envs={envs} context={pluginContext[plugin.id]} openShell={openShellFor} onSourceDiff={openSourceDiff} />))}
      {/* Plugins that run without being seen: status bar items, and tool runs. */}
      <div hidden>
        {statusPlugins.map((plugin) => <PageLoadBoundary key={`status:${plugin.id}`}><PluginPage plugin={plugin} envs={envs} embedded openShell={openShellFor} context={BACKGROUND} /></PageLoadBoundary>)}
        {toolRuns.map((run) => <PageLoadBoundary key={`run:${run.run}`}><PluginPage plugin={run.plugin} envs={envs} embedded openShell={openShellFor}
          context={{ tool: { run: run.run, name: run.name, input: run.input } }} onToolResult={(result) => finishTool(run.run, result)} /></PageLoadBoundary>)}
      </div>
    </main>
  </div>
    <ServiceStatusBar vault={status} services={services} pending={pending.length}
      openWrites={envs.filter((e) => e.write_mode === "temporary" || e.write_mode === "permanent").length}
      openWriteNames={envs.filter((e) => e.write_mode === "temporary" || e.write_mode === "permanent").map((e) => e.name)}
      openOpenWrites={() => { setOpenWritesSignal((n) => n + 1); setPage("environments"); }}
      openMcp={() => setPage("mcp")} openApprovals={() => setPage("approvals")} plugins={enabledPlugins} openPlugin={openPlugin} />
    <CommandPalette open={paletteOpen} setOpen={setPaletteOpen} envs={envs} dashboards={dashboardList} onOpenDashboard={openDashboard} plugins={pagePlugins} openPlugin={openPlugin} pluginCommands={paletteCommands} environmentLinks={paletteEnvLinks} setPage={setPage} lock={requestLock}
      showEnvironment={(env) => { setEnvironmentFocus(env.id); setPage("environments"); }}
      openShell={(env) => { setShellTarget({ env: env.name }); setPage("shell"); }}
      newEnvironment={() => { setPage("environments"); if (!creatingEnvironment) leave(() => setCreatingEnvironment(true)); }}
      signInAll={(() => {
        const linked = envs.filter((env) => !!resolveCredentialFlow(credentialPlugins, env.credential_provider));
        if (!linked.length) return undefined;
        const needing = linked.filter((env) => env.needs_sign_in);
        const targets = needing.length > 0 ? needing : linked;
        return { count: targets.length, needsOnly: needing.length > 0, run: () => startBatchSignIn(targets.map((e) => e.id)) };
      })()}
      toggleTheme={() => setTheme(shown === "dark" ? "light" : "dark")}
      themeIsDark={shown === "dark"} />
    <BatchSignInDialog state={batchSignIn} onCancel={cancelBatchSignIn} onClose={() => setBatchSignIn(null)} />
    <EnvironmentSourceDialog
      diff={sourceDiff}
      onClose={closeSourceDiff}
      onApplied={(report) => {
        void refreshPage();
        setNotice({ text: t("environments.sources.appliedNotice", { created: report.created, updated: report.updated, removed: report.removed }), activity: false });
      }}
    />
    {discardDialog}
    <ConfirmDialog open={lockConfirm} busy={busy} tone="warn" title={t("app.lockConfirm.title")} description={t("settingsPage.lockPending", { count: pending.length })}
      confirmLabel={t("app.lockConfirm.confirm")} onOpenChange={(open) => { if (!open) setLockConfirm(false); }} onConfirm={async () => { setLockConfirm(false); lock(); }} />
    <ConfirmDialog
      open={modeDecision !== null}
      busy={busy}
      tone={modeDecision?.mode === "permanent" || modeDecision?.environment.stage === "pro" ? "danger" : "warn"}
      title={modeDecision?.mode === "temporary" ? t("app.writeMode.temporaryTitle") : t("app.writeMode.permanentTitle")}
      description={modeDecision ? t(modeDecision.mode === "temporary" ? "app.writeMode.temporaryDescription" : "app.writeMode.permanentDescription", { name: modeDecision.environment.name }) : ""}
      confirmLabel={modeDecision?.mode === "temporary" ? t("app.writeMode.enableTemporary") : t("app.writeMode.enablePermanent")}
      destructive={modeDecision?.environment.stage === "pro"}
      confirmDisabled={modeDecision?.mode === "temporary" && (!Number.isSafeInteger(Number(minutes)) || Number(minutes) < 1 || Number(minutes) > 4_294_967_295)}
      onOpenChange={(open) => { if (!open && !busy) setModeDecision(null); }}
      onConfirm={async () => {
        if (!modeDecision) return;
        // mutate: a failed refresh after a successful change must not report the change as failed.
        await mutate(() => ipc.mode(modeDecision.environment.id, modeDecision.mode, modeDecision.mode === "temporary" ? Number(minutes) : undefined));
        setModeDecision(null);
      }}
    >
      {modeDecision?.environment.stage === "pro" && <Banner tone="danger" compact><Icon name="alert" />{t("stage.proWriteWarning")}</Banner>}
      {modeDecision && <Props compact>
        <div><dt>{t("common.environment")}</dt><dd>{modeDecision.environment.name}</dd></div>
        <div><dt>{t("common.database")}</dt><dd className="mono">{modeDecision.environment.database}</dd></div>
        <div><dt>URL</dt><dd className="mono">{modeDecision.environment.url}</dd></div>
      </Props>}
      {modeDecision?.mode === "temporary" && <label className={field} htmlFor="write-minutes"><span>{t("app.writeMode.durationMinutes")}</span>
        <div className="flex items-center gap-2">
          <input id="write-minutes" className="w-28" type="number" min={1} max={4_294_967_295} step={1} value={minutes} disabled={busy} onChange={(event) => setMinutes(event.target.value)} />
          {[15, 60, 240].map((value) => <Button key={value} size="sm" aria-pressed={minutes === String(value)} disabled={busy} onClick={() => setMinutes(String(value))}>{value < 60 ? `${value} min` : `${value / 60} h`}</Button>)}
        </div>
      </label>}
      <Banner tone="info" compact><Icon name="shield" />{t("app.writeMode.warning")}</Banner>
    </ConfirmDialog>
    <ConfirmDialog
      open={decision !== null}
      busy={false}
      tone={decision?.approve && !decision.approvals.some((a) => a.method === "unlink" || onPro(a)) ? "warn" : "danger"}
      title={t(decision?.approve === false ? "app.approval.confirmRejectTitle" : "app.approval.confirmSendTitle", { count: decision?.approvals.length ?? 1 })}
      description={t(decision?.approve === false ? "app.approval.confirmRejectDescription" : "app.approval.confirmSendDescription", { count: decision?.approvals.length ?? 1 })}
      confirmLabel={t(decision?.approve === false ? "app.approval.confirmReject" : "app.approval.confirmSend", { count: decision?.approvals.length ?? 1 })}
      destructive={decision?.approve === false || !!decision?.approvals.some((a) => a.method === "unlink")}
      onOpenChange={(open) => { if (!open) setDecision(null); }}
      // Close at once; each request shows its progress in Approvals.
      // Rejecting starts in the reason field so R, Enter rejects; approving keeps the safe default focus.
      initialFocus={decision?.approve === false ? batchReasonInput : undefined}
      onConfirm={async () => { if (decision) void decideAll(decision.approvals, decision.approve, decision.approve ? undefined : batchReason, decision.corrections); }}
    >
      {decision?.approve && decision.approvals.some(onPro) && <Banner tone="danger" compact><Icon name="alert" />{t("approvals.proWarning")}</Banner>}
      {decision?.approve && decision.approvals.length > 1 && decision.approvals.some((a) => a.method === "unlink") && <Banner tone="danger" compact><Icon name="alert" />{t("approvals.batchDeletes", { count: decision.approvals.filter((a) => a.method === "unlink").length })}</Banner>}
      {decision?.approvals.length === 1 && <div className="grid border border-line rounded-md overflow-hidden [&_.call_dt]:pl-2.5">
        <div className="flex items-center gap-2 px-2.5 py-2"><code className={method(methodTone(decision.approvals[0].method))}>{decision.approvals[0].method}</code><strong className="mono">{decision.approvals[0].model}</strong><Chip className="ml-auto"><Icon name="server" />{decision.approvals[0].environment_name}</Chip></div>
        <CallDetails item={decision.corrections ? withCorrections(decision.approvals[0], decision.corrections) : decision.approvals[0]} />
      </div>}
      {decision && decision.approvals.length > 1 && <ul className="grid max-h-[220px] overflow-auto border border-line rounded-md">
        {decision.approvals.map((a) => <li key={a.id} className="flex items-center gap-2 px-2 py-[5px] border-t border-line first:border-t-0 text-sm"><code className={method(methodTone(a.method))}>{a.method}</code><span className="mono">{a.model}</span><Chip className="ml-auto"><Icon name="server" />{a.environment_name}</Chip></li>)}
      </ul>}
      {decision?.approve === false && <label className={field}><span>{t("approvals.reasonLabel")}</span>
        <input ref={batchReasonInput} value={batchReason} maxLength={500} placeholder={t("approvals.batchReasonPlaceholder")} onChange={(event) => setBatchReason(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); void decideAll(decision.approvals, false, batchReason); setDecision(null); } }} /></label>}
    </ConfirmDialog>
    <div className="fixed right-4 bottom-10 z-50 flex flex-col items-end gap-2 max-w-[calc(100%-2rem)] pointer-events-none"><DesktopNotices />
      {error && <div className={toast({ tone: "danger" })} role="alert"><Icon name="alert" /><span className="grow">{formatAppError(error)}</span><IconButton size="sm" aria-label={t("common.dismissError")} onClick={() => setError("")}><Icon name="x" /></IconButton></div>}
      {notice && <div className={toast({ tone: "info" })} role="status"><Icon name="check" className="text-ok" /><span className="grow">{notice.text}</span>
      {notice.activity && <Button variant="ghost" size="sm" onClick={() => { setNotice(null); setPage("activity"); }}>{t("approvals.viewActivity")}</Button>}
      <IconButton size="sm" aria-label={t("common.close")} onClick={() => setNotice(null)}><Icon name="x" /></IconButton>
    </div>}</div>
  </div>;
}
