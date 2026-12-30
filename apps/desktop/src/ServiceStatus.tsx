import type { Service, ServiceStatus as Services } from "./ipc";
import { Icon, isIconName } from "./Icon";
import { useTranslation } from "react-i18next";
import { formatDateTime } from "./i18n/format";
import { formatAppError } from "./appError";
import { StatusDot, cx, tones, type Tone } from "./ui";
import { usePluginStatuses } from "./pluginHost";
import { usePluginHealthSummary } from "./HealthChip";
import type { Plugin } from "./ipc";

/** Vault state from `vault_status`. */
export type VaultState = "loading" | "absent" | "locked" | "unlocked" | string;

/** A service is active only while listening and unlocked. MCP keeps listening while locked but rejects requests. */
export function serviceState(service: Service, unlocked: boolean): { text: string; tone: Tone } {
  if (service.state === "error") return { text: "error", tone: "danger" };
  if (service.state === "stopped") return { text: "stopped", tone: "neutral" };
  return unlocked ? { text: "active", tone: "ok" } : { text: "lockedListening", tone: "neutral" };
}

const item = "inline-flex items-center gap-1.5 px-2 whitespace-nowrap [&_.icon]:size-3";
// A toned button keeps its color on hover.
const button = "h-5 rounded-sm cursor-pointer hover:bg-hover";

function ServiceItem({ label, service, unlocked, open, count, details = [] }: { label: string; service: Service; unlocked: boolean; open?: () => void; count?: number; details?: string[] }) {
  const { t } = useTranslation();
  const state = serviceState(service, unlocked);
  const text = state.text === "error" ? t("service.error") : state.text === "stopped" ? t("service.stopped") : state.text === "active" ? t("service.active") : t("service.lockedListening");
  const tip = [`${label} ${text}`, service.error ? formatAppError({ code: service.error }) : service.address ?? "",
    ...(unlocked ? details : [t("service.unlockRequired")])].filter(Boolean).join("\n");
  const content = <><StatusDot kind="small" tone={state.tone} />{label} {text}{count ? ` · ${t("service.connections", { count })}` : ""}</>;
  const tone = service.state === "error" ? "text-danger" : "";
  return open ? <button className={`${item} ${button} ${tone || "hover:text-fg"}`} onClick={open} data-tip={tip}>{content}</button>
    : <span className={`${item} h-full ${tone}`} data-tip={tip}>{content}</span>;
}

/** Keep the status bar mounted across navigation. */
export default function ServiceStatus({ vault, services, pending = 0, openWrites = 0, openWriteNames = [], openMcp, openApprovals, openOpenWrites, plugins = [], openPlugin }: {
  vault: VaultState;
  services: Services | null;
  pending?: number;
  openWrites?: number;
  /** Shown in the tooltip, so the bar says which environments without opening the page. */
  openWriteNames?: string[];
  openMcp?: () => void;
  openApprovals?: () => void;
  openOpenWrites?: () => void;
  /** Turned-on plugins: the ones that set a status (`odx.status`) show it, and a click opens them. */
  plugins?: Plugin[];
  openPlugin?: (id: string) => void;
}) {
  const { t } = useTranslation();
  const unlocked = vault === "unlocked";
  const statuses = usePluginStatuses();
  const healthSummary = usePluginHealthSummary();
  // The wrapper's paint containment keeps a theme's zone CSS (which cannot select it) inside the bar.
  return <div className="flex-[0_0_24px] [contain:paint]"><footer data-odx-zone="statusbar" className="h-6 flex items-center gap-0.5 px-1.5 [background:var(--statusbar-bg)] border-t border-line text-fg-3 text-xs select-none" aria-label={t("service.statusLabel")}>
    {unlocked && services && <ServiceItem label="MCP" service={services.mcp} unlocked={unlocked} open={openMcp}
      count={unlocked ? services.connections.length : undefined}
      details={services.connections.length ? services.connections.map((c) => t("service.connectionSince", { client: c.cwd ?? c.client_label ?? t("common.deletedClient"), time: formatDateTime(new Date(c.since), { hour: "2-digit", minute: "2-digit" }) })
        + (c.calls ? ` · ${t("mcpLocal.calls", { count: c.calls })}` : "")) : [t("service.noConnector")]} />}
    {unlocked && plugins.filter((plugin) => statuses[plugin.id]).map((plugin) => <button key={plugin.id} className={cx(item, button, tones[statuses[plugin.id].tone], "text-tone")}
      data-tip={plugin.name} onClick={() => openPlugin?.(plugin.id)}><Icon name={isIconName(plugin.icon) ? plugin.icon : "code"} />{statuses[plugin.id].text}</button>)}
    {unlocked && plugins.filter((plugin) => !statuses[plugin.id] && plugin.placements.includes("status") && healthSummary[plugin.id]).map((plugin) => {
      const counts = healthSummary[plugin.id];
      const tone: Tone = counts.error > 0 ? "danger" : "warn";
      const total = counts.error + counts.warn;
      return <button key={`hc:${plugin.id}`} className={cx(item, button, tones[tone], "text-tone")}
        data-tip={`${plugin.name} · ${t("health.checkIssues", { count: total })}`} onClick={() => openPlugin?.(plugin.id)}>
        <Icon name={isIconName(plugin.icon) ? plugin.icon : "code"} />{plugin.name} · {total}
      </button>;
    })}
    {unlocked ? <span className="ml-auto inline-flex items-center gap-1">
      {openWrites > 0 && <button className={`${item} ${button} text-warn`} data-tip={[t("service.openWritesTip"), ...openWriteNames].join("\n")} onClick={openOpenWrites}><Icon name="pencil" />{t("service.openWrites", { count: openWrites })}</button>}
      <button className={`${item} ${button} ${pending ? "text-warn" : "hover:text-fg"}`} onClick={openApprovals}><Icon name="check" />{pending ? t("service.pendingApprovals", { count: pending }) : t("service.noPendingApprovals")}</button>
    </span>
      : <span className={`${item} h-full`}>{t("service.unlockToAccess")}</span>}
  </footer></div>;
}
