import { useEffect, useMemo, useRef, useState } from "react";
import { readThemeTokens, tokensCss, useTheme, type Theme } from "./theme";
import { formatAppError, normalizeAppError } from "../appError";
import { Banner } from "../ui";

// An artifact cannot prove a user click, so record opens are rate-limited instead.
const OPEN_RECORD_INTERVAL_MS = 1500;
const MIN_HEIGHT = 120;
const MAX_HEIGHT = 1200;
// Live queries an artifact may have in flight; each one also waits for an environment slot.
const MAX_INFLIGHT_QUERIES = 8;
const COPY_INTERVAL_MS = 1000;
const MAX_COPY_CHARS = 1_000_000;

const ARTIFACT_CSP = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:;";

type FrameEnvironment = { id: string; name: string };
type Payload = { datasets: Record<string, unknown>; environments: FrameEnvironment[] };

// Runs before the artifact's markup. With an embedded #odx-data block (an exported file) there is no host:
// the data is read once and every host message is a no-op.
const BOOTSTRAP = `
(function () {
  var embedded = document.getElementById("odx-data");
  var exported = !!embedded;
  var dataListeners = [], themeListeners = [], manualHeight = false, lastHeight = 0;
  var pending = {}, seq = 0, errorCount = 0;
  function ask(msg) {
    return new Promise(function (resolve, reject) {
      var id = ++seq;
      pending[id] = [resolve, reject];
      msg.id = id;
      post(msg);
    });
  }
  function post(msg) { if (!exported) parent.postMessage(msg, "*"); }
  // Errors in the artifact's own code reach the card, so a broken artifact is not just blank.
  function report(error, where) {
    if (exported || errorCount >= 20) return;
    errorCount++;
    var message = error && error.message ? error.message : String(error);
    post({ type: "odx:error", message: message.slice(0, 500), where: where || "" });
  }
  window.addEventListener("error", function (ev) {
    report(ev.error || ev.message, ev.lineno ? "line " + ev.lineno + ":" + ev.colno : "");
  });
  window.addEventListener("unhandledrejection", function (ev) { report(ev.reason, "promise"); });
  function emit(list, value) {
    for (var i = 0; i < list.length; i++) { try { list[i](value); } catch (e) { console.error(e); report(e, "callback"); } }
  }
  window.odx = {
    data: exported ? JSON.parse(embedded.textContent) : null,
    environments: [],
    theme: document.documentElement.dataset.theme,
    exported: exported,
    onData: function (cb) {
      if (typeof cb !== "function") return;
      dataListeners.push(cb);
      if (window.odx.data !== null) cb(window.odx.data);
    },
    onTheme: function (cb) { if (typeof cb === "function") themeListeners.push(cb); },
    query: function (q) {
      if (exported) return Promise.reject(new Error("live queries are not available in an exported file"));
      return ask({ type: "odx:query", query: q });
    },
    copy: function (text) {
      if (typeof text !== "string") return Promise.reject(new Error("copy takes a string"));
      if (exported) return navigator.clipboard ? navigator.clipboard.writeText(text) : Promise.reject(new Error("clipboard unavailable"));
      return ask({ type: "odx:copy", text: text });
    },
    openUrl: function (url) {
      if (typeof url !== "string" || !/^https?:[/][/]/i.test(url)) return;
      if (exported) window.open(url, "_blank", "noopener");
      else post({ type: "odx:open_url", url: url });
    },
    openRecord: function (model, id, environment) {
      if (typeof model !== "string" || !Number.isInteger(id) || id <= 0) return;
      post({ type: "odx:open_record", model: model, id: id, environment: typeof environment === "string" ? environment : undefined });
    },
    resize: function (height) {
      if (typeof height === "number" && height >= ${MIN_HEIGHT} && height <= ${MAX_HEIGHT}) {
        manualHeight = true;
        post({ type: "odx:resize", height: Math.round(height) });
      }
    }
  };
  window.addEventListener("message", function (ev) {
    if (exported || ev.source !== parent || !ev.data) return;
    if (ev.data.type === "odx:reply" && pending[ev.data.id]) {
      var p = pending[ev.data.id];
      delete pending[ev.data.id];
      if (ev.data.ok) p[0](ev.data.data); else p[1](new Error(ev.data.error || "query failed"));
    } else if (ev.data.type === "odx:data") {
      window.odx.data = ev.data.payload;
      window.odx.environments = (ev.data.payload && ev.data.payload.environments) || [];
      emit(dataListeners, ev.data.payload);
    } else if (ev.data.type === "odx:theme" && (ev.data.theme === "light" || ev.data.theme === "dark")) {
      var root = document.documentElement;
      root.dataset.theme = ev.data.theme;
      root.style.colorScheme = ev.data.theme;
      var tokens = document.getElementById("odx-tokens");
      if (tokens && typeof ev.data.css === "string") tokens.textContent = ev.data.css;
      window.odx.theme = ev.data.theme;
      emit(themeListeners, { theme: ev.data.theme });
    }
  });
  // Web links (target=_blank included) open in the system browser; the sandbox would block them.
  if (!exported) document.addEventListener("click", function (ev) {
    var a = ev.target && ev.target.closest ? ev.target.closest("a[href]") : null;
    if (!a || !/^https?:[/][/]/i.test(a.href)) return;
    ev.preventDefault();
    window.odx.openUrl(a.href);
  });
  if (exported && window.odx.data) window.odx.environments = window.odx.data.environments || [];
  document.addEventListener("DOMContentLoaded", function () {
    post({ type: "odx:ready" });
    if (exported || typeof ResizeObserver === "undefined") return;
    // Fit the frame to the content until the artifact sets a height itself.
    new ResizeObserver(function () {
      if (manualHeight) return;
      var h = Math.min(${MAX_HEIGHT}, Math.max(${MIN_HEIGHT}, Math.ceil(document.body.getBoundingClientRect().height)));
      if (Math.abs(h - lastHeight) < 2) return;
      lastHeight = h;
      post({ type: "odx:resize", height: h });
    }).observe(document.body);
  });
})();
`;

const escapeHtml = (s: string) =>
  s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c] ?? c);

function buildDocument(opts: { html: string; theme: Theme; tokens: Record<string, string>; embedded?: Payload; title?: string }): string {
  // "<" escaped so no value can close the data block early.
  const data = opts.embedded
    ? `<script type="application/json" id="odx-data">${JSON.stringify(opts.embedded).replace(/</g, "\\u003c")}</script>`
    : "";
  return `<!doctype html>
<html data-theme="${opts.theme}" style="color-scheme: ${opts.theme}">
<head>
<meta charset="utf-8" />
<meta http-equiv="Content-Security-Policy" content="${ARTIFACT_CSP}" />
${opts.title ? `<title>${escapeHtml(opts.title)}</title>` : ""}
<style id="odx-tokens">${tokensCss(opts.tokens)}</style>
<style>
  body { margin: 0; padding: 10px; box-sizing: border-box; background: ${opts.embedded ? "var(--bg)" : "transparent"}; color: var(--text); font-family: system-ui, -apple-system, sans-serif; font-size: 13px; }
</style>
${data}
<script>${BOOTSTRAP}</script>
</head>
<body>${opts.html}</body>
</html>`;
}

/** A standalone .html with the current data and theme embedded; it keeps the no-network CSP. */
export function artifactExportHtml(opts: { title: string; html: string; datasets: Record<string, unknown>; environments: FrameEnvironment[]; theme: Theme }): string {
  return buildDocument({
    html: opts.html,
    theme: opts.theme,
    tokens: readThemeTokens(),
    embedded: { datasets: opts.datasets, environments: opts.environments },
    title: opts.title,
  });
}

export function ArtifactFrame({
  html,
  datasets,
  height,
  environments,
  fill = false,
  onOpenRecord,
  onOpenUrl,
  onQuery,
  onCopy,
  onError,
  loadDocument,
}: {
  html: string;
  datasets: Record<string, unknown>;
  height: number;
  environments: FrameEnvironment[];
  /** Fill the parent's height (full-screen view) instead of fitting the content. */
  fill?: boolean;
  onOpenRecord?: (model: string, id: number, environment?: string) => void;
  onOpenUrl?: (url: string) => void;
  onQuery?: (query: unknown) => Promise<unknown>;
  onCopy?: (text: string) => Promise<void>;
  /** An uncaught error in the artifact's code, with where it happened. */
  onError?: (message: string) => void;
  /** Hands the document to the host and resolves the URL to load it from. Without it the frame uses srcdoc,
   * which inherits the app's CSP and so runs no inline script (fine for tests, not for the app). */
  loadDocument?: (doc: string) => Promise<string>;
}) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const readyRef = useRef(false);
  const lastOpenRef = useRef(0);
  const lastCopyRef = useRef(0);
  const inflightRef = useRef(0);
  const handlers = useRef({ onOpenRecord, onOpenUrl, onQuery, onCopy, onError });
  handlers.current = { onOpenRecord, onOpenUrl, onQuery, onCopy, onError };
  const [frameHeight, setFrameHeight] = useState(height);
  const theme = useTheme();
  const latest = useRef({ datasets, environments, theme });
  latest.current = { datasets, environments, theme };

  useEffect(() => {
    setFrameHeight(height);
  }, [height]);

  // Built once per html: theme switches arrive as messages, so the artifact keeps its state.
  const srcDoc = useMemo(() => buildDocument({ html, theme: latest.current.theme, tokens: readThemeTokens() }), [html]);
  const [src, setSrc] = useState<string | null>(null);
  const [loadError, setLoadError] = useState("");
  const loadRef = useRef(loadDocument);
  loadRef.current = loadDocument;
  useEffect(() => {
    const load = loadRef.current;
    if (!load) return;
    let live = true;
    readyRef.current = false;
    setSrc(null);
    setLoadError("");
    load(srcDoc).then(
      (url) => { if (live) setSrc(url); },
      (reason: unknown) => { if (live) setLoadError(formatAppError(normalizeAppError(reason))); },
    );
    return () => { live = false; };
  }, [srcDoc]);

  // Nothing is sent before the artifact says it is ready; "ready" then sends everything current.
  const send = (kind: "data" | "theme") => {
    const win = iframeRef.current?.contentWindow;
    if (!win || !readyRef.current) return;
    const now = latest.current;
    if (kind === "data") {
      const payload: Payload = { datasets: now.datasets, environments: now.environments };
      win.postMessage({ type: "odx:data", payload }, "*");
    } else {
      win.postMessage({ type: "odx:theme", theme: now.theme, css: tokensCss(readThemeTokens()) }, "*");
    }
  };

  useEffect(() => send("data"), [datasets, environments]);
  useEffect(() => send("theme"), [theme]);

  useEffect(() => {
    const reply = (id: unknown, result: { ok: true; data: unknown } | { ok: false; error: string }) =>
      iframeRef.current?.contentWindow?.postMessage({ type: "odx:reply", id, ...result }, "*");
    const fail = (id: unknown, error: string) => reply(id, { ok: false, error });
    // Opening something outside the app is rate-limited: an artifact cannot prove a user click.
    const mayOpen = () => {
      const now = Date.now();
      if (now - lastOpenRef.current < OPEN_RECORD_INTERVAL_MS) return false;
      lastOpenRef.current = now;
      return true;
    };
    const onMessage = (ev: MessageEvent) => {
      if (ev.source !== iframeRef.current?.contentWindow) return;
      const msg = ev.data as { type?: unknown; id?: unknown; model?: unknown; height?: unknown; url?: unknown; text?: unknown; query?: unknown; environment?: unknown; message?: unknown; where?: unknown } | null;
      if (!msg || typeof msg !== "object") return;
      const h = handlers.current;
      if (msg.type === "odx:ready") {
        readyRef.current = true;
        send("theme");
        send("data");
      } else if (msg.type === "odx:query") {
        if (!h.onQuery) return fail(msg.id, "live queries are not available here");
        if (inflightRef.current >= MAX_INFLIGHT_QUERIES) return fail(msg.id, "too many queries at once; wait for the previous ones");
        inflightRef.current++;
        h.onQuery(msg.query)
          .then((data) => reply(msg.id, { ok: true, data }), (reason: unknown) => fail(msg.id, formatAppError(normalizeAppError(reason))))
          .finally(() => { inflightRef.current--; });
      } else if (msg.type === "odx:copy") {
        if (!h.onCopy || typeof msg.text !== "string" || msg.text.length > MAX_COPY_CHARS) return fail(msg.id, "cannot copy that");
        const now = Date.now();
        if (now - lastCopyRef.current < COPY_INTERVAL_MS) return fail(msg.id, "copying too often");
        lastCopyRef.current = now;
        h.onCopy(msg.text).then(() => reply(msg.id, { ok: true, data: true }), () => fail(msg.id, "clipboard unavailable"));
      } else if (msg.type === "odx:open_url" && typeof msg.url === "string" && /^https?:\/\//i.test(msg.url)) {
        if (mayOpen()) h.onOpenUrl?.(msg.url);
      } else if (msg.type === "odx:open_record" && typeof msg.model === "string" && typeof msg.id === "number" && Number.isInteger(msg.id) && msg.id > 0) {
        if (mayOpen()) h.onOpenRecord?.(msg.model, msg.id, typeof msg.environment === "string" ? msg.environment : undefined);
      } else if (msg.type === "odx:error" && typeof msg.message === "string") {
        const where = typeof msg.where === "string" && msg.where ? ` (${msg.where.slice(0, 40)})` : "";
        h.onError?.(msg.message.slice(0, 500) + where);
      } else if (msg.type === "odx:resize" && typeof msg.height === "number" && msg.height >= MIN_HEIGHT && msg.height <= MAX_HEIGHT) {
        setFrameHeight(Math.round(msg.height));
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  if (loadError) return <Banner tone="danger" role="alert">{loadError}</Banner>;
  return (
    <iframe
      ref={iframeRef}
      title="Odx Artifact"
      sandbox="allow-scripts"
      {...(loadDocument ? { src: src ?? "about:blank" } : { srcDoc })}
      className={fill ? "w-full h-full border-0 rounded-sm bg-transparent" : "w-full border-0 rounded-sm bg-transparent"}
      style={fill ? undefined : { height: frameHeight }}
      data-testid="dashboard-artifact-frame"
    />
  );
}
