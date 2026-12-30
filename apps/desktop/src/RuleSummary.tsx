import { useTranslation } from "react-i18next";
import type { PluginRulePack, PluginRuleSpec, Rule, RuleModelSelector, RuleSelector } from "./ipc";
import { Json } from "./json";
import { Chip } from "./ui";

/** A saved rule, or one a plugin's pack declares. */
type AnyRule = Rule | PluginRuleSpec;

/** What a rule applies to, such as `write res.partner`. */
export function useRuleTarget() {
  const { t } = useTranslation();
  const model = (selector: RuleModelSelector | null | undefined, plain: string) => selector?.kind === "all" ? t("rules.selectors.all")
    : selector?.kind === "regex" ? `/${selector.pattern}/` : selector?.kind === "exact" ? selector.value : plain || t("rules.selectors.all");
  return (rule: AnyRule) => `${rule.method === "all" ? t("rules.methodAny") : rule.method} ${model(rule.model_selector, rule.model)}`;
}

/** What the call must carry for the rule to match. */
export function RuleCondition({ rule }: { rule: AnyRule }) {
  const { t } = useTranslation();
  const selectors: RuleSelector[] = rule.field_selectors?.length ? rule.field_selectors : ("fields" in rule ? rule.fields ?? [] : []).map((value) => ({ kind: "exact", value }));
  return <>{rule.kind === "fields" ? selectors.map((s) => s.kind === "regex" ? `/${s.pattern}/` : s.value).join(", ")
    : rule.kind === "values" ? <Json value={rule.values} /> : t("rules.kinds.method")}</>;
}

export const approves = (pack: PluginRulePack) => pack.rules.some((rule) => rule.action === "approve");

/** How many rules of a pack block and how many approve writes; the second kind stands out. */
export function PackCounts({ pack }: { pack: PluginRulePack }) {
  const { t } = useTranslation();
  const approve = pack.rules.filter((rule) => rule.action === "approve").length;
  const block = pack.rules.length - approve;
  return <>
    {block > 0 && <Chip>{t("rules.packBlocks", { count: block })}</Chip>}
    {approve > 0 && <Chip tone="danger">{t("rules.packApproves", { count: approve })}</Chip>}
  </>;
}

const OPERATIONS = { read: "rules.operationsList.read", write: "rules.operationsList.write", delete: "rules.operationsList.delete" } as const;

/** Every rule given, in full: whoever turns a pack on must see what it lets through. */
export function PackRules({ rules }: { rules: PluginRuleSpec[] }) {
  const { t } = useTranslation();
  const target = useRuleTarget();
  return <ul className="grid gap-1.5">
    {rules.map((rule, index) => <li key={index} className="grid gap-0.5 min-w-0">
      <span className="flex flex-wrap items-center gap-1.5">
        <Chip tone={rule.action === "block" ? "danger" : "warn"}>{t(rule.action === "block" ? "rules.badges.block" : "rules.badges.approve")}</Chip>
        <code className="text-fg wrap-anywhere">{target(rule)}</code>
        {rule.name && <span className="text-fg-3">{rule.name}</span>}
      </span>
      <small className="text-xs text-fg-3 wrap-anywhere">
        {rule.operations.map((operation) => operation in OPERATIONS ? t(OPERATIONS[operation as keyof typeof OPERATIONS]) : operation).join(", ")}
        {" · "}{rule.kind === "fields" && `${t("rules.kinds.fields")}: `}{rule.kind === "values" && `${t("rules.kinds.values")}: `}<RuleCondition rule={rule} />
        {rule.action === "approve" && ` · ${t("rules.records", { count: rule.max_records })}`}
        {rule.action === "approve" && Object.keys(rule.context ?? {}).length > 0 && <> · {t("rules.context")}: <Json value={rule.context} /></>}
      </small>
    </li>)}
  </ul>;
}
