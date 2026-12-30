import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import type { CredentialFlow, Plugin, PluginContextRule } from "./ipc";
import { PackCounts, PackRules } from "./RuleSummary";
import { Chip } from "./ui";

const PERMISSION_ICON = { "odoo:read": "eye", "odoo:write": "pencil", storage: "database", net: "globe", credentials: "key", rules: "shield", environment_sources: "server", mcp_context: "message", context_rules: "settings" } as const;
const PERMISSION_TEXT = { "odoo:read": "read", "odoo:write": "write", storage: "storage", net: "net", credentials: "credentials", rules: "rules", environment_sources: "environmentSources", mcp_context: "mcpContext", context_rules: "contextRules" } as const;

const metaPill = "inline-flex items-center px-1.5 py-px rounded-sm border border-line bg-surface-2 font-mono text-xs text-fg";
const row = "flex flex-wrap items-center gap-1.5 text-fg-3";

/** Odoo context keys that only change the language, the clock or how a contact's name reads; the core refuses the dangerous ones. */
const HARMLESS_CONTEXT_KEYS = new Set(["lang", "tz", "show_address", "show_address_only", "show_email", "show_vat", "address_inline"]);

/** Host of a URL template or pattern as written; null when it is the environment's own server. */
function templateHost(url: string): string | null {
  if (/^\{env\.url\}(?=[/?#]|$)/.test(url)) return null;
  const host = /^[a-z*]+:\/\/([^/?#]+)/i.exec(url)?.[1] ?? url;
  return host === "{env.host}" ? null : host.slice(host.lastIndexOf("@") + 1);
}

function Pills({ label, items }: { label: string; items: { key: string; text: string }[] }) {
  return items.length > 0 && <li className={row}><span>{label}:</span>{items.map((item) => <code key={item.key} className={metaPill}>{item.text}</code>)}</li>;
}

/** One contribution with its full text a click away. */
function Expandable({ summary, open, children }: { summary: ReactNode; open?: boolean; children: ReactNode }) {
  return <details open={open} className="min-w-0 border border-line rounded-md">
    <summary className="px-2 py-1 cursor-pointer text-fg [&>*]:align-middle">{summary}</summary>
    <div className="grid gap-1.5 px-2 pb-2 pt-1 border-t border-line text-fg-2">{children}</div>
  </details>;
}

/** Everything a plugin may do and declares, for the plugin list and before turning it on (`open` shows the risky parts expanded). */
export function PermissionList({ plugin, envNames = {}, open = false }: { plugin: Plugin; envNames?: Record<string, string>; open?: boolean }) {
  const { t } = useTranslation();
  const named = (ids: string[]) => ids.map((id) => envNames[id] ?? id).join(", ");
  const declarative = [
    plugin.credential_flows?.length ? t("plugins.declarative.credentialFlows") : null,
    plugin.rule_packs?.length ? t("plugins.declarative.rulePacks") : null,
    plugin.health_checks?.length ? t("plugins.declarative.healthChecks") : null,
    plugin.environment_sources?.length ? t("plugins.declarative.environmentSources") : null,
    plugin.environment_facts?.length ? t("plugins.declarative.environmentFacts") : null,
    plugin.links?.length ? t("plugins.declarative.externalLinks") : null,
    plugin.resources?.length || plugin.prompts?.length ? t("plugins.declarative.mcpContext") : null,
    plugin.context_rules?.length ? t("plugins.declarative.contextRules") : null,
  ].filter((item): item is string => !!item);
  const ownServer = t("plugins.environmentServer");
  const flowHosts = (flow: CredentialFlow, kind: "browser" | "http") => [...new Set(flow.steps.filter((step) => step.kind === kind)
    .flatMap((step) => step.kind === "browser" ? [step.url, step.match_url, ...(step.finish_url ? [step.finish_url] : [])] : [step.url])
    .map((url) => templateHost(url) ?? ownServer))].join(", ");
  const scope = (environments?: string[]) => environments?.length ? <p>{t("plugins.environments")}: {named(environments)}</p> : null;
  const contextRule = (rule: PluginContextRule) => <li key={rule.id} className="grid gap-0.5">
    <span className="flex flex-wrap items-center gap-1.5"><code className={metaPill}>{rule.id}</code><code className="text-fg wrap-anywhere">{rule.method || t("rules.methodAny")} {rule.model || t("rules.selectors.all")}</code>
      {[...Object.keys(rule.set ?? {}), ...(rule.unset ?? [])].some((key) => !HARMLESS_CONTEXT_KEYS.has(key)) && <Chip tone="warn">{t("plugins.contextAltersOdoo")}</Chip>}</span>
    {Object.entries(rule.set ?? {}).map(([key, value]) => <span key={key} className="text-xs wrap-anywhere">{t("plugins.contextSet")} <code className="text-fg">{key} = {JSON.stringify(value)}</code></span>)}
    {!!rule.unset?.length && <span className="text-xs wrap-anywhere">{t("plugins.contextUnset")} <code className="text-fg">{rule.unset.join(", ")}</code></span>}
    {!!rule.environments?.length && <span className="text-xs">{t("plugins.environments")}: {named(rule.environments)}</span>}
  </li>;
  return <>
    {plugin.placements.length > 0
      ? <p className="text-fg-3 text-sm">{t("plugins.shows")}: <span className="text-fg-2">{plugin.placements.map((place) => t(`plugins.placement.${place}`)).join(", ")}</span></p>
      : <p className="text-fg-3 text-sm">{t("plugins.noPage", { items: declarative.join(", ") })}</p>}
    <p className="text-fg-3 text-sm">{t("plugins.environments")}: <span className="text-fg-2">{plugin.environments?.length ? named(plugin.environments) : t("plugins.allEnvironments")}</span></p>
    {!plugin.permissions.length && <p className="text-fg-3 text-sm">{t("plugins.noPermissions")}</p>}
    <ul className="grid gap-1.5 text-sm">
      {plugin.permissions.map((permission) => <li key={permission} className="flex items-start gap-1.5">
        <Icon name={PERMISSION_ICON[permission]} className="mt-0.5 text-fg-3" />
        <span><code className={metaPill}>{permission}</code> <span className="text-fg-2">· {t(`plugins.permission.${PERMISSION_TEXT[permission]}`)}</span></span>
      </li>)}
      <Pills label={t("plugins.models")} items={plugin.models.map((model) => ({ key: model, text: model }))} />
      <Pills label={t("plugins.hosts")} items={plugin.hosts.map((host) => ({ key: host, text: host }))} />
      {!!plugin.credential_flows?.length && <li className="grid gap-1 text-fg-3"><span>{t("plugins.credentialFlows")}:</span>
        {plugin.credential_flows.map((flow) => <div key={flow.id} className="grid gap-0.5">
          <code className={`${metaPill} justify-self-start`}>{flow.label} ({flow.steps.map((step) => step.kind).join(" → ")}{flow.browser_profile === "persistent" ? ` · ${t("plugins.persistentProfile")}` : ""})</code>
          {flow.steps.some((step) => step.kind === "browser") && <span className="text-xs">{t("plugins.browserHosts")}: <span className="font-mono text-fg-2 wrap-anywhere">{flowHosts(flow, "browser")}</span></span>}
          {flow.steps.some((step) => step.kind === "http") && <span className="text-xs">{t("plugins.httpHosts")}: <span className="font-mono text-fg-2 wrap-anywhere">{flowHosts(flow, "http")}</span></span>}
        </div>)}</li>}
      {!!plugin.rule_packs?.length && <li className="grid gap-1.5 text-fg-3"><span>{t("plugins.rulePacks")}:</span>
        {plugin.rule_packs.map((pack) => <Expandable key={pack.id} open={open} summary={<span className="inline-flex flex-wrap items-center gap-1.5">{pack.name}<PackCounts pack={pack} /></span>}>
          {pack.description && <p className="text-xs">{pack.description}</p>}
          <PackRules rules={pack.rules} />
        </Expandable>)}</li>}
      {!!plugin.context_rules?.length && <li className="grid gap-1.5 text-fg-3">
        <Expandable open={open} summary={`${t("plugins.contextRules")} (${plugin.context_rules.length})`}><ul className="grid gap-2">{plugin.context_rules.map(contextRule)}</ul></Expandable></li>}
      <Pills label={t("plugins.healthChecks")} items={(plugin.health_checks ?? []).map((check) => ({ key: check.id, text: `${check.label} (${check.kind})` }))} />
      <Pills label={t("plugins.environmentSources")} items={(plugin.environment_sources ?? []).map((src) => ({ key: src.id, text: `${src.label} (${src.kind})` }))} />
      {!!plugin.resources?.length && <li className="grid gap-1.5 text-fg-3"><span>{t("plugins.resources")} ({plugin.resources.length}):</span>
        {plugin.resources.map((resource) => <Expandable key={resource.slug} summary={<>{resource.name || resource.slug} <code className="text-xs text-fg-3">{resource.slug}</code></>}>
          {resource.description && <p>{resource.description}</p>}{scope(resource.environments)}
          <pre className="max-h-60 overflow-auto font-mono text-xs whitespace-pre-wrap wrap-anywhere">{resource.content}</pre>
        </Expandable>)}</li>}
      {!!plugin.prompts?.length && <li className="grid gap-1.5 text-fg-3"><span>{t("plugins.prompts")} ({plugin.prompts.length}):</span>
        {plugin.prompts.map((prompt) => <Expandable key={prompt.name} summary={prompt.name}>
          {prompt.description && <p>{prompt.description}</p>}{scope(prompt.environments)}
          <pre className="max-h-60 overflow-auto font-mono text-xs whitespace-pre-wrap wrap-anywhere">{prompt.template}</pre>
        </Expandable>)}</li>}
      <Pills label={t("plugins.environmentFacts")} items={(plugin.environment_facts ?? []).map((fact) => ({ key: fact.key, text: `${fact.label} (${fact.kind})` }))} />
      <Pills label={t("plugins.tableViews")} items={(plugin.table_views ?? []).map((view) => ({ key: view.model, text: `${view.label} (${view.model})` }))} />
      <Pills label={t("plugins.links")} items={(plugin.links ?? []).map((link) => ({ key: link.id, text: `${link.label}${link.model ? ` (${link.model})` : ""} → ${templateHost(link.url) ?? ownServer}` }))} />
      {plugin.actions.length > 0 && <li className="text-fg-3">{t("plugins.actions")}: <span className="text-fg-2">{plugin.actions.map((action) => action.model ? `${action.label} (${action.model})` : `${action.label} (Ctrl+K)`).join(", ")}</span></li>}
      <Pills label={t("plugins.events")} items={(plugin.events ?? []).map((event) => ({ key: event.name, text: event.name }))} />
      {/* Run hidden on request: by a Terminal command, or by an agent through plugin_run. */}
      <Pills label={t("plugins.tools")} items={(plugin.tools ?? []).map((tool) => ({ key: tool.name, text: tool.name }))} />
    </ul></>;
}
