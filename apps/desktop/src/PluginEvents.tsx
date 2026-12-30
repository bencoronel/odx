import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import { ipc, type EventRoute, type Plugin, type PluginEventsView } from "./ipc";
import { formatAppError, normalizeAppError } from "./appError";
import { Button, IconButton } from "./ui";

/** The events a plugin emits, those still queued, and the program the user sends each one to. */
export default function PluginEvents({ plugin }: { plugin: Plugin }) {
  const { t } = useTranslation();
  const [view, setView] = useState<PluginEventsView | null>(null);
  const [editing, setEditing] = useState<{ event: string; program: string; args: string } | null>(null);
  const [error, setError] = useState("");
  const load = useCallback(() => Promise.resolve().then(() => ipc.pluginEvents(plugin.id)).then(setView), [plugin.id]);
  const fail = (reason: unknown) => setError(formatAppError(normalizeAppError(reason)));
  useEffect(() => { void load().catch(fail); }, [load, plugin.updated_at]);
  const change = (action: Promise<void>) => action.then(load).then(() => { setError(""); setEditing(null); }).catch(fail);
  const save = (event: string, program: string, args: string[]) => change(ipc.setEventRoute(plugin.id, event, program, args));
  const pick = () => ipc.pickPath(false, t("plugins.eventPickTitle"))
    .then((program) => { if (program) setEditing((current) => current && { ...current, program }); }, fail);
  const state = (route: EventRoute | undefined) => !route ? t("plugins.eventNoRoute")
    : t(route.approved_version === plugin.updated_at ? "plugins.eventRuns" : "plugins.eventAsks");
  return <div className="grid gap-1.5 text-sm">
    <div className="flex flex-wrap items-center gap-1.5">
      <span className="text-fg-2">{t("plugins.events")}:</span>
      <span className="text-fg-3">{t("plugins.eventsQueued", { count: view?.queued ?? 0 })}</span>
      {!!view?.queued && <Button size="sm" onClick={() => void change(ipc.clearPluginEvents(plugin.id))}>{t("plugins.eventsClear")}</Button>}
    </div>
    {plugin.events?.map(({ name, description }) => {
      const route = view?.routes.find((candidate) => candidate.event === name);
      return <div key={name} className="grid gap-1.5 border border-line rounded-md px-2 py-1.5">
        <div className="flex flex-wrap items-center gap-1.5">
          <code className="text-fg">{name}</code>
          {route && <code className="text-xs text-fg-2 wrap-anywhere">→ {[route.program, ...route.args].join(" ")}</code>}
          <span className="text-fg-3 text-xs">{state(route)}</span>
          <span className="ml-auto flex flex-none items-center gap-1">
            {route?.approved_version === plugin.updated_at && <Button size="sm" onClick={() => void save(name, route.program, route.args)}>{t("plugins.eventAskAgain")}</Button>}
            <IconButton size="sm" aria-label={t(route ? "plugins.eventEditRoute" : "plugins.eventSetRoute", { event: name })} aria-expanded={editing?.event === name}
              onClick={() => setEditing(editing?.event === name ? null : { event: name, program: route?.program ?? "", args: route?.args.join("\n") ?? "" })}><Icon name="pencil" /></IconButton>
            {route && <IconButton size="sm" aria-label={t("plugins.eventRemoveRoute", { event: name })} onClick={() => void change(ipc.deleteEventRoute(plugin.id, name))}><Icon name="trash" /></IconButton>}
          </span>
        </div>
        {description && <p className="text-fg-3 text-xs">{description}</p>}
        {editing?.event === name && <form className="grid gap-1.5" onSubmit={(submit) => {
          submit.preventDefault();
          void save(name, editing.program, editing.args.split("\n").filter((arg) => arg));
        }}>
          <div className="flex flex-wrap items-center gap-1.5">
            <input className="mono h-7 flex-1 min-w-40" value={editing.program} placeholder="/home/user/bin/script" aria-label={t("plugins.eventProgram")} onChange={(input) => setEditing({ ...editing, program: input.target.value })} />
            <Button size="sm" onClick={() => void pick()}>{t("plugins.eventPick")}</Button>
          </div>
          <textarea className="mono" rows={2} value={editing.args} placeholder={t("plugins.eventArgsHint")} aria-label={t("plugins.eventArgs")} onChange={(input) => setEditing({ ...editing, args: input.target.value })} />
          <Button size="sm" type="submit" className="justify-self-start" disabled={!editing.program.trim()}>{t("common.save")}</Button>
        </form>}
      </div>;
    })}
    <p className="text-fg-3 text-xs">{t("plugins.eventsHint")}</p>
    {error && <p className="text-danger text-xs" role="alert">{error}</p>}
  </div>;
}
