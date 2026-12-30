import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import type { ScopeWarning } from "./pluginBundle";
import { banner } from "./ui";

/** What an import left out, or could not tell the scope of, one line each. */
export function ScopeWarnings({ warnings }: { warnings: ScopeWarning[] }) {
  const { t } = useTranslation();
  const missing = warnings.some((warning) => warning.kind !== "unscoped_rules");
  return <div className={banner({ tone: "warn", compact: true })} role="alert">
    <Icon name="alert" />
    <div className="grid gap-1 min-w-0">
      <ul className="grid gap-1">
        {warnings.map((warning, index) => <li key={index}>{warning.kind === "unscoped_rules"
          ? t("plugins.scope.unscopedRules", { plugin: warning.plugin })
          : t(({ plugin: "plugins.scope.plugin", resource: "plugins.scope.resource", prompt: "plugins.scope.prompt", context_rule: "plugins.scope.contextRule" } as const)[warning.kind], { plugin: warning.plugin, item: warning.item, names: warning.names.join(", ") })}</li>)}
      </ul>
      {missing && <p>{t("plugins.scope.hint")}</p>}
    </div>
  </div>;
}
