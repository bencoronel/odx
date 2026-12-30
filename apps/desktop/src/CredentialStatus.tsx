import { useTranslation } from "react-i18next";
import { Icon } from "./Icon";
import { formatAppError } from "./appError";
import { formatDateTime } from "./i18n/format";
import type { CredentialFlow, Environment, Plugin } from "./ipc";
import { formatRemaining, useExpiryClock, useNow } from "./time";
import { Banner, Button, IconButton, countdown } from "./ui";
import type { SignIn } from "./useSignIns";

// Each of these keeps its own clock, so a countdown does not redraw the whole environment every second.

const expiry = (env: Environment) => env.credential_expires_at ? Date.parse(env.credential_expires_at) : NaN;
const SOON_MS = 15 * 60_000;
/** Seconds only matter at the end. */
const SECONDS_BELOW_MS = 120_000;

export function SignInButton({ env, flow, busy, running, onSignIn }: { env: Environment; flow: { plugin: Plugin; flow: CredentialFlow } | null; busy: boolean; running: boolean; onSignIn: () => void }) {
  const { t } = useTranslation();
  const at = expiry(env);
  const expired = at <= useExpiryClock(at);
  return <Button size="sm" variant={env.needs_sign_in || expired ? "primary" : "default"} disabled={busy || running || !flow} onClick={onSignIn}
    data-tip={flow ? `${flow.plugin.name} · ${flow.flow.label}` : t("environments.credentialProviderUnavailable")}>
    <Icon name={running ? "refresh" : "key"} className={running ? "animate-spin" : undefined} />
    {t(env.needs_sign_in || env.has_secret ? "environments.signInAgain" : "environments.signIn")}
  </Button>;
}

/** The credential is missing, expired or about to expire; nothing otherwise. */
export function CredentialBanner({ env, disabled, onSignIn }: { env: Environment; disabled: boolean; onSignIn: () => void }) {
  const { t } = useTranslation();
  const at = expiry(env);
  const left = at - useExpiryClock(at);
  const gone = env.needs_sign_in || left <= 0;
  if (!gone && !(left <= SOON_MS)) return null;
  const units = { hour: t("common.hourShort"), minute: t("common.minuteShort") };
  return <Banner tone={gone ? "warn" : "info"} role="status">
    <Icon name="key" />
    <span className="flex-1">{env.needs_sign_in ? t("environments.needsSignInBanner") : gone ? t("environments.credentialExpiredBanner")
      : t("environments.credentialExpiringSoonBanner", { remaining: left > SECONDS_BELOW_MS ? `${Math.ceil(left / 60_000)} ${units.minute}` : formatRemaining(left, units) })}</span>
    <Button size="sm" variant="primary" disabled={disabled} onClick={onSignIn}>{t("environments.signInAgain")}</Button>
  </Banner>;
}

/** A sign-in in progress, with its way out, or why the last one failed. */
export function SignInStatus({ signIn, browser, onCancel, onDismiss }: { signIn: SignIn; /** The flow opens a window the user has to finish in. */ browser: boolean; onCancel?: () => void; onDismiss?: () => void }) {
  const { t } = useTranslation();
  if (signIn.running) return <Banner tone="info" role="status">
    <Icon name="refresh" className="animate-spin" />
    <span className="flex-1">{t(signIn.cancelling ? "environments.batchSignIn.cancelling" : browser ? "environments.signInContinue" : "environments.signInRunning")}{signIn.error && <small className="block text-danger">{formatAppError(signIn.error)}</small>}</span>
    {onCancel && <Button size="sm" disabled={signIn.cancelling} onClick={onCancel}>{t("common.cancel")}</Button>}
  </Banner>;
  if (!signIn.error) return null;
  return <Banner tone="danger" role="alert"><Icon name="alert" /><span className="flex-1">{formatAppError(signIn.error)}</span>
    {onDismiss && <IconButton size="sm" aria-label={t("common.dismissError")} onClick={onDismiss}><Icon name="x" /></IconButton>}
  </Banner>;
}

export function WriteCountdown({ until }: { until: number }) {
  const { t } = useTranslation();
  const now = useNow(true);
  return <span className={countdown("warn")} data-tip={t("environments.readOnlyAt", { time: formatDateTime(new Date(until), { hour: "2-digit", minute: "2-digit" }) })}><Icon name="clock" />
    <time dateTime={new Date(until).toISOString()}>{formatRemaining(until - now, { hour: t("common.hourShort"), minute: t("common.minuteShort") })}</time></span>;
}
