import { useEffect, useMemo, useState, type Dispatch, type SetStateAction } from "react";
import { useTranslation } from "react-i18next";
import { ipc, type Health, type ProxiesView, type Stage } from "./ipc";
import { Icon } from "./Icon";
import Select from "./Select";
import { STAGES, StageBadge } from "./StageBadge";
import { createEnvironment, proxyChoice, proxyOptions, type FormDraft } from "./EnvironmentForm";
import { formatAppError, normalizeAppError, type ErrorState } from "./appError";
import { envKey, relinkDashboardsForEnvironment, type BundleEnvironment } from "./teamBundle";
import { Banner, Button, IconButton, cx, panelBody } from "./ui";

type PendingCreds = { login: string; secret: string };
type CheckResult = { ok: boolean; text: string };

/** The imported environments still waiting for credentials: fill, test and save each one, or all at once. Stays mounted
 * while there are none, so what was typed survives. */
export default function TeamBundlePanelWizard({
  pendingEnvs,
  updatePendingEnvs,
  busy,
  setBusy,
  setError,
  setNote,
  clearMessages,
  onConfigureEnvironment,
  onEnvironmentSaved,
}: {
  pendingEnvs: BundleEnvironment[];
  updatePendingEnvs: (updater: (cur: BundleEnvironment[]) => BundleEnvironment[]) => void;
  /** Shared with the panel: an import or export and a save never run together. */
  busy: boolean;
  setBusy: (busy: boolean) => void;
  setError: Dispatch<SetStateAction<ErrorState>>;
  setNote: (note: string) => void;
  clearMessages: () => void;
  onConfigureEnvironment?: (draft: FormDraft) => void;
  onEnvironmentSaved?: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const [creds, setCreds] = useState<Record<string, PendingCreds>>({});
  const [rowProxies, setRowProxies] = useState<Record<string, string>>({});
  const [proxies, setProxies] = useState<ProxiesView>({ proxies: [], default: null });
  const [bulkProxy, setBulkProxy] = useState("inherit");
  const [rowErrors, setRowErrors] = useState<Record<string, ErrorState>>({});
  const [rowChecks, setRowChecks] = useState<Record<string, CheckResult>>({});
  const [checkingKeys, setCheckingKeys] = useState<Record<string, boolean>>({});
  const [savingKeys, setSavingKeys] = useState<Record<string, boolean>>({});
  const [bulkEmail, setBulkEmail] = useState("");
  const [quickFillOpen, setQuickFillOpen] = useState(false);
  const [envSearch, setEnvSearch] = useState("");
  const [stageFilter, setStageFilter] = useState<Stage | "all">("all");

  // Load saved proxy profiles whenever there are pending environments to configure, and pre-select matching proxy hints.
  useEffect(() => {
    if (pendingEnvs.length === 0) return;
    let alive = true;
    void ipc.proxies().then((view) => {
      if (!alive || !view) return;
      const list = Array.isArray(view.proxies) ? view.proxies : [];
      setProxies({ proxies: list, default: view.default ?? null });
      if (list.length > 0) {
        const byName = new Map(list.map((p) => [p.name.toLowerCase(), p.id]));
        setRowProxies((cur) => {
          const next = { ...cur };
          let changed = false;
          for (const env of pendingEnvs) {
            const key = envKey(env);
            if (next[key] || !env.proxy_name) continue;
            if (env.proxy_name === "__direct__") {
              next[key] = "direct";
              changed = true;
            } else {
              const id = byName.get(env.proxy_name.toLowerCase());
              if (id) {
                next[key] = `p:${id}`;
                changed = true;
              }
            }
          }
          return changed ? next : cur;
        });
      }
    }).catch(() => {});
    return () => { alive = false; };
  }, [pendingEnvs]);

  // Drop stored pending templates that already exist in the vault (e.g. created via the full form).
  useEffect(() => {
    if (pendingEnvs.length === 0) return;
    let alive = true;
    void ipc.environments().then((existing) => {
      if (!alive) return;
      const existingTargets = new Set(existing.map((e) => envKey(e)));
      updatePendingEnvs((cur) => {
        const filtered = cur.filter((e) => !existingTargets.has(envKey(e)));
        return filtered.length === cur.length ? cur : filtered;
      });
    }).catch(() => {});
    return () => { alive = false; };
  // Reconcile once on mount.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function setEnvCred(key: string, field: keyof PendingCreds, value: string) {
    setCreds((cur) => ({ ...cur, [key]: { login: cur[key]?.login ?? "", secret: cur[key]?.secret ?? "", [field]: value } }));
    setRowErrors((cur) => (cur[key] ? { ...cur, [key]: "" } : cur));
    setRowChecks((cur) => {
      if (!cur[key]) return cur;
      const next = { ...cur };
      delete next[key];
      return next;
    });
  }

  function applyBulkEmail() {
    const email = bulkEmail.trim();
    if (!email) return;
    setCreds((cur) => {
      const next = { ...cur };
      for (const env of pendingEnvs) {
        const key = envKey(env);
        if (!next[key]?.login?.trim()) {
          next[key] = { login: email, secret: next[key]?.secret ?? "" };
        }
      }
      return next;
    });
  }

  function applyBulkProxy() {
    setRowProxies((cur) => {
      const next = { ...cur };
      for (const env of pendingEnvs) {
        next[envKey(env)] = bulkProxy;
      }
      return next;
    });
    setRowChecks({});
  }

  async function checkOnePending(env: BundleEnvironment) {
    const key = envKey(env);
    const login = (creds[key]?.login ?? "").trim();
    const secret = (creds[key]?.secret ?? "").trim();
    if (!login || !secret) return;
    setCheckingKeys((cur) => ({ ...cur, [key]: true }));
    setRowErrors((cur) => ({ ...cur, [key]: "" }));
    try {
      const proxy = proxyChoice(rowProxies[key] ?? "inherit");
      const health: Health = await ipc.checkDraft({
        name: env.name,
        url: env.url,
        database: env.database,
        login,
        secret,
        protocol: env.protocol,
        context: {},
      }, proxy);
      if (health.status === "ok") {
        const version = health.server_version ? `Odoo ${health.server_version}` : "OK";
        setRowChecks((cur) => ({ ...cur, [key]: { ok: true, text: `${version} · ${health.latency_ms}ms` } }));
      } else {
        setRowChecks((cur) => ({ ...cur, [key]: { ok: false, text: health.error || t("settingsPage.bundle.checkFailed") } }));
      }
    } catch (reason) {
      const err = normalizeAppError(reason);
      setRowChecks((cur) => ({ ...cur, [key]: { ok: false, text: typeof err === "string" ? err : formatAppError(err) } }));
    } finally {
      setCheckingKeys((cur) => {
        const next = { ...cur };
        delete next[key];
        return next;
      });
    }
  }

  /** Part of an import that did not get saved; the rest did. */
  const notSaved = (name: string) => (reason: unknown) => setError((shown) => [shown && formatAppError(shown), t("settingsPage.bundle.notSaved", { name, detail: formatAppError(normalizeAppError(reason)) })].filter(Boolean).join("\n"));

  async function saveOnePending(env: BundleEnvironment, notifyRefresh = true): Promise<boolean> {
    const key = envKey(env);
    const login = (creds[key]?.login ?? "").trim();
    const secret = (creds[key]?.secret ?? "").trim();
    if (!login || !secret) return false;
    setSavingKeys((cur) => ({ ...cur, [key]: true }));
    setRowErrors((cur) => ({ ...cur, [key]: "" }));
    if (notifyRefresh) setError("");
    try {
      const proxy = proxyChoice(rowProxies[key] ?? "inherit");
      const created = await createEnvironment({
        name: env.name,
        url: env.url,
        database: env.database,
        login,
        secret,
        protocol: env.protocol,
        context: {},
      }, env.tags, proxy, { project: env.project ?? null, stage: env.stage ?? null, notes: env.notes }, notSaved(env.name));
      await relinkDashboardsForEnvironment(created);
      updatePendingEnvs((cur) => cur.filter((e) => envKey(e) !== key));
      setCreds((cur) => { const next = { ...cur }; delete next[key]; return next; });
      setRowProxies((cur) => { const next = { ...cur }; delete next[key]; return next; });
      setRowChecks((cur) => { const next = { ...cur }; delete next[key]; return next; });
      if (notifyRefresh) await onEnvironmentSaved?.();
      return true;
    } catch (reason) {
      setRowErrors((cur) => ({ ...cur, [key]: normalizeAppError(reason) }));
      return false;
    } finally {
      setSavingKeys((cur) => {
        const next = { ...cur };
        delete next[key];
        return next;
      });
    }
  }

  const readyEnvs = useMemo(
    () => pendingEnvs.filter((e) => {
      const c = creds[envKey(e)];
      return Boolean(c?.login.trim() && c?.secret.trim());
    }),
    [pendingEnvs, creds],
  );

  async function saveAllConfigured() {
    if (readyEnvs.length === 0) return;
    setBusy(true);
    clearMessages();
    let saved = 0;
    try {
      for (const env of readyEnvs) {
        if (await saveOnePending(env, false)) saved++;
      }
      if (saved > 0) {
        await onEnvironmentSaved?.();
        setNote(t("settingsPage.bundle.savedEnvs", { count: saved }));
      }
    } finally {
      setBusy(false);
    }
  }

  const availableStages = useMemo(() => {
    const present = new Set(pendingEnvs.map((e) => e.stage).filter((s): s is Stage => Boolean(s)));
    return STAGES.filter((s) => present.has(s));
  }, [pendingEnvs]);

  const visiblePendingEnvs = useMemo(() => {
    const q = envSearch.trim().toLowerCase();
    return pendingEnvs.filter((e) => {
      if (stageFilter !== "all" && e.stage !== stageFilter) return false;
      if (!q) return true;
      return (
        e.name.toLowerCase().includes(q)
        || e.url.toLowerCase().includes(q)
        || e.database.toLowerCase().includes(q)
        || (e.stage ?? "").toLowerCase().includes(q)
        || (e.project ?? "").toLowerCase().includes(q)
      );
    });
  }, [pendingEnvs, envSearch, stageFilter]);

  if (pendingEnvs.length === 0) return null;
  const proxyList = proxyOptions(proxies);

  return <div className={cx(panelBody, "grid gap-2.5 border-t border-line min-w-0")}>
    <div className="flex flex-wrap items-center justify-between gap-2 min-w-0">
      <div className="min-w-0">
        <strong className="text-xs text-fg-2">{t("settingsPage.bundle.pendingEnvsTitle")} ({pendingEnvs.length})</strong>
        <p className="text-2xs text-fg-3 mt-0.5">{t("settingsPage.bundle.pendingSavedHint")}</p>
      </div>
      <div className="flex flex-wrap items-center gap-1.5 shrink-0">
        <Button size="sm" variant={quickFillOpen ? "primary" : "ghost"} disabled={busy} aria-expanded={quickFillOpen} onClick={() => setQuickFillOpen((v) => !v)}>
          <Icon name="pencil" />{t("settingsPage.bundle.quickFill")}
        </Button>
        {readyEnvs.length > 0 && (
          <Button size="sm" variant="primary" disabled={busy} onClick={() => void saveAllConfigured()}>
            <Icon name="check" />{t("settingsPage.bundle.saveConfigured", { count: readyEnvs.length })}
          </Button>
        )}
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => {
          updatePendingEnvs(() => []);
          setCreds({});
          setRowProxies({});
          setRowErrors({});
          setRowChecks({});
          setEnvSearch("");
          setStageFilter("all");
          setQuickFillOpen(false);
        }}>{t("settingsPage.bundle.clearPending")}</Button>
      </div>
    </div>

    {quickFillOpen && (
      <div className="flex flex-wrap items-center gap-2 p-2 rounded-md border border-line bg-surface-2 min-w-0">
        <div className="flex items-center gap-1.5 flex-1 min-w-[220px]">
          <input
            type="email"
            className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0 flex-1"
            value={bulkEmail}
            onChange={(e) => setBulkEmail(e.target.value)}
            placeholder={t("settingsPage.bundle.bulkEmailPlaceholder")}
            aria-label={t("settingsPage.bundle.bulkEmailPlaceholder")}
          />
          <Button size="sm" className="h-7" disabled={!bulkEmail.trim()} onClick={applyBulkEmail}>
            {t("settingsPage.bundle.applyEmailAll")}
          </Button>
        </div>
        {proxies.proxies.length > 0 && (
          <div className="flex items-center gap-1.5 min-w-[200px]">
            <Select
              className="min-w-0 flex-1"
              label={t("settingsPage.bundle.bulkProxyLabel")}
              value={bulkProxy}
              options={proxyList}
              onChange={setBulkProxy}
            />
            <Button size="sm" className="h-7" onClick={applyBulkProxy}>
              {t("settingsPage.bundle.applyProxyAll")}
            </Button>
          </div>
        )}
      </div>
    )}

    {(pendingEnvs.length > 5 || availableStages.length > 1) && (
      <div className="flex flex-wrap items-center gap-2 min-w-0">
        {pendingEnvs.length > 5 && (
          <input
            type="search"
            className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-[160px] flex-1"
            value={envSearch}
            onChange={(e) => setEnvSearch(e.target.value)}
            placeholder={t("settingsPage.bundle.filterPendingPlaceholder")}
            aria-label={t("settingsPage.bundle.filterPendingPlaceholder")}
          />
        )}
        {availableStages.length > 1 && (
          <div className="flex flex-wrap items-center gap-1">
            <button
              type="button"
              className={cx(
                "text-2xs px-2 py-0.5 rounded-full border cursor-pointer",
                stageFilter === "all" ? "bg-accent-soft border-accent/40 text-accent font-medium" : "bg-surface border-line text-fg-3 hover:text-fg",
              )}
              onClick={() => setStageFilter("all")}
            >
              {t("settingsPage.bundle.stageAll")} ({pendingEnvs.length})
            </button>
            {availableStages.map((s) => {
              const count = pendingEnvs.filter((e) => e.stage === s).length;
              return (
                <button
                  key={s}
                  type="button"
                  className={cx(
                    "text-2xs px-2 py-0.5 rounded-full border cursor-pointer uppercase",
                    stageFilter === s ? "bg-accent-soft border-accent/40 text-accent font-medium" : "bg-surface border-line text-fg-3 hover:text-fg",
                  )}
                  onClick={() => setStageFilter(stageFilter === s ? "all" : s)}
                >
                  {s} ({count})
                </button>
              );
            })}
          </div>
        )}
      </div>
    )}

    <ul className="grid gap-2 min-w-0 m-0 p-0 list-none">
      {visiblePendingEnvs.map((env) => {
        const key = envKey(env);
        const cred = creds[key] ?? { login: "", secret: "" };
        const saving = Boolean(savingKeys[key]);
        const checking = Boolean(checkingKeys[key]);
        const rowError = rowErrors[key];
        const rowCheck = rowChecks[key];
        const hasCreds = Boolean(cred.login.trim() && cred.secret.trim());
        const canSave = hasCreds && !saving && !checking && !busy;
        return (
          <li key={key} className="grid gap-2 px-2.5 py-2 rounded-md border border-line bg-surface-2 min-w-0">
            <div className="flex items-center justify-between gap-2 min-w-0">
              <span className="flex items-center gap-1.5 min-w-0 flex-1 text-xs">
                <StageBadge stage={env.stage} compact />
                <strong className="text-fg truncate shrink-0 max-w-[40%]">{env.name}</strong>
                <code className="text-fg-3 truncate min-w-0" title={`${env.url} · ${env.database}`}>{env.url} · {env.database}</code>
              </span>
              <span className="inline-flex items-center gap-1 shrink-0">
                {onConfigureEnvironment && (
                  <IconButton
                    size="sm"
                    disabled={saving || busy}
                    title={t("settingsPage.bundle.configureEnv")}
                    aria-label={t("settingsPage.bundle.configureEnv")}
                    onClick={() => onConfigureEnvironment({
                      values: { name: env.name, url: env.url, database: env.database, login: cred.login, secret: cred.secret, protocol: env.protocol },
                      tags: env.tags,
                      project: env.project ?? "",
                      stage: env.stage ?? null,
                      notes: env.notes,
                    })}
                  >
                    <Icon name="external" />
                  </IconButton>
                )}
                <IconButton
                  size="sm"
                  disabled={saving || busy}
                  title={t("settingsPage.bundle.dismissPending")}
                  aria-label={t("settingsPage.bundle.dismissPending")}
                  onClick={() => {
                    updatePendingEnvs((cur) => cur.filter((e) => envKey(e) !== key));
                    setCreds((cur) => { const next = { ...cur }; delete next[key]; return next; });
                    setRowProxies((cur) => { const next = { ...cur }; delete next[key]; return next; });
                    setRowErrors((cur) => { const next = { ...cur }; delete next[key]; return next; });
                    setRowChecks((cur) => { const next = { ...cur }; delete next[key]; return next; });
                  }}
                >
                  <Icon name="x" />
                </IconButton>
              </span>
            </div>
            <div className={cx(
              "grid max-sm:grid-cols-1 gap-1.5 items-center min-w-0",
              proxies.proxies.length > 0
                ? "grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(110px,0.75fr)_auto_auto]"
                : "grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto_auto]",
            )}>
              <input
                type="text"
                autoComplete="off"
                className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0"
                value={cred.login}
                disabled={saving || busy}
                onChange={(e) => setEnvCred(key, "login", e.target.value)}
                placeholder={t("settingsPage.bundle.envLoginPlaceholder")}
                aria-label={`${env.name} — ${t("settingsPage.bundle.envLoginPlaceholder")}`}
              />
              <input
                type="password"
                autoComplete="new-password"
                className="h-7 text-xs px-2 rounded-sm border border-line bg-surface text-fg min-w-0"
                value={cred.secret}
                disabled={saving || busy}
                onChange={(e) => setEnvCred(key, "secret", e.target.value)}
                placeholder={t("settingsPage.bundle.envSecretPlaceholder")}
                aria-label={`${env.name} — ${t("settingsPage.bundle.envSecretPlaceholder")}`}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && canSave) {
                    e.preventDefault();
                    void saveOnePending(env);
                  }
                }}
              />
              {proxies.proxies.length > 0 && (
                <Select
                  className="min-w-0"
                  label={`${env.name} — ${t("settingsPage.bundle.proxyLabel")}`}
                  value={rowProxies[key] ?? "inherit"}
                  disabled={saving || busy}
                  options={proxyList}
                  onChange={(value) => {
                    setRowProxies((cur) => ({ ...cur, [key]: value }));
                    setRowChecks((cur) => { const next = { ...cur }; delete next[key]; return next; });
                  }}
                />
              )}
              <IconButton
                className="h-7 w-7"
                disabled={!canSave}
                onClick={() => void checkOnePending(env)}
                title={t("settingsPage.bundle.testConnection")}
                aria-label={t("settingsPage.bundle.testConnection")}
              >
                {checking ? <Icon name="spinner" className="animate-spin" /> : <Icon name="plug" />}
              </IconButton>
              <Button size="sm" className="h-7" variant="primary" disabled={!canSave} onClick={() => void saveOnePending(env)}>
                {saving ? <Icon name="spinner" className="animate-spin" /> : <Icon name="check" />}
                {t("common.save")}
              </Button>
            </div>
            {rowCheck && (
              <Banner tone={rowCheck.ok ? "ok" : "danger"} compact role="status">
                <Icon name={rowCheck.ok ? "check" : "alert"} />
                {rowCheck.text}
              </Banner>
            )}
            {rowError && (
              <Banner tone="danger" compact role="alert">
                <Icon name="alert" />
                {typeof rowError === "string" ? rowError : formatAppError(rowError)}
              </Banner>
            )}
          </li>
        );
      })}
    </ul>
  </div>;
}
