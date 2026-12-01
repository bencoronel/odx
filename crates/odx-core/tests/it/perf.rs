//! Benchmark of the Core calls the desktop UI makes, over a large vault. Not part of the suite.
//! Run: cargo test --release -p odx-core --test it perf -- --ignored --nocapture
use crate::support;
use chrono::Utc;
use odx_core::{
    ActivityCursor, ActivityFilter, Capability, ClientScope, Core, EnvironmentDraft, RuleDraft,
    SavedViewDraft, WriteMode,
    audit::{AuditDetails, AuditEvent, AuditPayload},
    headers::HeaderEntry,
};
use serde_json::{Value, json};
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const PASSWORD: &str = "fictional master password";
const ENVIRONMENTS: usize = 300;
const RULES: usize = 500;
const VIEWS: usize = 200;
const CLIENTS: usize = 50;
const PENDING: usize = 100;
const EVENTS: usize = 200_000;
const HISTORY: usize = 5_000;
const SESSIONS_BYTES: usize = 5 * 1024 * 1024;

#[derive(Default)]
struct Table(Vec<(String, usize, Duration, Duration)>);
impl Table {
    #[allow(clippy::print_stdout)]
    fn add(&mut self, name: &str, mut samples: Vec<Duration>) {
        samples.sort();
        let (median, max) = (samples[samples.len() / 2], samples[samples.len() - 1]);
        self.0.push((name.into(), samples.len(), median, max));
        println!(
            "{name:<52} n={:<3} median {:>9.2} ms   max {:>9.2} ms",
            samples.len(),
            ms(median),
            ms(max)
        );
    }
    /// Time `reps` runs of an async call.
    async fn time<T, Fut: Future<Output = T>>(
        &mut self,
        name: &str,
        reps: usize,
        mut call: impl FnMut() -> Fut,
    ) {
        let mut samples = Vec::new();
        for _ in 0..reps {
            let start = Instant::now();
            let out = call().await;
            samples.push(start.elapsed());
            drop(out);
        }
        self.add(name, samples);
    }
}
fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn rule_draft(i: usize, env: &str) -> RuleDraft {
    let value = match i % 5 {
        0 => json!({"action":"block","scope":{"kind":"global"},"operations":["read","write"],
            "model_selector":{"kind":"exact","value":format!("x.blocked{i}")},"method":"all"}),
        1 => json!({"action":"block","scope":{"kind":"global"},"operations":["read"],
            "model_selector":{"kind":"regex","pattern":format!(r"^x\.legacy{i}\..*$")},"method":"all"}),
        2 => {
            json!({"action":"block","scope":{"kind":"environment"},"operations":["write","delete"],
            "model_selector":{"kind":"regex","pattern":format!(r"^x\.secret{i}(\.line)?$")},"method":"all"})
        }
        3 => json!({"action":"approve","scope":{"kind":"environment"},"operations":["write"],
            "model_selector":{"kind":"exact","value":format!("x.approved{i}")},"method":"write","max_records":5}),
        _ => json!({"action":"approve","scope":{"kind":"environment"},"operations":["write"],
            "model_selector":{"kind":"regex","pattern":format!(r"^x\.batch{i}\..*$")},"method":"create","max_records":3}),
    };
    let mut full = json!({"environment_id": env, "model":"", "kind":"method", "context":{},
        "max_records":0, "name": format!("rule {i}")});
    for (k, v) in value.as_object().unwrap() {
        full[k] = v.clone();
    }
    serde_json::from_value(full).unwrap()
}

/// Insert the audit history straight into the encrypted database (one transaction), as `insert_event` does.
/// Event `i` is the `i`th newest; returns the cursor of the event at `deep`.
fn insert_events(
    path: &std::path::Path,
    envs: &[String],
    clients: &[String],
    deep: usize,
) -> ActivityCursor {
    let db = rusqlite::Connection::open(path).unwrap();
    db.pragma_update(None, "key", PASSWORD).unwrap();
    let now = Utc::now().timestamp_micros();
    let step = 28 * 24 * 3600 * 1_000_000 / EVENTS as i64;
    let ops = [
        "search_read:res.partner",
        "read:res.partner",
        "search_count:sale.order",
        "fields_get:res.partner",
        "write:res.partner",
        "create:sale.order",
    ];
    let mut cursor = None;
    db.execute_batch("BEGIN").unwrap();
    {
        let mut audit = db
            .prepare("INSERT INTO audit_events(activity_key,at,client_id,payload,bytes) VALUES(?1,?2,?3,?4,?5)")
            .unwrap();
        let mut activity = db
            .prepare("INSERT INTO activity(activity_key,at,environment_id,client_id,operation,outcome,write,terminal,last_seq) VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8)")
            .unwrap();
        for i in 0..EVENTS {
            let at = now - i as i64 * step;
            let id = format!("perf-{i}");
            // Environment 299 only has three events, so filtering on it scans the whole history.
            let env = if i % 60_000 == 7 {
                &envs[ENVIRONMENTS - 1]
            } else {
                &envs[i % (ENVIRONMENTS - 1)]
            };
            let client = (i % 7 != 0).then(|| &clients[i % clients.len()]);
            let operation = ops[i % ops.len()];
            let outcome = match i % 25 {
                0 | 1 => "failed",
                2 => "denied",
                3 => "rejected",
                _ => "succeeded",
            };
            let details = AuditDetails {
                request: Some(AuditPayload {
                    text: format!("{{\"model\":\"res.partner\",\"method\":\"{operation}\",\"args\":[[[\"name\",\"ilike\",\"fixture {i}\"]]],\"kwargs\":{{\"fields\":[\"name\",\"email\",\"phone\"],\"limit\":80}}}}").repeat(2),
                    truncated: false,
                }),
                response: Some(AuditPayload {
                    text: format!("[{{\"id\":{i},\"name\":\"Fixture partner {i}\",\"email\":\"fixture{i}@example.test\"}}]").repeat(4),
                    truncated: false,
                }),
                duration_ms: Some(40 + (i % 90) as u64),
                ..Default::default()
            };
            let event = AuditEvent {
                request_id: Some(id.clone()),
                details: Some(details),
                at: chrono::DateTime::from_timestamp_micros(at).unwrap(),
                client_id: client.cloned(),
                environment_id: env.clone(),
                operation: operation.into(),
                outcome: outcome.into(),
            };
            let payload = serde_json::to_vec(&event).unwrap();
            let key = format!("request:{id}");
            audit
                .execute(rusqlite::params![
                    key,
                    at,
                    client,
                    payload,
                    payload.len() as i64
                ])
                .unwrap();
            let seq = db.last_insert_rowid();
            activity
                .execute(rusqlite::params![
                    key,
                    at,
                    env,
                    client,
                    operation,
                    outcome,
                    i % 6 >= 4,
                    seq
                ])
                .unwrap();
            if i == deep {
                cursor = Some(ActivityCursor { at, key });
            }
        }
    }
    db.execute_batch("COMMIT").unwrap();
    cursor.unwrap()
}

#[allow(clippy::print_stdout)]
async fn build_vault(core: &Arc<Core>, url: &str, table: &mut Table) -> Vec<String> {
    let started = Instant::now();
    let mut ids = Vec::new();
    for i in 0..ENVIRONMENTS {
        let mut draft: EnvironmentDraft = support::draft(&format!("Environment {i:03}"), url);
        draft.context = json!({"lang":"es_ES","tz":"Europe/Madrid","allowed_company_ids":[1,2,3]});
        let env = core.save_environment(draft).await.unwrap();
        let tags = ["prod", "odoo17", &format!("customer-{}", i % 40)].map(String::from);
        core.set_environment_tags(&env.id, &tags).await.unwrap();
        let header = |name: &str| HeaderEntry {
            name: name.into(),
            value: format!("value-{i}"),
            enabled: true,
        };
        let headers = vec![header("X-Tenant"), header("X-Trace"), header("X-Source")];
        core.set_headers(Some(&env.id), headers).await.unwrap();
        ids.push(env.id);
    }
    for i in 0..CLIENTS - 1 {
        // One more client exists already: the local stdio profile.
        core.create_client(
            &format!("agent {i}"),
            ClientScope::All,
            vec![Capability::OdooRead, Capability::OdooWriteRequest],
        )
        .await
        .unwrap();
    }
    for i in 0..RULES {
        // Environment rules: half on environment 0, which the run_tool benchmark uses, so all 500 are in force there.
        let env = if i % 2 == 0 {
            &ids[0]
        } else {
            &ids[i % ENVIRONMENTS]
        };
        core.save_rule(rule_draft(i, env)).await.unwrap();
    }
    for i in 0..VIEWS {
        let schedule = (i % 3 == 0).then(|| {
            serde_json::from_value(json!({"enabled":true,"environment_ids":[ids[i % ENVIRONMENTS], ids[(i + 1) % ENVIRONMENTS]],
                "interval_minutes":60,"alert_on":{"kind":"any_rows"}})).unwrap()
        });
        let draft: SavedViewDraft = serde_json::from_value(json!({
            "name": format!("View {i}"), "description": "Overdue partners of the current quarter",
            "model": "res.partner", "domain": [["customer_rank",">",0],["active","=",true]],
            "fields": ["name","email","phone","country_id"], "order": "name asc", "limit": 80}))
        .unwrap();
        core.save_view(SavedViewDraft { schedule, ..draft })
            .await
            .unwrap();
    }
    for i in 0..HISTORY {
        core.shell_history_add(
            &format!("env.search_read('res.partner', [['id','>',{i}]])"),
            None,
        )
        .await
        .unwrap();
    }
    let blob = format!("{{\"tabs\":[\"{}\"]}}", "x".repeat(SESSIONS_BYTES));
    core.shell_sessions_save(&blob).await.unwrap();
    println!(
        "vault built through the API in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    let _ = table;
    ids
}

/// Run `ten_deep` activity pages and optionally a `save_rule` loop while timing `approvals()` and `status()`.
#[allow(clippy::too_many_arguments)]
async fn contention(
    table: &mut Table,
    core: &Arc<Core>,
    label: &str,
    deep: &ActivityCursor,
    pages: usize,
    saves: bool,
    sessions: bool,
    edited: &RuleDraft,
) {
    let stop = Arc::new(AtomicBool::new(false));
    let mut tasks = Vec::new();
    let page_samples = Arc::new(std::sync::Mutex::new(Vec::new()));
    for _ in 0..pages {
        let (core, stop, deep, samples) = (
            core.clone(),
            stop.clone(),
            deep.clone(),
            page_samples.clone(),
        );
        tasks.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let start = Instant::now();
                core.activity(Some(deep.clone()), ActivityFilter::default())
                    .await
                    .unwrap();
                samples.lock().unwrap().push(start.elapsed());
            }
        }));
    }
    let save_samples = Arc::new(std::sync::Mutex::new(Vec::new()));
    if saves {
        let (core, stop, samples, edited) = (
            core.clone(),
            stop.clone(),
            save_samples.clone(),
            edited.clone(),
        );
        tasks.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let start = Instant::now();
                core.save_rule(edited.clone()).await.unwrap();
                samples.lock().unwrap().push(start.elapsed());
            }
        }));
    }
    let session_samples = Arc::new(std::sync::Mutex::new(Vec::new()));
    if sessions {
        let (core, stop, samples) = (core.clone(), stop.clone(), session_samples.clone());
        let blob = format!("{{\"tabs\":[\"{}\"]}}", "z".repeat(SESSIONS_BYTES));
        tasks.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let start = Instant::now();
                core.shell_sessions_save(&blob).await.unwrap();
                samples.lock().unwrap().push(start.elapsed());
            }
        }));
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let (mut approvals, mut status) = (Vec::new(), Vec::new());
    for _ in 0..40 {
        let start = Instant::now();
        core.approvals().await.unwrap();
        approvals.push(start.elapsed());
        let start = Instant::now();
        core.status().await;
        status.push(start.elapsed());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.store(true, Ordering::Relaxed);
    for task in tasks {
        task.await.unwrap();
    }
    table.add(&format!("[contention {label}] approvals()"), approvals);
    table.add(&format!("[contention {label}] status()"), status);
    let samples = std::mem::take(&mut *page_samples.lock().unwrap());
    if !samples.is_empty() {
        table.add(&format!("[contention {label}] activity deep page"), samples);
    }
    let samples = std::mem::take(&mut *save_samples.lock().unwrap());
    if !samples.is_empty() {
        table.add(&format!("[contention {label}] save_rule"), samples);
    }
    let samples = std::mem::take(&mut *session_samples.lock().unwrap());
    if !samples.is_empty() {
        table.add(
            &format!("[contention {label}] shell_sessions_save 5 MB"),
            samples,
        );
    }
}

#[test]
#[ignore = "benchmark: run with the command in the module comment"]
#[allow(clippy::print_stdout)]
fn perf() {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap()
        .block_on(run());
}

#[allow(clippy::print_stdout)]
async fn run() {
    let mut table = Table::default();
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let path = tmp.path().join("vault.sqlite3");

    // create: a new vault each time (two key derivations).
    let mut samples = Vec::new();
    for i in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let fresh = Core::new(dir.path().join(format!("v{i}.sqlite3"))).unwrap();
        let start = Instant::now();
        fresh.create(PASSWORD).await.unwrap();
        samples.push(start.elapsed());
    }
    table.add("create (empty vault)", samples);

    let core = Core::new(&path).unwrap();
    core.create(PASSWORD).await.unwrap();
    let envs = build_vault(&core, &sim.url, &mut table).await;
    let clients: Vec<String> = core
        .clients()
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    core.lock().await;
    let started = Instant::now();
    let deep = insert_events(&path, &envs, &clients, EVENTS / 2);
    println!(
        "{EVENTS} audit events inserted in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    println!(
        "vault file: {} MiB",
        std::fs::metadata(&path).unwrap().len() >> 20
    );

    // unlock: KDF + load + validation + pruning. Each repetition locks first.
    let mut samples = Vec::new();
    for _ in 0..5 {
        core.lock().await;
        let start = Instant::now();
        core.unlock(PASSWORD).await.unwrap();
        samples.push(start.elapsed());
    }
    table.add("unlock (300 env, 500 rules, 200k events)", samples);
    // The background prune_now after unlock holds the connection; measure what the first poll pays for it.
    core.lock().await;
    core.unlock(PASSWORD).await.unwrap();
    let start = Instant::now();
    core.activity(None, ActivityFilter::default())
        .await
        .unwrap();
    let first = start.elapsed();
    table.add("activity() first page right after unlock", vec![first]);

    // Environment 0 carries every rule; the approvals queue on it.
    let env0 = envs[0].clone();
    let issued = core
        .create_client(
            "benchmark",
            ClientScope::All,
            vec![Capability::OdooRead, Capability::OdooWriteRequest],
        )
        .await
        .unwrap();
    let client = core.authenticate_client(&issued.token).await.unwrap();
    // At most 50 approvals queue per environment: spread them over four.
    for env in &envs[..4] {
        core.set_write_mode(env, WriteMode::Approval, None)
            .await
            .unwrap();
    }
    let mut pending = Vec::new();
    for i in 0..PENDING {
        let (core, client) = (core.clone(), client.clone());
        pending.push(tokio::spawn(async move {
            let args = json!({"env":format!("Environment 00{}", i % 4),"model":"res.partner","ids":[i + 1],"values":{"name":format!("pending {i}")}});
            if let Err(error) = core.run_tool(&client, "write", args).await {
                println!("pending write {i} ended: {}", error.code.as_str());
            }
        }));
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    while core.approvals().await.unwrap().len() < PENDING {
        assert!(Instant::now() < deadline, "the approvals did not queue");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    println!("{PENDING} approvals pending");

    // The 2 s / 5 s polls and the pages that load on navigation.
    table.time("status()", 50, || core.status()).await;
    table
        .time("approvals() (100 pending)", 50, || core.approvals())
        .await;
    table
        .time("environments() (300)", 50, || core.environments())
        .await;
    table.time("settings()", 50, || core.settings()).await;
    table.time("mcp_json()", 50, || core.mcp_json()).await;
    table
        .time("mcp_connections()", 50, || core.mcp_connections())
        .await;
    table.time("clients() (50)", 50, || core.clients()).await;
    table
        .time("rules(None) (500)", 20, || core.rules(None))
        .await;
    table
        .time("rules(Some(env)) (500)", 20, || core.rules(Some(&env0)))
        .await;
    table.time("views() (200)", 20, || core.views()).await;
    table
        .time("shell_history()", 20, || core.shell_history())
        .await;
    table
        .time("shell_sessions() (5 MB)", 10, || core.shell_sessions())
        .await;
    let blob = format!("{{\"tabs\":[\"{}\"]}}", "y".repeat(SESSIONS_BYTES));
    table
        .time("shell_sessions_save (5 MB)", 10, || {
            core.shell_sessions_save(&blob)
        })
        .await;
    let mut counter = 0;
    table
        .time("shell_history_add (1 command)", 10, || {
            counter += 1;
            let command = format!("env.search_count('res.partner', [['id','>',{counter}]])");
            let core = core.clone();
            async move { core.shell_history_add(&command, None).await }
        })
        .await;
    table
        .time("context_settings(Some(env))", 20, || {
            core.context_settings(Some(&env0))
        })
        .await;
    table
        .time("header_settings(Some(env))", 20, || {
            core.header_settings(Some(&env0))
        })
        .await;
    table.time("tag_colors()", 20, || core.tag_colors()).await;

    // Activity: pages, filters and a deep cursor over 200k events.
    let activity = |cursor: Option<ActivityCursor>, filter: ActivityFilter| {
        let core = core.clone();
        async move { core.activity(cursor, filter).await.unwrap() }
    };
    table
        .time("activity() first page", 20, || {
            activity(None, Default::default())
        })
        .await;
    let by_env = ActivityFilter {
        environment_id: Some(envs[5].clone()),
        ..Default::default()
    };
    table
        .time(
            "activity() filter environment (1/300 of events)",
            10,
            || activity(None, by_env.clone()),
        )
        .await;
    let rare = ActivityFilter {
        environment_id: Some(envs[ENVIRONMENTS - 1].clone()),
        ..Default::default()
    };
    table
        .time(
            "activity() filter environment (3 events: full scan)",
            5,
            || activity(None, rare.clone()),
        )
        .await;
    let errors = ActivityFilter {
        errors_only: true,
        ..Default::default()
    };
    table
        .time("activity() filter errors_only (~8%)", 10, || {
            activity(None, errors.clone())
        })
        .await;
    let writes = ActivityFilter {
        writes_only: true,
        ..Default::default()
    };
    table
        .time("activity() filter writes_only (~33%)", 10, || {
            activity(None, writes.clone())
        })
        .await;
    let text = ActivityFilter {
        q: Some("sale.order".into()),
        ..Default::default()
    };
    table
        .time("activity() text 'sale.order' (~33%)", 10, || {
            activity(None, text.clone())
        })
        .await;
    let text = ActivityFilter {
        q: Some("Environment 150".into()),
        ..Default::default()
    };
    table
        .time("activity() text matching an environment name", 5, || {
            activity(None, text.clone())
        })
        .await;
    let text = ActivityFilter {
        q: Some("no-such-text".into()),
        ..Default::default()
    };
    table
        .time("activity() text without matches (full scan)", 5, || {
            activity(None, text.clone())
        })
        .await;
    table
        .time("activity() deep page (cursor at 100 000)", 20, || {
            activity(Some(deep.clone()), Default::default())
        })
        .await;
    // The row the user opens: a request that has details.
    let id = "perf-123".to_owned();
    table
        .time("activity_details()", 20, || {
            core.activity_details(id.clone())
        })
        .await;
    // Fresh keys, so the page cache does not hide the cold cost of the last page.
    table
        .time("activity() with `since` (last hour)", 10, || {
            activity(
                None,
                ActivityFilter {
                    since: Some(Utc::now() - chrono::Duration::hours(1)),
                    ..Default::default()
                },
            )
        })
        .await;

    // Single writes: each rewrites the whole configuration blob.
    table
        .time("set_write_mode (small vault write)", 10, || {
            core.set_write_mode(&envs[10], WriteMode::Permanent, None)
        })
        .await;
    let mut i = 0;
    table
        .time("save_rule (new rule, 501+ rules)", 10, || {
            i += 1;
            core.save_rule(rule_draft(i % 3 + 10_000, &envs[2]))
        })
        .await;
    table
        .time("save_settings", 10, || async {
            core.save_settings(core.settings().await.unwrap().settings)
                .await
                .unwrap()
        })
        .await;

    // Policy evaluation and the upstream calls.
    let call = |tool: &'static str, args: Value| {
        let (core, client) = (core.clone(), client.clone());
        async move { core.run_tool(&client, tool, args).await }
    };
    table
        .time("run_tool search_read, env 0, 500 rules", 30, || {
            call(
                "search_read",
                json!({"env":"Environment 000","model":"res.partner","fields":["name"],"limit":5}),
            )
        })
        .await;
    table
        .time("run_tool search_read, env 1, global rules only", 30, || {
            call(
                "search_read",
                json!({"env":"Environment 001","model":"res.partner","fields":["name"],"limit":5}),
            )
        })
        .await;
    table
        .time("check_environment (simulator)", 20, || {
            core.check_environment(&envs[0])
        })
        .await;

    // Contention: does the slow work block the UI's poll?
    table
        .time("approvals() idle", 40, || core.approvals())
        .await;
    // Edit the second rule (a global block) over and over.
    let mut edited = rule_draft(1, "");
    edited.id = Some(core.rules(None).await.unwrap()[1].rule.id.clone());
    contention(
        &mut table,
        &core,
        "10 deep pages",
        &deep,
        10,
        false,
        false,
        &edited,
    )
    .await;
    contention(
        &mut table,
        &core,
        "save_rule loop",
        &deep,
        0,
        true,
        false,
        &edited,
    )
    .await;
    contention(
        &mut table,
        &core,
        "10 deep pages + save_rule",
        &deep,
        10,
        true,
        false,
        &edited,
    )
    .await;
    contention(
        &mut table,
        &core,
        "shell_sessions_save loop",
        &deep,
        0,
        false,
        true,
        &edited,
    )
    .await;
    // Slow text filter: a full scan holds the connection for ~0.5 s.
    let slow = ActivityFilter {
        q: Some("no-such-text".into()),
        ..Default::default()
    };
    let scan = {
        let (core, slow) = (core.clone(), slow.clone());
        tokio::spawn(async move { core.activity(None, slow).await.unwrap() })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    table
        .time(
            "[contention full-scan text filter running] approvals()",
            5,
            || core.approvals(),
        )
        .await;
    table
        .time(
            "[contention full-scan text filter running] set_write_mode",
            1,
            || core.set_write_mode(&envs[11], WriteMode::Permanent, None),
        )
        .await;
    scan.await.unwrap();

    println!("\n| call | n | median ms | max ms |\n|---|---|---|---|");
    for (name, n, median, max) in &table.0 {
        println!("| {name} | {n} | {:.2} | {:.2} |", ms(*median), ms(*max));
    }
    for task in pending {
        task.abort();
    }
}
