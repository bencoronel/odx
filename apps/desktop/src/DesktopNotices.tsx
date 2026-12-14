import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Icon } from "./Icon";
import { UpdateNotice } from "./Updates";
import { useTranslation } from "react-i18next";
import { IconButton, toast } from "./ui";
import { readDismissedNotices, writeDismissedNotices } from "./prefs";

import type { DesktopStatus } from "./bindings/DesktopStatus";
export type { DesktopStatus };

/** Report unavailable tray or notifications, once: a dismissed notice stays hidden on later launches. */
export function DesktopNoticeList({ status }: { status: DesktopStatus | null }) {
  const { t } = useTranslation();
  const [dismissed, setDismissed] = useState(readDismissedNotices);
  if (!status) return null;
  const notices: [string, string][] = [];
  if (!status.tray) notices.push(["tray", t("desktop.trayUnavailable")]);
  if (status.notifications_error) notices.push(["notifications", t("desktop.notificationsUnavailable")]);
  const dismiss = (key: string) => { const next = [...dismissed, key]; writeDismissedNotices(next); setDismissed(next); };
  return <>{notices.filter(([key]) => !dismissed.includes(key)).map(([key, text]) => <div key={key} className={toast({ tone: "info" })} role="status"><Icon name="alert" /><span className="grow">{text}</span>
    <IconButton size="sm" aria-label={t("common.close")} onClick={() => dismiss(key)}><Icon name="x" /></IconButton></div>)}</>;
}

export default function DesktopNotices() {
  const [status, setStatus] = useState<DesktopStatus | null>(null);
  useEffect(() => {
    const load = () => { void invoke<DesktopStatus>("desktop_status").then(setStatus).catch(() => undefined); };
    load();
    const stop = listen("desktop-status-changed", load);
    return () => { void stop.then((unlisten) => unlisten()); };
  }, []);
  return <><DesktopNoticeList status={status} /><UpdateNotice /></>;
}
