import { createContext, useSyncExternalStore } from "react";
import type { Tone } from "./ui";
import type { IconName } from "./Icon";
import type { EnvironmentFactValue, Pending, Plugin } from "./ipc";

/** Whether the plugin may work with this environment: one without environments may with all of them. */
export const covers = (plugin: Pick<Plugin, "environments">, environmentId: string) => !plugin.environments?.length || plugin.environments.includes(environmentId);

// What plugins show outside their page, kept for this run of the app only: a count on their sidebar entry
// (`odx.badge`) and an item in the status bar (`odx.status`).
function store<T>() {
  let values: Readonly<Record<string, T>> = {};
  const listeners = new Set<() => void>();
  const subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
  return {
    /** Sets or, with null, clears a plugin's value. */
    set(id: string, value: T | null) {
      const { [id]: _, ...rest } = values;
      values = value === null ? rest : { ...rest, [id]: value };
      listeners.forEach((listener) => listener());
    },
    use: () => useSyncExternalStore(subscribe, () => values),
  };
}

const badges = store<number>();
export const setPluginBadge = (id: string, count: number | null) => badges.set(id, count || null);
export const usePluginBadges = badges.use;

export type PluginStatus = { text: string; tone: Tone };
const statuses = store<PluginStatus>();
export const setPluginStatus = statuses.set;
export const usePluginStatuses = statuses.use;

/** Pending approvals as the app last loaded them, for plugins listening to `odx.on("approvals")`. */
const approvals = store<Pending[]>();
export const setPendingApprovals = (pending: Pending[]) => approvals.set("all", pending);
export const usePendingApprovals = () => approvals.use().all;

/** A plugin's button under tables of its model; `run` opens the plugin with the rows' ids. */
export type PluginRecordAction = { key: string; plugin: string; action: string; label: string; icon: IconName; model: string;
  /** Environments the plugin is limited to; empty or missing means all. */
  environments?: string[];
  run: (target: { environment?: { id: string; name: string }; model: string; ids: number[] }) => void };
/** A plugin's external link under tables of its model; `run` resolves and opens it for one record. */
export type PluginRecordLink = { key: string; plugin: string; link: string; label: string; icon: IconName; model: string;
  /** Environments the plugin is limited to; empty or missing means all. */
  environments?: string[];
  run: (target: { environment?: { id: string; name: string }; model: string; id: number }) => void };
/** The record actions of turned-on plugins, for tables outside the Terminal (dashboard widgets). */
export const PluginRecordActions = createContext<PluginRecordAction[]>([]);

/** Metadata a plugin's page reported (`odx.reportFact`), for whoever shows it. */
type ReportedFact = { environmentId: string; fact: EnvironmentFactValue };
const factListeners = new Set<(reported: ReportedFact) => void>();
export const reportedFact = (reported: ReportedFact) => factListeners.forEach((listener) => listener(reported));
export const onReportedFact = (listener: (reported: ReportedFact) => void) => { factListeners.add(listener); return () => { factListeners.delete(listener); }; };
