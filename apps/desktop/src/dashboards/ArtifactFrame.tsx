import * as Dialog from "@radix-ui/react-dialog";
import { createPortal } from "react-dom";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { readThemeTokens, tokensCss, useTheme, useThemeKey, type Theme } from "./theme";
import { formatAppError, normalizeAppError } from "../appError";
import { dialogContent, dialogOverlay } from "../ConfirmDialog";
import { Icon } from "../Icon";
import { Banner, IconButton, cx, selectOption } from "../ui";
import { changeZoom, isZoomKey } from "../zoom";

// An artifact cannot prove a user click, so record opens are rate-limited instead.
const OPEN_RECORD_INTERVAL_MS = 1500;
const MIN_HEIGHT = 120;
const MAX_HEIGHT = 1600;
// Live queries an artifact may have in flight; each one also waits for an environment slot.
const MAX_INFLIGHT_QUERIES = 8;
const COPY_INTERVAL_MS = 1000;
const MAX_COPY_CHARS = 1_000_000;
const MAX_MODAL_HTML_CHARS = 512 * 1024;
type ModalWidth = "sm" | "md" | "lg" | "xl" | "full" | number;
type ModalHeight = "auto" | "full" | number;
type ArtifactModal = { title: string; html: string; width: ModalWidth; height: ModalHeight };
type SelectOptionItem = { index: number; value: string; label: string; disabled: boolean };
type ArtifactSelectMenu = {
  top?: number;
  bottom?: number;
  left: number;
  width: number;
  maxHeight: number;
  selectedIndex: number;
  activeIndex: number;
  options: SelectOptionItem[];
};
const MODAL_WIDTH_PX: Record<"sm" | "md" | "lg" | "xl", number> = {
  sm: 480,
  md: 680,
  lg: 920,
  xl: 1160,
};
const parseModalWidth = (raw: unknown): ModalWidth => {
  if (raw === "sm" || raw === "md" || raw === "lg" || raw === "xl" || raw === "full") return raw;
  if (typeof raw === "number" && Number.isFinite(raw)) return Math.max(320, Math.min(1400, Math.round(raw)));
  return "md";
};
const parseModalHeight = (raw: unknown): ModalHeight => {
  if (raw === "auto" || raw === "full") return raw;
  if (typeof raw === "number" && Number.isFinite(raw)) return Math.max(180, Math.min(1200, Math.round(raw)));
  return "auto";
};
const modalWidthCss = (w: ModalWidth) =>
  w === "full" ? "calc(100vw - 32px)" : `min(${typeof w === "number" ? w : MODAL_WIDTH_PX[w]}px, calc(100vw - 32px))`;
const modalHeightCss = (h: ModalHeight) =>
  h === "auto" ? undefined : h === "full" ? "85dvh" : `min(${h}px, 85dvh)`;

const ARTIFACT_CSP = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:;";

type FrameEnvironment = { id: string; name: string };
export type ArtifactToastTone = "ok" | "info" | "warn" | "danger";
type Payload = { datasets: Record<string, unknown>; environments: FrameEnvironment[]; params?: Record<string, unknown>; context?: unknown };

// Runs before the artifact's markup. With an embedded #odx-data block (an exported file) there is no host:
// the data is read once and every host message is a no-op.
const BOOTSTRAP = `
(function () {
  var embedded = document.getElementById("odx-data");
  var exported = !!embedded;
  var dataListeners = [], themeListeners = [], modalListeners = [], manualHeight = false, lastHeight = 0;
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
    // The sandbox's opaque origin makes the engine hide throws from handlers it calls itself ("Script error.").
    if (!ev.error && ev.message === "Script error.") return report("Script error. The browser hid the details: use addEventListener or try/catch instead of an inline on... attribute", "");
    report(ev.error || ev.message, ev.lineno ? "line " + ev.lineno + ":" + ev.colno : "");
  });
  window.addEventListener("unhandledrejection", function (ev) { report(ev.reason, "promise"); });
  // Console output also reaches the host (a plugin keeps it for plugin_logs); the page's own console still gets it.
  var logCount = 0;
  ["error", "warn", "info", "log"].forEach(function (level) {
    var original = console[level];
    console[level] = function () {
      if (original) original.apply(console, arguments);
      if (exported || logCount >= 300) return;
      logCount++;
      var parts = [];
      for (var i = 0; i < arguments.length; i++) {
        var a = arguments[i];
        if (typeof a === "string") parts.push(a);
        else if (a instanceof Error) parts.push(a.stack || a.message);
        else { try { parts.push(JSON.stringify(a)); } catch (e) { parts.push(String(a)); } }
      }
      post({ type: "odx:log", level: level, message: parts.join(" ").slice(0, 2000) });
    };
  });
  function emit(list, value) {
    for (var i = 0; i < list.length; i++) { try { list[i](value); } catch (e) { console.error(e); report(e, "callback"); } }
  }
  window.odx = {
    data: exported ? JSON.parse(embedded.textContent) : null,
    environments: [],
    params: {},
    context: null,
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
    },
    openModal: function (opts) {
      var o = typeof opts === "string" ? { html: opts } : (opts && typeof opts === "object" ? opts : null);
      if (!o || typeof o.html !== "string") return;
      if (exported) {
        var dlg = document.getElementById("odx-export-modal");
        if (!dlg) {
          dlg = document.createElement("dialog");
          dlg.id = "odx-export-modal";
          dlg.style.cssText = "padding:0;border:1px solid var(--border-strong);border-radius:var(--radius-lg,8px);background:var(--surface);color:var(--text);max-width:min(720px,92vw);max-height:85vh;width:100%;";
          document.body.appendChild(dlg);
        }
        dlg.innerHTML = "";
        var bar = document.createElement("div");
        bar.style.cssText = "display:flex;align-items:center;justify-content:space-between;padding:10px 14px;border-bottom:1px solid var(--border);font-weight:600;font-size:13px;";
        var h = document.createElement("span");
        h.textContent = typeof o.title === "string" ? o.title : "";
        var btn = document.createElement("button");
        btn.type = "button";
        btn.textContent = "×";
        btn.onclick = function () { dlg.close(); };
        bar.appendChild(h);
        bar.appendChild(btn);
        var body = document.createElement("div");
        body.style.cssText = "padding:14px;overflow:auto;max-height:calc(85vh - 50px);";
        body.innerHTML = o.html;
        dlg.appendChild(bar);
        dlg.appendChild(body);
        if (!dlg.open) dlg.showModal();
        return;
      }
      post({
        type: "odx:open_modal",
        title: typeof o.title === "string" ? o.title.slice(0, 160) : "",
        html: o.html.slice(0, ${MAX_MODAL_HTML_CHARS}),
        width: o.width === "sm" || o.width === "md" || o.width === "lg" || o.width === "xl" || o.width === "full"
          ? o.width
          : (typeof o.width === "number" && Number.isFinite(o.width) ? Math.round(o.width) : "md"),
        height: o.height === "auto" || o.height === "full"
          ? o.height
          : (typeof o.height === "number" && Number.isFinite(o.height) ? Math.round(o.height) : "auto")
      });
    },
    closeModal: function () {
      if (exported) {
        var dlg = document.getElementById("odx-export-modal");
        if (dlg && dlg.open) dlg.close();
        return;
      }
      post({ type: "odx:close_modal" });
    },
    setParam: function (param, value, label) {
      if (typeof param !== "string" || !param) return;
      post({ type: "odx:set_param", param: param, value: value === undefined ? null : value, label: typeof label === "string" ? label : undefined });
    },
    openPage: function (page) {
      if (typeof page !== "string" || !page) return;
      post({ type: "odx:open_page", page: page });
    },
    toast: function (text, tone) {
      if (typeof text !== "string" || !text.trim()) return;
      post({ type: "odx:toast", text: text.slice(0, 240), tone: tone === "ok" || tone === "info" || tone === "warn" || tone === "danger" ? tone : "info" });
    },
    refresh: function () {
      post({ type: "odx:refresh" });
    },
    postToParent: function (data) {
      post({ type: "odx:modal_message", data: data === undefined ? null : data });
    },
    onModalMessage: function (cb) {
      if (typeof cb === "function") modalListeners.push(cb);
    },
    // What only some hosts answer (a plugin page): the host checks each kind against what the page may do.
    request: function (kind, payload) {
      if (exported) return Promise.reject(new Error("not available in an exported file"));
      return ask({ type: "odx:request", kind: String(kind), payload: payload === undefined ? null : payload });
    }
  };
  window.odx.storage = {
    get: function () { return window.odx.request("storage.get"); },
    set: function (value) { return window.odx.request("storage.set", value); }
  };
  window.odx.write = function (call) { return window.odx.request("write", call); };
  window.odx.writeBatch = function (calls) { return window.odx.request("write_batch", calls); };
  window.odx.fields = function (q) { return window.odx.request("fields", q); };
  window.odx.saveFile = function (name, content, options) { return window.odx.request("save_file", { name: name, content: content, base64: !!(options && options.base64) }); };
  window.odx.call = function (call) { return window.odx.request("call", call); };
  // App changes the host tells about (approvals, environments): each listener gets the latest at once, then every change.
  var eventListeners = {}, lastEvents = {};
  window.odx.on = function (name, cb) {
    if (typeof cb !== "function") return;
    (eventListeners[name] = eventListeners[name] || []).push(cb);
    if (Object.prototype.hasOwnProperty.call(lastEvents, name)) { try { cb(lastEvents[name]); } catch (e) { report(e, "event"); } }
  };
  window.odx.notify = function (message) { return window.odx.request("notify", { message: message }); };
  window.odx.emit = function (name, data) { return window.odx.request("emit", { name: name, data: data === undefined ? null : data }); };
  window.odx.badge = function (count) { return window.odx.request("badge", { count: count === undefined ? null : count }); };
  window.odx.status = function (text, tone) { return window.odx.request("status", { text: text === undefined ? null : text, tone: tone || "neutral" }); };
  window.odx.reportHealthCheck = function (check) { return window.odx.request("health_check", check); };
  window.odx.reportFact = function (fact) { return window.odx.request("fact", fact); };
  window.odx.submitEnvironmentSource = function (sourceId, drafts) { return window.odx.request("environment_source", { source_id: sourceId, drafts: drafts }); };
  // A plugin's tools (Terminal commands, plugin_run): the host opens it hidden with odx.context.tool = {run, name, input}.
  var toolHandler = null, toolsDone = {};
  function runTool() {
    var tool = window.odx.context && window.odx.context.tool;
    if (!tool || toolsDone[tool.run]) return;
    if (!toolHandler) {
      // Give the page's scripts a moment to register; then say what is missing instead of timing out.
      return setTimeout(function () {
        if (toolHandler || toolsDone[tool.run]) return runTool();
        toolsDone[tool.run] = true;
        window.odx.request("tool_result", { run: tool.run, ok: false, error: "the plugin did not call odx.onTool" });
      }, 3000);
    }
    toolsDone[tool.run] = true;
    Promise.resolve().then(function () { return toolHandler(tool.name, tool.input); }).then(
      function (value) { return window.odx.request("tool_result", { run: tool.run, ok: true, value: value === undefined ? null : value }); },
      function (e) { return window.odx.request("tool_result", { run: tool.run, ok: false, error: e && e.message ? e.message : String(e) }); })
      // An answer that cannot be sent (a function, a DOM node) still ends the run, with why.
      .catch(function (e) { window.odx.request("tool_result", { run: tool.run, ok: false, error: "the answer could not be sent: " + (e && e.message ? e.message : String(e)) }); });
  }
  window.odx.onTool = function (cb) { if (typeof cb === "function") { toolHandler = cb; runTool(); } };
  window.odx.fetch = function (request) { return window.odx.request("fetch", request); };
  window.odx.openTerminal = function (environment, command) { return window.odx.request("terminal", { environment: environment, command: command }); };
  // Upgrade native <select> popups to the host's Odx-styled menu (GTK native popups ignore CSS).
  var activeSelect = null;
  function openHostSelect(sel) {
    if (exported || !sel || sel.disabled || sel.multiple || sel.size > 1) return false;
    var r = sel.getBoundingClientRect();
    var opts = [];
    for (var i = 0; i < sel.options.length; i++) {
      var o = sel.options[i];
      opts.push({ index: i, value: o.value, label: o.textContent || o.label || "", disabled: !!o.disabled });
    }
    if (!opts.length) return false;
    activeSelect = sel;
    post({
      type: "odx:open_select",
      rect: { left: r.left, top: r.top, bottom: r.bottom, width: r.width, height: r.height },
      selectedIndex: sel.selectedIndex,
      options: opts
    });
    return true;
  }
  document.addEventListener("mousedown", function (ev) {
    if (exported || ev.button !== 0) return;
    var sel = ev.target && ev.target.closest ? ev.target.closest("select") : null;
    if (!sel || sel.disabled || sel.multiple || sel.size > 1) return;
    ev.preventDefault();
    sel.focus();
    openHostSelect(sel);
  }, true);
  document.addEventListener("keydown", function (ev) {
    if (exported) return;
    if (ev.ctrlKey && !ev.altKey && !ev.metaKey && ["+", "=", "-", "0"].indexOf(ev.key) >= 0) {
      ev.preventDefault();
      post({ type: "odx:zoom", key: ev.key });
      return;
    }
    var sel = ev.target && ev.target.tagName === "SELECT" ? ev.target : null;
    if (!sel || sel.disabled || sel.multiple || sel.size > 1) return;
    if (ev.key === " " || ev.key === "Enter" || ev.key === "ArrowDown" || ev.key === "ArrowUp") {
      ev.preventDefault();
      openHostSelect(sel);
    }
  }, true);
  window.addEventListener("message", function (ev) {
    if (exported || ev.source !== parent || !ev.data) return;
    if (ev.data.type === "odx:select_pick") {
      var sel = activeSelect;
      activeSelect = null;
      if (sel && sel.isConnected && typeof ev.data.index === "number" && ev.data.index >= 0 && ev.data.index < sel.options.length) {
        if (sel.selectedIndex !== ev.data.index) {
          sel.selectedIndex = ev.data.index;
          sel.dispatchEvent(new Event("input", { bubbles: true }));
          sel.dispatchEvent(new Event("change", { bubbles: true }));
        }
        sel.focus();
      }
      return;
    }
    if (ev.data.type === "odx:modal_message") {
      emit(modalListeners, ev.data.data);
      return;
    }
    if (ev.data.type === "odx:reply" && pending[ev.data.id]) {
      var p = pending[ev.data.id];
      delete pending[ev.data.id];
      if (ev.data.ok) p[0](ev.data.data); else p[1](new Error(ev.data.error || "query failed"));
    } else if (ev.data.type === "odx:data") {
      window.odx.data = ev.data.payload;
      window.odx.environments = (ev.data.payload && ev.data.payload.environments) || [];
      window.odx.params = (ev.data.payload && ev.data.payload.params) || {};
      window.odx.context = (ev.data.payload && ev.data.payload.context) || null;
      emit(dataListeners, ev.data.payload);
      runTool();
    } else if (ev.data.type === "odx:event" && typeof ev.data.name === "string") {
      lastEvents[ev.data.name] = ev.data.data;
      emit(eventListeners[ev.data.name] || [], ev.data.data);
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
  // Handlers and timers run inside a try/catch, so their errors keep their message and stack (see "Script error." above).
  function guard(fn) {
    if (typeof fn !== "function" || fn.__odxGuard) return fn;
    var safe = function () { try { return fn.apply(this, arguments); } catch (e) { report(e, "handler"); } };
    safe.__odxGuard = true;
    return safe;
  }
  var guarded = new WeakMap();
  var addListener = EventTarget.prototype.addEventListener, removeListener = EventTarget.prototype.removeEventListener;
  EventTarget.prototype.addEventListener = function (type, listener, options) {
    var fn = listener;
    if (typeof listener === "function") { fn = guarded.get(listener); if (!fn) { fn = guard(listener); guarded.set(listener, fn); } }
    return addListener.call(this, type, fn, options);
  };
  EventTarget.prototype.removeEventListener = function (type, listener, options) {
    return removeListener.call(this, type, (typeof listener === "function" && guarded.get(listener)) || listener, options);
  };
  [window.HTMLElement, window.SVGElement, window.Document].forEach(function (type) {
    if (!type) return;
    Object.getOwnPropertyNames(type.prototype).forEach(function (name) {
      var d = name.slice(0, 2) === "on" ? Object.getOwnPropertyDescriptor(type.prototype, name) : null;
      if (!d || !d.get || !d.set || !d.configurable) return;
      Object.defineProperty(type.prototype, name, { configurable: true, enumerable: d.enumerable, get: d.get, set: function (v) { d.set.call(this, guard(v)); } });
    });
  });
  ["setTimeout", "setInterval", "requestAnimationFrame"].forEach(function (name) {
    var original = window[name];
    if (typeof original === "function") window[name] = function (fn) {
      var args = Array.prototype.slice.call(arguments);
      args[0] = guard(fn);
      return original.apply(window, args);
    };
  });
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

/** Odx's look for unstyled controls and tables, from the theme tokens. Every selector is in :where(), so it weighs
 * nothing and any CSS of the page wins. A native <select>'s open list is drawn by the system, not by this sheet. */
const BASE_CSS = `
:where(button, input, select, textarea) { font: inherit; color: inherit; box-sizing: border-box; }
:where(button) { display: inline-flex; align-items: center; justify-content: center; gap: 6px; height: 28px; padding: 0 12px; border: 1px solid var(--border-strong); border-radius: var(--radius-md, 6px); background: var(--surface); color: var(--text); font-size: 12px; font-weight: 500; white-space: nowrap; cursor: pointer; transition: background-color .12s, border-color .12s, color .12s; }
:where(button:hover:not(:disabled)) { background: var(--hover); }
:where(button:disabled) { opacity: .45; cursor: not-allowed; }
:where(button.primary) { border-color: var(--accent); background: var(--accent); color: var(--accent-fg); }
:where(button.primary:hover:not(:disabled)) { border-color: var(--accent-hover, var(--accent)); background: var(--accent-hover, var(--accent)); }
:where(button.danger) { border-color: var(--danger); background: var(--danger); color: #fff; }
:where(button.ghost) { border-color: transparent; background: transparent; color: var(--text-2); }
:where(button.ghost:hover:not(:disabled)) { background: var(--hover); color: var(--text); }
:where(input:not([type=checkbox], [type=radio], [type=range], [type=color], [type=file]), select, textarea) { height: 28px; padding: 0 9px; border: 1px solid var(--border-strong); border-radius: var(--radius-md, 6px); background-color: var(--surface-2); color: var(--text); font-size: 13px; transition: border-color .12s, box-shadow .12s; }
:where(textarea) { height: auto; padding: 7px 9px; font-family: var(--font-mono, monospace); font-size: 12px; line-height: 1.5; }
:where(select) { appearance: none; padding-right: 26px; background-image: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 6'%3E%3Cpath d='M1 1l4 4 4-4' fill='none' stroke='%238a93a0' stroke-width='1.5' stroke-linecap='round' stroke-linejoin='round'/%3E%3C/svg%3E"); background-repeat: no-repeat; background-position: right 9px center; background-size: 10px 6px; cursor: pointer; }
:where(input:focus, select:focus, textarea:focus) { outline: none; border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
:where(input, textarea)::placeholder { color: var(--text-3); }
:where(input:disabled, select:disabled, textarea:disabled) { opacity: .55; }
:where(input[type=checkbox], input[type=radio]) { appearance: none; width: 14px; height: 14px; margin: 0; display: inline-grid; place-content: center; vertical-align: -2px; border: 1px solid var(--border-strong); border-radius: var(--radius-sm, 4px); background: var(--surface); cursor: pointer; }
:where(input[type=radio]) { border-radius: 50%; }
:where(input[type=checkbox])::after { content: ""; width: 7px; height: 4px; border-left: 2px solid var(--accent-fg); border-bottom: 2px solid var(--accent-fg); transform: translateY(-1px) rotate(-45deg); opacity: 0; }
:where(input[type=radio])::after { content: ""; width: 6px; height: 6px; border-radius: 50%; background: var(--accent-fg); opacity: 0; }
:where(input[type=checkbox]:checked, input[type=radio]:checked) { border-color: var(--accent); background: var(--accent); }
:where(input[type=checkbox]:checked, input[type=radio]:checked)::after { opacity: 1; }
:where(button, a, summary, [tabindex], input[type=checkbox], input[type=radio]):focus-visible { outline: 2px solid var(--accent); outline-offset: 1px; }
:where(a) { color: var(--accent-text, var(--accent)); }
:where(table) { border-collapse: collapse; font-size: 12px; }
:where(th, td) { padding: 5px 8px; border-bottom: 1px solid var(--border); text-align: left; vertical-align: top; }
:where(th) { color: var(--text-3); font-size: 11px; font-weight: 500; }
:where(code, kbd, pre) { font-family: var(--font-mono, monospace); font-size: 12px; }
::-webkit-scrollbar { width: 10px; height: 10px; }
::-webkit-scrollbar-thumb { background: var(--border-strong); border: 3px solid transparent; border-radius: 10px; background-clip: padding-box; }
::-webkit-scrollbar-track, ::-webkit-scrollbar-corner { background: transparent; }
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
<style>${BASE_CSS}</style>
<style>
  body { margin: 0; padding: 12px; box-sizing: border-box; background: ${opts.embedded ? "var(--bg)" : "transparent"}; color: var(--text); font-family: var(--font-sans, system-ui), system-ui, -apple-system, sans-serif; font-size: 13px; }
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
  title,
  fill = false,
  onOpenRecord,
  onOpenUrl,
  onQuery,
  onCopy,
  onError,
  onLog,
  onRequest,
  onSetParam,
  onOpenPage,
  onToast,
  onRefresh,
  params,
  context,
  events,
  loadDocument,
  onOpenModal,
  onCloseModal,
  onModalMessage,
}: {
  html: string;
  datasets: Record<string, unknown>;
  height: number;
  environments: FrameEnvironment[];
  /** Accessible title for the iframe (defaults to "Odx Artifact"). */
  title?: string;
  /** Fill the parent's height (full-screen view) instead of fitting the content. */
  fill?: boolean;
  onOpenRecord?: (model: string, id: number, environment?: string) => void;
  onOpenUrl?: (url: string) => void;
  onQuery?: (query: unknown) => Promise<unknown>;
  onCopy?: (text: string) => Promise<void>;
  /** An uncaught error in the artifact's code, with where it happened. */
  onError?: (message: string) => void;
  /** A console line the artifact printed. */
  onLog?: (level: string, message: string) => void;
  /** App state the page listens to with `odx.on(name)`, by name; each one is sent when it changes. */
  events?: Record<string, unknown>;
  /** `odx.request` (storage, write, openTerminal): only hosts that offer them pass it. */
  onRequest?: (kind: string, payload: unknown) => Promise<unknown>;
  /** Update a dashboard filter parameter from inside an artifact. */
  onSetParam?: (param: string, value: unknown, label?: string) => void;
  /** Switch to another dashboard page from inside an artifact. */
  onOpenPage?: (page: string) => void;
  /** Show a subtle host toast pill on the card. */
  onToast?: (text: string, tone: ArtifactToastTone) => void;
  /** Trigger a widget refresh from inside an artifact (rate-limited). */
  onRefresh?: () => void;
  /** Active dashboard parameter values exposed to the artifact in `odx.params` and `onData`. */
  params?: Record<string, unknown>;
  /** What the host opened it for (a plugin page: the environment), as `odx.context`. */
  context?: unknown;
  /** Hands the document to the host and resolves the URL to load it from. Without it the frame uses srcdoc,
   * which inherits the app's CSP and so runs no inline script (fine for tests, not for the app). */
  loadDocument?: (doc: string) => Promise<string>;
  /** Internal: nested modal frame delegates back to the parent modal host. */
  onOpenModal?: (modal: ArtifactModal) => void;
  onCloseModal?: () => void;
  onModalMessage?: (data: unknown) => void;
}) {
  const iframeRef = useRef<HTMLIFrameElement>(null);
  const readyRef = useRef(false);
  const lastOpenRef = useRef(0);
  const lastCopyRef = useRef(0);
  const lastRefreshRef = useRef(0);
  const inflightRef = useRef(0);
  const [modal, setModal] = useState<ArtifactModal | null>(null);
  const [selectMenu, setSelectMenu] = useState<ArtifactSelectMenu | null>(null);
  const selectMenuRef = useRef<HTMLDivElement>(null);
  const pickSelectOption = (index: number) => {
    setSelectMenu(null);
    iframeRef.current?.contentWindow?.postMessage({ type: "odx:select_pick", index }, "*");
  };
  useEffect(() => {
    if (!selectMenu) return;
    const closeOutside = (e: PointerEvent) => {
      if (!selectMenuRef.current?.contains(e.target as Node)) setSelectMenu(null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") { e.preventDefault(); setSelectMenu(null); }
      else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        setSelectMenu((cur) => {
          if (!cur || !cur.options.length) return cur;
          const step = e.key === "ArrowDown" ? 1 : -1;
          let next = cur.activeIndex;
          for (let i = 0; i < cur.options.length; i++) {
            next = (next + step + cur.options.length) % cur.options.length;
            if (!cur.options[next].disabled) break;
          }
          return { ...cur, activeIndex: next };
        });
      } else if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        const opt = selectMenu.options[selectMenu.activeIndex];
        if (opt && !opt.disabled) pickSelectOption(opt.index);
      }
    };
    const onScroll = () => setSelectMenu(null);
    document.addEventListener("pointerdown", closeOutside);
    window.addEventListener("keydown", onKey);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onScroll);
    return () => {
      document.removeEventListener("pointerdown", closeOutside);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onScroll);
    };
  }, [selectMenu]);
  useLayoutEffect(() => {
    if (!selectMenu || !selectMenuRef.current) return;
    const menuWidth = selectMenuRef.current.offsetWidth;
    const clampedLeft = Math.max(8, Math.min(selectMenu.left, window.innerWidth - menuWidth - 8));
    if (clampedLeft !== selectMenu.left) setSelectMenu((cur) => cur ? { ...cur, left: clampedLeft } : cur);
  }, [selectMenu]);
  const handlers = useRef({ onOpenRecord, onOpenUrl, onQuery, onCopy, onError, onLog, onRequest, onSetParam, onOpenPage, onToast, onRefresh, onOpenModal, onCloseModal, onModalMessage });
  handlers.current = { onOpenRecord, onOpenUrl, onQuery, onCopy, onError, onLog, onRequest, onSetParam, onOpenPage, onToast, onRefresh, onOpenModal, onCloseModal, onModalMessage };
  const [frameHeight, setFrameHeight] = useState(height);
  const theme = useTheme();
  const themeKey = useThemeKey();
  const latest = useRef({ datasets, environments, theme, params, context, events });
  latest.current = { datasets, environments, theme, params, context, events };
  // What each event last sent, so only changes go out.
  const sentEvents = useRef<Record<string, string>>({});

  useEffect(() => {
    setFrameHeight(height);
  }, [height]);

  // Built once per html: theme switches arrive as messages, so the artifact keeps its state.
  const srcDoc = useMemo(() => buildDocument({ html, theme: latest.current.theme, tokens: readThemeTokens() }), [html]);
  const [src, setSrc] = useState<string | null>(null);
  // The document that said it is ready. Until then WebKit paints a frame opaque white, whatever its CSS, so it stays unseen.
  const [shown, setShown] = useState<string | null>(null);
  const current = useRef<string | null>(null);
  current.current = loadDocument ? src : srcDoc;
  const [loadError, setLoadError] = useState("");
  const loadRef = useRef(loadDocument);
  loadRef.current = loadDocument;
  useEffect(() => {
    const load = loadRef.current;
    if (!load) return;
    let live = true;
    readyRef.current = false;
    // The old document stays until the new one is ready: going through about:blank first could cancel the next
    // navigation in WebKit and leave the frame empty.
    setLoadError("");
    load(srcDoc).then(
      (url) => { if (live) setSrc(url); },
      (reason: unknown) => { if (live) setLoadError(formatAppError(normalizeAppError(reason))); },
    );
    return () => { live = false; };
  }, [srcDoc]);

  // Nothing is sent before the artifact says it is ready; "ready" then sends everything current.
  const send = (kind: "data" | "theme" | "events") => {
    const win = iframeRef.current?.contentWindow;
    if (!win || !readyRef.current) return;
    const now = latest.current;
    if (kind === "events") {
      for (const [name, data] of Object.entries(now.events ?? {})) {
        const json = JSON.stringify(data);
        if (sentEvents.current[name] === json) continue;
        sentEvents.current[name] = json;
        win.postMessage({ type: "odx:event", name, data }, "*");
      }
    } else if (kind === "data") {
      const payload: Payload = {
        datasets: now.datasets,
        environments: now.environments,
        ...(now.params === undefined ? {} : { params: now.params }),
        ...(now.context === undefined ? {} : { context: now.context }),
      };
      win.postMessage({ type: "odx:data", payload }, "*");
    } else {
      win.postMessage({ type: "odx:theme", theme: now.theme, css: tokensCss(readThemeTokens()) }, "*");
    }
  };

  useEffect(() => send("data"), [datasets, environments, params, context]);
  useEffect(() => send("theme"), [theme, themeKey]);
  useEffect(() => send("events"), [events]);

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
      const msg = ev.data as { type?: unknown; key?: unknown; id?: unknown; model?: unknown; height?: unknown; url?: unknown; text?: unknown; query?: unknown; environment?: unknown; message?: unknown; where?: unknown; kind?: unknown; payload?: unknown; level?: unknown; title?: unknown; html?: unknown; width?: unknown; param?: unknown; value?: unknown; label?: unknown; page?: unknown; tone?: unknown; rect?: unknown; selectedIndex?: unknown; options?: unknown; data?: unknown } | null;
      if (!msg || typeof msg !== "object") return;
      const h = handlers.current;
      if (msg.type === "odx:ready") {
        readyRef.current = true;
        setShown(current.current);
        sentEvents.current = {};
        send("theme");
        send("data");
        send("events");
      } else if (msg.type === "odx:query") {
        if (!h.onQuery) return fail(msg.id, "live queries are not available here");
        if (inflightRef.current >= MAX_INFLIGHT_QUERIES) return fail(msg.id, "too many queries at once; wait for the previous ones");
        inflightRef.current++;
        h.onQuery(msg.query)
          .then((data) => reply(msg.id, { ok: true, data }), (reason: unknown) => fail(msg.id, formatAppError(normalizeAppError(reason))))
          .finally(() => { inflightRef.current--; });
      } else if (msg.type === "odx:request" && typeof msg.kind === "string") {
        if (!h.onRequest) return fail(msg.id, "not available here");
        if (inflightRef.current >= MAX_INFLIGHT_QUERIES) return fail(msg.id, "too many requests at once; wait for the previous ones");
        inflightRef.current++;
        h.onRequest(msg.kind, msg.payload)
          .then((data) => reply(msg.id, { ok: true, data: data ?? null }), (reason: unknown) => fail(msg.id, reason instanceof Error ? reason.message : formatAppError(normalizeAppError(reason))))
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
      } else if (msg.type === "odx:zoom" && isZoomKey(msg.key)) {
        // Only while the user is in this page: it could send the message on its own.
        if (document.activeElement === iframeRef.current) changeZoom(msg.key);
      } else if (msg.type === "odx:log" && typeof msg.message === "string" && typeof msg.level === "string") {
        h.onLog?.(msg.level, msg.message.slice(0, 2000));
      } else if (msg.type === "odx:resize" && typeof msg.height === "number" && msg.height >= MIN_HEIGHT && msg.height <= MAX_HEIGHT) {
        setFrameHeight(Math.round(msg.height));
      } else if (msg.type === "odx:open_modal" && typeof msg.html === "string") {
        const next: ArtifactModal = {
          title: typeof msg.title === "string" ? msg.title.slice(0, 160) : "",
          html: msg.html.slice(0, MAX_MODAL_HTML_CHARS),
          width: parseModalWidth(msg.width),
          height: parseModalHeight(msg.height),
        };
        if (h.onOpenModal) h.onOpenModal(next);
        else setModal(next);
      } else if (msg.type === "odx:close_modal") {
        if (h.onCloseModal) h.onCloseModal();
        else setModal(null);
      } else if (msg.type === "odx:modal_message") {
        h.onModalMessage?.(msg.data ?? null);
      } else if (msg.type === "odx:set_param" && typeof msg.param === "string" && msg.param) {
        h.onSetParam?.(msg.param, msg.value ?? null, typeof msg.label === "string" ? msg.label : undefined);
      } else if (msg.type === "odx:open_page" && typeof msg.page === "string" && msg.page) {
        h.onOpenPage?.(msg.page);
      } else if (msg.type === "odx:toast" && typeof msg.text === "string" && msg.text.trim()) {
        const tone: ArtifactToastTone = msg.tone === "ok" || msg.tone === "info" || msg.tone === "warn" || msg.tone === "danger" ? msg.tone : "info";
        h.onToast?.(msg.text.slice(0, 240), tone);
      } else if (msg.type === "odx:refresh") {
        const now = Date.now();
        if (now - lastRefreshRef.current >= 1000) {
          lastRefreshRef.current = now;
          h.onRefresh?.();
        }
      } else if (msg.type === "odx:open_select" && Array.isArray(msg.options) && msg.rect && typeof msg.rect === "object") {
        const frameRect = iframeRef.current?.getBoundingClientRect();
        if (!frameRect) return;
        const r = msg.rect as { left?: unknown; top?: unknown; bottom?: unknown; width?: unknown };
        if (typeof r.left !== "number" || typeof r.top !== "number" || typeof r.bottom !== "number" || typeof r.width !== "number") return;
        const opts: SelectOptionItem[] = msg.options
          .filter((o): o is Record<string, unknown> => Boolean(o && typeof o === "object"))
          .map((o, i) => ({
            index: typeof o.index === "number" ? o.index : i,
            value: typeof o.value === "string" ? o.value : "",
            label: typeof o.label === "string" ? o.label : "",
            disabled: Boolean(o.disabled),
          }));
        if (!opts.length) return;
        const maxHeight = Math.min(260, window.innerHeight - 16);
        const topEdge = frameRect.top + r.top;
        const bottomEdge = frameRect.top + r.bottom;
        const below = window.innerHeight - bottomEdge;
        const above = topEdge;
        const openBelow = below >= Math.min(maxHeight, opts.length * 32 + 8) || below >= above;
        const availableHeight = openBelow ? Math.min(maxHeight, below - 8) : Math.min(maxHeight, above - 8);
        const selectedIndex = typeof msg.selectedIndex === "number" && msg.selectedIndex >= 0 && msg.selectedIndex < opts.length ? msg.selectedIndex : 0;
        setSelectMenu({
          ...(openBelow ? { top: bottomEdge + 4 } : { bottom: window.innerHeight - topEdge + 4 }),
          left: Math.max(8, Math.min(frameRect.left + r.left, window.innerWidth - r.width - 8)),
          width: r.width,
          maxHeight: Math.max(80, availableHeight),
          selectedIndex,
          activeIndex: selectedIndex,
          options: opts,
        });
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  if (loadError) return <Banner tone="danger" role="alert">{loadError}</Banner>;
  return (
    <>
      <iframe
        // A new frame per document, so each change of code is a fresh navigation.
        key={loadDocument ? src ?? "" : undefined}
        ref={iframeRef}
        title={title || "Odx Artifact"}
        sandbox="allow-scripts"
        {...(loadDocument ? { src: src ?? "about:blank" } : { srcDoc })}
        className={cx("w-full border-0 rounded-sm bg-transparent", fill && "h-full", (shown === null || shown !== current.current) && "opacity-0")}
        style={fill ? undefined : { height: frameHeight }}
        data-testid="dashboard-artifact-frame"
      />
      {selectMenu && createPortal(
        <div
          ref={selectMenuRef}
          role="listbox"
          className="select-menu fixed z-130 overflow-auto p-[3px] border border-line-strong rounded-md bg-surface shadow-pop"
          style={{
            top: selectMenu.top ?? "auto",
            bottom: selectMenu.bottom ?? "auto",
            left: selectMenu.left,
            minWidth: selectMenu.width,
            maxWidth: "min(360px, calc(100vw - 16px))",
            maxHeight: selectMenu.maxHeight,
          }}
        >
          {selectMenu.options.map((opt) => (
            <div
              key={opt.index}
              role="option"
              aria-selected={opt.index === selectMenu.selectedIndex}
              aria-disabled={opt.disabled || undefined}
              className={selectOption(opt.index === selectMenu.activeIndex)}
              style={opt.disabled ? { opacity: 0.45, pointerEvents: "none" } : undefined}
              onMouseEnter={() => setSelectMenu((cur) => cur ? { ...cur, activeIndex: opt.index } : cur)}
              onMouseDown={(e) => { e.preventDefault(); if (!opt.disabled) pickSelectOption(opt.index); }}
            >
              <span className="inline-flex items-center w-5 flex-[0_0_20px] text-accent-text [&_.icon]:size-[13px]" aria-hidden="true">
                {opt.index === selectMenu.selectedIndex && <Icon name="check" />}
              </span>
              <span>{opt.label}</span>
            </div>
          ))}
        </div>,
        document.body,
      )}
      {modal && (
        <Dialog.Root open onOpenChange={(open) => { if (!open) setModal(null); }}>
          <Dialog.Portal>
            <Dialog.Overlay className={dialogOverlay} />
            <Dialog.Content
              className={`${dialogContent} max-h-[85dvh] p-0 gap-0 grid-rows-[auto_minmax(0,1fr)] overflow-hidden`}
              style={{ width: modalWidthCss(modal.width), height: modalHeightCss(modal.height) }}
              aria-describedby={undefined}
            >
              <header className="flex items-center justify-between gap-2 px-3.5 py-2.5 border-b border-line bg-surface shrink-0">
                <Dialog.Title className="m-0 text-sm font-semibold text-fg truncate">
                  {modal.title || title || "Odx"}
                </Dialog.Title>
                <Dialog.Close asChild>
                  <IconButton aria-label="Close"><Icon name="x" /></IconButton>
                </Dialog.Close>
              </header>
              <div className={modal.height === "auto" ? "min-h-0 overflow-y-auto bg-bg" : "min-h-0 bg-bg"}>
                <ArtifactFrame
                  html={modal.html}
                  datasets={datasets}
                  height={typeof modal.height === "number" ? modal.height : 240}
                  environments={environments}
                  title={modal.title || title}
                  fill={modal.height !== "auto"}
                  onOpenRecord={onOpenRecord}
                  onOpenUrl={onOpenUrl}
                  onQuery={onQuery}
                  onCopy={onCopy}
                  onError={onError}
                  onLog={onLog}
                  onRequest={onRequest}
                  onSetParam={onSetParam}
                  onOpenPage={onOpenPage}
                  onToast={onToast}
                  onRefresh={onRefresh}
                  params={params}
                  context={context}
                  events={events}
                  loadDocument={loadDocument}
                  onOpenModal={setModal}
                  onCloseModal={() => setModal(null)}
                  onModalMessage={(data) => iframeRef.current?.contentWindow?.postMessage({ type: "odx:modal_message", data }, "*")}
                />
              </div>
            </Dialog.Content>
          </Dialog.Portal>
        </Dialog.Root>
      )}
    </>
  );
}
