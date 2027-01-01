import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ConfirmDialog } from "./ConfirmDialog";
import { credentialFlowOptions, decodeCredentialProvider, draftFrom, encodeCredentialProvider, proxyChoice, proxyOptions, resolveCredentialFlow } from "./EnvironmentForm";
import HeaderInput from "./HeaderInput";
import { forgetHealth } from "./HealthChip";
import { Icon } from "./Icon";
import Select from "./Select";
import { MAX_TAGS, MAX_TAG_CHARS } from "./bindings/limits";
import { sameTag, uniqueTags } from "./TagEditor";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { ipc, type Environment, type Plugin, type ProxiesView } from "./ipc";
import { tagChipStyle, tagTone, useTagColors } from "./tagColors";
import { Banner, Button, PanelHeader, chip, cx, detail, detailHeader, field, panel, panelBody, tile } from "./ui";

const NO_PLUGINS: Plugin[] = [];

/** Changes to several environments at once: proxy, tags, sign-in and credentials. */
export default function BulkActionsPanel({ envs, pendingCount, allTags, credentialPlugins = NO_PLUGINS, onBatchSignIn, refresh, clear, cancel }: {
  envs: Environment[];
  /** Pending approvals in the selected environments; credential changes revoke them. */
  pendingCount: number;
  allTags: string[];
  credentialPlugins?: Plugin[];
  onBatchSignIn?: (ids: string[]) => void;
  refresh: () => Promise<void>;
  clear: () => void;
  cancel: () => void;
}) {
  const { t } = useTranslation();
  const tagColors = useTagColors();
  const [proxies, setProxies] = useState<ProxiesView | null>(null);
  const [proxy, setProxy] = useState("inherit");
  const [tagInput, setTagInput] = useState("");
  const [login, setLogin] = useState("");
  const [secret, setSecret] = useState("");
  const [running, setRunning] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [result, setResult] = useState<{ tone: "ok" | "warn" | "danger" | "info"; message: string } | null>(null);

  useEffect(() => {
    let active = true;
    ipc.proxies().then((list) => { if (active) setProxies(list); }, () => { if (active) setProxies({ proxies: [], default: null }); });
    return () => { active = false; };
  }, []);

  const selectedTags = useMemo(
    () => uniqueTags(envs.flatMap((e) => e.tags)).sort((a, b) => a.localeCompare(b)),
    [envs],
  );
  const signInIds = useMemo(
    () => envs.filter((env) => !!resolveCredentialFlow(credentialPlugins, env.credential_provider)).map((env) => env.id),
    [envs, credentialPlugins],
  );

  const linkedCount = envs.filter((env) => env.credential_provider).length;
  const authOptions = useMemo(() => credentialFlowOptions(credentialPlugins, envs.map((env) => env.id)), [credentialPlugins, envs]);
  const [chosenAuth, setAuth] = useState("");
  // The choice may stop being valid when the selection changes.
  const auth = authOptions.some((option) => option.value === chosenAuth) ? chosenAuth : "";
  const [confirmingAuth, setConfirmingAuth] = useState(false);
  const authChanges = envs.filter((env) => encodeCredentialProvider(env.credential_provider) !== auth);
  const keysLost = auth ? authChanges.filter((env) => env.has_secret).length : 0;
  const applyAuth = () => runBulk(async (env) => {
    if (encodeCredentialProvider(env.credential_provider) === auth) return false;
    await ipc.updateEnvironment(env.id, draftFrom(env, { credential_provider: decodeCredentialProvider(auth) }));
    return true;
  });

  /** `note`: added to the outcome, whatever it is. */
  async function runBulk(fn: (env: Environment) => Promise<boolean>, targets = envs, note = "") {
    if (running || envs.length === 0) return;
    setRunning(true);
    setResult(null);
    const report = (tone: "ok" | "warn" | "danger" | "info", message: string) => setResult({ tone: note && tone === "ok" ? "warn" : tone, message: note ? `${message.replace(/\.?$/, ".")} ${note}` : message });
    let updated = 0;
    let failed = 0;
    let firstError: ErrorState = "";
    try {
      for (const env of targets) {
        try {
          if (await fn(env)) {
            updated += 1;
            forgetHealth(env.id);
          }
        } catch (reason) {
          failed += 1;
          if (!firstError) firstError = normalizeAppError(reason);
        }
      }
      if (updated > 0) await refresh();
      if (failed > 0 && updated === 0) {
        report("danger", formatAppError(firstError));
      } else if (failed > 0) {
        report("warn", t("environments.bulk.partial", { updated, failed, error: formatAppError(firstError) }));
      } else if (updated === 0) {
        report("info", t("environments.bulk.noChanges"));
      } else {
        report("ok", updated === 1 ? t("environments.bulk.updatedOne") : t("environments.bulk.updatedMany", { count: updated }));
      }
    } finally {
      setRunning(false);
    }
  }

  const applyProxy = () => runBulk(async (env) => {
    await ipc.saveEnvironmentProxy(env.id, proxyChoice(proxy));
    return true;
  });

  const addTag = async () => {
    const tag = tagInput.trim();
    if (!tag) return;
    await runBulk(async (env) => {
      if (env.tags.some((existing) => sameTag(existing, tag)) || env.tags.length >= MAX_TAGS) return false;
      await ipc.setTags(env.id, [...env.tags, tag]);
      return true;
    });
    setTagInput("");
  };

  const removeTag = (tag: string) => runBulk(async (env) => {
    if (!env.tags.some((existing) => sameTag(existing, tag))) return false;
    await ipc.setTags(env.id, env.tags.filter((existing) => !sameTag(existing, tag)));
    return true;
  });

  const applyCredentials = async () => {
    const nextLogin = login.trim();
    if (!nextLogin && !secret) return;
    // A flow owns its environment's credential: another user or key here would wipe it.
    const targets = envs.filter((env) => !env.credential_provider);
    await runBulk(async (env) => {
      const effectiveLogin = nextLogin || env.login;
      if (effectiveLogin === env.login && !secret) return false;
      await ipc.updateEnvironment(env.id, draftFrom(env, { login: effectiveLogin, secret }));
      return true;
    }, targets, linkedCount ? t("environments.bulk.skippedLinked", { count: linkedCount }) : "");
    setSecret("");
  };

  return <div className={detail} aria-label={t("environments.bulk.title")}>
    <header className={detailHeader}>
      <span className={tile("accent")}><Icon name="rows" /></span>
      <div className="min-w-0 flex-1 grid gap-1">
        <div className="flex flex-wrap items-center gap-2">
          <h2>{t("environments.bulk.selectedCount", { count: envs.length })}</h2>
          <span className="flex items-center gap-2 ml-auto">
            <Button size="sm" variant="ghost" disabled={running} onClick={clear}>{t("environments.clearSelection")}</Button>
            <Button size="sm" disabled={running} onClick={cancel}>{t("common.cancel")}</Button>
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-1">
          {envs.slice(0, 8).map((env) => <span key={env.id} className={chip()}>{env.name}</span>)}
          {envs.length > 8 && <span className={chip()}>+{envs.length - 8}</span>}
        </div>
      </div>
    </header>

    {running && <Banner tone="info" role="status"><Icon name="refresh" className="animate-spin" />{t("environments.bulk.applying", { count: envs.length })}</Banner>}
    {result && !running && <Banner tone={result.tone} role={result.tone === "danger" ? "alert" : "status"}><Icon name={result.tone === "ok" ? "check" : "alert"} />{result.message}</Banner>}

    {onBatchSignIn && signInIds.length > 0 && (
      <section className={panel} aria-label={t("environments.batchSignIn.title")}>
        <PanelHeader><h3>{t("environments.batchSignIn.title")}</h3></PanelHeader>
        <div className={cx(panelBody, "flex flex-wrap items-center justify-between gap-3")}>
          <p className="text-xs text-fg-3">
            {t("environments.batchSignIn.bulkHint", { count: signInIds.length })}
          </p>
          <Button variant="primary" disabled={running} onClick={() => onBatchSignIn(signInIds)}>
            <Icon name="key" />
            {t("environments.signInAll", { count: signInIds.length })}
          </Button>
        </div>
      </section>
    )}

    <section className={panel} aria-label={t("proxy.title")}>
      <PanelHeader><h3>{t("proxy.title")}</h3></PanelHeader>
      <div className={cx(panelBody, "flex flex-wrap items-end gap-3")}>
        <label className={cx(field, "grow min-w-[200px]")}>
          <span>{t("environments.environmentProxy")}</span>
          {proxies
            ? <Select label={t("environments.environmentProxy")} value={proxy} options={proxyOptions(proxies)} onChange={setProxy} disabled={running} />
            : <span className="text-fg-3 text-sm">{t("common.loading")}</span>}
        </label>
        <Button variant="primary" disabled={running || !proxies} onClick={() => void applyProxy()}>{t("environments.bulk.applyProxy")}</Button>
      </div>
    </section>

    <form className={panel} aria-label={t("environments.tags")} onSubmit={(e) => { e.preventDefault(); void addTag(); }}>
      <PanelHeader><h3>{t("environments.tags")}</h3></PanelHeader>
      <div className={cx(panelBody, "grid gap-3")}>
        <div className="flex flex-wrap items-end gap-3">
          <label className={cx(field, "grow min-w-[200px]")}>
            <span>{t("environments.addTag")}</span>
            <HeaderInput aria-label={t("environments.addTag")} maxLength={MAX_TAG_CHARS} disabled={running} placeholder={t("environments.addTag")}
              value={tagInput} suggestions={allTags} showAll onChange={setTagInput} onBlur={() => undefined} />
          </label>
          <Button type="submit" variant="primary" disabled={running || !tagInput.trim()}>{t("environments.bulk.addTag")}</Button>
        </div>
        {selectedTags.length > 0 && <div className="flex flex-wrap items-center gap-1.5 pt-2 border-t border-line">
          <span className="text-xs text-fg-3 mr-1">{t("environments.bulk.removeTagHint")}</span>
          {selectedTags.map((tag) => <span key={tag} className={chip({ token: true, tone: tagTone(tagColors, tag) })} style={tagChipStyle(tagColors, tag)}>
            {tag}
            <button type="button" disabled={running} aria-label={t("environments.bulk.removeTag", { tag })} onClick={() => void removeTag(tag)}>
              <Icon name="x" />
            </button>
          </span>)}
        </div>}
      </div>
    </form>

    {(authOptions.length > 1 || linkedCount > 0) && <form className={panel} aria-label={t("environmentForm.authentication")} onSubmit={(e) => { e.preventDefault(); if (authChanges.length && (keysLost > 0 || pendingCount > 0)) setConfirmingAuth(true); else void applyAuth(); }}>
      <PanelHeader><h3>{t("environmentForm.authentication")}</h3></PanelHeader>
      <ConfirmDialog open={confirmingAuth} busy={running} tone="warn"
        title={t("environments.bulk.applyAuth")}
        description={[keysLost ? t("environments.bulk.authKeysLost", { count: keysLost }) : "", pendingCount ? t("environments.bulk.credentialsWarning", { count: pendingCount }) : ""].filter(Boolean).join("\n\n")}
        confirmLabel={t("environments.bulk.applyAuth")}
        onOpenChange={(open) => { if (!open) setConfirmingAuth(false); }}
        onConfirm={applyAuth} />
      <div className={cx(panelBody, "flex flex-wrap items-end gap-3")}>
        <label className={cx(field, "grow min-w-[200px]")}>
          <span>{t("environmentForm.authentication")}</span>
          <Select label={t("environmentForm.authentication")} value={auth} options={authOptions} onChange={setAuth} disabled={running} />
        </label>
        <Button type="submit" variant="primary" disabled={running || !authChanges.length}>{t("environments.bulk.applyAuth")}</Button>
      </div>
    </form>}

    <form className={panel} autoComplete="off" aria-label={t("environmentForm.credential")} onSubmit={(e) => { e.preventDefault(); if (pendingCount > 0 && (login.trim() || secret)) setConfirming(true); else void applyCredentials(); }}>
      <PanelHeader><h3>{t("environmentForm.credential")}</h3></PanelHeader>
      <ConfirmDialog open={confirming} busy={running} tone="warn"
        title={t("environments.bulk.updateCredentials")}
        description={t("environments.bulk.credentialsWarning", { count: pendingCount })}
        confirmLabel={t("settingsTable.saveAndRevoke")}
        onOpenChange={(open) => { if (!open) setConfirming(false); }}
        onConfirm={applyCredentials} />
      <div className={cx(panelBody, "grid gap-3")}>
        <p className="text-xs text-fg-3">{t("environments.bulk.credentialsHint")}{linkedCount > 0 && ` ${t("environments.bulk.linkedHint", { count: linkedCount })}`}</p>
        <div className="grid grid-cols-2 gap-3 max-sm:grid-cols-1">
          <label className={field}>
            <span>{t("environmentForm.user")}</span>
            <input type="text" aria-label={t("environmentForm.user")} autoComplete="off" disabled={running}
              placeholder={t("environments.bulk.keepCurrent")} value={login} onChange={(e) => setLogin(e.target.value)} />
          </label>
          <label className={field}>
            <span>{t("environmentForm.apiKey")}</span>
            <input type="password" aria-label={t("environmentForm.apiKey")} autoComplete="new-password" disabled={running}
              placeholder={t("environments.bulk.keepCurrent")} value={secret} onChange={(e) => setSecret(e.target.value)} />
          </label>
        </div>
        <div className="flex justify-end">
          <Button type="submit" variant="primary" disabled={running || (!login.trim() && !secret)}>{t("environments.bulk.updateCredentials")}</Button>
        </div>
      </div>
    </form>
  </div>;
}
