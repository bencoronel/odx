import { useEffect, useState, useSyncExternalStore } from "react";
import { usePageVisible } from "./pageVisibility";
import { formatDateTime, formatRelativeTime } from "./i18n/format";

/** Run the countdown clock only while needed, and only while its page is on screen. */
export function useNow(wanted: boolean, intervalMs = 1000): number {
  const [now, setNow] = useState(Date.now);
  const pageVisible = usePageVisible();
  const active = wanted && pageVisible;
  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), intervalMs);
    return () => window.clearInterval(timer);
  }, [active, intervalMs]);
  return now;
}

// One time for every user of the clock, so two parts of a page never disagree on whether something expired.
let clock = Date.now();
const ticking = new Set<() => void>();
let ticker = 0;
function onTick(listener: () => void) {
  if (!ticking.size) {
    clock = Date.now();
    ticker = window.setInterval(() => { clock = Date.now(); for (const run of [...ticking]) run(); }, 1000);
  }
  ticking.add(listener);
  return () => { ticking.delete(listener); if (!ticking.size) window.clearInterval(ticker); };
}
const never = () => () => undefined;

/** A value read from the clock every second while its page is on screen. Renders only when the value changes, and all
 * users share one timer, so a long list can have one per row. */
export function useClock<T extends string | number | undefined>(read: (now: number) => T): T {
  // Stopped, it may be far behind: a first render sets it, and then the first subscriber.
  const visible = usePageVisible();
  if (!ticking.size && Date.now() - clock >= 1000) clock = Date.now();
  return useSyncExternalStore(visible ? onTick : never, () => read(clock));
}

/** Clock for a deadline shown in minutes: every 30 s, every second for the last two minutes, stopped once it passes. */
export function useExpiryClock(at: number): number {
  const [now, setNow] = useState(Date.now);
  const pageVisible = usePageVisible();
  useEffect(() => {
    if (!Number.isFinite(at) || !pageVisible) return;
    let timer = 0;
    const tick = () => {
      const current = Date.now();
      setNow(current);
      // Never sleep past the point where seconds start to show.
      if (at > current) timer = window.setTimeout(tick, Math.max(1000, Math.min(30_000, at - current - 120_000)));
    };
    tick();
    return () => window.clearTimeout(timer);
  }, [at, pageVisible]);
  return now;
}

export function formatRemaining(ms: number, units: { hour: string; minute: string }): string {
  if (ms <= 0) return "0:00";
  const total = Math.ceil(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h} ${units.hour} ${String(m).padStart(2, "0")} ${units.minute}` : `${m}:${s}`;
}

/** Relative time for recent events; date for older events. */
export function relativeTime(iso: string, now = Date.now()): string {
  const elapsed = Math.max(0, (now - Date.parse(iso)) / 1000);
  // Pick the unit by the rounded value, so 59.5 minutes reads "1 hour ago", never "60 minutes ago".
  const seconds = Math.round(elapsed), minutes = Math.round(elapsed / 60), hours = Math.round(elapsed / 3600), days = Math.round(elapsed / 86400);
  if (seconds < 60) return formatRelativeTime(-seconds, "second");
  if (minutes < 60) return formatRelativeTime(-minutes, "minute");
  if (hours < 24) return formatRelativeTime(-hours, "hour");
  if (days < 30) return formatRelativeTime(-days, "day");
  return formatDateTime(new Date(iso), { day: "2-digit", month: "2-digit", year: "numeric" });
}
