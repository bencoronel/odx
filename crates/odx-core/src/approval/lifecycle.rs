//! Approval lifecycle on the core: register a write and wait (`submit`), list pending requests, decide,
//! and dispatch an approved write exactly once; plus the revocations that end pending requests.
use crate::ErrorCode;
use crate::audit::AuditOutcome;
use crate::{
    approval::{Approval, Corrections, Decision, State, Upload},
    audit::{AuditDetails, AuditLog, AuditRequest},
    clients::ClientIdentity,
    config::Environment,
    error::{OdxError, Result},
    execution::{AuditedCall, Core, Inner, Target, Upstream},
    output::{Outcome, ToolError},
    policy::{self, Effect},
    vault::Vault,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

/// Revoke unsent requests matching `filter`; return those awaiting a decision.
pub(crate) fn revoke_where(
    pending: &mut HashMap<String, Approval>,
    filter: impl Fn(&Approval) -> bool,
) -> Vec<String> {
    pending
        .iter_mut()
        .filter(|(_, approval)| filter(approval))
        .filter_map(|(id, approval)| approval.revoke().then(|| id.clone()))
        .collect()
}

pub(crate) fn revoke_environment(
    pending: &mut HashMap<String, Approval>,
    environment_id: &str,
) -> Vec<String> {
    revoke_where(pending, |a| a.call.environment_id == environment_id)
}

pub(crate) fn revoke_client(
    pending: &mut HashMap<String, Approval>,
    client_id: &str,
) -> Vec<String> {
    revoke_where(pending, |a| a.client_id.as_deref() == Some(client_id))
}

/// Revalidate authorization immediately before dispatch.
pub(crate) fn authorization_current(
    v: &Vault,
    env: &Environment,
    call: &crate::approval::ApprovalCall,
    authorization: &policy::Authorization,
) -> bool {
    let now = v.now();
    let (Some(args), Some(kwargs)) = (call.args.as_array(), call.kwargs.as_object()) else {
        return false;
    };
    let effective = policy::EffectiveCall {
        environment_id: &env.id,
        model: &call.model,
        method: &call.method,
        args,
        kwargs,
    };
    let Ok(rules) = crate::extensions::effective_rules(v) else {
        return false;
    };
    // Blocks are checked with the delete-aware classification, as at dispatch; the authorization
    // itself is revalidated as the write it was requested as (authorize below, never a second decide).
    let block_effect = Effect::classify(&call.method, &call.args);
    if matches!(
        policy::decide(&rules, env, &effective, &block_effect, now),
        policy::Decision::Blocked(_)
    ) {
        return false;
    }
    match authorization {
        // Human approval remains valid while the environment permits writes.
        policy::Authorization::Individual => policy::authorize(env, Effect::Write, now).is_ok(),
        policy::Authorization::Free => {
            matches!(policy::authorize(env, Effect::Write, now), Ok(false))
        }
        policy::Authorization::Rule {
            rule_id,
            rule_revision,
        } => {
            matches!(policy::authorize(env, Effect::Write, now), Ok(true))
                && rules.iter().any(|rule| {
                    rule.id == *rule_id
                        && rule.revision == *rule_revision
                        && rule.matches(&effective, &Effect::Write, now)
                })
        }
    }
}

pub(crate) fn revoke_all(pending: &mut HashMap<String, Approval>) -> Vec<String> {
    revoke_where(pending, |_| true)
}

/// Final outcome delivered to an approval's waiting client.
#[derive(Debug)]
pub(crate) enum ApprovalEnd {
    /// Result, upstream metrics and, when a person corrected them, the values sent.
    Executed(Value, Upstream, Option<Value>),
    /// Optional human reason, relayed to the agent.
    Rejected(Option<String>),
    Revoked,
    Expired,
    Cancelled,
    Failed(OdxError),
}

/// A request registered with wait_approval=false: approval_status reports it to the client that made it.
pub(crate) struct Detached {
    pub(crate) client_id: String,
    pub(crate) created: Instant,
    /// None while undecided or running.
    /// The result comes with the values sent when a person corrected them.
    pub(crate) outcome: Option<std::result::Result<(Value, Option<Value>), ToolError>>,
}
/// Where the client finds the values a person corrected before approving.
pub(crate) const CORRECTED: &str = "values_corrected_by_user";
/// Undecided requests at once, in all and per environment: enough for a script's batch, few enough to review.
const MAX_PENDING: usize = 200;
const MAX_PENDING_PER_ENVIRONMENT: usize = 50;
/// Outcomes kept for approval_status: the oldest finished ones go first beyond this many.
const MAX_DETACHED: usize = 1000;
/// Finished outcomes are kept this long.
const DETACHED_TTL: Duration = Duration::from_secs(3600);

/// How `submit` treats a request.
#[derive(Default)]
pub(crate) struct Handling {
    /// Return at once as Submitted::Pending when a person must decide.
    pub(crate) detach: bool,
    /// Wait for a person even when free-write mode or a rule would let the call through.
    pub(crate) always_ask: bool,
    /// A local file whose content replaces its description in the arguments when sending.
    pub(crate) upload: Option<Upload>,
}

/// A request whose decision was just taken, and what sending it needs.
struct Claimed {
    env: Environment,
    call: crate::approval::ApprovalCall,
    client: Option<String>,
    details: AuditDetails,
    /// The values sent, when a person corrected them.
    corrected: Option<Value>,
    upload: Option<Upload>,
}

/// How submit ended for its caller.
pub(crate) enum Submitted {
    /// Result, upstream metrics, the human wait and the values sent when a person corrected them.
    Done(Value, Upstream, Duration, Option<Value>),
    /// Registered with wait_approval=false; approval_status reports its outcome.
    Pending {
        id: String,
        expires_at: Option<chrono::DateTime<Utc>>,
    },
}

/// Unsent request awaiting outcome persistence.
pub(crate) struct Ended {
    audit: Option<Arc<AuditLog>>,
    approval: Approval,
    outcome: AuditOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct PendingApproval {
    pub id: String,
    /// Originating API/MCP client; absent for local administration.
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_label: Option<String>,
    pub environment_id: String,
    pub environment_name: String,
    pub model: String,
    pub method: String,
    /// `delete` for unlink and relational deletes, x2many shorthand included. Never `read`.
    #[cfg_attr(test, ts(type = "\"write\" | \"delete\""))]
    pub effect: Effect,
    #[cfg_attr(test, ts(type = "unknown"))]
    pub args: Value,
    #[cfg_attr(test, ts(type = "unknown"))]
    pub kwargs: Value,
    #[cfg_attr(test, ts(type = "Record<string, unknown>"))]
    pub context: Value,
    pub created_at: chrono::DateTime<Utc>,
    pub expires_at: chrono::DateTime<Utc>,
}

/// New client request notice for desktop notifications.
#[derive(Debug, Clone, Serialize)]
pub struct ApprovalNotice {
    pub approval_id: String,
    pub client_label: Option<String>,
    pub environment_name: String,
    pub model: String,
    pub method: String,
}

impl Inner {
    /// Remove unsent terminal requests and notify waiters: `revoked`, `expired` or `cancelled`.
    pub(crate) fn end(&mut self, ids: Vec<String>, outcome: AuditOutcome) -> Vec<Ended> {
        ids.into_iter()
            .filter_map(|id| {
                let approval = self.pending.remove(&id)?;
                if let Some(tx) = self.waiters.remove(&id) {
                    let _ = tx.send(match outcome {
                        AuditOutcome::Expired => ApprovalEnd::Expired,
                        AuditOutcome::Cancelled => ApprovalEnd::Cancelled,
                        _ => ApprovalEnd::Revoked,
                    });
                }
                Some(Ended {
                    audit: self.audit.clone(),
                    approval,
                    outcome,
                })
            })
            .collect()
    }
}

impl Core {
    /// Record unsent outcomes. Audit failure marks audit unhealthy without reopening terminal requests.
    pub(crate) async fn record(&self, ended: Vec<Ended>) {
        for Ended {
            audit,
            approval,
            outcome,
        } in ended
        {
            let Some(log) = audit else { continue };
            let request = AuditRequest {
                log,
                id: approval.id,
                details: approval.details,
                started: std::time::Instant::now(),
            };
            let operation = format!("{}:{}", approval.call.method, approval.call.model);
            let _ = self
                .log_outcome_as(
                    request,
                    approval.client_id.as_deref(),
                    &approval.call.environment_id,
                    &operation,
                    outcome,
                )
                .await;
        }
    }
    /// Oldest first: a stable order, so a new request never moves into the row the user is about to decide.
    pub async fn approvals(&self) -> Result<Vec<PendingApproval>> {
        let mut guard = self.inner.lock().await;
        let s = &mut *guard;
        // Field access, not vault(): pending is borrowed mutably alongside it.
        let v = s.vault.as_ref().ok_or(OdxError::Locked)?;
        let now = v.now();
        for approval in s.pending.values_mut() {
            approval.expire_if_due(now);
        }
        let mut list: Vec<PendingApproval> = s
            .pending
            .values()
            .filter(|p| p.state == crate::approval::State::Pending)
            .filter_map(|p| {
                let e = v
                    .data()
                    .environments
                    .iter()
                    .find(|e| e.id == p.call.environment_id)?;
                Some(PendingApproval {
                    id: p.id.clone(),
                    client_id: p.client_id.clone(),
                    client_label: p.client_id.as_ref().and_then(|c| {
                        v.data()
                            .clients
                            .iter()
                            .find(|g| &g.id == c)
                            .map(|g| g.label.clone())
                    }),
                    environment_id: e.id.clone(),
                    environment_name: e.name.clone(),
                    model: p.call.model.clone(),
                    method: p.call.method.clone(),
                    effect: p.effect.clone(),
                    args: p.call.args.clone(),
                    kwargs: p.call.kwargs.clone(),
                    context: p.call.kwargs.get("context").cloned().unwrap_or(json!({})),
                    created_at: p.created_at,
                    expires_at: p.call.expires_at,
                })
            })
            .collect();
        list.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        Ok(list)
    }
    /// Status of requests this client registered with wait_approval=false: pending, executed (with the result),
    /// rejected, expired, revoked, cancelled or failed (with the error); unknown for ids it does not own or that aged out.
    pub(crate) async fn detached_status(&self, client_id: &str, ids: &[String]) -> Vec<Value> {
        let s = self.inner.lock().await;
        ids.iter()
            .map(|id| {
                let Some(entry) = s.detached.get(id).filter(|d| d.client_id == client_id) else {
                    return json!({"approval_id": id, "status": "unknown"});
                };
                match &entry.outcome {
                    None => {
                        let running = s
                            .pending
                            .get(id)
                            .is_some_and(|p| matches!(p.state, State::Approved | State::Sent));
                        json!({"approval_id": id, "status": if running { "running" } else { "pending" }})
                    }
                    Some(Ok((result, corrected))) => {
                        let mut status = json!({"approval_id": id, "status": "executed", "result": result});
                        if let Some(values) = corrected {
                            status[CORRECTED] = values.clone();
                        }
                        status
                    }
                    Some(Err(error)) => {
                        let status = match error.code {
                            ErrorCode::ApprovalRejected => "rejected",
                            ErrorCode::ApprovalExpired => "expired",
                            ErrorCode::ApprovalRevoked => "revoked",
                            ErrorCode::Cancelled => "cancelled",
                            _ => "failed",
                        };
                        json!({"approval_id": id, "status": status,
                               "error": error.envelope(id)["error"]})
                    }
                }
            })
            .collect()
    }
    /// Cancellation by the human or a client abandoning its wait.
    pub async fn cancel_approval(&self, id: &str) -> Result<()> {
        self.withdraw(id, false).await.map(drop)
    }
    /// Remove an undecided request and notify its waiter as cancelled or expired. Reject already approved or sent requests.
    pub(crate) async fn withdraw(&self, id: &str, expire: bool) -> Result<AuditOutcome> {
        let mut s = self.inner.lock().await;
        let now = s.vault.as_ref().map_or_else(Utc::now, |v| v.now());
        let p = s.pending.get_mut(id).ok_or(OdxError::ApprovalUnavailable)?;
        p.expire_if_due(now);
        let outcome = match p.state {
            State::Pending if !expire => AuditOutcome::Cancelled,
            State::Pending | State::Expired => AuditOutcome::Expired,
            _ => return Err(OdxError::ApprovalUnavailable),
        };
        let ended = s.end(vec![id.to_owned()], outcome);
        drop(s);
        self.record(ended).await;
        Ok(outcome)
    }
    /// Deliver the human decision and outcome to any waiting client.
    pub async fn decide(&self, id: &str, approve: bool) -> Result<Value> {
        self.decide_measured(id, approve, None, &Vec::new())
            .await
            .map(|(value, _)| value)
    }
    /// Approve with some values corrected: they pass the same checks before being sent, and the client is told what was sent.
    pub async fn approve_corrected(&self, id: &str, corrections: &Corrections) -> Result<Value> {
        self.decide_measured(id, true, None, corrections)
            .await
            .map(|(value, _)| value)
    }
    /// Reject and tell the waiting client why; blank reasons are dropped, long ones cut to 500 characters.
    pub async fn reject(&self, id: &str, reason: Option<String>) -> Result<Value> {
        let reason = reason
            .map(|r| r.trim().chars().take(500).collect::<String>())
            .filter(|r| !r.is_empty());
        self.decide_measured(id, false, reason, &Vec::new())
            .await
            .map(|(value, _)| value)
    }
    /// Like `decide`, with upstream metrics; rejection has none. Waiters receive their metrics through the channel.
    pub(crate) async fn decide_measured(
        &self,
        id: &str,
        approve: bool,
        reason: Option<String>,
        corrections: &Corrections,
    ) -> Result<(Value, Upstream)> {
        // Only the winning decision closes the request.
        let claimed = self.claim(id, approve, corrections).await?;
        let corrected = claimed.corrected.clone();
        let result = self.dispatch(id, approve, claimed).await;
        let mut s = self.inner.lock().await;
        if let Some(tx) = s.waiters.remove(id) {
            let end = match &result {
                Ok(_) if !approve => ApprovalEnd::Rejected(reason),
                Ok((value, up)) => ApprovalEnd::Executed(value.clone(), *up, corrected),
                Err(error) => ApprovalEnd::Failed(error.duplicate()),
            };
            let _ = tx.send(end);
        }
        s.pending.remove(id);
        result
    }
    async fn claim(&self, id: &str, approve: bool, corrections: &Corrections) -> Result<Claimed> {
        let mut s = self.inner.lock().await;
        let v = s.vault()?;
        let mut call = s
            .pending
            .get(id)
            .ok_or(OdxError::ApprovalUnavailable)?
            .call
            .clone();
        let env = v.data().connection_environment(&call.environment_id)?;
        let now = v.now();
        let (corrected, asked) = match super::correct::correct(&mut call, corrections)? {
            Some(corrected) => (Some(corrected.sent), Some(corrected.asked)),
            None => (None, None),
        };
        let p = s.pending.get_mut(id).ok_or(OdxError::ApprovalUnavailable)?;
        p.decide(
            if approve {
                Decision::Approve
            } else {
                Decision::Reject
            },
            now,
        )?;
        let mut details = p.details.clone();
        details.authorization = Some(p.authorization());
        if let Some(asked) = &asked {
            details.correct(&env, &call, asked);
            p.call = call.clone();
            p.details = details.clone();
        }
        Ok(Claimed {
            env,
            call,
            client: p.client_id.clone(),
            details,
            corrected,
            upload: p.upload.clone(),
        })
    }
    async fn dispatch(
        &self,
        id: &str,
        approve: bool,
        claimed: Claimed,
    ) -> Result<(Value, Upstream)> {
        let Claimed {
            env,
            call,
            client,
            details,
            upload,
            ..
        } = claimed;
        // Measure `upstream_ms` after the decision: admission, audit, login and dispatch.
        let mut up = Upstream::start();
        let client = client.as_deref();
        let operation = format!("{}:{}", call.method, call.model);
        let authorization = details
            .authorization
            .clone()
            .unwrap_or(policy::Authorization::Individual);
        let audit = self.audit_request(id, details).await?;
        if !approve {
            self.log_outcome_as(audit, client, &env.id, &operation, AuditOutcome::Rejected)
                .await?;
            return Ok((json!({"status":"rejected"}), up));
        }
        let session = self.inner.lock().await.session;
        let prepared = async {
            let resolved = self.resolve_protocol(env.clone(), session).await?;
            let args = call.args.clone();
            Ok(match &upload {
                Some(upload) => {
                    let (args, permit) = self.fill_upload(upload, &call.method, args).await?;
                    (resolved, args, Some(permit))
                }
                None => (resolved, args, None),
            })
        };
        let (env, args, _permit) = match prepared.await {
            Ok(prepared) => prepared,
            Err(error) => {
                let mut audit = audit;
                audit.finish_odx_error(&env, &error);
                let _ = self
                    .log_outcome_as(audit, client, &env.id, &operation, AuditOutcome::NotSent)
                    .await;
                return Err(error);
            }
        };
        let kwargs = call.kwargs.clone();
        let audited = AuditedCall {
            actor: client,
            env: &env,
            revision: call.revision,
            session,
            operation: &operation,
            model: &call.model,
            method: &call.method,
            args: move |_| args,
            kwargs,
            write: true,
            recorded: true,
            max_response: crate::odoo::jsonrpc::MAX_RESPONSE,
            initial_policy: None,
            read_relations: None,
        };
        // The sent transition shares the lock used by vault_lock and revision changes.
        let (value, _) = self
            .audited_call(audit, audited, &mut up, || async {
                let mut s = self.inner.lock().await;
                if s.audit_failed {
                    return Err(OdxError::Persistence);
                }
                let v = s.vault()?;
                let latest = v.data().connection_environment(&env.id)?;
                // Revalidate against current mode, deadline and rule.
                let now = v.now();
                let latest_rules = crate::extensions::effective_rules(v)?;
                let block_rule = if let (Some(args), Some(kwargs)) =
                    (call.args.as_array(), call.kwargs.as_object())
                {
                    let effective = policy::EffectiveCall {
                        environment_id: &env.id,
                        model: &call.model,
                        method: &call.method,
                        args,
                        kwargs,
                    };
                    let effect = Effect::classify(&call.method, &call.args);
                    match policy::decide(&latest_rules, &latest, &effective, &effect, now) {
                        policy::Decision::Blocked(blocks) => blocks.rule.or(blocks.opaque),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(rule) = block_rule {
                    return Err(OdxError::RuleDenied(vec![policy::trace_rule(rule)]));
                }
                let authorized = authorization_current(v, &latest, &call, &authorization);
                let pending = s.pending.get_mut(id).ok_or(OdxError::ApprovalUnavailable)?;
                // A human decision was already checked against the deadline when it was taken; a slow
                // login or a wait for a slot after it must not void it. Free and rule authorizations still expire.
                let individual = matches!(authorization, policy::Authorization::Individual);
                if pending.state != State::Approved
                    || latest.revision != call.revision
                    || (call.expires_at <= now && !individual)
                    || !authorized
                {
                    return Err(OdxError::ApprovalUnavailable);
                }
                // Sent requests remain until the outcome is known, regardless of revocation or expiry.
                pending.state = State::Sent;
                Ok(latest)
            })
            .await?;
        Ok((value, up))
    }
    /// Register, execute if permitted or await human approval. Return result, upstream metrics and human wait time
    /// (zero in free-write mode).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn submit(
        self: &Arc<Self>,
        client: &ClientIdentity,
        target: &Target,
        model: &str,
        method: &str,
        args: Value,
        kwargs: Value,
        effect: Effect,
        context_rules: Vec<String>,
        handling: Handling,
    ) -> Result<Submitted, ToolError> {
        let Handling {
            detach,
            always_ask,
            upload,
        } = handling;
        let env = &target.env;
        self.reject_credential_call(Some(&client.client_id), env, model, method, &args, &kwargs)
            .await?;
        if let (Some(positional), Some(named)) = (args.as_array(), kwargs.as_object()) {
            let (policies, policy_now) = self
                .policy_snapshot(&env.id)
                .await
                .map_err(ToolError::from)?;
            let call = policy::EffectiveCall {
                environment_id: &env.id,
                model,
                method,
                args: positional,
                kwargs: named,
            };
            let deciding_rule = match policy::decide(&policies, env, &call, &effect, policy_now) {
                policy::Decision::Blocked(blocks) => blocks.first(),
                _ => None,
            };
            if let Some(rule) = deciding_rule {
                let rules = vec![policy::trace_rule(rule)];
                let details = AuditDetails {
                    context_rules,
                    ..AuditDetails::denied(rules.clone())
                };
                self.log_as(
                    Some(&client.client_id),
                    &env.id,
                    &format!("{method}:{model}"),
                    AuditOutcome::Denied,
                    details,
                )
                .await
                .map_err(ToolError::from)?;
                return Err(ToolError::blocked("operation blocked", rules));
            }
        }
        // Human wait spans request creation to execution start.
        let requested;
        let (id, deadline, details, waiter) = {
            let mut s = self.inner.lock().await;
            let v = s.vault()?;
            let now = v.now();
            let rules = crate::extensions::effective_rules(v)?;
            let decision =
                if let (Some(positional), Some(named)) = (args.as_array(), kwargs.as_object()) {
                    let call = policy::EffectiveCall {
                        environment_id: &env.id,
                        model,
                        method,
                        args: positional,
                        kwargs: named,
                    };
                    policy::decide(&rules, env, &call, &effect, now)
                } else {
                    // Uninspected arguments: no block or rule lookup, and never an automatic approval.
                    match policy::authorize(env, effect.clone(), now) {
                        Err(_) => policy::Decision::ReadOnly,
                        Ok(false) => policy::Decision::Free,
                        Ok(true) => policy::Decision::Individual,
                    }
                };
            // Free-write skips approval; approval mode uses a matching valid rule or a human decision. unlink and relational deletes always require individual approval.
            let authorization = match decision {
                policy::Decision::Blocked(blocks) => {
                    let message = if blocks.field.is_some() {
                        "generic calls cannot safely apply field protection; use a structured read"
                    } else if blocks.opaque.is_some() {
                        "opaque methods are blocked while field protection applies"
                    } else {
                        "operation blocked"
                    };
                    let rules = blocks.first().map(policy::trace_rule);
                    return Err(ToolError::blocked(message, rules.into_iter().collect()));
                }
                policy::Decision::ReadOnly => {
                    return Err(ToolError::new(
                        ErrorCode::Forbidden,
                        format!("environment {} is read-only", env.name),
                        Outcome::NotSent,
                    ));
                }
                policy::Decision::Free | policy::Decision::Rule { .. } if always_ask => {
                    policy::Authorization::Individual
                }
                policy::Decision::Free => policy::Authorization::Free,
                policy::Decision::Rule { id, revision } => policy::Authorization::Rule {
                    rule_id: id.to_owned(),
                    rule_revision: revision,
                },
                policy::Decision::Individual => policy::Authorization::Individual,
            };
            let needs_approval = authorization == policy::Authorization::Individual;
            let minutes = s
                .vault
                .as_ref()
                .map_or(crate::config::Settings::default().approval_minutes, |v| {
                    v.data().settings.approval_minutes
                });
            // Vault clock: a system clock moved back must not extend approvals.
            let now = s.vault.as_ref().map_or_else(Utc::now, |v| v.now());
            // Remove only orphaned terminal/expired requests without waiters. Approved and sent requests remain until their outcome.
            let crate::execution::Inner {
                pending, waiters, ..
            } = &mut *s;
            pending.retain(|id, p| {
                use crate::approval::State;
                waiters.contains_key(id)
                    || matches!(p.state, State::Approved | State::Sent)
                    || (p.state == State::Pending && p.call.expires_at > now)
            });
            if s.pending.len() >= MAX_PENDING
                || s.pending
                    .values()
                    .filter(|p| p.call.environment_id == env.id)
                    .count()
                    >= MAX_PENDING_PER_ENVIRONMENT
            {
                return Err(OdxError::Capacity.into());
            }
            let call = crate::approval::ApprovalCall {
                environment_id: env.id.clone(),
                model: model.into(),
                method: method.into(),
                args,
                kwargs,
                revision: env.revision,
                expires_at: now + super::ttl(chrono::Duration::minutes(i64::from(minutes))),
            };
            let mut approval = Approval::for_call(env, call, effect, now);
            approval.client_id = Some(client.client_id.clone());
            approval.upload = upload;
            approval.details.authorization = Some(authorization);
            approval.details.context_rules = context_rules;
            let id = approval.id.clone();
            // Wait on Instant from the vault-clock TTL; system time can be skewed against the vault clock.
            let ttl = (approval.call.expires_at - now)
                .to_std()
                .unwrap_or_default();
            let details = approval.details.clone();
            s.pending.insert(id.clone(), approval);
            requested = Instant::now();
            let deadline = requested + ttl;
            let waiter = if needs_approval {
                let (tx, rx) = oneshot::channel();
                s.waiters.insert(id.clone(), tx);
                let client_label = s.vault.as_ref().and_then(|v| {
                    v.data()
                        .clients
                        .iter()
                        .find(|g| g.id == client.client_id)
                        .map(|g| g.label.clone())
                });
                let _ = self.notices.send(ApprovalNotice {
                    approval_id: id.clone(),
                    client_label,
                    environment_name: env.name.clone(),
                    model: model.into(),
                    method: method.into(),
                });
                Some(rx)
            } else {
                None
            };
            (id, deadline, details, waiter)
        };
        let Some(mut waiter) = waiter else {
            // Free-write/rule execution uses the human-approval path in a separate task. Cancellation or disconnect cannot interrupt sent writes or their outcome audit.
            let core = self.clone();
            return tokio::spawn(async move {
                core.decide_measured(&id, true, None, &Vec::new()).await
            })
            .await
            .map_err(|_| {
                ToolError::new(
                    ErrorCode::UncertainResult,
                    "execution interrupted; Odoo may have applied the write",
                    Outcome::Uncertain,
                )
            })?
            .map(|(value, up)| Submitted::Done(value, up, Duration::ZERO, None))
            .map_err(Into::into);
        };
        // Register in a separate task with the guard armed before awaiting it; cancellation removes the request after registration completes.
        let logging = {
            let (core, client_id, env_id) =
                (self.clone(), client.client_id.clone(), env.id.clone());
            let (operation, id) = (format!("{method}:{model}"), id.clone());
            tokio::spawn(async move {
                let logged = core
                    .log_request_as(
                        Some(&client_id),
                        &env_id,
                        &operation,
                        AuditOutcome::Pending,
                        &id,
                        details,
                    )
                    .await;
                if logged.is_err() {
                    // Failed registration removes the request without an Activity entry.
                    let mut s = core.inner.lock().await;
                    s.pending.remove(&id);
                    s.waiters.remove(&id);
                }
                logged.map(drop)
            })
        };
        let mut guard = CancelGuard {
            core: self.clone(),
            id: id.clone(),
            armed: true,
            logging: Some(logging),
        };
        let logged = guard.logging.as_mut().expect("registration").await;
        guard.logging = None;
        match logged {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                guard.armed = false;
                return Err(error.into());
            }
            Err(_) => return Err(OdxError::Persistence.into()),
        }
        if detach {
            // The request outlives this call: nobody cancels it on disconnect, and its outcome is kept.
            let expires_at = {
                let mut s = self.inner.lock().await;
                let now = Instant::now();
                s.detached.retain(|_, d| {
                    d.outcome.is_none() || now.duration_since(d.created) < DETACHED_TTL
                });
                if s.detached.len() >= MAX_DETACHED
                    && let Some(oldest) = s
                        .detached
                        .iter()
                        .filter(|(_, d)| d.outcome.is_some())
                        .min_by_key(|(_, d)| d.created)
                        .map(|(id, _)| id.clone())
                {
                    s.detached.remove(&oldest);
                }
                s.detached.insert(
                    id.clone(),
                    Detached {
                        client_id: client.client_id.clone(),
                        created: now,
                        outcome: None,
                    },
                );
                // Disarm only once registered: a disconnect while waiting for the lock still cancels the request.
                guard.armed = false;
                s.pending.get(&id).map(|p| p.call.expires_at)
            };
            let core = self.clone();
            let pending = id.clone();
            tokio::spawn(async move {
                let mut waiter = waiter;
                let outcome = core
                    .await_decision(&pending, deadline, &mut waiter, requested)
                    .await
                    .map(|(value, _, _, corrected)| (value, corrected));
                if let Some(entry) = core.inner.lock().await.detached.get_mut(&pending) {
                    entry.outcome = Some(outcome);
                }
                core.detached_changed.notify_waiters();
            });
            return Ok(Submitted::Pending { id, expires_at });
        }
        let result = self
            .await_decision(&id, deadline, &mut waiter, requested)
            .await;
        guard.armed = false;
        result.map(|(value, up, wait, corrected)| Submitted::Done(value, up, wait, corrected))
    }

    /// Wait for the human decision until `deadline`, then report how the request ended.
    async fn await_decision(
        &self,
        id: &str,
        deadline: Instant,
        waiter: &mut oneshot::Receiver<ApprovalEnd>,
        requested: Instant,
    ) -> Result<(Value, Upstream, Duration, Option<Value>), ToolError> {
        let end = match tokio::time::timeout_at(deadline.into(), &mut *waiter).await {
            Ok(end) => end,
            Err(_) => match self.withdraw(id, true).await {
                Ok(_) => {
                    return Err(ToolError::new(
                        ErrorCode::ApprovalExpired,
                        "request expired without a human decision",
                        Outcome::NotSent,
                    ));
                }
                // Approved or sent: receive the real outcome through the channel.
                Err(_) => (&mut *waiter).await,
            },
        };
        match end {
            Err(_) => Err(ToolError::new(
                ErrorCode::ApprovalRevoked,
                "request revoked",
                Outcome::NotSent,
            )),
            Ok(ApprovalEnd::Executed(value, up, corrected)) => {
                let wait = up.started.saturating_duration_since(requested);
                Ok((value, up, wait, corrected))
            }
            Ok(ApprovalEnd::Rejected(reason)) => Err(ToolError::new(
                ErrorCode::ApprovalRejected,
                match reason {
                    Some(reason) => format!(
                        "request rejected by a human; nothing was sent to Odoo. Reason: {reason}"
                    ),
                    None => "request rejected by a human; nothing was sent to Odoo".into(),
                },
                Outcome::NotSent,
            )),
            Ok(ApprovalEnd::Revoked) => Err(ToolError::new(
                ErrorCode::ApprovalRevoked,
                "request revoked: vault, environment, mode or client changed",
                Outcome::NotSent,
            )),
            Ok(ApprovalEnd::Expired) => Err(ToolError::new(
                ErrorCode::ApprovalExpired,
                "request expired without a human decision",
                Outcome::NotSent,
            )),
            Ok(ApprovalEnd::Cancelled) => Err(ToolError::new(
                ErrorCode::Cancelled,
                "request cancelled; nothing was sent to Odoo",
                Outcome::NotSent,
            )),
            Ok(ApprovalEnd::Failed(error)) => Err(error.into()),
        }
    }
}

/// Remove the request when its client abandons the wait through cancellation, EOF or disconnect.
struct CancelGuard {
    core: Arc<Core>,
    id: String,
    armed: bool,
    /// Await pending registration before cancellation.
    logging: Option<tokio::task::JoinHandle<crate::error::Result<()>>>,
}
impl Drop for CancelGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let core = self.core.clone();
        let id = std::mem::take(&mut self.id);
        let logging = self.logging.take();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                // Failed registration already removed the request.
                if let Some(logging) = logging
                    && !matches!(logging.await, Ok(Ok(())))
                {
                    return;
                }
                // Dispatch closes approved or sent requests.
                let _ = core.cancel_approval(&id).await;
            });
        }
    }
}
