import { useEffect, useMemo, useRef } from "react";
import { applyPolledChecks } from "./HealthChip";
import { ipc, type Environment, type Plugin } from "./ipc";
import { covers } from "./pluginHost";

/** One environment per tick, each at most once per period, so a long list never asks all its servers at once. */
const TICK_MS = 10_000;
const PERIOD_MS = 5 * 60_000;

/** The plugin runs checks here by itself (bridge ones only arrive from its page). */
const checks = (plugin: Plugin, env: Environment) => covers(plugin, env.id) && !!plugin.health_checks?.some((check) => check.kind !== "bridge");
const signedIn = (env: Environment) => !env.needs_sign_in && (env.has_secret || !!env.credential_provider) && !(env.credential_expires_at && Date.parse(env.credential_expires_at) <= Date.now());

/** Keeps plugin checks current while Odx is open: only with the vault unlocked and the window visible. `plugins`: the enabled ones. */
export function usePluginHealthPolling(envs: Environment[], plugins: Plugin[], unlocked: boolean) {
  const targets = useMemo(() => unlocked ? envs.filter((env) => plugins.some((plugin) => checks(plugin, env))) : [], [envs, plugins, unlocked]);
  const latest = useRef({ targets, plugins });
  latest.current = { targets, plugins };
  const asked = useRef(new Map<string, number>());
  const wanted = targets.length > 0;
  useEffect(() => {
    if (!wanted) return;
    let live = true;
    let busy = false;
    const timer = window.setInterval(() => {
      if (busy || document.hidden) return;
      const now = Date.now();
      const last = (env: Environment) => asked.current.get(env.id) ?? 0;
      const due = latest.current.targets.filter((env) => signedIn(env) && now - last(env) >= PERIOD_MS);
      if (!due.length) return;
      const env = due.reduce((oldest, item) => last(item) < last(oldest) ? item : oldest);
      asked.current.set(env.id, now);
      busy = true;
      void ipc.environmentHealthChecks(env.id).then((results) => {
        // The answer may come after a lock, or after the environment or the plugin was removed.
        const current = live ? latest.current.targets.find((item) => item.id === env.id) : undefined;
        if (current) applyPolledChecks(current, results.filter((result) => latest.current.plugins.some((plugin) => plugin.id === result.plugin_id && covers(plugin, env.id))));
      }, () => undefined).finally(() => { busy = false; });
    }, TICK_MS);
    return () => { live = false; window.clearInterval(timer); };
  }, [wanted]);
}
