import { useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useTranslation } from "react-i18next";
import { CellActions, TableBlock } from "./TableBlock";
import { cellText, exportFormats, rowsTable, saveTable, toJson, toMarkdown, toTsv, type ExportFormat, type Table } from "./table";
import type { Field } from "./shell/complete";
import { ipc } from "./ipc";
import { TooltipLayer } from "./TooltipLayer";
import { WindowTitleBar } from "./WindowTitleBar";
import { storedTheme } from "./windowState";
import { applyTheme, resolveTheme } from "./themes";
import SearchField from "./SearchField";
import { Icon, isIconName } from "./Icon";
import { useDismiss } from "./ContextMenu";
import { MoreMenu } from "./Menu";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { IconButton, Segment, Segmented, appWindow, cx, empty, filterCount, filterOption, filterOptions, searchIcon, searchInput } from "./ui";

/** `envId` and `context` let the window repeat its read to add a column; it can do nothing else with them. */
type Payload = { table: Table; footer?: string; fields?: Field[]; title?: string; envId?: string; context?: Record<string, unknown>;
  /** Plugin actions for the table's model: a click asks the main window to open the plugin on these rows. */
  actions?: { plugin: string; action: string; label: string; icon: string; model: string }[] };
// Taken once per window (the app hands each window its own table, once), outside React so StrictMode cannot ask twice.
const taken = invoke<Payload | null>("table_window_take").catch(() => null);
const copies = { TSV: toTsv, JSON: toJson, Markdown: toMarkdown };
/** Reads whose `fields` can grow by one column and run again as they were. */
const FETCHABLE = ["search_read", "read"];

/** A Terminal table in a window of its own, with a window's controls: filter, columns, table or records, copy and save.
 * Sorting, field labels and totals come with the table; nothing links back to the session it came from. */
export default function TableWindow() {
  const { t } = useTranslation();
  const [payload, setPayload] = useState<Payload | null | undefined>(undefined);
  const [data, setData] = useState<Table | null>(null);
  const [hidden, setHidden] = useState<string[]>([]);
  const [expanded, setExpanded] = useState(false);
  const [query, setQuery] = useState("");
  const [note, setNote] = useState<{ text: string; error?: boolean } | null>(null);
  useLayoutEffect(() => {
    void taken.then((taken) => { setPayload(taken); setData(taken?.table ?? null); });
    // Same theme as the main window: saved themes come from what it last applied.
    applyTheme(resolveTheme(storedTheme(), null, !!window.matchMedia?.("(prefers-color-scheme: light)").matches));
  }, []);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.ctrlKey && !event.altKey && !event.metaKey && event.key.toLowerCase() === "w") {
        event.preventDefault();
        void getCurrentWindow().close().catch(() => undefined);
        return;
      }
      if (event.key === "Escape" && !(event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement)) {
        event.preventDefault();
        void getCurrentWindow().close().catch(() => undefined);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  // Filtering is deferred: the box answers typing at once and the rows follow. Rows are projected once per column choice,
  // so filtering reuses the same row arrays.
  const q = useDeferredValue(query).trim().toLowerCase();
  const projected = useMemo(() => {
    if (!data) return null;
    const shownColumns = data.columns.flatMap((column, j) => hidden.includes(column) ? [] : [j]);
    return { columns: shownColumns.map((j) => data.columns[j]), rows: data.rows.map((row) => ({ row, shown: shownColumns.map((j) => row[j]) })) };
  }, [data, hidden]);
  const table = useMemo(() => data && projected && {
    ...data,
    columns: projected.columns,
    rows: projected.rows.filter(({ row }) => !q || row.some((value) => cellText(value).toLowerCase().includes(q))).map(({ shown }) => shown),
  }, [data, projected, q]);
  const say = (text: string, error = false) => { setNote({ text, error }); setTimeout(() => setNote(null), 4000); };
  // A new column repeats the same read with that field added; the rows stay the ones shown.
  async function addColumn(name: string) {
    const call = data?.call;
    if (!data || !call || !payload?.envId) return;
    const fields = [...call.kwargs.fields as string[], name];
    const next = { ...call, kwargs: { ...call.kwargs, fields } };
    try {
      const result = await ipc.shell({ environment_id: payload.envId, ...next, context: payload.context ?? {}, confirmed: false });
      setData({ ...rowsTable((result.data as Record<string, unknown>[]).slice(0, data.rows.length)), model: data.model, call: next });
    } catch (reason) { say(formatAppError(normalizeAppError(reason) as ErrorState), true); }
  }
  const fetchable = !!data?.call && FETCHABLE.includes(data.call.method) && Array.isArray(data.call.kwargs.fields) && !!payload?.envId;
  const cellActions = useMemo(() => ({ fields: () => payload?.fields,
    recordActions: payload?.actions?.map((item) => ({ key: `${item.plugin}:${item.action}`, label: item.label, icon: isIconName(item.icon) ? item.icon : "code" as const, model: item.model,
      run: (ids: number[]) => void invoke("plugin_open", { id: item.plugin, action: item.action, model: item.model, ids, environmentId: payload.envId ?? null }).catch(() => undefined) })) }), [payload]);
  // The table element is kept while only the filter box changes, so typing does not re-run the table's render.
  const block = useMemo(() => table && data && payload ? <TableBlock table={table} expanded={expanded} onToggle={() => setExpanded(!expanded)} bare
    headerEnd={<ColumnPicker columns={data.columns} hidden={hidden} fields={fetchable ? payload.fields ?? [] : []}
      toggle={(name) => data.columns.includes(name) ? setHidden(hidden.includes(name) ? hidden.filter((c) => c !== name) : [...hidden, name]) : void addColumn(name)} />} /> : null,
  // eslint-disable-next-line react-hooks/exhaustive-deps
  [table, expanded, data, payload, hidden]);
  if (payload === undefined) return null;
  return <div className={appWindow}>
    <TooltipLayer />
    <WindowTitleBar title={payload?.title} />
    {payload && data && table ? <>
      <div className="flex items-center gap-2 px-2.5 py-2 border-b border-line bg-surface font-sans">
        <SearchField className="flex-[0_1_360px] min-w-40" value={query} onChange={setQuery} label={t("tableWindow.filter")} placeholder={t("tableWindow.filter")}
          filtered={!!q} count={{ shown: table.rows.length, total: data.rows.length, text: t("shell.filtered", { shown: table.rows.length, count: data.rows.length }) }} />
        {note && <span className={note.error ? "text-danger text-sm" : "text-ok text-sm"} role={note.error ? "alert" : "status"}>{note.text}</span>}
        <span className="flex items-center gap-2 ml-auto">
          {!q && <span className="text-fg-3 text-sm">{t("shell.row", { count: table.rows.length })}</span>}
          <Segmented role="radiogroup" aria-label={t("tableWindow.view")}>
            <Segment role="radio" aria-checked={!expanded} aria-pressed={!expanded} onClick={() => setExpanded(false)}><Icon name="table" />{t("tableWindow.table")}</Segment>
            <Segment role="radio" aria-checked={expanded} aria-pressed={expanded} onClick={() => setExpanded(true)}><Icon name="rows" />{t("tableWindow.records")}</Segment>
          </Segmented>
          <Actions table={table} say={say} />
        </span>
      </div>
      <div className="table-window relative flex flex-1 flex-col min-h-0 bg-surface-2 font-mono text-sm overflow-hidden cursor-text">
        <CellActions.Provider value={cellActions}>
          <div className="term-out relative flex flex-1 flex-col min-h-0 overflow-auto leading-[1.55] [scrollbar-width:thin] [scrollbar-color:var(--border-strong)_transparent]">
            {block}
          </div>
        </CellActions.Provider>
      </div>
      {payload.footer && payload.footer !== t("shell.row", { count: data.rows.length }) && <footer className="px-3 py-1.5 border-t border-line bg-chrome text-xs text-fg-3 font-sans truncate">{payload.footer}</footer>}
    </> : <p className={empty}>{t("shell.tableGone")}</p>}
  </div>;
}

/** Every column the table has, plus (when the read can be repeated) every other field of the model, ticked when shown. */
function ColumnPicker({ columns, hidden, fields, toggle }: { columns: string[]; hidden: string[]; fields: Field[]; toggle: (name: string) => void }) {
  const { t } = useTranslation();
  // Fixed position: the table scrolls and would clip a panel inside it.
  const [open, setOpen] = useState<{ top: number; right: number } | null>(null);
  const [query, setQuery] = useState("");
  const root = useRef<HTMLDivElement>(null);
  useDismiss(!!open, () => root.current, () => setOpen(null));
  const label = (name: string) => fields.find((f) => f.name === name)?.label;
  const names = [...columns, ...fields.map((f) => f.name).filter((name) => !columns.includes(name)).sort()];
  const q = query.trim().toLowerCase();
  const listed = names.filter((name) => !q || name.toLowerCase().includes(q) || (label(name) ?? "").toLowerCase().includes(q));
  return <div ref={root} onKeyDown={(e) => { if (e.key === "Escape" && open) { e.stopPropagation(); setOpen(null); } }}>
    <IconButton size="sm" aria-haspopup="dialog" aria-expanded={!!open} aria-label={t("tableWindow.columns")} data-tip={open ? undefined : t("tableWindow.columns")}
      onClick={(event) => {
        const rect = event.currentTarget.getBoundingClientRect();
        setOpen(open ? null : { top: rect.bottom + 4, right: window.innerWidth - rect.right });
      }}><Icon name="eye" /></IconButton>
    {open && <div className="fixed z-20 grid w-[300px] max-h-[60vh] overflow-auto border border-line-strong rounded-md bg-surface shadow-pop" role="dialog" aria-label={t("tableWindow.columns")} style={open}>
      <label className="relative block"><Icon name="search" className={searchIcon} /><input autoFocus type="search" className={searchInput} value={query} placeholder={t("tableWindow.findColumn")} aria-label={t("tableWindow.findColumn")} onChange={(e) => setQuery(e.target.value)} /></label>
      <ul className={filterOptions}>{listed.map((name) => <li key={name}><label className={filterOption}>
        <input type="checkbox" checked={columns.includes(name) && !hidden.includes(name)} onChange={() => toggle(name)} />
        <span className="truncate mono">{name}</span>{label(name) && <span className={cx(filterCount, "truncate")}>{label(name)}</span>}
      </label></li>)}</ul>
    </div>}
  </div>;
}

/** The ⋯ menu: copy the rows shown, or save them to Downloads. */
function Actions({ table, say }: { table: Table; say: (text: string, error?: boolean) => void }) {
  const { t } = useTranslation();
  const copy = (format: keyof typeof copies) =>
    void navigator.clipboard.writeText(copies[format](table)).then(() => say(t("shell.copiedAs", { format })), () => undefined);
  const save = (format: ExportFormat) => void saveTable(table, format)
    .then((path) => say(t("shell.exported", { path })), (reason) => say(formatAppError(normalizeAppError(reason)), true));
  return <MoreMenu label={t("environments.moreActions")} items={[
    ...(Object.keys(copies) as (keyof typeof copies)[]).map((format) => ({ label: t("shell.copyAs", { format }), icon: "copy" as const, run: () => copy(format) })),
    ...(Object.keys(exportFormats) as ExportFormat[]).map((format) => ({ label: t("shell.saveAs", { format: exportFormats[format].label }), icon: "external" as const, run: () => save(format) })),
  ]} />;
}
