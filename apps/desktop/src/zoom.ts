import { getCurrentWebview } from "@tauri-apps/api/webview";
import { readPref, writePref } from "./prefs";

const KEY = "odx.zoom";
const MIN = 50;
const MAX = 200;
const STEP = 10;

const readZoom = () => readPref(KEY, (raw) => { const pct = Number(raw); return pct >= MIN && pct <= MAX ? pct : undefined; }, 100);
// The webview's own zoom, not CSS: positions measured in the page (menus, tooltips, drags) stay right.
const show = (pct: number) => void getCurrentWebview().setZoom(pct / 100).catch(() => undefined);

/** The keys that change the scale, for pages in a frame, which get their own key presses. */
export const isZoomKey = (key: unknown): key is string => typeof key === "string" && ["+", "=", "-", "0"].includes(key);

export function changeZoom(key: string) {
  const pct = key === "0" ? 100 : Math.min(MAX, Math.max(MIN, readZoom() + (key === "-" ? -STEP : STEP)));
  writePref(KEY, String(pct));
  show(pct);
}

export function restoreZoom() {
  if (readZoom() !== 100) show(readZoom());
}
