import * as Dialog from "@radix-ui/react-dialog";
import { useEffect, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { Icon, isIconName, type IconName } from "./Icon";
import { PAGE_ORDER, pages, shortcut, type Page, type PluginEntry } from "./Sidebar";
import { ipc, type Dashboard, type Environment, type ResolvedPluginLink } from "./ipc";
import { modeTone } from "./ModeSelect";
import { StageBadge } from "./StageBadge";
import { hostOf } from "./hosts";
import { modalOpen } from "./modal";
import { useFillIn } from "./fillIn";
import { dialogContent, dialogOverlay } from "./ConfirmDialog";
import { Button, cx, searchIcon, selectOption, tones } from "./ui";

type Group = "pages" | "environments" | "dashboards" | "actions";
/** `env` rows show the server and offer the Terminal as a second action (Ctrl+Enter). */
type Action = { id: string; group: Group; label: string; icon: IconName; hint?: string; keywords?: string; env?: Environment; run: () => void; alt?: () => void };
const groups: Group[] = ["pages", "environments", "dashboards", "actions"];
/** Rows drawn at first and per step: with hundreds of environments the palette opens at once and fills in behind. */
const FIRST_ROWS = 40;
const ROWS_STEP = 100;

/** Ctrl+K anywhere while unlocked; the Terminal binds no Ctrl+K, so it wins there too. Confirmation dialogs keep the keyboard. */
export default function CommandPalette({ open, setOpen, envs, dashboards, onOpenDashboard, plugins = [], openPlugin, pluginCommands = [], environmentLinks = [], setPage, showEnvironment, openShell, lock, newEnvironment, signInAll, toggleTheme, themeIsDark }: {
  open: boolean;
  setOpen: (open: boolean) => void;
  envs: Environment[];
  dashboards?: Dashboard[] | null;
  onOpenDashboard?: (id: string) => void;
  plugins?: PluginEntry[];
  openPlugin?: (id: string) => void;
  /** Plugins' own commands (actions without a model). */
  pluginCommands?: { id: string; label: string; keywords: string; icon: IconName; run: () => void }[];
  /** Resolved environment-level plugin links. */
  environmentLinks?: { env: Environment; link: ResolvedPluginLink }[];
  setPage: (page: Page) => void;
  showEnvironment: (env: Environment) => void;
  openShell: (env: Environment) => void;
  lock: () => void;
  newEnvironment?: () => void;
  signInAll?: { count: number; needsOnly: boolean; run: () => void };
  toggleTheme?: () => void;
  themeIsDark?: boolean;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  useEffect(() => {
    const onKey = (event: globalThis.KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== "k") return;
      // Ctrl+K closes the palette itself; it opens only when nothing modal is up.
      if (!open && modalOpen()) return;
      event.preventDefault();
      setOpen(!open);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setOpen]);
  useEffect(() => { if (open) { setQuery(""); setIndex(0); } }, [open]);

  const actions: Action[] = [
    ...PAGE_ORDER.map((page): Action => ({ id: `page-${page}`, group: "pages", label: t(pages[page].title), keywords: t("palette.goTo", { page: "" }), icon: pages[page].icon, hint: shortcut(page), run: () => setPage(page) })),
    ...(openPlugin ? plugins.map((plugin): Action => ({ id: `plugin-${plugin.id}`, group: "pages", label: plugin.name, keywords: "plugin",
      icon: isIconName(plugin.icon) ? plugin.icon : "code", run: () => openPlugin(plugin.id) })) : []),
    ...envs.map((env): Action => ({ id: `env-${env.id}`, group: "environments", label: env.name, icon: "server", env,
      keywords: `${env.url} ${env.database} ${env.project ?? ""} ${env.stage ?? ""} ${env.tags.join(" ")}`, run: () => showEnvironment(env), alt: () => openShell(env) })),
    ...(onOpenDashboard ? (dashboards ?? []).map((d): Action => ({
      id: `dash-${d.id}`, group: "dashboards", label: d.name, icon: "table",
      keywords: `${d.description} ${d.tags.join(" ")}`, run: () => onOpenDashboard(d.id),
    })) : []),
    ...pluginCommands.map((command): Action => ({ ...command, id: `plugin-command-${command.id}`, group: "actions", keywords: `${command.keywords} plugin` })),
    ...environmentLinks.map(({ env, link }): Action => ({
      id: `env-link-${env.id}-${link.plugin_id}-${link.link_id}`, group: "actions",
      label: t("palette.externalLink", { label: link.label, environment: env.name }),
      keywords: `${link.label} ${link.plugin_name} ${env.name} ${env.database} external link`,
      icon: isIconName(link.icon) ? link.icon : "external",
      run: () => { void ipc.openExternal(link.url).catch(() => undefined); },
    })),
    ...(signInAll ? [{ id: "sign-in-all", group: "actions" as const, label: t(signInAll.needsOnly ? "environments.signInAllNeeds" : "environments.signInAll", { count: signInAll.count }), keywords: "sign in login credentials batch", icon: "key" as const, run: signInAll.run }] : []),
    ...(newEnvironment ? [{ id: "new-env", group: "actions" as const, label: t("environments.newEnvironment"), icon: "plus" as const, hint: "Ctrl+N", run: newEnvironment }] : []),
    ...(toggleTheme ? [{ id: "theme", group: "actions" as const, label: t(themeIsDark ? "app.theme.useLight" : "app.theme.useDark"), icon: (themeIsDark ? "sun" : "moon") as IconName, run: toggleTheme }] : []),
    { id: "lock", group: "actions", label: t("palette.lock"), icon: "lock", run: lock },
  ];
  // Every word must appear in the label or keywords, in any order.
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const matching = actions.filter((action) => { const text = `${action.label} ${action.keywords ?? ""}`.toLowerCase(); return words.every((word) => text.includes(word)); });
  // Environments and dashboards first once the user types: that is what a search usually looks for.
  const order = words.length ? ["environments", "dashboards", "pages", "actions"] : groups;
  const shown = order.flatMap((group) => matching.filter((action) => action.group === group));
  const active = shown[Math.min(index, shown.length - 1)];
  const [limit, setLimit] = useFillIn(open ? shown.length : 0, FIRST_ROWS, ROWS_STEP);
  useEffect(() => setLimit(FIRST_ROWS), [open, query, setLimit]);
  // The active row is always drawn, so keys reach the end of a list that is still filling in.
  const drawn = shown.slice(0, Math.max(limit, Math.min(index, shown.length - 1) + 1));
  useEffect(() => { if (active) document.getElementById(`palette-${active.id}`)?.scrollIntoView?.({ block: "nearest" }); }, [active]);

  const choose = (action: Action, alt = false) => { setOpen(false); (alt && action.alt ? action.alt : action.run)(); };
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    const at = active ? shown.indexOf(active) : 0;
    const move = (next: number) => { event.preventDefault(); setIndex(Math.max(0, Math.min(shown.length - 1, next))); };
    if (event.key === "ArrowDown") move(at + 1);
    else if (event.key === "ArrowUp") move(at - 1);
    else if (event.key === "Home" && event.ctrlKey) move(0);
    else if (event.key === "End" && event.ctrlKey) move(shown.length - 1);
    else if (event.key === "Enter" && active) { event.preventDefault(); choose(active, event.ctrlKey || event.metaKey || event.shiftKey); }
  };

  return <Dialog.Root open={open} onOpenChange={setOpen}>
    <Dialog.Portal>
      <Dialog.Overlay className={dialogOverlay} />
      <Dialog.Content className={`${dialogContent} w-[min(560px,calc(100%-32px))] gap-2 p-2.5`} aria-describedby={undefined}>
        <Dialog.Title className="sr-only">{t("palette.title")}</Dialog.Title>
        <label className="relative block"><Icon name="search" className={searchIcon} />
          <input role="combobox" aria-expanded="true" aria-controls="palette-list" aria-label={t("palette.description")} aria-activedescendant={active ? `palette-${active.id}` : undefined} aria-autocomplete="list" className="pl-[27px] h-7 text-base"
            placeholder={t("palette.placeholder")} value={query} onChange={(event) => { setQuery(event.target.value); setIndex(0); }} onKeyDown={onKeyDown} />
        </label>
        <ul id="palette-list" className="scroll-list grid gap-px max-h-[min(460px,65dvh)] overflow-auto" role="listbox" aria-label={t("palette.results")}>
          {drawn.map((action, i) => <PaletteRow key={action.id} action={action} active={action === active}
            heading={shown[i - 1]?.group !== action.group ? (action.group === "dashboards" ? t("navigation.views.title") : t(`palette.groups.${action.group}`)) : undefined}
            hover={() => setIndex(i)} choose={(alt) => choose(action, alt)} />)}
          {!shown.length && <li className="text-fg-3 text-sm px-2 py-1.5" role="presentation">{t("palette.empty")}</li>}
        </ul>
        <footer className="flex gap-3.5 pt-1.5 px-1 border-t border-line text-fg-3 text-xs [&>span]:inline-flex [&>span]:items-center [&>span]:gap-1 [&_kbd]:min-w-4 [&_kbd]:border [&_kbd]:[font:500_10px/14px_var(--font-mono)]" aria-hidden="true">
          <span><kbd>↑</kbd><kbd>↓</kbd>{t("palette.keysMove")}</span>
          <span><kbd>↵</kbd>{t("palette.keysOpen")}</span>
          {active?.alt && <span><kbd>Ctrl</kbd><kbd>↵</kbd>{t("palette.keysShell")}</span>}
        </footer>
      </Dialog.Content>
    </Dialog.Portal>
  </Dialog.Root>;
}

function PaletteRow({ action, active, heading, hover, choose }: { action: Action; active: boolean; heading?: string; hover: () => void; choose: (alt: boolean) => void }) {
  const { t } = useTranslation();
  const env = action.env;
  return <>
    {heading && <li className="px-2 pt-2 pb-[3px] first:pt-0.5 text-fg-3 text-2xs font-semibold tracking-[.06em] uppercase" role="presentation">{heading}</li>}
    <li id={`palette-${action.id}`} role="option" aria-selected={active} aria-label={action.label}
      className={cx(selectOption(active), "group gap-2 min-h-8! pt-[5px] pb-[5px]")} onMouseMove={hover} onClick={() => choose(false)}>
      {env
        ? <span className="relative inline-grid place-items-center flex-none"><Icon name="server" /><span className={cx("size-[7px] rounded-full bg-tone flex-none absolute -right-[3px] -bottom-[3px] shadow-[0_0_0_2px_var(--surface)]", tones[modeTone[env.write_mode]])} /></span>
        : <Icon name={action.icon} />}
      <span className="flex-1 grid min-w-0 leading-[1.3]"><span className="flex items-center gap-1.5 min-w-0"><StageBadge stage={env?.stage} compact /><span className="truncate">{action.label}</span></span>
        {env && <small className="truncate text-fg-3 font-mono text-xs">{[env.project, hostOf(env.url), env.database].filter(Boolean).join(" · ")}</small>}</span>
      {action.hint && <kbd>{action.hint}</kbd>}
      {action.alt && <Button variant="ghost" size="sm" className={cx("flex-none", !active && "opacity-0 group-hover:opacity-100")} tabIndex={-1} aria-label={t("palette.openInShell", { name: action.label })}
        onClick={(event) => { event.stopPropagation(); choose(true); }}><Icon name="terminal" />{t("palette.shell")}</Button>}
    </li>
  </>;
}
