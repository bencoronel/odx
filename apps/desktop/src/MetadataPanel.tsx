import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon, isIconName } from "./Icon";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { ipc, type EnvironmentFactValue, type ResolvedPluginLink } from "./ipc";
import { Banner, Button, Chip, PanelHeader, chip, cx, panel, panelBody } from "./ui";

export function ExternalLinksPanel({ links }: { links: ResolvedPluginLink[] }) {
  const { t } = useTranslation();
  const [error, setError] = useState<ErrorState>("");
  return <section className={panel} aria-label={t("environments.externalLinks.title")}>
    <PanelHeader><h3>{t("environments.externalLinks.title")}</h3></PanelHeader>
    <div className={cx(panelBody, "flex flex-wrap items-center gap-1.5")}>
      {links.map((link) => <Button key={`${link.plugin_id}:${link.link_id}`} size="sm" data-tip={link.plugin_name}
        onClick={() => { setError(""); void ipc.openExternal(link.url).catch((reason) => setError(normalizeAppError(reason))); }}>
        <Icon name={isIconName(link.icon) ? link.icon : "external"} />{link.label}
      </Button>)}
      {error && <Banner tone="danger" compact role="alert" className="w-full"><Icon name="alert" />{formatAppError(error)}</Banner>}
    </div>
  </section>;
}

/** What plugins found out about this environment (its version, its modules...). */
export function MetadataPanel({ facts, loading, error, onRefresh }: { facts: EnvironmentFactValue[]; loading: boolean; error: ErrorState; onRefresh: () => void }) {
  const { t } = useTranslation();
  return <section className={panel} aria-label={t("environments.metadata.title")}>
    <PanelHeader>
      <h3>{t("environments.metadata.title")}</h3>
      <Button size="sm" disabled={loading} onClick={onRefresh}><Icon name="refresh" className={loading ? "animate-spin" : undefined} />{t("common.refresh")}</Button>
    </PanelHeader>
    <div className={cx(panelBody, "grid gap-2")}>
      {error && <Banner tone="danger" compact role="alert"><Icon name="alert" />{formatAppError(error)}</Banner>}
      {facts.length === 0 ? <p className="text-fg-3 text-sm">{t("environments.metadata.empty")}</p>
        : <ul className="grid gap-2 text-sm">
          {facts.map((fact) => <li key={`${fact.plugin_id}:${fact.key}`} className="flex flex-wrap items-center gap-x-2 gap-y-1 min-w-0">
            <code className={cx(chip({ token: true }), "font-mono")}>{fact.key}</code>
            <span className="text-fg-3">{fact.label}</span>
            <span className="ml-auto flex items-center gap-1.5 min-w-0">
              <strong className="font-mono font-medium truncate" title={fact.value}>{fact.value || "—"}</strong>
              <Chip>{fact.plugin_name}</Chip>
            </span>
          </li>)}
        </ul>}
    </div>
  </section>;
}
