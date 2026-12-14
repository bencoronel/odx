import { useEffect, useState } from "react";

const LIST_WIDTH = { min: 220, max: 600, initial: 300 };
const clampWidth = (width: number) => Math.round(Math.min(LIST_WIDTH.max, Math.max(LIST_WIDTH.min, width)));
/** Default width for the window: 300 px up to about 1400 px wide, then a fifth of it, at most 440 px. */
const fitted = () => Math.round(Math.min(440, Math.max(LIST_WIDTH.initial, (typeof window === "undefined" ? 0 : window.innerWidth) * 0.21)));
const stored = (key: string) => { try { const value = Number(localStorage.getItem(key)); return value ? clampWidth(value) : null; } catch { return null; } };

/** List width, remembered on this computer under `storageKey` once the user resizes it; until then it follows the window. */
export function useListWidth(storageKey: string): [number, (width: number, persist?: boolean) => void] {
  const [width, set] = useState(() => stored(storageKey) ?? fitted());
  useEffect(() => {
    const resize = () => { if (stored(storageKey) === null) set(fitted()); };
    window.addEventListener("resize", resize);
    return () => window.removeEventListener("resize", resize);
  }, [storageKey]);
  return [width, (next, persist = true) => {
    const value = clampWidth(next);
    set(value);
    if (persist) try { localStorage.setItem(storageKey, String(value)); } catch { /* Optional preference. */ }
  }];
}

/** Drag, arrow keys or double-click (reset) to resize the list. `detail`: `width` is the panel on the right of the handle, so it grows leftwards. */
export function ListResizer({ width, setWidth, label, detail = false }: { width: number; setWidth: (width: number, persist?: boolean) => void; label: string; detail?: boolean }) {
  const sign = detail ? -1 : 1;
  return <div className="absolute z-3 inset-y-0 -right-1 w-[7px] cursor-col-resize touch-none after:absolute after:inset-y-0 after:left-[3px] after:w-px after:bg-transparent after:transition-colors after:duration-120 focus-visible:outline-none focus-visible:after:left-0.5 focus-visible:after:w-[3px] focus-visible:after:bg-accent max-sm:hidden" role="separator" aria-orientation="vertical" tabIndex={0}
    aria-label={label} aria-valuemin={LIST_WIDTH.min} aria-valuemax={LIST_WIDTH.max} aria-valuenow={width}
    onPointerDown={(e) => {
      e.preventDefault();
      const handle = e.currentTarget;
      const start = e.clientX - sign * width;
      handle.setPointerCapture(e.pointerId);
      let last = width;
      // Save once on release, not on every pointer move.
      const move = (event: PointerEvent) => { last = sign * (event.clientX - start); setWidth(last, false); };
      const stop = () => { setWidth(last); handle.removeEventListener("pointermove", move); handle.removeEventListener("pointerup", stop); handle.removeEventListener("pointercancel", stop); };
      handle.addEventListener("pointermove", move);
      handle.addEventListener("pointerup", stop);
      handle.addEventListener("pointercancel", stop);
    }}
    onDoubleClick={() => setWidth(fitted())}
    onKeyDown={(e) => {
      const step = e.shiftKey ? 64 : 16;
      if (e.key === "ArrowLeft") setWidth(width - sign * step);
      else if (e.key === "ArrowRight") setWidth(width + sign * step);
      else if (e.key === "Home") setWidth(LIST_WIDTH.min);
      else if (e.key === "End") setWidth(LIST_WIDTH.max);
      else return;
      e.preventDefault();
    }} />;
}
