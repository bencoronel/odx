import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { ipc, type DashboardParam, type ParamOption } from "../ipc";
import { Icon } from "../Icon";
import Select from "../Select";
import { Button, Chip, IconButton, cx } from "../ui";
import { ALL_DATE_RANGE, DatePicker, DateRangePicker, MonthPicker } from "./DatePickers";

export type ParamValues = Record<string, unknown>;

export function currentMonth(today = new Date()): string {
  return `${today.getFullYear()}-${String(today.getMonth() + 1).padStart(2, "0")}`;
}

export function shiftMonth(month: string, delta: number): string {
  const match = /^(\d{4})-(\d{2})$/.exec(month.trim());
  const base = match ? { y: Number(match[1]), m: Number(match[2]) } : null;
  const [y, m] = base && base.m >= 1 && base.m <= 12 ? [base.y, base.m] : currentMonth().split("-").map(Number);
  const index = y * 12 + (m - 1) + delta;
  return `${Math.floor(index / 12)}-${String((index % 12) + 1).padStart(2, "0")}`;
}

// Same look as the app's inputs and Select.
export const control = "h-7 px-[9px] border border-line-strong rounded-md bg-surface-2 text-fg text-base transition-[border-color,box-shadow] duration-120 hover:border-accent focus-visible:border-accent focus-visible:shadow-[0_0_0_3px_var(--accent-soft)] focus-visible:outline-none";

function asList(value: unknown): unknown[] {
  return Array.isArray(value) ? value : value === undefined || value === null || value === "" ? [] : [value];
}

/** Searches a record parameter's model by name and keeps the picks with their labels. */
function RecordPicker({
  dashboardId,
  param,
  value,
  allValues,
  labels,
  onPick,
}: {
  dashboardId: string;
  param: Extract<DashboardParam, { kind: "record" }>;
  value: unknown;
  allValues: ParamValues;
  labels: Record<string, string>;
  onPick: (value: unknown, option?: ParamOption) => void;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [options, setOptions] = useState<ParamOption[]>([]);
  const [openList, setOpenList] = useState(false);
  const [active, setActive] = useState(-1);
  const listId = useId();
  const request = useRef(0);
  const paramsKey = JSON.stringify(allValues);
  useEffect(() => {
    if (!openList) return;
    const current = ++request.current;
    const timer = window.setTimeout(() => {
      ipc.dashboardParamOptions(dashboardId, param.id, query, allValues)
        .then((found) => { if (current === request.current) { setOptions(found); setActive(-1); } })
        .catch(() => { if (current === request.current) setOptions([]); });
    }, 200);
    return () => window.clearTimeout(timer);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dashboardId, param.id, query, openList, paramsKey]);

  const picked = asList(value);
  const choose = (option: ParamOption) => {
    const id = /^-?\d+$/.test(option.value) ? Number(option.value) : option.value;
    onPick(param.multiple ? [...picked.filter((p) => p !== id), id] : id, option);
    setQuery("");
    setOpenList(false);
  };
  const shown = openList && options.length > 0;
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!openList) setOpenList(true);
      if (options.length) setActive((i) => (e.key === "ArrowDown" ? (i + 1) % options.length : (i <= 0 ? options.length : i) - 1));
    } else if (e.key === "Enter" && shown && options[active]) {
      e.preventDefault();
      choose(options[active]);
    } else if (e.key === "Escape" && openList) {
      // Only the list closes; a dialog around it stays open.
      e.preventDefault();
      e.stopPropagation();
      setOpenList(false);
    }
  };
  return (
    <div className="relative flex items-center gap-1 flex-wrap">
      {picked.map((id) => (
        <Chip key={String(id)}>
          {labels[String(id)] ?? String(id)}
          <button
            type="button"
            className="ml-1 bg-transparent border-0 p-0 cursor-pointer text-fg-3 hover:text-fg"
            aria-label={t("dashboards.removeValue")}
            onClick={() => onPick(param.multiple ? picked.filter((p) => p !== id) : null)}
          >
            ×
          </button>
        </Chip>
      ))}
      {(param.multiple || picked.length === 0) && (
        <input
          className={cx(control, "w-36")}
          value={query}
          placeholder={t("dashboards.searchRecord")}
          aria-label={param.label}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={shown}
          aria-controls={listId}
          aria-activedescendant={shown && active >= 0 ? `${listId}-${active}` : undefined}
          onFocus={() => setOpenList(true)}
          // Options take the mouse press without focus (preventDefault), so a blur means the user left the picker.
          onBlur={() => setOpenList(false)}
          onKeyDown={onKeyDown}
          onChange={(e) => { setQuery(e.target.value); setOpenList(true); }}
        />
      )}
      {shown && (
        <ul id={listId} role="listbox" aria-label={param.label} className="absolute left-0 top-full mt-1 z-30 m-0 p-1 list-none min-w-48 max-h-64 overflow-auto bg-surface border border-line rounded-sm shadow-pop">
          {options.map((o, i) => (
            <li
              key={o.value}
              id={`${listId}-${i}`}
              role="option"
              aria-selected={i === active}
              className={cx("text-xs px-2 py-1 rounded-sm cursor-pointer hover:bg-surface-2 text-fg", i === active && "bg-surface-2")}
              onMouseDown={(e) => { e.preventDefault(); choose(o); }}
            >
              {o.label}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** The dashboard's global filters; every change reruns the widgets on screen. */
export function FilterBar({
  dashboardId,
  params,
  values,
  onChange,
  clickedLabels,
}: {
  dashboardId: string;
  params: DashboardParam[];
  values: ParamValues;
  onChange: (values: ParamValues) => void;
  /** Labels of values a widget click set (a bar's or row's name for its id). */
  clickedLabels?: Record<string, string>;
}) {
  const { t } = useTranslation();
  // Labels of picked records, so chips read names rather than ids.
  const [picked, setLabels] = useState<Record<string, string>>({});
  const labels = clickedLabels ? { ...clickedLabels, ...picked } : picked;
  const set = (id: string, value: unknown) => onChange({ ...values, [id]: value });
  const changed = params.some((p) => p.kind !== "month" && p.kind !== "date_range" && asList(values[p.id]).length > 0)
    || params.some((p) => p.kind === "date_range" && (
      p.default_preset
        ? values[p.id] !== undefined
        : values[p.id] !== undefined && values[p.id] !== null && values[p.id] !== "" && values[p.id] !== ALL_DATE_RANGE
    ))
    || params.some((p) => p.kind === "month" && values[p.id] !== undefined && values[p.id] !== currentMonth());

  return (
    <div className="flex items-center gap-x-4 gap-y-2 flex-wrap px-3 py-2 border border-line rounded-md bg-surface-2/40" role="search" aria-label={t("dashboards.filters")}>
      <Icon name="filter" className="text-fg-3" />
      {params.map((p) => (
        <div key={p.id} className="flex items-center gap-1.5">
          <span className="text-xs text-fg-2">{p.label}</span>
          {p.kind === "month" && (() => {
            const month = typeof values[p.id] === "string" ? (values[p.id] as string) : currentMonth();
            return (
              <div className="flex items-center gap-0.5">
                <IconButton size="sm" aria-label={t("dashboards.previousMonth")} onClick={() => set(p.id, shiftMonth(month, -1))}>
                  <Icon name="chevron" className="rotate-180" />
                </IconButton>
                <MonthPicker label={p.label} value={month} onChange={(m) => set(p.id, m)} />
                <IconButton size="sm" aria-label={t("dashboards.nextMonth")} onClick={() => set(p.id, shiftMonth(month, 1))}>
                  <Icon name="chevron" />
                </IconButton>
              </div>
            );
          })()}
          {p.kind === "date" && (
            <DatePicker label={p.label} value={typeof values[p.id] === "string" ? (values[p.id] as string) : ""} onChange={(d) => set(p.id, d || null)} />
          )}
          {p.kind === "date_range" && (
            <DateRangePicker label={p.label} value={values[p.id]} defaultPreset={p.default_preset} onChange={(range) => set(p.id, range)} />
          )}
          {p.kind === "select" && !p.multiple && (
            <Select
              className="w-44"
              label={p.label}
              value={String(values[p.id] ?? "")}
              onChange={(v) => set(p.id, v || null)}
              options={[{ value: "", label: t("dashboards.all") }, ...p.options]}
            />
          )}
          {p.kind === "select" && p.multiple && (
            <div className="flex items-center gap-1 flex-wrap">
              {p.options.map((o) => {
                const picked = asList(values[p.id]);
                const on = picked.includes(o.value);
                return (
                  <button
                    key={o.value}
                    type="button"
                    aria-pressed={on}
                    className={cx("h-6 px-2 text-2xs rounded-full border cursor-pointer", on ? "bg-accent text-accent-fg border-accent" : "bg-surface text-fg-2 border-line hover:text-fg")}
                    onClick={() => set(p.id, on ? picked.filter((v) => v !== o.value) : [...picked, o.value])}
                  >
                    {o.label}
                  </button>
                );
              })}
            </div>
          )}
          {p.kind === "record" && (
            <RecordPicker
              dashboardId={dashboardId}
              param={p}
              value={values[p.id]}
              allValues={values}
              labels={labels}
              onPick={(value, option) => {
                if (option) setLabels((prev) => ({ ...prev, [option.value]: option.label }));
                set(p.id, value);
              }}
            />
          )}
          {p.kind === "text" && (
            <input
              className={cx(control, "w-40")}
              aria-label={p.label}
              defaultValue={String(values[p.id] ?? "")}
              key={String(values[p.id] ?? "")}
              onKeyDown={(e) => { if (e.key === "Enter") set(p.id, (e.target as HTMLInputElement).value.trim() || null); }}
              onBlur={(e) => { const v = e.target.value.trim() || null; if (v !== (values[p.id] ?? null)) set(p.id, v); }}
            />
          )}
        </div>
      ))}
      {changed && (
        <Button size="sm" className="ml-auto" onClick={() => onChange({})}>
          {t("dashboards.resetFilters")}
        </Button>
      )}
    </div>
  );
}
