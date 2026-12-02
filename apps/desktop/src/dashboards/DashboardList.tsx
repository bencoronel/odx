import { useMemo, useRef, type Dispatch, type SetStateAction } from "react";
import { useTranslation } from "react-i18next";
import type { Dashboard } from "../ipc";
import { Icon } from "../Icon";
import SearchField from "../SearchField";
import { DASHBOARD_TEMPLATES, type DashboardTemplate } from "./templates";
import { Button, Chip, StatusDot, cx, envList, envListText, listEmpty, listEmptyIcon, listPane, listToolbar } from "../ui";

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
  /** Search and tag live in the page, so they survive opening a dashboard. */
  filter: string;
  setFilter: (filter: string) => void;
  activeTag: string | null;
  setActiveTag: Dispatch<SetStateAction<string | null>>;
}) {
  const { t } = useTranslation();
  const searchRef = useRef<HTMLInputElement>(null);

  const allTags = useMemo(() => {
    const set = new Set<string>();
    for (const d of dashboards ?? []) {
      for (const tag of d.tags) set.add(tag);
    }
    return [...set].sort((a, b) => a.localeCompare(b));
  }, [dashboards]);

  const filtered = useMemo(() => {
    const q = filter.trim().toLowerCase();
    return (dashboards ?? []).filter((d) => {
      if (activeTag && !d.tags.some((t) => t.toLowerCase() === activeTag.toLowerCase())) return false;
      if (!q) return true;
      return (
        d.name.toLowerCase().includes(q) ||
        d.description.toLowerCase().includes(q) ||
        d.tags.some((t) => t.toLowerCase().includes(q))
      );
    });
  }, [dashboards, filter, activeTag]);

  return (
    <section className={listPane}>
      <div className={listToolbar}>
        <div className="flex items-center gap-2">
          <SearchField
            className="grow min-w-0"
            inputRef={searchRef}
            label={t("dashboards.searchPlaceholder")}
            value={filter}
            onChange={setFilter}
            placeholder={t("dashboards.searchPlaceholder")}
          />
          <Button variant="primary" size="sm" iconOnly aria-label={t("dashboards.newDashboard")} onClick={onNew}>
            <Icon name="plus" />
          </Button>
        </div>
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

      <div className={envList}>
        {dashboards === null ? (
          <div className={listEmpty}>
            <Icon name="spinner" className="animate-spin" />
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
            const hasAlert = Boolean(dash.schedule?.enabled && dash.schedule.last_runs.some((r) => r.triggered || r.error));
            const active = dash.id === selectedId;
            return (
              <button
                key={dash.id}
                type="button"
                aria-current={active ? "true" : undefined}
                className={cx(
                  "w-full text-left px-2.5 py-2 rounded-md border flex flex-col gap-1 cursor-pointer transition-colors",
                  active
                    ? "bg-accent-soft/70 border-accent/40 text-fg"
                    : "bg-transparent border-transparent hover:bg-surface-2 text-fg",
                )}
                onClick={() => onOpen(dash.id)}
              >
                <div className="flex items-center gap-1.5 min-w-0">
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
            );
          })
        )}
      </div>
      <div className="p-1 border-t border-line">
        <Button variant="ghost" size="sm" full className="justify-start" onClick={onRecentlyDeleted}>
          <Icon name="trash" /> {t("dashboards.recentlyDeleted")}
        </Button>
      </div>
    </section>
  );
}
