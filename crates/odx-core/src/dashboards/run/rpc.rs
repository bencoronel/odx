//! Dashboard reads: the calls widgets make and their short-TTL cache with inflight deduplication.
use super::*;

/// Short-TTL cache for dashboard read queries (`offset == 0`).
pub(super) const DASHBOARD_RPC_TTL: std::time::Duration = std::time::Duration::from_secs(10);
pub(super) const MAX_DASHBOARD_RPC_ENTRIES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct CacheKey {
    session: u64,
    vault_generation: u64,
    environment_id: String,
    environment_revision: u64,
    client_id: Option<String>,
    client_revision: Option<u64>,
    model: String,
    method: String,
    canonical_args_json: String,
    canonical_kwargs_json: String,
    canonical_context_json: String,
}

pub(super) struct CacheEntry {
    at: std::time::Instant,
    result: ShellResult,
}

pub(super) type InflightResult = std::result::Result<ShellResult, ToolError>;
pub(super) type InflightTx = tokio::sync::watch::Sender<Option<InflightResult>>;
pub(super) type InflightRx = tokio::sync::watch::Receiver<Option<InflightResult>>;

#[derive(Default)]
pub(super) struct CacheState {
    entries: std::collections::HashMap<CacheKey, CacheEntry>,
    inflight: std::collections::HashMap<CacheKey, InflightRx>,
}

#[derive(Default)]
pub(crate) struct DashboardRpcCache {
    state: std::sync::Mutex<CacheState>,
}

impl DashboardRpcCache {
    pub(crate) fn clear(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.entries.clear();
        state.inflight.clear();
    }
}

pub(super) struct InflightGuard<'a> {
    cache: &'a DashboardRpcCache,
    key: Option<CacheKey>,
    /// This leader's own entry: after a clear, another call may lead the same key.
    rx: InflightRx,
}

impl CacheState {
    /// Remove the in-flight entry if it is still `rx`'s; whether it was.
    fn finish(&mut self, key: &CacheKey, rx: &InflightRx) -> bool {
        let own = self
            .inflight
            .get(key)
            .is_some_and(|current| current.same_channel(rx));
        if own {
            self.inflight.remove(key);
        }
        own
    }
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut state = self
                .cache
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.finish(&key, &self.rx);
        }
    }
}

pub(super) fn canonicalize_value(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut entries: Vec<(&String, Value)> = map
                .iter()
                .map(|(k, val)| (k, canonicalize_value(val)))
                .collect();
            entries.sort_by_key(|(k, _)| *k);
            let mut sorted = Map::with_capacity(entries.len());
            for (k, val) in entries {
                sorted.insert(k.clone(), val);
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_value).collect()),
        other => other.clone(),
    }
}

pub(super) fn canonical_json(value: &Value) -> String {
    serde_json::to_string(&canonicalize_value(value)).unwrap_or_default()
}

/// A read-only call, either by the desktop (client = None) or an audited MCP client.
pub(in crate::dashboards) fn read_call_as(
    environment_id: &str,
    model: &str,
    method: &str,
    args: Vec<Value>,
    kwargs: Map<String, Value>,
    client: Option<&ClientIdentity>,
) -> ShellCall {
    ShellCall {
        environment_id: environment_id.to_owned(),
        model: model.to_owned(),
        method: method.into(),
        args,
        kwargs,
        context: Map::new(),
        confirmed: false,
        client_id: client.map(|c| c.client_id.clone()),
        client_revision: client.map(|c| c.revision),
    }
}

/// A read-only call made by the desktop itself (no client grant applies).
pub(in crate::dashboards) fn read_call(
    environment_id: &str,
    model: &str,
    method: &str,
    args: Vec<Value>,
    kwargs: Map<String, Value>,
) -> ShellCall {
    read_call_as(environment_id, model, method, args, kwargs, None)
}

impl Core {
    /// Execute a dashboard read call with short-TTL caching and inflight deduplication.
    pub(crate) async fn dashboard_read_call(
        &self,
        call: ShellCall,
    ) -> std::result::Result<ShellResult, ToolError> {
        // A client's call must reach policed_call so it is audited; only the desktop's own reads are cached.
        if call.client_id.is_some() || call.kwargs.contains_key("context") {
            return self.shell_call(call).await;
        }
        let key = {
            let s = self.inner.lock().await;
            let Ok(v) = s.vault() else {
                drop(s);
                return self.shell_call(call).await;
            };
            let data = v.data();
            let Ok(env) = data.environment(&call.environment_id) else {
                drop(s);
                return self.shell_call(call).await;
            };
            CacheKey {
                session: s.session,
                vault_generation: v.generation,
                environment_id: env.id.clone(),
                environment_revision: env.revision,
                client_id: call.client_id.clone(),
                client_revision: call.client_revision,
                model: call.model.clone(),
                method: call.method.clone(),
                canonical_args_json: canonical_json(&Value::Array(call.args.clone())),
                canonical_kwargs_json: canonical_json(&Value::Object(call.kwargs.clone())),
                canonical_context_json: canonical_json(&Value::Object(call.context.clone())),
            }
        };

        enum Action {
            Hit(ShellResult),
            Wait(InflightRx),
            Leader(InflightTx),
        }

        let action = {
            let mut state = self
                .dashboard_rpc_cache
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = state.entries.get(&key) {
                if entry.at.elapsed() < DASHBOARD_RPC_TTL {
                    Action::Hit(ShellResult {
                        upstream_ms: 0,
                        ..entry.result.clone()
                    })
                } else {
                    state.entries.remove(&key);
                    if let Some(rx) = state.inflight.get(&key) {
                        Action::Wait(rx.clone())
                    } else {
                        let (tx, rx) = tokio::sync::watch::channel(None);
                        state.inflight.insert(key.clone(), rx);
                        Action::Leader(tx)
                    }
                }
            } else if let Some(rx) = state.inflight.get(&key) {
                Action::Wait(rx.clone())
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                state.inflight.insert(key.clone(), rx);
                Action::Leader(tx)
            }
        };

        match action {
            Action::Hit(res) => Ok(res),
            Action::Wait(mut rx) => loop {
                if let Some(res) = rx.borrow().clone() {
                    return res.map(|ok| ShellResult {
                        upstream_ms: 0,
                        ..ok
                    });
                }
                if rx.changed().await.is_err() {
                    return self.shell_call(call).await;
                }
            },
            Action::Leader(tx) => {
                let mut guard = InflightGuard {
                    cache: &self.dashboard_rpc_cache,
                    key: Some(key.clone()),
                    rx: tx.subscribe(),
                };
                let res = self.shell_call(call).await;
                {
                    let mut state = self
                        .dashboard_rpc_cache
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    guard.key = None;
                    let still_inflight = state.finish(&key, &guard.rx);
                    if still_inflight && let Ok(ref ok) = res {
                        state
                            .entries
                            .retain(|_, e| e.at.elapsed() < DASHBOARD_RPC_TTL);
                        while state.entries.len() >= MAX_DASHBOARD_RPC_ENTRIES {
                            let Some(oldest) = state
                                .entries
                                .iter()
                                .min_by_key(|(_, e)| e.at)
                                .map(|(k, _)| k.clone())
                            else {
                                break;
                            };
                            state.entries.remove(&oldest);
                        }
                        state.entries.insert(
                            key,
                            CacheEntry {
                                at: std::time::Instant::now(),
                                result: ok.clone(),
                            },
                        );
                    }
                }
                let _ = tx.send(Some(res.clone()));
                res
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_call_does_not_end_a_newer_one_with_the_same_key() {
        let key = CacheKey {
            session: 1,
            vault_generation: 1,
            environment_id: "e".into(),
            environment_revision: 1,
            client_id: None,
            client_revision: None,
            model: "res.partner".into(),
            method: "search_count".into(),
            canonical_args_json: "[]".into(),
            canonical_kwargs_json: "{}".into(),
            canonical_context_json: "{}".into(),
        };
        let (_old, old) = tokio::sync::watch::channel(None);
        let (_new, new) = tokio::sync::watch::channel(None);
        let mut state = CacheState::default();
        // A write cleared the cache after the old read started, and a new identical read took its place.
        state.inflight.insert(key.clone(), new.clone());
        assert!(!state.finish(&key, &old));
        assert!(state.inflight.contains_key(&key));
        assert!(state.finish(&key, &new));
        assert!(state.inflight.is_empty());
    }

    #[test]
    fn each_scope_forgets_only_its_own_reads() {
        use crate::execution::OdooReads::{self, *};
        let core = Core::new("unused.sqlite3").unwrap();
        let rpc_key = CacheKey {
            session: 1,
            vault_generation: 1,
            environment_id: "e1".into(),
            environment_revision: 1,
            client_id: None,
            client_revision: None,
            model: "res.partner".into(),
            method: "search_count".into(),
            canonical_args_json: "[]".into(),
            canonical_kwargs_json: "{}".into(),
            canonical_context_json: "{}".into(),
        };
        let check: crate::extensions::HealthCheckResult = serde_json::from_value(json!({
            "plugin_id": "p", "plugin_name": "P", "check_id": "c", "label": "C", "status": "ok",
            "checked_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let keys = [("e1", "p1"), ("e1", "p2"), ("e2", "p1")]
            .map(|(env, plugin)| (env.to_owned(), plugin.to_owned(), "c".to_owned()));
        // Dashboard reads kept, then which of `keys` are.
        let kept = |scope: OdooReads<'_>| {
            let minute = std::time::Duration::from_secs(60);
            let state = || core.dashboard_rpc_cache.state.lock().unwrap();
            let (_tx, rx) = tokio::sync::watch::channel(None);
            state().inflight.insert(rpc_key.clone(), rx);
            for key in &keys {
                let since = core.health_check_cache.forgets();
                core.health_check_cache
                    .insert(since, key.clone(), minute, check.clone());
                core.fact_cache.insert(since, key.clone(), minute, None);
            }
            core.forget_odoo_reads(scope);
            let health = keys
                .each_ref()
                .map(|k| core.health_check_cache.get(k).is_some());
            let facts = keys.each_ref().map(|k| core.fact_cache.get(k).is_some());
            assert_eq!(health, facts);
            (!state().inflight.is_empty(), facts)
        };
        assert_eq!(kept(All), (false, [false; 3]));
        assert_eq!(kept(Dashboards), (false, [true; 3]));
        assert_eq!(kept(Plugins), (true, [false; 3]));
        assert_eq!(kept(Environment("e1")), (true, [false, false, true]));
        assert_eq!(kept(Plugin("p1")), (false, [false, true, false]));
    }

    #[test]
    fn canonical_json_normalizes_object_key_order() {
        let mut a = Map::new();
        a.insert("z".into(), json!({"b": 2, "a": 1}));
        a.insert("a".into(), json!([{"y": 1, "x": 2}]));
        let mut b = Map::new();
        b.insert("a".into(), json!([{"x": 2, "y": 1}]));
        b.insert("z".into(), json!({"a": 1, "b": 2}));
        assert_eq!(
            canonical_json(&Value::Object(a)),
            canonical_json(&Value::Object(b))
        );
    }

    #[test]
    fn dashboard_rpc_cache_evicts_expired_and_enforces_max_entries() {
        let cache = DashboardRpcCache::default();
        let make_key = |idx: usize, client_id: Option<&str>| CacheKey {
            session: 1,
            vault_generation: 1,
            environment_id: "env-1".into(),
            environment_revision: 1,
            client_id: client_id.map(str::to_owned),
            client_revision: client_id.map(|_| 1),
            model: "res.partner".into(),
            method: "search_count".into(),
            canonical_args_json: format!("[{idx}]"),
            canonical_kwargs_json: "{}".into(),
            canonical_context_json: "{}".into(),
        };
        {
            let mut state = cache.state.lock().unwrap();
            let expired = std::time::Instant::now() - std::time::Duration::from_secs(30);
            state.entries.insert(
                make_key(0, Some("c1")),
                CacheEntry {
                    at: expired,
                    result: ShellResult {
                        data: json!(0),
                        write: false,
                        upstream_ms: 5,
                        upstream_bytes: 10,
                    },
                },
            );
            for i in 1..=MAX_DASHBOARD_RPC_ENTRIES + 10 {
                state
                    .entries
                    .retain(|_, e| e.at.elapsed() < DASHBOARD_RPC_TTL);
                while state.entries.len() >= MAX_DASHBOARD_RPC_ENTRIES {
                    let oldest = state
                        .entries
                        .iter()
                        .min_by_key(|(_, e)| e.at)
                        .map(|(k, _)| k.clone())
                        .unwrap();
                    state.entries.remove(&oldest);
                }
                state.entries.insert(
                    make_key(i, None),
                    CacheEntry {
                        at: std::time::Instant::now(),
                        result: ShellResult {
                            data: json!(i),
                            write: false,
                            upstream_ms: 5,
                            upstream_bytes: 10,
                        },
                    },
                );
            }
            assert!(!state.entries.contains_key(&make_key(0, Some("c1"))));
            assert_eq!(state.entries.len(), MAX_DASHBOARD_RPC_ENTRIES);
        }
        cache.clear();
        assert!(cache.state.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn dashboard_read_call_deduplicates_inflight_and_caches_desktop_reads_only() {
        use axum::{Json, Router, extract::State, routing::post};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        #[derive(Clone)]
        struct MockState {
            rpc_calls: Arc<AtomicUsize>,
            gate: Arc<tokio::sync::Notify>,
            gate_open: Arc<std::sync::atomic::AtomicBool>,
        }

        async fn handler(State(st): State<MockState>, Json(body): Json<Value>) -> Json<Value> {
            let id = body["id"].clone();
            let method = body["method"].as_str().unwrap_or("");
            if method == "call" {
                let svc = body["params"]["service"].as_str().unwrap_or("");
                if svc == "common" {
                    return Json(json!({"jsonrpc": "2.0", "id": id, "result": 7}));
                }
                if svc == "object" {
                    st.rpc_calls.fetch_add(1, Ordering::SeqCst);
                    while !st.gate_open.load(Ordering::SeqCst) {
                        st.gate.notified().await;
                    }
                    return Json(json!({"jsonrpc": "2.0", "id": id, "result": 42}));
                }
            }
            Json(json!({"jsonrpc": "2.0", "id": id, "result": null}))
        }

        let state = MockState {
            rpc_calls: Arc::new(AtomicUsize::new(0)),
            gate: Arc::new(tokio::sync::Notify::new()),
            gate_open: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        let app = Router::new()
            .route("/jsonrpc", post(handler))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let url = format!("http://{addr}");

        let tmp = tempfile::tempdir().unwrap();
        let core = Core::new(tmp.path().join("vault.sqlite3")).unwrap();
        core.create("fixture password").await.unwrap();
        let env = core
            .save_environment(crate::config::EnvironmentDraft {
                name: "Sim".into(),
                url,
                database: "db".into(),
                login: "user".into(),
                protocol: crate::Protocol::LegacyJsonrpc,
                context: json!({}),
                secret: "secret".into(),
                credential_provider: None,
            })
            .await
            .unwrap();
        let issued = core
            .create_client(
                "reader",
                crate::ClientScope::All,
                vec![crate::clients::Capability::OdooRead],
            )
            .await
            .unwrap();
        let client = core.authenticate_client(&issued.token).await.unwrap();

        // Two concurrent identical desktop reads coalesce into a single upstream RPC.
        let (c1, c2) = (core.clone(), core.clone());
        let (e1, e2) = (env.id.clone(), env.id.clone());
        let h1 = tokio::spawn(async move {
            c1.dashboard_read_call(read_call(
                &e1,
                "res.partner",
                "search_count",
                vec![json!([])],
                Map::new(),
            ))
            .await
        });
        let h2 = tokio::spawn(async move {
            c2.dashboard_read_call(read_call(
                &e2,
                "res.partner",
                "search_count",
                vec![json!([])],
                Map::new(),
            ))
            .await
        });
        while state.rpc_calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        tokio::task::yield_now().await;
        state.gate_open.store(true, Ordering::SeqCst);
        state.gate.notify_waiters();
        let (r1, r2) = tokio::join!(h1, h2);
        assert_eq!(r1.unwrap().unwrap().data, json!(42));
        assert_eq!(r2.unwrap().unwrap().data, json!(42));
        assert_eq!(state.rpc_calls.load(Ordering::SeqCst), 1);

        // Sequential repeat hits the TTL cache (no additional RPC).
        let r3 = core
            .dashboard_read_call(read_call(
                &env.id,
                "res.partner",
                "search_count",
                vec![json!([])],
                Map::new(),
            ))
            .await
            .unwrap();
        assert_eq!(r3.data, json!(42));
        assert_eq!(state.rpc_calls.load(Ordering::SeqCst), 1);

        // A context is part of the read: the same one is reused, another asks Odoo.
        let archived = || {
            let mut call = read_call(
                &env.id,
                "res.partner",
                "search_count",
                vec![json!([])],
                Map::new(),
            );
            call.context.insert("active_test".into(), json!(false));
            call
        };
        core.dashboard_read_call(archived()).await.unwrap();
        core.dashboard_read_call(archived()).await.unwrap();
        assert_eq!(state.rpc_calls.load(Ordering::SeqCst), 2);

        // MCP client reads always go upstream (and so are audited), never through the cache.
        for n in 3..=4 {
            let r4 = core
                .dashboard_read_call(read_call_as(
                    &env.id,
                    "res.partner",
                    "search_count",
                    vec![json!([])],
                    Map::new(),
                    Some(&client),
                ))
                .await
                .unwrap();
            assert_eq!(r4.data, json!(42));
            assert_eq!(state.rpc_calls.load(Ordering::SeqCst), n);
        }

        // An Odoo write clears the cache.
        core.set_write_mode(&env.id, crate::config::WriteMode::Permanent, None)
            .await
            .unwrap();
        let cached = read_call(&env.id, "res.partner", "search_count", vec![], Map::new());
        core.dashboard_read_call(cached).await.unwrap();
        assert!(
            !core
                .dashboard_rpc_cache
                .state
                .lock()
                .unwrap()
                .entries
                .is_empty()
        );
        let mut write = read_call(
            &env.id,
            "res.partner",
            "write",
            vec![json!([1]), json!({"name": "x"})],
            Map::new(),
        );
        write.confirmed = true;
        core.shell_call(write).await.unwrap();
        assert!(
            core.dashboard_rpc_cache
                .state
                .lock()
                .unwrap()
                .entries
                .is_empty()
        );

        // Locking clears the cache.
        core.lock().await;
        assert!(
            core.dashboard_rpc_cache
                .state
                .lock()
                .unwrap()
                .entries
                .is_empty()
        );
        server.abort();
    }
}
