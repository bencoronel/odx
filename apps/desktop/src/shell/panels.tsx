import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { Environment } from "../ipc";
import { readSnippets, writeSnippets, type ShellSnippet } from "../prefs";
import type { Confirmation } from "./sessions";
import { CallDetails, ValuesTable, recordIds, writtenValues } from "../ApprovalDetails";
import { EnvIcon } from "../EnvIcon";
import { hostOf } from "../hosts";
import { Icon } from "../Icon";
import { FloatingMenu } from "../Menu";
import { modeLabels, modeTone } from "../ModeSelect";
import { StageBadge } from "../StageBadge";
import { Button, IconButton, StatusDot, cx, method, methodTone, moreMenu, searchIcon, searchInput } from "../ui";

/** The command Ctrl+R found, first line only, with the query marked where it occurs. */
export function SearchMatch({ command, query }: { command: string; query: string }) {
  const line = command.split("\n")[0];
  const at = query ? line.toLowerCase().indexOf(query.toLowerCase()) : -1;
  return <span className="min-w-0 overflow-hidden text-ellipsis text-fg">{at < 0 ? line : <>{line.slice(0, at)}<mark className="rounded-xs bg-accent-soft text-accent-text">{line.slice(at, at + query.length)}</mark>{line.slice(at + query.length)}</>}{line !== command && " …"}</span>;
}

/** Past this many environments the menu gets a search box, as the tag filter does. */
const MENU_SEARCH_FROM = 8;

/** Environments for a new session; arrows move, Enter opens the first match, Escape and outside clicks close. */
export function EnvironmentMenu({ envs, at, choose, close }: { envs: Environment[]; at: { left: number; top: number }; choose: (env: Environment) => void; close: () => void }) {
  const { t } = useTranslation();
  const searchable = envs.length > MENU_SEARCH_FROM;
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const shown = envs.filter((env) => !q || [env.name, hostOf(env.url), env.database, ...env.tags].some((value) => value.toLowerCase().includes(q)));
  return <FloatingMenu at={at} label={t("shell.newSession")} className={cx(moreMenu, "grid-rows-[auto_minmax(0,1fr)] w-[260px] max-h-[60vh] [&_.favicon]:size-3.5")} close={close}
    onKey={(event) => {
      // Enter in the search box opens the first match.
      if (event.key === "Enter" && (event.target as Element).matches("input") && shown[0]) { event.preventDefault(); choose(shown[0]); }
    }}>
    {searchable && <label className="relative block mx-0.5 mt-0.5 mb-1"><Icon name="search" className={searchIcon} />
      <input type="search" className={searchInput} value={query} placeholder={t("shell.findEnvironment")} aria-label={t("shell.findEnvironment")} spellCheck={false} onChange={(e) => setQuery(e.target.value)} /></label>}
    <div className="grid min-h-0 overflow-auto">
      {shown.map((env) => <button key={env.id} type="button" role="menuitem" onClick={() => choose(env)}>
        <EnvIcon env={env} /><StageBadge stage={env.stage} compact /><span className="grow truncate">{env.name}</span><StatusDot tone={modeTone[env.write_mode]} data-tip={t(modeLabels[env.write_mode] as "mode.readOnly")} />
      </button>)}
      {!shown.length && <p className="px-2 py-1.5 text-fg-3 text-sm">{t("shell.noMatches")}</p>}
    </div>
  </FloatingMenu>;
}

/** `\?` as sections of commands; picking one types its first word, ready for arguments. Parsed from the translated
 * help so both views share one text: section titles start a line, commands are indented, the rest are notes. */
function helpSections(text: string) {
  const sections: { title: string; items: { usage: string; description: string }[] }[] = [];
  const notes: string[] = [];
  for (const line of text.split("\n")) {
    if (!line.trim()) continue;
    if (/^\s/.test(line) && sections.length) {
      const [usage, ...rest] = line.trim().split(/\s{2,}/);
      sections[sections.length - 1].items.push({ usage, description: rest.join(" ") });
    } else if (!notes.length && !/[.:]\s/.test(line) && line.length < 40) sections.push({ title: line, items: [] });
    else notes.push(line);
  }
  return { sections, notes };
}

export function HelpPanel({ insert, close }: { insert: (command: string) => void; close: () => void }) {
  const { t } = useTranslation();
  const { sections, notes } = helpSections(t("shell.help"));
  return <aside className="term-help absolute top-2 right-2 bottom-[52px] z-6 flex flex-col w-[min(460px,calc(100%-16px))] border border-line-strong rounded-md bg-surface shadow-pop font-sans cursor-default" aria-label={t("shell.helpTitle")} onMouseUp={(e) => e.stopPropagation()}>
    <div className={PANEL_HEAD}><span className={PANEL_TITLE}>{t("shell.helpTitle")}</span>
      <IconButton size="sm" aria-label={t("common.close")} onClick={close}><Icon name="x" /></IconButton></div>
    <div className="flex-1 min-h-0 overflow-auto px-3 pt-2 pb-3">
      {sections.map((section) => <section key={section.title}><h4 className="mt-2.5 mb-1 text-fg-3 text-xs font-semibold">{section.title}</h4>
        <ul className="grid gap-px">{section.items.map((item) => <li key={item.usage}>
          <button type="button" className="grid gap-px w-full px-2 py-[5px] rounded-sm text-fg text-left cursor-pointer hover:bg-hover" onClick={() => insert(`${item.usage.split(/\s/)[0]} `)}><code className="text-xs">{item.usage}</code>{item.description && <span className="text-fg-3 text-xs">{item.description}</span>}</button>
        </li>)}</ul></section>)}
      {notes.map((note) => <p key={note} className="mt-2 text-fg-3 text-xs leading-[1.5]">{note}</p>)}
    </div>
  </aside>;
}

const BUILTIN_SNIPPETS: { id: string; nameKey: string; command: string }[] = [
  { id: "b-emails", nameKey: "shell.builtinSnippets.failedEmails", command: "search mail.mail -d [('state','=','exception')] -f id,subject,email_to,date -o \"date desc\" -l 30" },
  { id: "b-crons", nameKey: "shell.builtinSnippets.activeCrons", command: "search ir.cron -d [('active','=',True)] -f id,name,nextcall,numbercall -o \"nextcall asc\" -l 50" },
  { id: "b-modules", nameKey: "shell.builtinSnippets.installedModules", command: "search ir.module.module -d [('state','=','installed')] -f name,shortdesc,latest_version -o \"name asc\" -l 100" },
  { id: "b-params", nameKey: "shell.builtinSnippets.systemParams", command: "search ir.config_parameter -f key,value -o \"key asc\" -l 100" },
  { id: "b-users", nameKey: "shell.builtinSnippets.internalUsers", command: "search res.users -d [('share','=',False),('active','=',True)] -f id,name,login,login_date -o \"login_date desc\" -l 50" },
  { id: "b-sales", nameKey: "shell.builtinSnippets.recentSales", command: "search sale.order -d [('date_order','>=','{{days_ago:7}}')] -f name,partner_id,amount_total,state,date_order -o \"date_order desc\" -l 30" },
];

function expandSnippetDates(command: string): string {
  const now = new Date();
  const fmtDate = (d: Date) => d.toISOString().slice(0, 10);
  const fmtDateTime = (d: Date) => d.toISOString().slice(0, 19).replace("T", " ");
  return command
    .replace(/\{\{today\}\}/g, () => fmtDate(now))
    .replace(/\{\{now\}\}/g, () => fmtDateTime(now))
    .replace(/\{\{days_ago:(\d+)\}\}/g, (_, n) => fmtDate(new Date(now.getTime() - Number(n) * 86_400_000)))
    .replace(/\{\{hours_ago:(\d+)\}\}/g, (_, n) => fmtDateTime(new Date(now.getTime() - Number(n) * 3_600_000)));
}

export function SnippetsPanel({ currentInput, insert, run, close }: { currentInput: string; insert: (command: string) => void; run: (command: string) => void; close: () => void }) {
  const { t } = useTranslation();
  const [custom, setCustom] = useState<ShellSnippet[]>(readSnippets);
  const [query, setQuery] = useState("");
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [cmd, setCmd] = useState(currentInput.trim());

  const saveCustom = (next: ShellSnippet[]) => {
    setCustom(next);
    writeSnippets(next);
  };

  const all: ShellSnippet[] = [
    ...custom,
    ...BUILTIN_SNIPPETS.map((b) => ({ id: b.id, name: t(b.nameKey as never), command: b.command, builtin: true })),
  ];
  const q = query.trim().toLowerCase();
  const shown = all.filter((s) => !q || s.name.toLowerCase().includes(q) || s.command.toLowerCase().includes(q));

  return <aside className="term-help absolute top-2 right-2 bottom-[52px] z-6 flex flex-col w-[min(460px,calc(100%-16px))] border border-line-strong rounded-md bg-surface shadow-pop font-sans cursor-default" aria-label={t("shell.snippetsTitle")} onMouseUp={(e) => e.stopPropagation()}>
    <div className={PANEL_HEAD}>
      <span className={PANEL_TITLE}>{t("shell.snippetsTitle")}</span>
      <span className="flex items-center gap-1">
        <Button size="sm" variant={adding ? "accent" : "ghost"} onClick={() => { setAdding((v) => !v); if (!adding) setCmd(currentInput.trim()); }}><Icon name="plus" />{t("shell.saveSnippet")}</Button>
        <IconButton size="sm" aria-label={t("common.close")} onClick={close}><Icon name="x" /></IconButton>
      </span>
    </div>
    <div className="px-3 pt-2 pb-1.5 border-b border-line grid gap-2">
      <label className="relative block"><Icon name="search" className={searchIcon} />
        <input type="search" className={searchInput} value={query} placeholder={t("shell.searchSnippets")} aria-label={t("shell.searchSnippets")} onChange={(e) => setQuery(e.target.value)} /></label>
      {adding && <form className="grid gap-1.5 p-2 rounded-md border border-line bg-surface-2" onSubmit={(e) => {
        e.preventDefault();
        if (!name.trim() || !cmd.trim()) return;
        saveCustom([{ id: `u-${Date.now()}`, name: name.trim(), command: cmd.trim() }, ...custom]);
        setName("");
        setCmd("");
        setAdding(false);
      }}>
        <input autoFocus maxLength={80} placeholder={t("shell.snippetName")} value={name} onChange={(e) => setName(e.target.value)} />
        <input className="mono text-xs!" placeholder="search res.partner -l 20" value={cmd} onChange={(e) => setCmd(e.target.value)} />
        <div className="flex justify-end gap-1.5">
          <Button size="sm" variant="ghost" onClick={() => setAdding(false)}>{t("common.cancel")}</Button>
          <Button size="sm" variant="primary" type="submit" disabled={!name.trim() || !cmd.trim()}>{t("common.save")}</Button>
        </div>
      </form>}
    </div>
    <div className="flex-1 min-h-0 overflow-auto px-2 py-1.5">
      <ul className="grid gap-1">
        {shown.map((snippet) => <li key={snippet.id} className="group flex items-start gap-1.5 px-2 py-1.5 rounded-sm hover:bg-hover">
          <button type="button" className="grid gap-0.5 flex-1 min-w-0 text-left cursor-pointer bg-transparent border-0 p-0" onClick={() => insert(expandSnippetDates(snippet.command))}>
            <span className="text-xs font-medium text-fg truncate">{snippet.name}</span>
            <code className="text-2xs text-fg-3 truncate">{snippet.command}</code>
          </button>
          <span className="flex items-center gap-0.5 flex-none">
            <IconButton size="sm" aria-label={t("views.run")} data-tip={t("views.run")} onClick={() => run(expandSnippetDates(snippet.command))}><Icon name="arrow" /></IconButton>
            {!snippet.builtin && <IconButton size="sm" aria-label={t("common.delete")} data-tip={t("common.delete")} onClick={() => saveCustom(custom.filter((c) => c.id !== snippet.id))}><Icon name="trash" /></IconButton>}
          </span>
        </li>)}
        {shown.length === 0 && <li className="px-2 py-4 text-center text-fg-3 text-xs">{t("shell.noMatches")}</li>}
      </ul>
    </div>
  </aside>;
}

/** What a write will change, shown while the prompt asks to confirm it: the same view as Approvals. */
export function WritePreview({ pending, answer }: { pending: Confirmation; answer: (yes: boolean) => void }) {
  const { t } = useTranslation();
  const { call, env } = pending;
  const ids = recordIds(call);
  const values = writtenValues(call);
  return <section className="term-confirm grid gap-2 max-h-[45%] overflow-auto px-3.5 py-2.5 border-t border-line bg-warn-soft font-sans text-sm cursor-default" aria-label={t("shell.confirmPrompt", { name: env?.name })} onMouseUp={(e) => e.stopPropagation()}>
    <header className="flex items-center gap-2 min-w-0">
      <code className={method(methodTone(call.method))}>{call.method}</code><strong className="mono truncate">{call.model}</strong>
      <span className="text-fg-3 text-sm truncate">{env?.name}{ids ? ` · ${ids.join(", ")}` : ""}</span>
      <span className="flex items-center gap-2 ml-auto">
        <Button size="sm" onClick={() => answer(false)}>{t("common.cancel")}</Button>
        <Button size="sm" variant={call.method === "unlink" ? "danger" : "primary"} onClick={() => answer(true)}>{t("shell.send")}</Button>
      </span>
    </header>
    {values?.length ? <ValuesTable values={values} /> : <CallDetails item={{ args: call.args, kwargs: call.kwargs, context: {} }} />}
  </section>;
}


/** Header of the panels over the output (inspected value, help). */
export const PANEL_HEAD = "flex items-center gap-1.5 py-1.5 pr-1.5 pl-3 border-b border-line";
export const PANEL_TITLE = "flex-1 min-w-0 truncate text-fg-2 font-semibold";
