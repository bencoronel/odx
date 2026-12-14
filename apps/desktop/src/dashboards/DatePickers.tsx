import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useDismiss } from "../ContextMenu";
import { useTranslation } from "react-i18next";
import { Icon } from "../Icon";
import { Button, IconButton, cx } from "../ui";

const trigger = "h-7 min-w-36 inline-flex items-center gap-1.5 px-[9px] border border-line-strong rounded-md bg-surface-2 text-fg text-base cursor-pointer transition-[border-color,box-shadow] duration-120 hover:border-accent focus-visible:border-accent focus-visible:shadow-[0_0_0_3px_var(--accent-soft)] focus-visible:outline-none";
const cell = "h-7 rounded-md border-0 text-xs cursor-pointer";

function pad(n: number): string {
  return String(n).padStart(2, "0");
}

/** Parses a strict "YYYY-MM-DD" day string; returns null for malformed or rolled-over dates. */
function parseYmd(value: string): Date | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value.trim());
  if (!match) return null;
  const y = Number(match[1]);
  const m = Number(match[2]);
  const d = Number(match[3]);
  const date = new Date(y, m - 1, d);
  if (Number.isNaN(date.getTime()) || date.getFullYear() !== y || date.getMonth() !== m - 1 || date.getDate() !== d) {
    return null;
  }
  return date;
}

/** Parses a strict "YYYY-MM" month string; returns null if malformed or out of range. */
function parseYm(value: string): { y: number; m: number } | null {
  const match = /^(\d{4})-(\d{2})$/.exec(value.trim());
  if (!match) return null;
  const y = Number(match[1]);
  const m = Number(match[2]);
  if (!Number.isInteger(y) || y < 1 || y > 9999 || !Number.isInteger(m) || m < 1 || m > 12) return null;
  return { y, m };
}

/** Arrow keys move focus across a grid of buttons `cols` wide. */
const gridKeys = (cols: number) => (event: KeyboardEvent<HTMLElement>) => {
  const step = ({ ArrowLeft: -1, ArrowRight: 1, ArrowUp: -cols, ArrowDown: cols } as Record<string, number>)[event.key];
  if (!step) return;
  const cells = [...event.currentTarget.querySelectorAll("button")];
  const next = cells[cells.indexOf(document.activeElement as HTMLButtonElement) + step];
  if (!next) return;
  event.preventDefault();
  next.focus();
};

/** A themed popover under its trigger: focus moves in on open; Escape closes it and returns focus to the trigger. */
function Popover({ label, text, children, open, setOpen, wide = false, align = "start" }: {
  label: string;
  text: string;
  children: ReactNode;
  open: boolean;
  setOpen: (open: boolean) => void;
  wide?: boolean;
  align?: "start" | "end";
}) {
  const box = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  useDismiss(open, () => box.current, () => setOpen(false));
  useEffect(() => {
    if (open) (panel.current?.querySelector<HTMLElement>("[aria-pressed=true]") ?? panel.current?.querySelector<HTMLElement>("button"))?.focus();
  }, [open]);
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || !open) return;
    event.stopPropagation();
    setOpen(false);
    triggerRef.current?.focus();
  };
  return (
    <div ref={box} className="relative" onKeyDown={onKeyDown}>
      <button ref={triggerRef} type="button" className={trigger} aria-label={label} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="calendar" className="text-fg-3" />
        <span className="flex-1 text-left first-letter:uppercase">{text}</span>
      </button>
      {open && (
        <div
          ref={panel}
          role="dialog"
          aria-label={label}
          className={cx(
            "absolute top-full mt-1 z-30 p-2 bg-surface border border-line rounded-md shadow-pop max-w-[calc(100vw-16px)]",
            align === "end" ? "right-0" : "left-0",
            wide ? "w-80" : "w-64",
          )}
        >
          {children}
        </div>
      )}
    </div>
  );
}

function Header({ title, onPrev, onNext }: { title: string; onPrev: () => void; onNext: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="flex items-center justify-between mb-1.5">
      <IconButton size="sm" aria-label={t("dashboards.previous")} onClick={onPrev}><Icon name="chevron" className="rotate-180" /></IconButton>
      <span className="text-sm font-semibold text-fg capitalize">{title}</span>
      <IconButton size="sm" aria-label={t("dashboards.next")} onClick={onNext}><Icon name="chevron" /></IconButton>
    </div>
  );
}

/** Picks a month ("YYYY-MM") from a year's grid. */
export function MonthPicker({ label, value, onChange }: { label: string; value: string; onChange: (month: string) => void }) {
  const { i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const now = new Date();
  const parsed = parseYm(value);
  const y = parsed?.y ?? now.getFullYear();
  const m = parsed?.m ?? now.getMonth() + 1;
  const [year, setYear] = useState(y);
  useEffect(() => { if (open) setYear(y); }, [open, y]);
  const fmt = (month: number, style: "short" | "long") =>
    new Date(2000, month - 1, 1).toLocaleDateString(i18n.language, { month: style });
  return (
    <Popover label={label} text={`${fmt(m, "long")} ${y}`} open={open} setOpen={setOpen}>
      <Header title={String(year)} onPrev={() => setYear(year - 1)} onNext={() => setYear(year + 1)} />
      <div className="grid grid-cols-3 gap-1" onKeyDown={gridKeys(3)}>
        {Array.from({ length: 12 }, (_, i) => i + 1).map((month) => {
          const selected = parsed !== null && year === y && month === m;
          const current = year === now.getFullYear() && month === now.getMonth() + 1;
          return (
            <button
              key={month}
              type="button"
              aria-pressed={selected}
              className={cx(cell, "capitalize", selected ? "bg-accent text-accent-fg" : "bg-transparent text-fg hover:bg-surface-2", current && !selected && "ring-1 ring-accent")}
              onClick={() => { onChange(`${year}-${pad(month)}`); setOpen(false); }}
            >
              {fmt(month, "short")}
            </button>
          );
        })}
      </div>
    </Popover>
  );
}

/** Picks a day ("YYYY-MM-DD") from a month calendar, Monday first; empty means no filter. */
export function DatePicker({ label, value, onChange, placeholder, align }: {
  label: string;
  value: string;
  onChange: (date: string) => void;
  placeholder?: string;
  align?: "start" | "end";
}) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const today = new Date();
  const todayKey = `${today.getFullYear()}-${pad(today.getMonth() + 1)}-${pad(today.getDate())}`;
  const parsed = value ? parseYmd(value) : null;
  const base = parsed ?? today;
  const [view, setView] = useState({ y: base.getFullYear(), m: base.getMonth() });
  useEffect(() => { if (open) setView({ y: base.getFullYear(), m: base.getMonth() }); }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  const first = new Date(view.y, view.m, 1);
  const lead = (first.getDay() + 6) % 7;
  const days = new Date(view.y, view.m + 1, 0).getDate();
  const weekdays = Array.from({ length: 7 }, (_, i) => new Date(2024, 0, 1 + i).toLocaleDateString(i18n.language, { weekday: "narrow" }));
  const move = (delta: number) => setView(({ y, m }) => ({ y: m + delta < 0 ? y - 1 : m + delta > 11 ? y + 1 : y, m: (m + delta + 12) % 12 }));
  const text = parsed ? parsed.toLocaleDateString(i18n.language, { day: "numeric", month: "short", year: "numeric" }) : (placeholder ?? t("dashboards.all"));
  return (
    <Popover label={label} text={text} open={open} setOpen={setOpen} align={align}>
      <Header title={first.toLocaleDateString(i18n.language, { month: "long", year: "numeric" })} onPrev={() => move(-1)} onNext={() => move(1)} />
      <div className="grid grid-cols-7 gap-0.5 text-center" onKeyDown={gridKeys(7)}>
        {weekdays.map((d, i) => <span key={i} className="text-2xs text-fg-3 py-0.5 uppercase">{d}</span>)}
        {Array.from({ length: lead }, (_, i) => <span key={`l${i}`} />)}
        {Array.from({ length: days }, (_, i) => i + 1).map((day) => {
          const key = `${view.y}-${pad(view.m + 1)}-${pad(day)}`;
          const selected = parsed !== null && key === value;
          return (
            <button
              key={day}
              type="button"
              aria-pressed={selected}
              aria-label={key}
              className={cx(cell, selected ? "bg-accent text-accent-fg" : "bg-transparent text-fg hover:bg-surface-2", key === todayKey && !selected && "ring-1 ring-accent")}
              onClick={() => { onChange(key); setOpen(false); }}
            >
              {day}
            </button>
          );
        })}
      </div>
      <div className="flex justify-between mt-2">
        <button type="button" className="text-xs text-accent-text bg-transparent border-0 cursor-pointer" onClick={() => { onChange(todayKey); setOpen(false); }}>{t("dashboards.today")}</button>
        {value && <button type="button" className="text-xs text-fg-3 hover:text-fg bg-transparent border-0 cursor-pointer" onClick={() => { onChange(""); setOpen(false); }}>{t("dashboards.clearDate")}</button>}
      </div>
    </Popover>
  );
}

export const RANGE_PRESETS = ["today", "this_week", "this_month", "this_quarter", "ytd", "last_7_days", "last_30_days", "previous_month", "previous_quarter", "previous_year"] as const;
/** Explicit "all dates" value so clearing a range with a defaultPreset does not snap back to the default on UI or backend. */
export const ALL_DATE_RANGE = "__all__";
export type DateRange = string | { from: string; to: string };

/** A custom range from two days, in order. */
export const orderedRange = (a: string, b: string): DateRange => (a <= b ? { from: a, to: b } : { from: b, to: a });

/** A date range parameter: a preset (resolved by the backend when the widgets run) or custom from/to days, inclusive.
 * Unpicked (`undefined`), the parameter's default preset applies, or no filter. Explicitly cleared (`ALL_DATE_RANGE`, `""`, or `null`) stays "All". */
export function DateRangePicker({ label, value, defaultPreset, onChange }: {
  label: string;
  value: unknown;
  defaultPreset?: string;
  onChange: (range: DateRange | null) => void;
}) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const custom = value && typeof value === "object" && "from" in value && "to" in value ? (value as { from: string; to: string }) : null;
  const cleared = value === ALL_DATE_RANGE || value === "" || value === null;
  const preset = typeof value === "string" && !cleared ? value : value === undefined ? defaultPreset : undefined;
  const customFrom = custom?.from ?? "";
  const customTo = custom?.to ?? "";
  const [from, setFrom] = useState(customFrom);
  const [to, setTo] = useState(customTo);
  useEffect(() => {
    setFrom(customFrom);
    setTo(customTo);
  }, [customFrom, customTo]);
  const day = (d: string) => {
    const parsed = parseYmd(d);
    return parsed ? parsed.toLocaleDateString(i18n.language, { day: "numeric", month: "short", year: "numeric" }) : d;
  };
  const presetLabel = (p: string) => ((RANGE_PRESETS as readonly string[]).includes(p) ? t(`dashboards.rangePresets.${p as (typeof RANGE_PRESETS)[number]}`) : p);
  const text = custom ? `${day(custom.from)} – ${day(custom.to)}` : preset ? presetLabel(preset) : t("dashboards.all");
  return (
    <Popover label={label} text={text} open={open} setOpen={setOpen} wide>
      <div className="grid grid-cols-2 gap-0.5">
        {RANGE_PRESETS.map((p) => (
          <button key={p} type="button" aria-pressed={preset === p && !custom}
            className={cx(cell, "px-2 text-left", preset === p && !custom ? "bg-accent text-accent-fg" : "bg-transparent text-fg hover:bg-surface-2")}
            onClick={() => { onChange(p); setOpen(false); }}>
            {presetLabel(p)}
          </button>
        ))}
      </div>
      <div className="grid gap-1.5 mt-2 pt-2 border-t border-line">
        <span className="text-2xs text-fg-3">{t("dashboards.customRange")}</span>
        <div className="flex items-center gap-1.5">
          <DatePicker label={t("dashboards.rangeFrom")} placeholder={t("dashboards.rangeFrom")} value={from} onChange={setFrom} />
          <DatePicker label={t("dashboards.rangeTo")} placeholder={t("dashboards.rangeTo")} value={to} onChange={setTo} align="end" />
        </div>
        <div className="flex items-center justify-between">
          <button
            type="button"
            className="text-xs text-fg-3 hover:text-fg bg-transparent border-0 cursor-pointer"
            onClick={() => { setFrom(""); setTo(""); onChange(defaultPreset ? ALL_DATE_RANGE : null); setOpen(false); }}
          >
            {t("dashboards.clearDate")}
          </button>
          <Button size="sm" disabled={!from || !to} onClick={() => { onChange(orderedRange(from, to)); setOpen(false); }}>{t("dashboards.applyRange")}</Button>
        </div>
      </div>
    </Popover>
  );
}
