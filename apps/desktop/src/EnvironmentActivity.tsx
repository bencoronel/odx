import { useEffect, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import { ipc, type ActivityEvent, type Environment } from "./ipc";
import { relativeTime } from "./time";
import { formatDateTime } from "./i18n/format";
import { usePageVisible } from "./pageVisibility";
import { Button, cx, envList, envListText, method, methodColumn, methodTone, outcomes, panel, panelBody, PanelHeader, StatusDot } from "./ui";

/** The details' full width (ui.ts `detail`) and the narrowest the column stays readable at. */
export const DETAIL_WIDTH = 760;
export const ACTIVITY_MIN = 360;
const GAP = 4;
const RIGHT_PADDING = 20;
/** The column appears only when the details keep their full width and it fits beside them. */
export const ROOM_FOR_ACTIVITY = DETAIL_WIDTH + GAP + ACTIVITY_MIN + RIGHT_PADDING;
const SHOWN = 15;
const REFRESH_MS = 15_000;

/** Whether the element is at least `min` px wide, following its resizes (window, list width, sidebar). */
export function useWiderThan(ref: RefObject<HTMLElement | null>, min: number): boolean {
  const [wide, setWide] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => setWide(el.clientWidth >= min));
    observer.observe(el);
    setWide(el.clientWidth >= min);
    return () => observer.disconnect();
  }, [ref, min]);
  return wide;
}

/** The environment's latest calls from Activity, drawn like the Activity page's list: what, who, how it ended, when. */
export default function EnvironmentActivity({ env, openActivity }: { env: Environment; openActivity?: () => void }) {
  const { t } = useTranslation();
  const [events, setEvents] = useState<ActivityEvent[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const pageVisible = usePageVisible();
  useEffect(() => {
    if (!pageVisible) return;
    let active = true;
    const load = () => ipc.activity(null, { environment_id: env.id })
      .then((page) => { if (active) { setEvents(page.events.slice(0, SHOWN)); setFailed(false); setNow(Date.now()); } })
      .catch(() => { if (active) setFailed(true); });
    void load();
    const timer = setInterval(() => { if (!document.hidden) void load(); }, REFRESH_MS);
    return () => { active = false; clearInterval(timer); };
  }, [env.id, pageVisible]);
  return <section className={panel} aria-label={t("environments.recentActivity")}>
    <PanelHeader><h3>{t("environments.recentActivity")}</h3>
      {openActivity && <Button size="sm" onClick={openActivity}><Icon name="activity" />{t("environments.allActivity")}</Button>}
    </PanelHeader>
    {failed && !events ? <p className={cx(panelBody, "text-sm text-fg-3")}>{t("environments.activityUnavailable")}</p>
      : events?.length === 0 ? <p className={cx(panelBody, "text-sm text-fg-3")}>{t("environments.noActivity")}</p>
      : <ul className={cx(envList, "flex-none overflow-visible")}>{(events ?? []).map((event, i) => {
        const [name, model] = event.operation.split(":");
        const outcome = outcomes[event.outcome] ?? { label: event.outcome, tone: "neutral" as const };
        const at = new Date(event.at);
        return <li key={event.request_id ?? `${event.at}-${i}`} onClick={openActivity}>
          <code className={cx(method(methodTone(name, event.write)), methodColumn)} data-tip={name}><span>{name}</span></code>
          <span className={envListText}>
            <strong className="mono">{model}</strong>
            <small>{event.client_id ? event.client_label ?? t("activity.revoked") : t("approvals.local")}</small>
          </span>
          <span className="inline-flex flex-none items-center gap-1.5 ml-auto text-fg-3 text-xs tabular-nums">
            <StatusDot tone={outcome.tone} data-tip={outcomes[event.outcome] ? t(outcome.label as "activity.outcomes.succeeded") : outcome.label} />
            <time dateTime={event.at} data-tip={formatDateTime(at, { dateStyle: "medium", timeStyle: "medium" })}>{relativeTime(event.at, now)}</time>
          </span>
        </li>;
      })}</ul>}
  </section>;
}
