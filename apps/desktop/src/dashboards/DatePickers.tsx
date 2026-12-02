import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../Icon";
import { IconButton, cx } from "../ui";

const trigger = "h-7 min-w-36 inline-flex items-center gap-1.5 px-[9px] border border-line-strong rounded-md bg-surface-2 text-fg text-base cursor-pointer transition-[border-color,box-shadow] duration-120 hover:border-accent focus-visible:border-accent focus-visible:shadow-[0_0_0_3px_var(--accent-soft)] focus-visible:outline-none";
const cell = "h-7 rounded-md border-0 text-xs cursor-pointer";

function pad(n: number): string {
  return String(n).padStart(2, "0");
}

/** A themed popover under its trigger; closes on Escape or a click outside. */
function Popover({ label, text, children, open, setOpen }: {
  label: string;
  text: string;
  children: ReactNode;
  open: boolean;
  setOpen: (open: boolean) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => { if (!box.current?.contains(e.target as Node)) setOpen(false); };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") setOpen(false); };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", esc);
    return () => { document.removeEventListener("pointerdown", outside); document.removeEventListener("keydown", esc); };
  }, [open, setOpen]);
  return (
    <div ref={box} className="relative">
      <button type="button" className={trigger} aria-label={label} aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="clock" className="text-fg-3" />
        <span className="flex-1 text-left capitalize">{text}</span>
      </button>
      {open && (
        <div role="dialog" aria-label={label} className="absolute left-0 top-full mt-1 z-30 w-64 p-2 bg-surface border border-line rounded-md shadow-pop">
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
      <IconButton size="sm" aria-label={t("dashboards.previous")} onClick={onPrev}><Icon name="chevron" className="rotate-90" /></IconButton>
      <span className="text-sm font-semibold text-fg capitalize">{title}</span>
      <IconButton size="sm" aria-label={t("dashboards.next")} onClick={onNext}><Icon name="chevron" className="-rotate-90" /></IconButton>
    </div>
  );
}

/** Picks a month ("YYYY-MM") from a year's grid. */
export function MonthPicker({ label, value, onChange }: { label: string; value: string; onChange: (month: string) => void }) {
  const { i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const [y, m] = value.split("-").map(Number);
  const [year, setYear] = useState(y);
  useEffect(() => { if (open) setYear(y); }, [open, y]);
  const fmt = (month: number, style: "short" | "long") =>
    new Date(2000, month - 1, 1).toLocaleDateString(i18n.language, { month: style });
  const now = new Date();
  return (
    <Popover label={label} text={`${fmt(m, "long")} ${y}`} open={open} setOpen={setOpen}>
      <Header title={String(year)} onPrev={() => setYear(year - 1)} onNext={() => setYear(year + 1)} />
      <div className="grid grid-cols-3 gap-1">
        {Array.from({ length: 12 }, (_, i) => i + 1).map((month) => {
          const selected = year === y && month === m;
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
export function DatePicker({ label, value, onChange }: { label: string; value: string; onChange: (date: string) => void }) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const today = new Date();
  const todayKey = `${today.getFullYear()}-${pad(today.getMonth() + 1)}-${pad(today.getDate())}`;
  const base = value ? new Date(`${value}T00:00:00`) : today;
  const [view, setView] = useState({ y: base.getFullYear(), m: base.getMonth() });
  useEffect(() => { if (open) setView({ y: base.getFullYear(), m: base.getMonth() }); }, [open]); // eslint-disable-line react-hooks/exhaustive-deps
  const first = new Date(view.y, view.m, 1);
  const lead = (first.getDay() + 6) % 7;
  const days = new Date(view.y, view.m + 1, 0).getDate();
  const weekdays = Array.from({ length: 7 }, (_, i) => new Date(2024, 0, 1 + i).toLocaleDateString(i18n.language, { weekday: "narrow" }));
  const move = (delta: number) => setView(({ y, m }) => ({ y: m + delta < 0 ? y - 1 : m + delta > 11 ? y + 1 : y, m: (m + delta + 12) % 12 }));
  const text = value ? new Date(`${value}T00:00:00`).toLocaleDateString(i18n.language, { day: "numeric", month: "short", year: "numeric" }) : t("dashboards.all");
  return (
    <Popover label={label} text={text} open={open} setOpen={setOpen}>
      <Header title={first.toLocaleDateString(i18n.language, { month: "long", year: "numeric" })} onPrev={() => move(-1)} onNext={() => move(1)} />
      <div className="grid grid-cols-7 gap-0.5 text-center">
        {weekdays.map((d, i) => <span key={i} className="text-2xs text-fg-3 py-0.5 uppercase">{d}</span>)}
        {Array.from({ length: lead }, (_, i) => <span key={`l${i}`} />)}
        {Array.from({ length: days }, (_, i) => i + 1).map((day) => {
          const key = `${view.y}-${pad(view.m + 1)}-${pad(day)}`;
          const selected = key === value;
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
