import { useEffect, useMemo, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { useTranslation } from "react-i18next";
import type { Dashboard } from "../ipc";
import { Icon } from "../Icon";
import { MoreMenu, type MenuItem } from "../Menu";
import SearchField from "../SearchField";
import Select from "../Select";
import { modalOpen } from "../modal";
import { usePageVisible } from "../pageVisibility";
import { readPref, writePref } from "../prefs";
import { DASHBOARD_TEMPLATES, type DashboardTemplate } from "./templates";
import { Button, Chip, IconButton, StatusDot, cx, envList, envListText, listEmpty, listEmptyIcon, listPane, listToolbar } from "../ui";

export type DashboardSort = "name" | "updated" | "alerts";

const SORT_KEY = "odx.dashboards.sort";
const PINNED_KEY = "odx.dashboards.pinned";

const readSort = (): DashboardSort =>
  readPref<DashboardSort>(SORT_KEY, (raw) => (raw === "name" || raw === "updated" || raw === "alerts" ? raw : undefined), "name");

const readPinned = (): string[] =>
  readPref<string[]>(PINNED_KEY, (raw) => {
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === "string") : undefined;
  }, []);

const hasDashboardAlert = (d: Dashboard) =>
  Boolean(d.schedule?.enabled && d.schedule.last_runs.some((r) => r.triggered || r.error));

const tagChip = (active: boolean) => cx(
  "text-2xs px-2 py-0.5 rounded-full border cursor-pointer",
  active ? "bg-accent-soft border-accent/40 text-accent font-medium" : "bg-surface border-line text-fg-3 hover:text-fg",
);

/** The dashboards to open, searchable and filtered by tag; empty, it offers the templates. */
export function DashboardList({
  dashboards,
  selectedId,
  onOpen,
  onNew,
  onTemplate,
  onRecentlyDeleted,
  onImport,
  onDuplicate,
  onSettings,
  onDelete,
  filter,
  setFilter,
  activeTag,
  setActiveTag,
}: {
  dashboards: Dashboard[] | null;
  selectedId: string | null;
  onOpen: (id: string) => void;
  onNew: () => void;
  onTemplate: (tpl: DashboardTemplate) => void;
  onRecentlyDeleted: () => void;
  onImport?: () => void;
  onDuplicate?: (dash: Dashboard) => void;
  onSettings?: (dash: Dashboard) => void;
  onDelete?: (dash: Dashboard) => void;
  /** Search and tag live in the page, so they survive opening a dashboard. */
  filter: string;
  setFilter: (filter: string) => void;
  activeTag: string | null;
  setActiveTag: Dispatch<SetStateAction<string | null>>;
}) {
  const { t } = useTranslation();
  const searchRef = useRef<HTMLInputElement>(null);
  const pageVisible = usePageVisible();
  const [sort, setSort] = useState<DashboardSort>(readSort);
  const [pinnedIds, setPinnedIds] = useState<string[]>(readPinned);

  const changeSort = (next: DashboardSort) => {
    setSort(next);
    writePref(SORT_KEY, next);
  };

  const togglePin = (id: string) => {
    setPinnedIds((prev) => {
      const next = prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id];
      writePref(PINNED_KEY, JSON.stringify(next));
      return next;
    });
  };

  // Ctrl+F or / focuses the dashboard search while the list is visible.
  useEffect(() => {
    if (!pageVisible) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.altKey || modalOpen()) return;
      const command = event.ctrlKey || event.metaKey;
      if (command && event.shiftKey) return;
      const key = event.key.toLowerCase();
      const typing = event.target instanceof Element && event.target.closest("input, textarea, select, [contenteditable]");
      if ((command && key === "f") || (!command && key === "/" && !typing)) {
        if (!searchRef.current) return;
        event.preventDefault();
        searchRef.current.focus();
        searchRef.current.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pageVisible]);

  const allTags = useMemo(() => {
    const set = new Set<string>();
    for (const d of dashboards ?? []) {
      for (const tag of d.tags) set.add(tag);
    }
    return [...set].sort((a, b) => a.localeCompare(b));
  }, [dashboards]);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const matches = (dashboards ?? []).filter((d) => {
      if (activeTag && !d.tags.some((t) => t.toLowerCase() === activeTag.toLowerCase())) return false;
      if (!q) return true;
      return (
        d.name.toLowerCase().includes(q) ||
        d.description.toLowerCase().includes(q) ||
        d.tags.some((t) => t.toLowerCase().includes(q))
      );
    });
    const pinnedSet = new Set(pinnedIds);
    return [...matches].sort((a, b) => {
      const pinDiff = Number(pinnedSet.has(b.id)) - Number(pinnedSet.has(a.id));
      if (pinDiff !== 0) return pinDiff;
      if (sort === "alerts") {
        const alertDiff = Number(hasDashboardAlert(b)) - Number(hasDashboardAlert(a));
        if (alertDiff !== 0) return alertDiff;
      } else if (sort === "updated") {
        const timeDiff = Date.parse(b.updated_at) - Date.parse(a.updated_at);
        if (Number.isFinite(timeDiff) && timeDiff !== 0) return timeDiff;
      }
      return a.name.localeCompare(b.name);
    });
  }, [dashboards, filter, activeTag, pinnedIds, sort]);

  const hasDashboards = (dashboards?.length ?? 0) > 0;
  const pinnedSet = useMemo(() => new Set(pinnedIds), [pinnedIds]);

  return (
    <section className={listPane}>
      <div className={listToolbar}>
        <div className="flex items-center gap-2">
          <SearchField
            className="grow min-w-0"
            inputRef={searchRef}
            shortcut
            label={t("dashboards.searchPlaceholder")}
            value={filter}
            onChange={setFilter}
            placeholder={t("dashboards.searchPlaceholder")}
          />
          <Button variant="primary" size="sm" iconOnly aria-label={t("dashboards.newDashboard")} onClick={onNew}>
            <Icon name="plus" />
          </Button>
        </div>
        {(dashboards?.length ?? 0) > 1 && (
          <div className="mt-1.5">
            <Select<DashboardSort>
              className="w-full"
              label={t("views.sortBy", "Sort dashboards")}
              value={sort}
              onChange={changeSort}
              options={[
                { value: "name", label: t("views.sortName", "Name A–Z") },
                { value: "updated", label: t("views.sortUpdated", "Recently updated") },
                { value: "alerts", label: t("views.sortAlerts", "Alerts first") },
              ]}
            />
          </div>
        )}
      </div>

      {allTags.length > 0 && (
        <div className="flex flex-wrap gap-1 px-2.5 pb-2 border-b border-line">
          <button type="button" className={tagChip(activeTag === null)} onClick={() => setActiveTag(null)}>
            {t("dashboards.all")}
          </button>
          {allTags.map((tag) => (
            <button key={tag} type="button" className={tagChip(activeTag === tag)} onClick={() => setActiveTag((prev) => (prev === tag ? null : tag))}>
              {tag}
            </button>
          ))}
        </div>
      )}

      <div className={cx(envList, "scroll-list")}>
        {dashboards === null ? (
          <div className={listEmpty}>
            <Icon name="spinner" className="animate-spin" />
          </div>
        ) : filtered.length === 0 && hasDashboards ? (
          <div className={listEmpty}>
            <div className={listEmptyIcon}><Icon name="search" /></div>
            <p className="m-0 text-sm font-medium text-fg-2">{t("views.noMatchingDashboards", "No matching dashboards")}</p>
            <Button size="sm" className="mt-2" onClick={() => { setFilter(""); setActiveTag(null); }}>
              {t("views.clearFilters", "Clear filters")}
            </Button>
          </div>
        ) : filtered.length === 0 ? (
          <div className={listEmpty}>
            <div className={listEmptyIcon}><Icon name="table" /></div>
            <p className="m-0 text-sm font-medium text-fg-2">{t("dashboards.emptyTitle")}</p>
            <p className="m-0 text-xs text-fg-3">{t("dashboards.emptyHint")}</p>
            <div className="flex flex-col gap-1.5 mt-3 w-full">
              {DASHBOARD_TEMPLATES.map((tpl) => (
                <Button key={tpl.id} size="sm" onClick={() => onTemplate(tpl)}>
                  <Icon name="plus" /> {t(tpl.nameKey)}
                </Button>
              ))}
            </div>
          </div>
        ) : (
          filtered.map((dash) => {
            const hasAlert = hasDashboardAlert(dash);
            const active = dash.id === selectedId;
            const pinned = pinnedSet.has(dash.id);
            return (
              <div
                key={dash.id}
                className={cx(
                  "group flex items-start gap-1 px-2.5 py-2 rounded-md border transition-colors",
                  active
                    ? "bg-accent-soft/70 border-accent/40 text-fg"
                    : "bg-transparent border-transparent hover:bg-surface-2 text-fg",
                )}
              >
                <button
                  type="button"
                  aria-current={active ? "true" : undefined}
                  className="flex-1 min-w-0 text-left bg-transparent border-0 p-0 flex flex-col gap-1 cursor-pointer text-inherit"
                  onClick={() => onOpen(dash.id)}
                >
                  <div className="flex items-center gap-1.5 min-w-0 w-full">
                    {hasAlert && <StatusDot tone="warn" />}
                    <span className={cx(envListText, "font-medium truncate flex-1")}>{dash.name}</span>
                    <span className="text-2xs mono text-fg-3 shrink-0">{dash.widgets.length}</span>
                  </div>
                  {(dash.tags.length > 0 || dash.description) && (
                    <div className="flex items-center gap-1 flex-wrap">
                      {dash.tags.slice(0, 3).map((tag) => (
                        <Chip key={tag}>{tag}</Chip>
                      ))}
                      {dash.tags.length === 0 && dash.description && (
                        <span className="text-2xs text-fg-3 truncate">{dash.description}</span>
                      )}
                    </div>
                  )}
                </button>
                <div className="flex items-center gap-0.5 shrink-0">
                  <IconButton
                    size="sm"
                    aria-label={pinned ? t("views.unpinDashboard", "Unpin dashboard") : t("views.pinDashboard", "Pin dashboard")}
                    aria-pressed={pinned}
                    title={pinned ? t("views.unpinDashboard", "Unpin dashboard") : t("views.pinDashboard", "Pin dashboard")}
                    className={pinned ? "text-accent" : "w-0 overflow-hidden opacity-0 group-hover:w-5 group-hover:overflow-visible group-hover:opacity-100 group-focus-within:w-5 group-focus-within:overflow-visible group-focus-within:opacity-100"}
                    onClick={() => togglePin(dash.id)}
                  >
                    <Icon name="pin" />
                  </IconButton>
                  {(onDuplicate || onSettings || onDelete) && (
                    <div className="w-0 overflow-hidden opacity-0 group-hover:w-auto group-hover:overflow-visible group-hover:opacity-100 group-focus-within:w-auto group-focus-within:overflow-visible group-focus-within:opacity-100">
                      <MoreMenu
                        label={t("views.dashboardActions")}
                        items={[
                          ...(onSettings ? [{ label: t("dashboards.editDashboard"), icon: "settings" as const, run: () => onSettings(dash) }] : []),
                          ...(onDuplicate ? [{ label: t("dashboards.duplicateDashboard"), icon: "copy" as const, run: () => onDuplicate(dash) }] : []),
                          ...(onDelete ? [null, { label: t("common.delete"), icon: "trash" as const, danger: true, run: () => onDelete(dash) }] : []),
                        ] as MenuItem[]}
                      />
                    </div>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>
      <div className="p-1 border-t border-line flex items-center gap-1">
        {onImport && (
          <Button variant="ghost" size="sm" className="flex-1 justify-center" onClick={onImport}>
            <Icon name="code" /> {t("views.importDashboard", "Import JSON")}
          </Button>
        )}
        <Button variant="ghost" size="sm" className={onImport ? "flex-1 justify-center" : "w-full justify-start"} onClick={onRecentlyDeleted}>
          <Icon name="trash" /> {t("dashboards.recentlyDeleted")}
        </Button>
      </div>
    </section>
  );
}
