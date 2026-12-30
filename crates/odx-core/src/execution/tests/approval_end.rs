use super::mode_test_support as support;
use super::*;
use crate::{
    clients::{Capability, ClientIdentity},
    config::{EnvironmentDraft, WriteMode},
};

use crate::{ActivityFilter, Protocol, approval::TTL};
use std::time::Duration;

struct Fixture {
    sim: support::Simulator,
    core: Arc<Core>,
    env: String,
    client: ClientIdentity,
    _tmp: tempfile::TempDir,
}
async fn fixture(mode: WriteMode) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
    core.create("fictional master password").await.unwrap();
    let env = core
        .save_environment(EnvironmentDraft {
            name: "A".into(),
            url: sim.url.clone(),
            database: "base-a".into(),
            login: "fixture-user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: "fixture-secret".into(),
            credential_provider: None,
        })
        .await
        .unwrap()
        .id;
    if mode != WriteMode::ReadOnly {
        let minutes = (mode == WriteMode::Temporary).then_some(5);
        core.set_write_mode(&env, mode, minutes).await.unwrap();
    }
    let issued = core
        .create_client(
            "fixture-client",
            crate::ClientScope::All,
            vec![Capability::OdooRead, Capability::OdooWriteRequest],
        )
        .await
        .unwrap();
    let client = core.authenticate_client(&issued.token).await.unwrap();
    Fixture {
        sim,
        core,
        env,
        client,
        _tmp: tmp,
    }
}
fn spawn_tool(
    core: &Arc<Core>,
    client: &ClientIdentity,
    tool: &'static str,
    arguments: Value,
) -> tokio::task::JoinHandle<std::result::Result<crate::ToolOutput, crate::ToolError>> {
    let (core, client) = (core.clone(), client.clone());
    tokio::spawn(async move { core.run_tool(&client, tool, arguments).await })
}
fn write() -> Value {
    json!({"env":"A","model":"res.partner","ids":[1],"values":{"name":"fixture"}})
}
fn read() -> Value {
    json!({"env":"A","model":"res.partner"})
}
async fn pending(core: &Core) -> String {
    for _ in 0..200 {
        if let Some(p) = core.approvals().await.unwrap().into_iter().next() {
            return p.id;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("pending approval did not appear");
}
async fn outcomes(core: &Core) -> Vec<(Option<String>, String)> {
    core.activity(None, ActivityFilter::default())
        .await
        .unwrap()
        .events
        .into_iter()
        .map(|e| (e.request_id, e.outcome))
        .collect()
}
async fn outcome(core: &Core, id: &str) -> String {
    outcomes(core)
        .await
        .into_iter()
        .find(|(r, _)| r.as_deref() == Some(id))
        .unwrap()
        .1
}
async fn audit_queue(core: &Core, queued: usize) {
    let audit = core.inner.lock().await.audit.clone().unwrap();
    audit
        .queued()
        .store(queued, std::sync::atomic::Ordering::SeqCst);
}

#[tokio::test]
async fn expiry_during_the_send_still_returns_the_real_result() {
    let f = fixture(WriteMode::Approval).await;
    TTL.with(|t| t.set(chrono::Duration::seconds(1)));
    let call = spawn_tool(&f.core, &f.client, "write", write());
    let id = pending(&f.core).await;
    f.sim.counts.pause_next_write();
    let decision = {
        let (core, id) = (f.core.clone(), id.clone());
        tokio::spawn(async move { core.decide(&id, true).await })
    };
    f.sim.counts.wait_for_write().await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    f.sim.counts.release_write();
    assert_eq!(decision.await.unwrap().unwrap(), json!(true));
    assert_eq!(call.await.unwrap().unwrap().data, json!(true));
    assert_eq!(f.sim.counts.writes(), 1);
    assert_eq!(outcome(&f.core, &id).await, "succeeded");
}

#[tokio::test]
async fn an_expired_request_is_recorded_as_expired() {
    let f = fixture(WriteMode::Approval).await;
    TTL.with(|t| t.set(chrono::Duration::milliseconds(300)));
    let call = spawn_tool(&f.core, &f.client, "write", write());
    let id = pending(&f.core).await;
    assert_eq!(call.await.unwrap().unwrap_err().code, "approval_expired");
    assert_eq!(outcome(&f.core, &id).await, "expired");
    assert!(f.core.inner.lock().await.pending.is_empty());
}

#[tokio::test]
async fn an_external_cancellation_wakes_the_waiting_client() {
    let f = fixture(WriteMode::Approval).await;
    let call = spawn_tool(&f.core, &f.client, "write", write());
    let id = pending(&f.core).await;
    f.core.cancel_approval(&id).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(2), call).await;
    assert_eq!(ended.unwrap().unwrap().unwrap_err().code, "cancelled");
    assert_eq!(outcome(&f.core, &id).await, "cancelled");
}

#[tokio::test]
async fn a_full_audit_queue_is_a_capacity_error_not_an_audit_failure() {
    let f = fixture(WriteMode::ReadOnly).await;
    audit_queue(&f.core, 128).await;
    let error = f
        .core
        .run_tool(&f.client, "search_read", read())
        .await
        .unwrap_err();
    assert_eq!(error.code, "capacity_exceeded");
    audit_queue(&f.core, 0).await;
    assert!(
        f.core
            .run_tool(&f.client, "search_read", read())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn closing_events_after_the_send_are_not_capped_by_the_queue() {
    let f = fixture(WriteMode::Permanent).await;
    f.sim.counts.pause_next_write();
    let call = spawn_tool(&f.core, &f.client, "write", write());
    f.sim.counts.wait_for_write().await;
    audit_queue(&f.core, 128).await;
    f.sim.counts.release_write();
    assert_eq!(call.await.unwrap().unwrap().data, json!(true));
    audit_queue(&f.core, 0).await;
    assert_eq!(outcomes(&f.core).await[0].1, "succeeded");
    assert!(
        f.core
            .run_tool(&f.client, "search_read", read())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn an_error_between_approval_and_send_closes_the_request() {
    for protocol in [Protocol::LegacyJsonrpc, Protocol::Auto] {
        closes_the_request(protocol).await;
    }
}
async fn closes_the_request(protocol: Protocol) {
    let f = fixture(WriteMode::Approval).await;
    // Auto resolves its protocol, which also takes a slot, before the call itself.
    f.core
        .inner
        .lock()
        .await
        .vault
        .as_mut()
        .unwrap()
        .data_mut()
        .environments[0]
        .protocol = protocol;
    let call = spawn_tool(&f.core, &f.client, "write", write());
    let id = pending(&f.core).await;
    // Environment capacity: 4 active calls and 16 queued.
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(f.core.limits.acquire(&f.env).await.unwrap());
    }
    let queued: Vec<_> = (0..16)
        .map(|_| {
            let (core, env) = (f.core.clone(), f.env.clone());
            tokio::spawn(async move { core.limits.acquire(&env).await.map(drop) })
        })
        .collect();
    while f.core.limits.queue_depth(&f.env).unwrap().environment < 16 {
        tokio::task::yield_now().await;
    }
    assert!(matches!(
        f.core.decide(&id, true).await,
        Err(OdxError::Capacity)
    ));
    let ended = tokio::time::timeout(Duration::from_secs(2), call).await;
    assert!(ended.unwrap().unwrap().is_err());
    assert!(f.core.inner.lock().await.pending.is_empty());
    assert_eq!(outcome(&f.core, &id).await, "not_sent");
    drop(held);
    for task in queued {
        let _ = task.await;
    }
    assert_eq!(f.sim.counts.writes(), 0);
}

#[tokio::test]
async fn a_changed_monitor_compares_with_the_last_successful_run() {
    let f = fixture(WriteMode::ReadOnly).await;
    let widget = json!({"id": "t", "title": "Partners", "environment_ids": [f.env],
        "spec": {"kind": "table", "model": "res.partner", "fields": ["name"]}});
    let schedule = json!({"enabled": true, "environment_ids": [f.env],
        "interval_minutes": 60, "alert_on": {"kind": "changed"}});
    f.core
        .save_dashboard(
            serde_json::from_value(
                json!({"name": "Watched", "widgets": [widget], "schedule": schedule}),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    // Runs the monitor now, as if its last successful count had been `count`.
    let run = async |count: Option<u64>| {
        {
            let mut state = f.core.inner.lock().await;
            let data = state.vault.as_mut().unwrap().data_mut();
            let schedule = data.dashboards[0].schedule.as_mut().unwrap();
            schedule.last_run_at = None;
            if let Some(count) = count {
                schedule.last_runs[0].count = count;
            }
        }
        f.core.dashboard_rpc_cache.clear();
        f.core.run_due_views().await.unwrap()
    };
    assert!(run(None).await.is_empty(), "nothing to compare with yet");
    f.sim.counts.fail_next_execute("temporarily unavailable");
    assert!(run(Some(3)).await[0].error.is_some());
    let alerts = run(None).await;
    assert_eq!(alerts.len(), 1, "3 before the failure, another count now");
    assert!(alerts[0].error.is_none());
    assert!(run(None).await.is_empty());
    // The results are stored, not only kept in memory.
    f.core.lock().await;
    f.core.unlock("fictional master password").await.unwrap();
    let stored = f.core.dashboards().await.unwrap().remove(0);
    assert_eq!(stored.schedule.unwrap().last_runs.len(), 1);
}

#[tokio::test]
async fn a_confirmed_shell_write_is_not_sent_once_the_mode_ended_during_login() {
    for expire in [true, false] {
        let f = fixture(WriteMode::Temporary).await;
        f.sim.counts.pause_next_login();
        if expire {
            let mut state = f.core.inner.lock().await;
            state.vault.as_mut().unwrap().data_mut().environments[0].write_until =
                Some(chrono::Utc::now() + chrono::Duration::seconds(1));
        }
        let (core, env) = (f.core.clone(), f.env.clone());
        let task = tokio::spawn(async move {
            core.shell_call(crate::ShellCall {
                environment_id: env,
                model: "res.partner".into(),
                method: "write".into(),
                args: vec![json!([1]), json!({"name":"x"})],
                kwargs: Default::default(),
                context: Default::default(),
                confirmed: true,
                client_id: None,
                client_revision: None,
            })
            .await
        });
        f.sim.counts.wait_for_login().await;
        if expire {
            tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        } else {
            f.core
                .set_write_mode(&f.env, WriteMode::ReadOnly, None)
                .await
                .unwrap();
        }
        f.sim.counts.release_login();
        assert!(task.await.unwrap().is_err(), "expire: {expire}");
        assert_eq!(f.sim.counts.writes(), 0, "expire: {expire}");
    }
}

#[tokio::test]
async fn an_agent_read_whose_environment_changed_while_queued_is_closed_not_sent() {
    let f = fixture(WriteMode::ReadOnly).await;
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(f.core.limits.acquire(&f.env).await.unwrap());
    }
    let task = spawn_tool(&f.core, &f.client, "search_read", read());
    while f.core.limits.queue_depth(&f.env).unwrap().environment < 1 {
        tokio::task::yield_now().await;
    }
    f.core
        .set_context(
            Some(&f.env),
            vec![crate::context::ContextEntry {
                name: "lang".into(),
                value: json!("es_ES"),
                enabled: true,
            }],
        )
        .await
        .unwrap();
    drop(held);
    assert!(task.await.unwrap().is_err());
    let outcomes = outcomes(&f.core).await;
    assert!(
        outcomes
            .iter()
            .all(|(_, outcome)| outcome != "attempted" && outcome != "succeeded"),
        "{outcomes:?}"
    );
}

#[tokio::test]
async fn a_shell_command_whose_environment_changed_while_queued_leaves_no_attempt() {
    let f = fixture(WriteMode::ReadOnly).await;
    let mut held = Vec::new();
    for _ in 0..4 {
        held.push(f.core.limits.acquire(&f.env).await.unwrap());
    }
    let shell = {
        let (core, env) = (f.core.clone(), f.env.clone());
        tokio::spawn(async move {
            core.shell_call(crate::ShellCall {
                environment_id: env,
                model: "res.partner".into(),
                method: "search_read".into(),
                args: vec![],
                kwargs: Default::default(),
                context: Default::default(),
                confirmed: false,
                client_id: None,
                client_revision: None,
            })
            .await
        })
    };
    while f.core.limits.queue_depth(&f.env).unwrap().environment < 1 {
        tokio::task::yield_now().await;
    }
    f.core
        .set_context(
            Some(&f.env),
            vec![crate::context::ContextEntry {
                name: "lang".into(),
                value: json!("es_ES"),
                enabled: true,
            }],
        )
        .await
        .unwrap();
    drop(held);
    assert!(shell.await.unwrap().is_err());
    assert!(
        outcomes(&f.core)
            .await
            .iter()
            .all(|(_, outcome)| outcome != "attempted")
    );
}
