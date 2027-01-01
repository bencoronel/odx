import { Fragment, memo, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { Corrections, Environment, Pending } from "./ipc";
import { EnvIcon } from "./EnvIcon";
import { StageBadge } from "./StageBadge";
import { ListResizer, useListWidth } from "./ListResizer";
import { Icon } from "./Icon";
import SearchField from "./SearchField";
import { relativeTime, useClock } from "./time";
import { useTranslation } from "react-i18next";
import { formatDateTime } from "./i18n/format";
import { CallDetails, RecordIds, RecordNames, ValuesTable, correctable, formatCompactValue, recordIds, requestTone, useCurrentRecords, withCorrections, writtenValues } from "./ApprovalDetails";
import { shellCommand } from "./shell/commands";
import CopyButton from "./CopyButton";
import { RuleDialog, fromApproval } from "./RulesPanel";
import { modalOpen } from "./modal";
import { usePageVisible } from "./pageVisibility";
import { useSearchShortcut } from "./useSearchShortcut";
import { Banner, Button, Props, banner, button, chip, count, countdown, cx, detail, detailHeader, detailPane, empty, emptyIcon, envList, envListText, listEmpty, listEmptyIcon, listPane, listToolbar, method, methodColumn, panel, searchIcon, searchInput, split, valuesTable, type Tone } from "./ui";

function ApprovalsPage({ pending, envs, deciding, decide, decideMany, openInShell, openEnvironment, filter, setFilter, focusId, renderPlugins }: {
  pending: Pending[];
  envs: Environment[];
  /** Ids whose decision is in flight; only those are locked. */
  deciding: ReadonlySet<string>;
  decide: (approval: Pending, approve: boolean, reason?: string, corrections?: Corrections) => void;
  /** Same decision for several selected requests, after confirmation. */
  decideMany: (approvals: Pending[], approve: boolean) => void;
  /** Run a read-only Terminal command on the request's environment. */
  openInShell: (approval: Pending, command: string) => void;
  openEnvironment: (id: string) => void;
  /** Kept by the app, so it survives switching pages. */
  filter: string;
  setFilter: (filter: string) => void;
  /** Request to select on arrival, such as a clicked notification. */
  focusId?: string | null;
  /** Panels of turned-on plugins placed in approvals, for the selected request. */
  renderPlugins?: (approval: Pending) => ReactNode;
}) {
  const { t } = useTranslation();
  const tr = t as unknown as (key: string, defaultValue: string, options?: Record<string, unknown>) => string;
  const now = useLastExpiry(pending);
  const [selectedId, setSelectedId] = useState<string | null>(focusId ?? null);
  const [nudge, setNudge] = useState(0);
  const [reason, setReason] = useState("");
  const [rejecting, setRejecting] = useState(false);
  const [rawOpen, setRawOpen] = useState(false);
  const [showKeys, setShowKeys] = useState(false);
  const [ruleFor, setRuleFor] = useState<Pending | null>(null);
  const query = filter.trim().toLowerCase();
  const visible = query ? pending.filter((p) => [p.method, p.model, p.environment_name, p.client_label ?? t("approvals.local")]
    .some((text) => text.toLowerCase().includes(query))) : pending;
  useEffect(() => {
    if (!focusId) return;
    setSelectedId(focusId);
    // A filter left from before must not hide the request asked for.
    if (!visible.some((p) => p.id === focusId)) setFilter("");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusId]);
  // After a decision, select the request that took its place.
  const lastIndex = useRef(0);
  const found = visible.findIndex((p) => p.id === selectedId);
  if (found >= 0) lastIndex.current = found;
  const selected: Pending | undefined = found >= 0 ? visible[found] : visible[Math.min(lastIndex.current, visible.length - 1)];
  // The row taken by position becomes the selection, so a request arriving later cannot slide under the cursor.
  // When the request before it expired or was cancelled instead of being decided here, nothing is decided until the user picks a row.
  const decided = useRef(new Set<string>());
  deciding.forEach((id) => decided.current.add(id));
  const [replaced, setReplaced] = useState(false);
  useEffect(() => {
    if (found >= 0 || !selected) return;
    if (selectedId && !decided.current.has(selectedId) && !pending.some((p) => p.id === selectedId)) setReplaced(true);
    setSelectedId(selected.id);
  }, [found, selected, selectedId, pending]);
  // Multiple selection: Ctrl toggles, Shift extends a range from the anchor. Below two, the cursor rules.
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const anchor = useRef<string | null>(null);
  const batch = visible.filter((p) => picked.has(p.id));
  const marking = batch.length > 0;
  // Marked requests are what A, R and the panel act on, unless the only one marked is under the cursor.
  const multi = marking && !(batch.length === 1 && batch[0].id === selected?.id);
  /** Move the cursor; `mode` keeps ("move"), marks (Space), toggles (Ctrl+click) or extends the selection instead of resetting it. */
  const choose = (id: string, mode: "single" | "move" | "mark" | "toggle" | "range" = "single") => {
    setSelectedId(id);
    setReplaced(false);
    if (mode === "range") {
      const to = visible.findIndex((p) => p.id === id);
      // The anchor may be gone (decided or filtered out); the range then starts at the target.
      const start = visible.findIndex((p) => p.id === (anchor.current ?? selected?.id));
      if (start < 0) anchor.current = id;
      const from = start < 0 ? to : start;
      setPicked(new Set(visible.slice(Math.min(from, to), Math.max(from, to) + 1).map((p) => p.id)));
      return;
    }
    anchor.current = id;
    if (mode === "move") return;
    if (mode === "single") return setPicked(new Set());
    // Ctrl+click starts from the request already shown, as in file managers; Space starts empty.
    const next = new Set(mode === "toggle" && !picked.size && selected && selected.id !== id ? [selected.id] : picked);
    if (!next.delete(id)) next.add(id);
    setPicked(next);
  };
  const list = useRef<HTMLUListElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const selectAllRef = useRef<HTMLInputElement>(null);
  const [listWidth, setListWidth] = useListWidth("odx.approvals.listWidth");
  const showBatchBar = visible.length > 1;
  const allSelected = visible.length > 0 && batch.length === visible.length;
  useEffect(() => {
    if (selectAllRef.current) selectAllRef.current.indeterminate = batch.length > 0 && !allSelected;
  }, [batch.length, allSelected, showBatchBar]);
  // Animate only requests that arrive after the page opened.
  const fresh = useRef(new Map<string, boolean>());
  const mounted = useRef(false);
  useEffect(() => { mounted.current = true; }, []);
  // Values being corrected before approving, for the request with this id.
  const [correcting, setCorrecting] = useState<{ id: string; values: Corrections } | null>(null);
  const corrections = correcting && correcting.id === selected?.id ? correcting.values : null;
  const approve = (item: Pending) => corrections?.some((fields) => Object.keys(fields).length) ? decide(item, true, undefined, corrections) : decide(item, true);
  useEffect(() => { setReason(""); setRejecting(false); setCorrecting(null); }, [selected?.id]);
  // Decided requests collapse for a moment instead of vanishing; filtering hides rows at once.
  const [leaving, setLeaving] = useState<{ item: Pending; index: number }[]>([]);
  const shown = useRef(visible);
  useEffect(() => {
    const gone = shown.current.flatMap((item, index) => pending.some((p) => p.id === item.id) ? [] : [{ item, index }]);
    if (!gone.length) return;
    setLeaving((rows) => [...rows, ...gone]);
    const timer = window.setTimeout(() => { timers.current.delete(timer); setLeaving((rows) => rows.filter((row) => !gone.includes(row))); }, 150);
    timers.current.add(timer);
  }, [pending]);
  // Cleared on unmount only: a newer decision must not cancel an earlier row's collapse.
  const timers = useRef(new Set<number>());
  useEffect(() => () => { timers.current.forEach((timer) => window.clearTimeout(timer)); }, []);
  // After the effect above, so it compares with the rows shown before this render.
  useEffect(() => { shown.current = visible; });

  useSearchShortcut(search, true);
  // ↑/↓ or j/k selects (Shift extends), Space toggles, Ctrl+A selects all, Esc clears;
  // A approves, R rejects and Shift+R asks for a reason first. With several selected, A and R act on all of them.
  const pageVisible = usePageVisible();
  useEffect(() => {
    if (!pageVisible) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.altKey || modalOpen()) return;
      const command = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();
      const typing = (event.target as Element).closest?.("input, textarea, select, [contenteditable]");
      if (key === "?" && !typing) { event.preventDefault(); setShowKeys((open) => !open); return; }
      if (!selected || typing) return;
      // A held key must not decide one request after another.
      if ((key === "a" || key === "r") && event.repeat) return;
      if (command) {
        if (key === "a") { event.preventDefault(); setPicked(new Set(visible.map((p) => p.id))); }
        return;
      }
      const index = visible.findIndex((p) => p.id === selected.id);
      const select = (next: number) => { event.preventDefault(); choose(visible[next].id, event.shiftKey ? "range" : picked.size ? "move" : "single"); };
      if (key === "arrowdown" || key === "j") select(Math.min(visible.length - 1, index + 1));
      else if (key === "arrowup" || key === "k") select(Math.max(0, index - 1));
      // Space on a focused button presses it.
      else if (key === " " && !(event.target as Element).closest?.("button, summary, a")) { event.preventDefault(); choose(selected.id, "mark"); }
      else if (key === "escape" && picked.size) { event.preventDefault(); setPicked(new Set()); }
      else if ((key === "a" || key === "r") && multi) {
        event.preventDefault();
        const ready = batch.filter((p) => !deciding.has(p.id) && (key === "r" || Date.parse(p.expires_at) > Date.now()));
        if (ready.length) decideMany(ready, key === "a");
      }
      else if (key === "v" && !multi) {
        const targets = recordIds(selected);
        if (targets) { event.preventDefault(); openInShell(selected, readCommand(selected, targets, writtenValues(selected))); }
      }
      else if ((key === "a" || key === "r") && !deciding.has(selected.id)) {
        event.preventDefault();
        if (replaced) setNudge((n) => n + 1);
        else if (key === "r" && event.shiftKey) setRejecting(true);
        else if (key === "r") decide(selected, false);
        else if (Date.parse(selected.expires_at) > Date.now()) approve(selected);
        else setNudge((n) => n + 1);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pageVisible, visible, selected, deciding, decide, decideMany, openInShell, picked, batch, multi, replaced, corrections]);
  useEffect(() => {
    list.current?.querySelector("[aria-selected=true]")?.scrollIntoView({ block: "nearest" });
  }, [selected?.id]);

  const remainingOf = (item: Pending) => Date.parse(item.expires_at) - now;

  const toolbar = <div className={listToolbar}>
    <SearchField className="min-w-0" inputRef={search} value={filter} onChange={setFilter} label={t("approvals.filterLabel")} placeholder={t("approvals.filterPlaceholder")} shortcut
      filtered={!!query} count={{ shown: visible.length, total: pending.length, text: t("approvals.filterCount", { shown: visible.length, total: pending.length }) }}
      inputProps={{ "aria-keyshortcuts": "Control+F /" }} />
  </div>;
  const item = selected;
  const expired = !!item && remainingOf(item) <= 0;
  const busy = !!item && deciding.has(item.id);
  const env = item && envs.find((e) => e.id === item.environment_id);
  const ids = item && recordIds(item);
  const values = item && writtenValues(corrections ? withCorrections(item, corrections) : item);
  const canCorrect = !!values?.some((record) => Object.values(record).some(correctable));
  const current = useCurrentRecords(multi ? undefined : item);
  const batchTargets = (batch.length > 0 ? batch : visible).filter((p) => !deciding.has(p.id));
  const batchApprovable = batchTargets.filter((p) => remainingOf(p) > 0);
  if (pending.length === 0) return <div className={empty}>
    <span className={emptyIcon("ok")}><Icon name="check" /></span>
    <h2>{t("approvals.emptyTitle")}</h2>
  </div>;
  return <div className={split} style={{ "--list-w": `${listWidth}px` } as CSSProperties}>
    <aside className={listPane} aria-label={t("approvals.listLabel")}>
      <ListResizer width={listWidth} setWidth={setListWidth} label={t("approvals.resizeList")} />
      {toolbar}
      {showBatchBar && <div className="flex flex-wrap items-center gap-1.5 px-2.5 py-1.5 border-b border-line bg-surface-2/60 text-xs">
        <label className="inline-flex items-center gap-1.5 cursor-pointer text-fg-2 hover:text-fg select-none min-w-0">
          <input ref={selectAllRef} type="checkbox" checked={allSelected}
            aria-label={batch.length > 0 ? tr("approvals.clear", "Clear") : tr("approvals.selectAll", "Select all")}
            onChange={() => setPicked(batch.length > 0 ? new Set() : new Set(visible.map((p) => p.id)))} />
          <span className="truncate">{batch.length > 0 ? tr("approvals.clear", "Clear") : tr("approvals.selectAll", "Select all")}</span>
          {batch.length > 0 && <span className={count()}>{batch.length}</span>}
        </label>
        <span className="flex items-center gap-1 ml-auto">
          <Button variant="dangerGhost" size="sm" disabled={!batchTargets.length} onClick={() => decideMany(batchTargets, false)}>
            {batch.length > 0 ? tr("approvals.rejectChecked", "Reject ({{count}})", { count: batchTargets.length }) : tr("approvals.rejectAllVisible", "Reject all ({{count}})", { count: batchTargets.length })}
          </Button>
          <Button size="sm" disabled={!batchApprovable.length} onClick={() => decideMany(batchApprovable, true)}>
            {batch.length > 0 ? tr("approvals.approveChecked", "Approve ({{count}})", { count: batchApprovable.length }) : tr("approvals.approveAllVisible", "Approve all ({{count}})", { count: batchApprovable.length })}
          </Button>
        </span>
      </div>}
      {!item ? <ul className={envList}><li className={listEmpty}><span className={listEmptyIcon}><Icon name="search" /></span><strong>{t("approvals.noMatches")}</strong><Button size="sm" className="mt-2" onClick={() => setFilter("")}><Icon name="x" />{t("approvals.clearFilter")}</Button></li></ul>
      : <ul className={cx(envList, "scroll-list")} role="listbox" aria-multiselectable="true" aria-label={t("approvals.listLabel")} ref={list}>
        {withLeaving(visible, leaving).map((p) => {
          if ("leaving" in p) return <li key={`leaving-${p.item.id}`} aria-hidden="true" className="grid! grid-rows-[0fr] p-0! opacity-0 pointer-events-none transition-[grid-template-rows,opacity] duration-150 ease-in starting:grid-rows-[1fr] starting:opacity-100">
            <span className="flex items-center gap-2.5 min-h-0 overflow-hidden px-2 py-[7px]"><code className={cx(method(requestTone(p.item)), methodColumn)}><span>{p.item.method}</span></code><span className={envListText}><strong className="mono">{p.item.model}</strong><small>{p.item.environment_name}</small></span></span>
          </li>;
          if (!fresh.current.has(p.id)) fresh.current.set(p.id, mounted.current);
          return <li key={p.id} role="option" aria-selected={marking ? picked.has(p.id) : p.id === item.id} tabIndex={p.id === item.id ? 0 : -1}
            aria-label={t("approvals.requestLabel", { method: p.method, model: p.model, environment: p.environment_name })}
            className={`relative pl-3${fresh.current.get(p.id) ? " animate-[arrive_.35s_ease-out]" : ""}${marking && p.id === item.id ? " cursor shadow-[inset_0_0_0_1px_var(--accent)]" : ""}`}
            // WebKit also clicks a focused option on Space (detail 0); the key handler already marked it.
            onClick={(event) => { if (event.detail) choose(p.id, event.shiftKey ? "range" : event.ctrlKey || event.metaKey ? "toggle" : "single"); }}>
            {showBatchBar && <input type="checkbox" tabIndex={-1} checked={picked.has(p.id)}
              className="opacity-75 hover:opacity-100 checked:opacity-100"
              aria-label={tr("approvals.selectRequest", "Select {{method}} on {{model}}", { method: p.method, model: p.model })}
              onClick={(event) => event.stopPropagation()}
              onChange={() => choose(p.id, "mark")} />}
            <code className={cx(method(requestTone(p)), methodColumn)}><span>{p.method}</span></code>
            <span className={cx(envListText, "grow")}>
              <strong className="mono">{p.model}</strong>
              <span className="flex items-center gap-1.5 min-w-0"><StageBadge stage={envs.find((e) => e.id === p.environment_id)?.stage} compact /><small className="min-w-0">{p.environment_name} · {p.client_label ?? t("approvals.local")} · <Ago iso={p.created_at} /></small>
                {deciding.has(p.id) ? <Icon name="refresh" className="animate-spin ml-auto size-3 text-fg-3" /> : <Countdown item={p} className="ml-auto h-4 px-1 text-2xs" />}</span>
            </span>
            <ValidityBar item={p} />
          </li>;
        })}
      </ul>}
      <div className="px-3 py-2 border-t border-line text-fg-3 text-xs">
        {showKeys && <div id="approval-keys" className="grid gap-2 mb-2 pb-2 border-b border-line">
          {KEY_GROUPS.map(([group, keys]) => <section key={group}>
            <p className="mb-0.5 text-fg-3 font-medium uppercase tracking-[.04em] text-2xs">{t(`approvals.keys.${group}`)}</p>
            <dl>{keys.map(([combo, action]) => <div key={action} className="grid grid-cols-[76px_minmax(0,1fr)] items-center gap-2 py-px"><dt>{combo.map((k) => <kbd key={k}>{k === "Space" ? t("approvals.keys.space") : k}</kbd>)}</dt><dd className="text-fg-2">{t(`approvals.keys.${action}`)}</dd></div>)}</dl>
          </section>)}
        </div>}
        <div className="flex items-center gap-2 flex-wrap gap-y-1">
          <span><kbd>↑</kbd><kbd>↓</kbd> {t("approvals.keys.move")}</span>
          <span><kbd>A</kbd> {t("approvals.keys.approve")}</span>
          <span><kbd>R</kbd> {t("approvals.keys.reject")}</span>
          <button type="button" className="ml-auto cursor-pointer hover:text-fg" aria-expanded={showKeys} aria-controls="approval-keys" aria-keyshortcuts="?" onClick={() => setShowKeys((open) => !open)}>
            <kbd>?</kbd> {t(showKeys ? "approvals.keys.hide" : "approvals.keys.all")}
          </button>
        </div>
      </div>
    </aside>
    <section className={detailPane}>
      {multi ? <BatchDetail batch={batch} deciding={deciding} now={now} decideMany={decideMany} clear={() => setPicked(new Set())} />
      : item && <div className={detail} aria-busy={busy}>
        <header className={detailHeader}>
          <code className={method(requestTone(item))}>{item.method}</code>
          <StageBadge stage={env?.stage} />
          <strong className="mono truncate">{item.model}</strong>
          <span className="flex items-center gap-2 ml-auto">
            <Button variant="dangerGhost" size="sm" disabled={busy || replaced} onClick={() => setRejecting(true)} aria-keyshortcuts="Shift+R" data-tip="⇧R"><Icon name="message" />{t("approvals.rejectWithReason")}</Button>
            <Button variant="dangerGhost" size="sm" disabled={busy || replaced} onClick={() => decide(item, false)} aria-keyshortcuts="R"><Icon name="x" />{t("approvals.reject")}</Button>
            <Button variant={item.effect === "delete" || env?.stage === "pro" ? "danger" : "primary"} size="sm" disabled={busy || expired || replaced} onClick={() => approve(item)} aria-keyshortcuts="A"><Icon name="check" />{busy ? t("common.processing") : t(corrections ? "approvals.approveCorrected" : "approvals.approve")}</Button>
          </span>
        </header>
        {rejecting && <div className="flex items-center gap-2 w-full">
          <label className="relative block grow"><Icon name="pencil" className={searchIcon} />
            <input className={searchInput} autoFocus value={reason} maxLength={500} disabled={busy} placeholder={t("approvals.reasonPlaceholder")} aria-label={t("approvals.reasonLabel")}
              onChange={(event) => setReason(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !busy) { event.preventDefault(); decide(item, false, reason); }
                else if (event.key === "Escape") { event.preventDefault(); setRejecting(false); setReason(""); }
              }} />
          </label>
          <Button variant="danger" size="sm" disabled={busy} onClick={() => decide(item, false, reason)}>{t("approvals.reject")}</Button>
          <Button variant="ghost" size="sm" onClick={() => { setRejecting(false); setReason(""); }}>{t("common.cancel")}</Button>
        </div>}
        {replaced && <Banner key={`replaced-${nudge}`} tone="warn" compact className={nudge ? "animate-[nudge_.3s_ease-in-out]" : undefined} role="status"><Icon name="alert" /><span className="grow">{t("approvals.replacedHint")}</span>
          <Button size="sm" onClick={() => setReplaced(false)}>{t("approvals.replacedContinue")}</Button></Banner>}
        {expired && <Banner key={nudge} tone="warn" compact className={nudge ? "animate-[nudge_.3s_ease-in-out]" : undefined} role="status"><Icon name="clock" />{t("approvals.expiredHint")}</Banner>}
        {item.method === "unlink" && ids && <div className={banner({ tone: "danger" })} role="note"><Icon name="alert" /><div className="grid gap-1.5 min-w-0"><strong>{t("approvals.unlinkWarning", { count: ids.length })}</strong><RecordNames ids={ids} records={current} limit={20} /></div></div>}
        {item.effect === "delete" && item.method !== "unlink" && <div className={banner({ tone: "danger" })} role="note"><Icon name="alert" /><strong>{t("approvals.relationalDelete")}</strong></div>}
        <div className={cx(panel, busy && "opacity-60")}>
          <Props compact>
            <div><dt>{t("common.environment")}</dt><dd className="flex items-center gap-2">{env
              ? <button type="button" className="flex items-center gap-1.5 cursor-pointer hover:text-accent-text hover:underline" onClick={() => openEnvironment(env.id)} data-tip={t("approvals.openEnvironment")}><EnvIcon env={env} /><StageBadge stage={env.stage} compact /><span>{item.environment_name}</span></button>
              : <><Icon name="server" />{item.environment_name}</>}</dd></div>
            <div><dt>{t("approvals.requestedBy")}</dt><dd className="flex items-center gap-2" data-tip={item.client_label ? t("approvals.clientRequest") : t("approvals.localRequest")}><Icon name="clients" />{item.client_label ?? t("approvals.local")}</dd></div>
            <div><dt>{t("approvals.requestedAt")}</dt><dd><time dateTime={item.created_at} data-tip={formatDateTime(new Date(item.created_at), { hour: "2-digit", minute: "2-digit", second: "2-digit" })}><Ago iso={item.created_at} /></time></dd></div>
            <div><dt>{t("approvals.expires")}</dt><dd><Countdown item={item} /></dd></div>
            {ids && <div><dt>{t("approvals.records", { count: ids.length })}</dt><dd className="flex flex-wrap items-center gap-1.5">
              <strong className={cx(count(ids.length > 1 && requestTone(item) === "warn" ? "warn" : undefined))}>{ids.length}</strong>
              {item.method !== "unlink" && <RecordNames ids={ids} records={current} />}
              <Button size="sm" onClick={() => openInShell(item, readCommand(item, ids, values))} aria-keyshortcuts="V" data-tip={`${t("approvals.viewRecordsHint")} · V`}><Icon name="terminal" />{t("approvals.viewRecords", { count: ids.length })}</Button>
            </dd></div>}
          </Props>
          {values && <ValuesTable key={corrections ? "correct" : "show"} values={values} current={item.method === "write" ? current : null}
            correct={corrections && !busy ? (record, field, value) => setCorrecting({ id: item.id, values: values.map((_, index) => index === record ? { ...corrections[index], [field]: value } : corrections[index] ?? {}) }) : undefined} />}
          {corrections && <p className="px-3 pb-2 text-fg-3 text-xs">{t("approvals.correctHint")}</p>}
          {values ? <div className="border-t border-line">
            <button type="button" className="w-full flex items-center gap-1.5 px-3 py-1.5 bg-transparent border-0 text-fg-3 text-xs text-left cursor-pointer hover:text-fg hover:bg-hover/60 transition-colors"
              aria-expanded={rawOpen} onClick={() => setRawOpen((o) => !o)}>
              <Icon name="chevron" className={cx("size-3 transition-transform duration-150", rawOpen && "rotate-90")} />
              <span>{t("approvals.rawCall")}</span>
            </button>
            <div hidden={!rawOpen}><CallDetails item={corrections ? withCorrections(item, corrections) : item} /></div>
          </div> : <CallDetails item={item} />}
          <div className="flex justify-end gap-1.5 px-2 py-1.5 border-t border-line">
            {canCorrect && <Button variant="ghost" size="sm" disabled={busy || expired} onClick={() => setCorrecting(corrections ? null : { id: item.id, values: [] })}><Icon name={corrections ? "undo" : "pencil"} />{t(corrections ? "approvals.discardCorrections" : "approvals.correct")}</Button>}
            {item.effect !== "delete" && <Button variant="ghost" size="sm" disabled={busy || expired} onClick={() => setRuleFor(item)}><Icon name="shield" />{t("rules.create")}</Button>}
            <CopyButton text={() => shellCommand(item)} label={t("approvals.copyCommand")} className={button({ variant: "ghost", size: "sm" })} />
          </div>
        </div>
        {renderPlugins?.(item)}
      </div>}
    </section>
    {ruleFor && <RuleDialog key={ruleFor.id} initial={fromApproval(ruleFor)} open onOpenChange={(open) => { if (!open) setRuleFor(null); }} approve={() => decide(ruleFor, true)} />}
  </div>;
}

/** Terminal read of the target records; for writes, also the fields about to change, to compare with the new values. */
type KeyText = "navigate" | "decide" | "select" | "move" | "viewInShell" | "filter" | "toggleKeys" | "approve" | "reject" | "rejectWithReason" | "mark" | "extend" | "selectAll" | "clear";
/** Shortcut legend: [group, [keys, action][]]. */
const KEY_GROUPS: [KeyText, [string[], KeyText][]][] = [
  ["navigate", [[["↑", "↓"], "move"], [["V"], "viewInShell"], [["/"], "filter"], [["?"], "toggleKeys"]]],
  ["decide", [[["A"], "approve"], [["R"], "reject"], [["⇧", "R"], "rejectWithReason"]]],
  ["select", [[["Space"], "mark"], [["⇧", "↑", "↓"], "extend"], [["Ctrl", "A"], "selectAll"], [["Esc"], "clear"]]],
];

/** Countdown tone by time left, whatever the operation: warn under 2 minutes, danger under 30 seconds. */
const urgency = (remaining: number): Tone | undefined => remaining <= 30_000 ? "danger" : remaining < 120_000 ? "warn" : undefined;

/** The latest expiry already passed (0 if none), to compare with `expires_at`: the page renders when a request expires, not every second. */
const useLastExpiry = (items: Pending[]) => useClock((now) => items.reduce((last, item) => {
  const at = Date.parse(item.expires_at);
  return at <= now && at > last ? at : last;
}, 0));

function Ago({ iso }: { iso: string }) {
  return <>{useClock((now) => relativeTime(iso, now))}</>;
}

function Countdown({ item, className }: { item: Pending; className?: string }) {
  const { t } = useTranslation();
  const at = Date.parse(item.expires_at);
  const tone = useClock((now) => urgency(at - now));
  const text = useClock((now) => {
    const remaining = at - now;
    return remaining <= 0 ? t("approvals.expired") : remaining < 60_000 ? t("approvals.expiresInSeconds", { count: Math.ceil(remaining / 1000) }) : t("approvals.expiresInMinutes", { count: Math.floor(remaining / 60_000) });
  });
  return <span className={cx(countdown(tone), className)} data-tip={t("approvals.validUntil", { time: formatDateTime(new Date(at), { hour: "2-digit", minute: "2-digit" }) })}>
    <Icon name="clock" /><time dateTime={item.expires_at}>{text}</time>
  </span>;
}

/** Remaining validity, in steps of 1%; color warns as expiry approaches. */
function ValidityBar({ item }: { item: Pending }) {
  const at = Date.parse(item.expires_at);
  const total = at - Date.parse(item.created_at);
  const tone = useClock((now) => urgency(at - now)) ?? "neutral";
  const left = useClock((now) => Math.round(Math.min(1, Math.max(0, (at - now) / total)) * 100) / 100);
  return <span className={`absolute left-3 right-2 bottom-0.5 h-0.5 rounded-[1px] bg-tone opacity-70 origin-left [transition:transform_1s_linear,background-color_.3s] tone-${tone}`} style={{ transform: `scaleX(${Number.isFinite(left) ? left : 1})` }} aria-hidden="true" />;
}

/** Rows still collapsing after their decision, back at the place they left. */
function withLeaving(visible: Pending[], leaving: { item: Pending; index: number }[]): (Pending | { leaving: true; item: Pending })[] {
  const rows: (Pending | { leaving: true; item: Pending })[] = [...visible];
  for (const { item, index } of [...leaving].sort((a, b) => a.index - b.index)) rows.splice(Math.min(index, rows.length), 0, { leaving: true, item });
  return rows;
}

function readCommand(item: Pick<Pending, "model">, ids: number[], values: Record<string, unknown>[] | null) {
  const fields = Object.keys(values?.[0] ?? {}).filter((field) => /^[a-z_][a-z0-9_]*$/i.test(field));
  return `read ${item.model} ${ids.join(",")}${fields.length ? ` -f display_name,${fields.join(",")}` : ""}`;
}

/** Summary of the selected requests, with one decision for all of them. */
function BatchDetail({ batch, deciding, now, decideMany, clear }: {
  batch: Pending[]; deciding: ReadonlySet<string>; now: number;
  decideMany: (approvals: Pending[], approve: boolean) => void; clear: () => void;
}) {
  const { t } = useTranslation();
  const tr = t as unknown as (key: string, defaultValue: string, options?: Record<string, unknown>) => string;
  const [expandedIds, setExpandedIds] = useState<ReadonlySet<string>>(new Set());
  const toggleExpand = (id: string) => setExpandedIds((prev) => {
    const next = new Set(prev);
    if (!next.delete(id)) next.add(id);
    return next;
  });
  const ready = batch.filter((p) => !deciding.has(p.id));
  const approvable = ready.filter((p) => Date.parse(p.expires_at) > now);
  return <div className={detail}>
    <header className={detailHeader}>
      <strong>{t("approvals.selectedCount", { count: batch.length })}</strong>
      <span className="flex items-center gap-2 ml-auto">
        <Button variant="ghost" size="sm" onClick={clear}>{t("approvals.clearSelection")}</Button>
        <Button variant="dangerGhost" size="sm" disabled={!ready.length} onClick={() => decideMany(ready, false)} aria-keyshortcuts="R"><Icon name="x" />{t("approvals.rejectAll", { count: ready.length })}</Button>
        <Button variant={approvable.some((p) => p.effect === "delete") ? "danger" : "primary"} size="sm" disabled={!approvable.length} onClick={() => decideMany(approvable, true)} aria-keyshortcuts="A"><Icon name="check" />{t("approvals.approveAll", { count: approvable.length })}</Button>
      </span>
    </header>
    {approvable.length < ready.length && <Banner tone="warn" compact role="status"><Icon name="clock" />{t("approvals.expiredSkipped", { count: ready.length - approvable.length })}</Banner>}
    <div className={panel}>
      <table className={cx(valuesTable, "[&_tbody_td]:align-middle")}>
        <thead><tr><th scope="col">{t("approvals.method")}</th><th scope="col">{t("approvals.model")}</th><th scope="col">{t("common.environment")}</th><th scope="col">{t("approvals.recordsColumn")}</th><th scope="col">{tr("approvals.changesColumn", "Changes")}</th></tr></thead>
        <tbody>{batch.map((p) => {
          const rowIds = recordIds(p);
          const rowValues = writtenValues(p);
          const entries = rowValues ? Object.entries(rowValues[0]) : [];
          const previewEntries = entries.slice(0, 4);
          const hasMore = !!rowValues && (entries.length > 4 || rowValues.length > 1);
          const isExpanded = expandedIds.has(p.id);
          return <Fragment key={p.id}>
            <tr>
              <td><code className={method(requestTone(p))}>{p.method}</code></td>
              <td className="mono">{p.model}</td>
              <td>{p.environment_name}</td>
              <td>{deciding.has(p.id) ? <Icon name="refresh" className="animate-spin" />
                : rowIds ? <span className="inline-flex flex-wrap items-center gap-1.5"><span>{rowIds.length}</span><RecordIds ids={rowIds} limit={5} /></span>
                : rowValues && rowValues.length > 1 ? rowValues.length : "—"}</td>
              <td>{rowValues ? <div className="flex flex-wrap items-center gap-1">
                {previewEntries.map(([field, val]) => <span key={field} className={cx(chip(), "max-w-[210px]")} title={`${field} = ${JSON.stringify(val)}`}>
                  <span className="mono text-fg-3">{field}</span><span>=</span><span className="mono truncate">{formatCompactValue(val)}</span>
                </span>)}
                {rowValues.length > 1 && <span className={count()}>{tr("approvals.recordsBadge", "{{count}} rec", { count: rowValues.length })}</span>}
                {hasMore && <button type="button" className="inline-flex items-center gap-0.5 text-xs text-accent-text hover:underline cursor-pointer bg-transparent border-0 px-1" aria-expanded={isExpanded} onClick={() => toggleExpand(p.id)}>
                  {isExpanded ? tr("approvals.hideDetails", "Hide") : entries.length > 4 ? `+${entries.length - 4}` : tr("approvals.showDetails", "Details")}
                </button>}
              </div> : "—"}</td>
            </tr>
            {isExpanded && rowValues && <tr><td colSpan={5} className="p-0! bg-surface-2/40"><ValuesTable values={rowValues} /></td></tr>}
          </Fragment>;
        })}</tbody>
      </table>
    </div>
  </div>;
}

export default memo(ApprovalsPage);
