import { useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import type { Environment, EnvironmentFactValue, Stage, WriteMode } from "./ipc";
import { modeIcons, modeLabels, modeTone } from "./ModeSelect";
import { STAGES, StageBadge } from "./StageBadge";
import { sameTag, uniqueTags } from "./TagEditor";
import { tagDotProps, useTagColors } from "./tagColors";
import { useDismiss } from "./ContextMenu";
import { Button, filterBadge, filterCount, filterHeading, filterOption, filterOptions, filterPanel, filterSection, searchIcon, searchInput } from "./ui";

export const WRITE_MODES: WriteMode[] = ["read_only", "approval", "temporary", "permanent"];

/** More than this in one list only slows the panel down: searching gets to the rest. */
const MAX_FACTS_SHOWN = 50;
const factToken = (fact: EnvironmentFactValue) => `${fact.key}=${fact.value}`;

/** Chosen values of one key are alternatives; different keys must all match. */
export function matchesFacts(facts: EnvironmentFactValue[], filter: string[]): boolean {
  if (!filter.length) return true;
  const tokens = new Set(facts.map(factToken));
  // Keys never hold "=", so what goes before the first one is the key even when the value has more.
  const byKey = new Map<string, boolean>();
  for (const token of filter) {
    const key = token.slice(0, token.indexOf("="));
    byKey.set(key, byKey.get(key) || tokens.has(token));
  }
  return [...byKey.values()].every(Boolean);
}

/** Filter button with a panel to pick tags (all must match), stages and write modes (any may match). */
export default function EnvironmentFilters({ envs, tags, setTags, modes, setModes, stages = [], setStages, problems = false, setProblems, problemCount = 0, facts = {}, factFilter = [], setFactFilter }: {
  envs: Environment[];
  tags: string[];
  setTags: (tags: string[]) => void;
  modes: WriteMode[];
  setModes: (modes: WriteMode[]) => void;
  stages?: Stage[];
  setStages?: (stages: Stage[]) => void;
  /** Only environments whose last connection check failed. */
  problems?: boolean;
  setProblems?: (problems: boolean) => void;
  problemCount?: number;
  /** Cached environment facts by environment id, for filtering by key=value. */
  facts?: Record<string, EnvironmentFactValue[]>;
  factFilter?: string[];
  setFactFilter?: (facts: string[]) => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const root = useRef<HTMLDivElement>(null);
  useDismiss(open, () => root.current, () => setOpen(false));
  const colors = useTagColors();
  const allTags = uniqueTags(envs.flatMap((env) => env.tags)).sort((a, b) => a.localeCompare(b));
  const count = (tag: string) => envs.filter((env) => env.tags.some((other) => sameTag(other, tag))).length;
  const checked = (tag: string) => tags.some((other) => sameTag(other, tag));
  const q = query.trim().toLowerCase();
  const listed = allTags.filter((tag) => !q || tag.toLowerCase().includes(q));
  const hasStages = envs.some((env) => !!env.stage) || stages.length > 0;
  // Every value with how many environments have it, counted in one pass and only while the panel is open.
  const factCounts = useMemo(() => {
    const counts = new Map<string, number>(open ? factFilter.map((token) => [token, 0]) : []);
    if (open) for (const env of envs) for (const token of new Set((facts[env.id] ?? []).map(factToken))) counts.set(token, (counts.get(token) ?? 0) + 1);
    return [...counts].sort(([a], [b]) => a.localeCompare(b));
  }, [open, envs, facts, factFilter]);
  const matchingFacts = factCounts.filter(([token]) => factFilter.includes(token) || !q || token.toLowerCase().includes(q))
    // Chosen ones first, so the cut never hides a filter that is on.
    .sort(([a], [b]) => Number(factFilter.includes(b)) - Number(factFilter.includes(a)));
  const shownFacts = matchingFacts.slice(0, Math.max(MAX_FACTS_SHOWN, factFilter.length));
  const withFacts = !!setFactFilter && factCounts.length > 0;
  const active = tags.length + modes.length + stages.length + (problems ? 1 : 0) + factFilter.length;
  const toggle = (tag: string) => setTags(checked(tag) ? tags.filter((other) => !sameTag(other, tag)) : [...tags, tag]);
  const toggleFact = (token: string) => {
    if (!setFactFilter) return;
    setFactFilter(factFilter.includes(token) ? factFilter.filter((other) => other !== token) : [...factFilter, token]);
  };

  return <div className="flex-none" ref={root} onKeyDown={(e) => { if (e.key === "Escape" && open) { e.stopPropagation(); setOpen(false); } }}>
    <Button size="sm" iconOnly variant={active ? "accent" : "default"} className="relative" aria-expanded={open} aria-haspopup="dialog"
      aria-label={t("environments.filters")} data-tip={t("environments.filters")} onClick={() => setOpen(!open)}>
      <Icon name="filter" />{active > 0 && <span className={filterBadge} aria-hidden="true">{active}</span>}
    </Button>
    {open && <div className={filterPanel} role="dialog" aria-label={t("environments.filters")}>
      <div className={filterSection}>
        {allTags.length + (withFacts ? factCounts.length : 0) > 8 && <label className="relative block"><Icon name="search" className={searchIcon} /><input className={searchInput} autoFocus type="search" value={query} placeholder={t(withFacts ? "environments.searchTagsAndFacts" : "environments.searchTags")} aria-label={t(withFacts ? "environments.searchTagsAndFacts" : "environments.searchTags")} onChange={(e) => setQuery(e.target.value)} /></label>}
        <span className={filterHeading}>{t("environments.tags")}</span>
        {allTags.length === 0 ? <p className="text-fg-3 text-sm">{t("environments.noTagsYet")}</p>
          : <ul className={filterOptions} aria-label={t("environments.tagFilter")}>
            {listed.map((tag) => { const dot = tagDotProps(colors, tag); return <li key={tag}><label className={filterOption}>
              <input type="checkbox" checked={checked(tag)} onChange={() => toggle(tag)} />
              <span className={dot.className} style={dot.style} aria-hidden="true" /><span className="truncate">{tag}</span><span className={filterCount}>{count(tag)}</span>
            </label></li>; })}
            {listed.length === 0 && <li className="text-fg-3 text-sm">{t("environments.noMatches")}</li>}
          </ul>}
      </div>
      {setStages && hasStages && <div className={filterSection}>
        <span className={filterHeading}>{t("environments.stage")}</span>
        <ul className={filterOptions} aria-label={t("stage.label")}>
          {STAGES.map((stage) => <li key={stage}><label className={filterOption}>
            <input type="checkbox" checked={stages.includes(stage)} onChange={() => setStages(stages.includes(stage) ? stages.filter((s) => s !== stage) : [...stages, stage])} />
            <StageBadge stage={stage} compact />
            <span className="truncate">{t(`stage.${stage}` as "stage.pro")}</span><span className={filterCount}>{envs.filter((env) => env.stage === stage).length}</span>
          </label></li>)}
        </ul>
      </div>}
      <div className={filterSection}>
        <span className={filterHeading}>{t("environments.writeMode")}</span>
        <ul className={filterOptions} aria-label={t("environments.modeFilter")}>
          {WRITE_MODES.map((mode) => <li key={mode}><label className={filterOption}>
            <input type="checkbox" checked={modes.includes(mode)} onChange={() => setModes(modes.includes(mode) ? modes.filter((m) => m !== mode) : [...modes, mode])} />
            <span className={`inline-grid place-items-center w-3.5 text-tone tone-${modeTone[mode]}`} aria-hidden="true"><Icon name={modeIcons[mode]} className="size-[13px]" /></span>
            <span className="truncate">{t(modeLabels[mode] as "mode.readOnly")}</span><span className={filterCount}>{envs.filter((env) => env.write_mode === mode).length}</span>
          </label></li>)}
        </ul>
      </div>
      {withFacts && <div className={filterSection}>
        <span className={filterHeading}>{t("environments.factFilter")}</span>
        <ul className={filterOptions} aria-label={t("environments.factFilter")}>
          {shownFacts.map(([token, amount]) => <li key={token}><label className={filterOption}>
            <input type="checkbox" checked={factFilter.includes(token)} onChange={() => toggleFact(token)} />
            <span className="truncate font-mono">{token}</span><span className={filterCount}>{amount}</span>
          </label></li>)}
          {shownFacts.length === 0 && <li className="text-fg-3 text-sm">{t("environments.noMatches")}</li>}
        </ul>
        {matchingFacts.length > shownFacts.length && <p className="px-1 text-fg-3 text-xs">{t("environments.moreFacts", { count: matchingFacts.length - shownFacts.length })}</p>}
      </div>}
      {setProblems && <div className={filterSection}>
        <span className={filterHeading}>{t("environments.connection")}</span>
        <ul className={filterOptions} aria-label={t("environments.connection")}>
          <li><label className={filterOption}>
            <input type="checkbox" checked={problems} onChange={() => setProblems(!problems)} />
            <span className="inline-block size-[7px] rounded-full tone-danger bg-tone" aria-hidden="true" />
            <span className="truncate">{t("environments.connectionProblems")}</span><span className={filterCount}>{problemCount}</span>
          </label></li>
        </ul>
      </div>}
      {active > 0 && <div className="flex justify-end px-2 py-1.5 border-t border-line"><Button size="sm" variant="ghost" onClick={() => { setTags([]); setModes([]); setStages?.([]); setProblems?.(false); setFactFilter?.([]); }}>{t("environments.clearFilters")}</Button></div>}
    </div>}
  </div>;
}
