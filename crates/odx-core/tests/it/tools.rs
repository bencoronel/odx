//! Client tool integration: validation, grants, policy and approvals.
use crate::support;
use odx_core::{Capability, ClientIdentity, Core, EnvironmentDraft, Protocol, WriteMode};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

struct Fixture {
    core: Arc<Core>,
    sim: support::Simulator,
    a: String,
    _b: String,
    _tmp: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let mut ids = vec![];
    for name in ["A", "B"] {
        let env = core
            .save_environment(EnvironmentDraft {
                name: name.into(),
                url: sim.url.clone(),
                database: "base-a".into(),
                login: "fixture-user".into(),
                protocol: Protocol::LegacyJsonrpc,
                context: json!({"lang": "es_ES"}),
                secret: "fixture-secret".into(),
                credential_provider: None,
            })
            .await
            .unwrap();
        ids.push(env.id);
    }
    Fixture {
        core,
        sim,
        _b: ids.pop().unwrap(),
        a: ids.pop().unwrap(),
        _tmp: tmp,
    }
}

async fn client(f: &Fixture, envs: &[&str], caps: &[Capability]) -> (ClientIdentity, String) {
    let issued = f
        .core
        .create_client(
            &format!("c{}", uuid_like()),
            envs.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            caps.to_vec(),
        )
        .await
        .unwrap();
    let token = issued.token.clone();
    (f.core.authenticate_client(&token).await.unwrap(), token)
}
fn uuid_like() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

#[tokio::test]
async fn reads_respect_grant_validate_before_sending_and_page() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;

    f.core
        .set_environment_tags(&f.a, &["Cliente A".into(), "staging".into()])
        .await
        .unwrap();
    let envs = f.core.run_tool(&reader, "envs", json!({})).await.unwrap();
    assert_eq!(
        envs.data,
        json!([{"name":"A","project":null,"stage":null,"protocol":"legacy_jsonrpc","write_mode":"read_only","context":{"lang":"es_ES"},"tags":["Cliente A","staging"]}])
    );
    assert!(
        !envs.data.to_string().contains("fixture-secret")
            && !envs.data.to_string().contains(&f.sim.url)
    );

    // Unavailable and ungranted environments share an error and make zero calls.
    for env in ["B", "Z"] {
        let err = f
            .core
            .run_tool(
                &reader,
                "search_count",
                json!({"env": env, "model": "res.partner"}),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code.as_str(), "environment_unavailable");
    }
    for bad in [
        json!({"env":"A","model":"res.partner","extra":1}),
        json!({"env":"A","model":"res.partner","limit":null}),
        json!({"env":"A","model":"res.partner","domain":"[]"}),
        json!({"env":"A","model":"res partner"}),
        json!({"env":"A","model":"res.partner","limit":1001}),
    ] {
        let err = f.core.run_tool(&reader, "search", bad).await.unwrap_err();
        assert_eq!(err.code.as_str(), "invalid_arguments");
    }
    assert_eq!(f.sim.counts.queries(), 0);
    assert_eq!(f.sim.counts.logins(), 0);

    let page = f
        .core
        .run_tool(
            &reader,
            "search",
            json!({"env":"A","model":"res.partner","limit":2,"offset":1}),
        )
        .await
        .unwrap();
    assert_eq!(page.data, json!([2, 3]));
    assert_eq!(
        page.meta["page"],
        json!({"limit":2,"offset":1,"returned":2,"has_more":true,"next_offset":3})
    );
    // The first call after unlock counts login calls and bytes.
    assert_eq!(page.meta["upstream_calls"], 2);
    let first_bytes = page.meta["upstream_bytes"].as_u64().unwrap();

    let read = f
        .core
        .run_tool(
            &reader,
            "read",
            json!({"env":"A","model":"res.partner","ids":[1,9]}),
        )
        .await
        .unwrap();
    assert_eq!(read.meta["missing_ids"], json!([9]));
    assert_eq!(read.meta["upstream_calls"], 1);
    let again = f
        .core
        .run_tool(
            &reader,
            "search",
            json!({"env":"A","model":"res.partner","limit":2,"offset":1}),
        )
        .await
        .unwrap();
    assert!(again.meta["upstream_bytes"].as_u64().unwrap() < first_bytes);

    let fields = f
        .core
        .run_tool(
            &reader,
            "fields",
            json!({"env":"A","model":"res.partner","q":"comp"}),
        )
        .await
        .unwrap();
    assert_eq!(fields.data[0]["name"], "company_id");
    assert_eq!(fields.data[0]["relation"], "res.company");

    let names = f
        .core
        .run_tool(
            &reader,
            "name_search",
            json!({"env":"A","model":"res.partner","name":"al","limit":2}),
        )
        .await
        .unwrap();
    assert_eq!(
        names.data,
        json!([{"id":1,"name":"Alpha"},{"id":2,"name":"Alphabet"}])
    );
    assert_eq!(names.meta["warnings"][0]["code"], "refine_query");
    // Normalize known legacy signatures to positional arguments for Odoo 16–19.
    for name in ["args", "domain"] {
        let out = f
            .core
            .run_tool(
                &reader,
                "call",
                json!({"env":"A","model":"res.partner","method":"name_search","args":["al"],"kwargs":{name:[]}}),
            )
            .await
            .unwrap();
        assert_eq!(
            out.data,
            json!([[1, "Alpha"], [2, "Alphabet"], [3, "Alps"]])
        );
    }

    let me = f
        .core
        .run_tool(&reader, "whoami", json!({"env":"A"}))
        .await
        .unwrap();
    assert_eq!(me.data["login"], "fixture-user");
    assert_eq!(me.data["uid"], 11);

    // Merge global < environment < call context, including call kwargs.context.
    let rows = f
        .core
        .run_tool(
            &reader,
            "search_read",
            json!({"env":"A","model":"res.partner","context":{"tz":"UTC"}}),
        )
        .await
        .unwrap();
    assert_eq!(rows.data[0]["context"], json!({"lang":"es_ES","tz":"UTC"}));
    let conflict = f.core.run_tool(&reader, "call", json!({"env":"A","model":"res.partner","method":"search_count","context":{},"kwargs":{"context":{}}})).await.unwrap_err();
    assert_eq!(conflict.code, "invalid_arguments");
    let count = f
        .core
        .run_tool(
            &reader,
            "call",
            json!({"env":"A","model":"res.partner","method":"search_count","args":[[]]}),
        )
        .await
        .unwrap();
    assert_eq!(count.data, 5);
    let private = f
        .core
        .run_tool(
            &reader,
            "call",
            json!({"env":"A","model":"res.partner","method":"_private"}),
        )
        .await
        .unwrap_err();
    assert_eq!(private.code, "invalid_arguments");

    // Identify logical Odoo errors without leaking secrets.
    let remote = f
        .core
        .run_tool(
            &reader,
            "search_count",
            json!({"env":"A","model":"broken.model"}),
        )
        .await
        .unwrap_err();
    assert_eq!(remote.code, "upstream_error");
    assert_eq!(remote.outcome, odx_core::Outcome::Failed);
    assert!(remote.message.contains("broken.model") && !remote.message.contains("fixture-secret"));
}

#[tokio::test]
async fn writes_follow_mode_and_wait_for_human_decisions() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let (writer, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    let write = json!({"env":"A","model":"res.partner","ids":[1],"values":{"name":"Ada"}});

    // Missing capabilities/read-only mode prevent upstream access.
    assert_eq!(
        f.core
            .run_tool(&reader, "write", write.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    assert_eq!(
        f.core
            .run_tool(&writer, "write", write.clone())
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    assert_eq!(f.sim.counts.writes(), 0);

    // Free-write executes without approval; create normalizes to ID lists.
    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    assert_eq!(
        f.core
            .run_tool(&writer, "write", write.clone())
            .await
            .unwrap()
            .data,
        json!(true)
    );
    let created = f
        .core
        .run_tool(
            &writer,
            "create",
            json!({"env":"A","model":"res.partner","values":{"name":"x"}}),
        )
        .await
        .unwrap();
    assert_eq!(created.data, json!([7]));
    assert_eq!(f.sim.counts.writes(), 2);

    // unlink always waits for a human, even in free-write mode, and reports this.
    let mut notices = f.core.approval_notices();
    let core = f.core.clone();
    let w = writer.clone();
    let pending = tokio::spawn(async move {
        core.run_tool(
            &w,
            "unlink",
            json!({"env":"A","model":"res.partner","ids":[1]}),
        )
        .await
    });
    let approval = wait_pending(&f.core).await;
    assert_eq!(approval["method"], "unlink");
    let notice = notices.try_recv().unwrap();
    assert_eq!(
        (notice.method.as_str(), notice.environment_name.as_str()),
        ("unlink", "A")
    );
    assert_eq!(notice.approval_id, approval["id"].as_str().unwrap());
    assert!(approval["client_label"].is_string());
    assert_eq!(f.sim.counts.writes(), 2);
    f.core
        .decide(approval["id"].as_str().unwrap(), true)
        .await
        .unwrap();
    assert_eq!(pending.await.unwrap().unwrap().data, json!(true));
    assert_eq!(f.sim.counts.writes(), 3);

    // call also waits in approval mode; rejection sends nothing.
    f.core
        .set_write_mode(&f.a, WriteMode::Approval, None)
        .await
        .unwrap();
    let core = f.core.clone();
    let w = writer.clone();
    let pending = tokio::spawn(async move {
        core.run_tool(
            &w,
            "call",
            json!({"env":"A","model":"sale.order","method":"action_confirm","args":[[1]]}),
        )
        .await
    });
    let approval = wait_pending(&f.core).await;
    f.core
        .decide(approval["id"].as_str().unwrap(), false)
        .await
        .unwrap();
    let err = pending.await.unwrap().unwrap_err();
    assert_eq!(err.code.as_str(), "approval_rejected");
    assert_eq!(f.sim.counts.writes(), 3);

    // Abandoning approval waits removes requests without dispatch.
    f.core
        .set_write_mode(&f.a, WriteMode::Approval, None)
        .await
        .unwrap();
    let core = f.core.clone();
    let w = writer.clone();
    let write2 = write.clone();
    let pending = tokio::spawn(async move { core.run_tool(&w, "write", write2).await });
    wait_pending(&f.core).await;
    pending.abort();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(f.core.approvals().await.unwrap().is_empty());
    assert_eq!(f.sim.counts.writes(), 3);

    // Revocation during a wait returns approval_revoked and invalidates the token.
    let core = f.core.clone();
    let w = writer.clone();
    let write3 = write.clone();
    let pending = tokio::spawn(async move { core.run_tool(&w, "write", write3).await });
    wait_pending(&f.core).await;
    f.core.revoke_client(&writer.client_id).await.unwrap();
    assert_eq!(pending.await.unwrap().unwrap_err().code, "approval_revoked");
    assert_eq!(
        f.core
            .run_tool(&writer, "envs", json!({}))
            .await
            .unwrap_err()
            .code,
        "unauthenticated"
    );

    // Locking revokes waits and disables all tools.
    let (writer2, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    let core = f.core.clone();
    let w = writer2.clone();
    let pending = tokio::spawn(async move { core.run_tool(&w, "write", write).await });
    wait_pending(&f.core).await;
    f.core.lock().await;
    assert_eq!(pending.await.unwrap().unwrap_err().code, "approval_revoked");
    assert_eq!(
        f.core
            .run_tool(&writer2, "envs", json!({}))
            .await
            .unwrap_err()
            .code,
        "locked"
    );
    assert_eq!(f.sim.counts.writes(), 3);
}

#[tokio::test]
async fn call_in_free_modes_only_queues_known_deletions_and_unlinks() {
    let f = fixture().await;
    let (writer, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    for mode in [WriteMode::Permanent, WriteMode::Temporary] {
        if mode == WriteMode::Temporary {
            f.core
                .set_write_mode(&f.a, WriteMode::Temporary, Some(5))
                .await
                .unwrap();
        } else {
            f.core.set_write_mode(&f.a, mode, None).await.unwrap();
        }
        for arguments in [
            json!({"env":"A","model":"sale.order","method":"action_confirm","args":[[3,5]]}),
            json!({"env":"A","model":"res.partner","method":"write","args":[[3,5],{"name":"x"}]}),
            json!({"env":"A","model":"res.partner","method":"create","args":[{"name":"x"}]}),
        ] {
            tokio::time::timeout(
                Duration::from_secs(2),
                f.core.run_tool(&writer, "call", arguments),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(f.core.approvals().await.unwrap().is_empty());
        }
        let sent = f.sim.counts.writes();
        for arguments in [
            json!({"env":"A","model":"res.partner","method":"unlink","args":[[1]]}),
            json!({"env":"A","model":"res.partner","method":"unlink","kwargs":{"ids":[1]}}),
            json!({"env":"A","model":"res.partner","method":"write","args":[[1],{"tags":[[2,8,0]]}]}),
            json!({"env":"A","model":"res.partner","method":"write","args":[[1]],"kwargs":{"vals":{"tags":[[3,8,0]]}}}),
            json!({"env":"A","model":"res.partner","method":"write","kwargs":{"ids":[1],"vals":{"tags":[[5,0,0]]}}}),
            json!({"env":"A","model":"res.partner","method":"write","args":[[1],{"tags":[[6,0,[3,5]]]}]}),
        ] {
            let core = f.core.clone();
            let writer = writer.clone();
            let pending =
                tokio::spawn(async move { core.run_tool(&writer, "call", arguments).await });
            let approval = wait_pending(&f.core).await;
            assert_eq!(f.sim.counts.writes(), sent);
            f.core
                .decide(approval["id"].as_str().unwrap(), false)
                .await
                .unwrap();
            assert_eq!(
                pending.await.unwrap().unwrap_err().code,
                "approval_rejected"
            );
            assert_eq!(f.sim.counts.writes(), sent);
        }
    }
}

#[tokio::test]
async fn concurrent_reads_share_one_login_and_a_failed_login_is_retried() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    // 30 cold-cache reads: 4 active and 16 queued per environment; excess calls return capacity_exceeded before Odoo.
    f.sim.counts.pause_next_login();
    let calls: Vec<_> = (0..30)
        .map(|_| {
            let (core, reader) = (f.core.clone(), reader.clone());
            tokio::spawn(async move {
                core.run_tool(
                    &reader,
                    "search_count",
                    json!({"env":"A","model":"res.partner"}),
                )
                .await
            })
        })
        .collect();
    f.sim.counts.wait_for_login().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    f.sim.counts.release_login();
    let (mut with_login, mut served) = (0, 0);
    for call in calls {
        match call.await.unwrap() {
            Ok(out) => {
                served += 1;
                with_login += usize::from(out.meta["upstream_calls"] == 2);
            }
            Err(e) => assert_eq!(e.code.as_str(), "capacity_exceeded"),
        }
    }
    assert!(served >= 20, "{served}");
    assert_eq!(f.sim.counts.logins(), 1);
    assert_eq!(with_login, 1, "only the call that logged in counts it");

    // Failed logins remain uncached so later calls can retry.
    f.core.lock().await;
    f.core.unlock("fictional master password").await.unwrap();
    f.sim.counts.fail_next_login();
    let err = f
        .core
        .run_tool(&reader, "whoami", json!({"env":"A"}))
        .await
        .unwrap_err();
    assert_eq!(err.code.as_str(), "upstream_auth");
    let me = f
        .core
        .run_tool(&reader, "whoami", json!({"env":"A"}))
        .await
        .unwrap();
    assert_eq!(me.data["uid"], 11);
    assert_eq!(me.meta["upstream_calls"], 2);
    assert_eq!(f.sim.counts.logins(), 3);
    // whoami uses normal read auditing, including login failures.
    let activity = f
        .core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap();
    let whoami: Vec<_> = activity
        .events
        .iter()
        .filter(|e| e.operation == "read:res.users")
        .map(|e| e.outcome.as_str())
        .collect();
    assert_eq!(whoami, ["succeeded", "failed"]);
}

#[tokio::test]
async fn relational_deletions_get_the_same_code_through_tools_and_call() {
    let f = fixture().await;
    let (writer, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    let code = |name: &'static str, arguments: Value| {
        let (core, writer) = (f.core.clone(), writer.clone());
        async move {
            core.run_tool(&writer, name, arguments)
                .await
                .unwrap_err()
                .code
        }
    };
    let pairs = [
        (
            code("create", json!({"env":"A","model":"res.partner","values":{"tags":[[2,8]]}})).await,
            code("call", json!({"env":"A","model":"res.partner","method":"create","args":[{"tags":[[2,8]]}]})).await,
        ),
        (
            code("write", json!({"env":"A","model":"res.partner","ids":[1,2],"values":{"tags":[[3,8]]}})).await,
            code("call", json!({"env":"A","model":"res.partner","method":"write","args":[[1,2],{"tags":[[3,8]]}]})).await,
        ),
    ];
    for (tool, call) in pairs {
        assert_eq!(tool, call);
        assert_eq!(tool, "invalid_arguments");
    }
    assert_eq!(f.sim.counts.writes(), 0);
    assert!(f.core.approvals().await.unwrap().is_empty());
}

async fn wait_pending(core: &Arc<Core>) -> Value {
    for _ in 0..100 {
        if let Some(p) = core.approvals().await.unwrap().into_iter().next() {
            return serde_json::to_value(p).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("pending approval did not appear");
}

/// Error code from an expected tool failure.
async fn code_of(
    f: &Fixture,
    client: &ClientIdentity,
    tool: &str,
    arguments: Value,
) -> &'static str {
    f.core
        .run_tool(client, tool, arguments)
        .await
        .unwrap_err()
        .code
        .as_str()
}

#[tokio::test]
async fn models_filters_by_q_and_pages_stably() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let models = |q: &str, extra: Value| {
        let mut arguments = json!({"env":"A","q":q});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (core, reader) = (f.core.clone(), reader.clone());
        async move { core.run_tool(&reader, "models", arguments).await.unwrap() }
    };

    // Match model or label; return model/name rows without internal IDs.
    let res = models("res", json!({})).await;
    assert_eq!(
        res.data,
        json!([{"model":"res.company","name":"Companies","transient":false},{"model":"res.partner","name":"Contact","transient":false},{"model":"res.users","name":"Users","transient":false}])
    );
    assert_eq!(
        res.meta["page"],
        json!({"limit":50,"offset":0,"returned":3,"has_more":false})
    );
    assert_eq!(
        models("ORDER", json!({})).await.data,
        json!([{"model":"sale.order","name":"Sales Order","transient":false}])
    );

    // Stable limit+1 pagination with explicit continuation.
    let first = models("", json!({"limit":2})).await;
    assert_eq!(first.data[1]["model"], "res.partner");
    assert_eq!(
        first.meta["page"],
        json!({"limit":2,"offset":0,"returned":2,"has_more":true,"next_offset":2})
    );
    let second = models("", json!({"limit":2,"offset":2})).await;
    assert_eq!(
        second.data,
        json!([{"model":"res.users","name":"Users","transient":false},{"model":"sale.order","name":"Sales Order","transient":false}])
    );
    assert_eq!(second.meta["page"]["has_more"], false);
    let none = models("zzz", json!({})).await;
    assert_eq!(none.data, json!([]));
    assert_eq!(none.meta["page"]["returned"], 0);

    // Require textual q; models rejects model arguments.
    let queries = f.sim.counts.queries();
    for bad in [
        json!({"env":"A"}),
        json!({"env":"A","q":1}),
        json!({"env":"A","q":"res","model":"res.partner"}),
        json!({"env":"A","q":"res","limit":0}),
        json!({"env":"A","q":"res","offset":-1}),
    ] {
        assert_eq!(
            code_of(&f, &reader, "models", bad).await,
            "invalid_arguments"
        );
    }
    assert_eq!(
        code_of(&f, &reader, "models", json!({"env":"B","q":"res"})).await,
        "environment_unavailable"
    );
    assert_eq!(f.sim.counts.queries(), queries, "nothing reaches Odoo");

    // ir.model read denial returns an explicit error instead of an empty list.
    f.sim
        .counts
        .fail_next_execute("You are not allowed to access 'Models' (ir.model) records.");
    let err = f
        .core
        .run_tool(&reader, "models", json!({"env":"A","q":"res"}))
        .await
        .unwrap_err();
    assert_eq!(
        (err.code.as_str(), err.outcome),
        ("upstream_error", odx_core::Outcome::Failed)
    );
    assert!(err.message.contains("ir.model"));
}

#[tokio::test]
async fn read_metadata_and_whoami_report_their_own_errors() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let queries = f.sim.counts.queries();

    // read requires 1–1000 unique positive IDs and explicit nonempty unique fields.
    let too_many: Vec<u32> = (1..=1001).collect();
    for bad in [
        json!({"env":"A","model":"res.partner"}),
        json!({"env":"A","model":"res.partner","ids":[]}),
        json!({"env":"A","model":"res.partner","ids":[0]}),
        json!({"env":"A","model":"res.partner","ids":[-1]}),
        json!({"env":"A","model":"res.partner","ids":[1,1]}),
        json!({"env":"A","model":"res.partner","ids":[1.5]}),
        json!({"env":"A","model":"res.partner","ids":["1"]}),
        json!({"env":"A","model":"res.partner","ids":[9007199254740992u64]}),
        json!({"env":"A","model":"res.partner","ids":too_many}),
        json!({"env":"A","model":"res.partner","ids":[1],"fields":[]}),
        json!({"env":"A","model":"res.partner","ids":[1],"fields":["name","name"]}),
        json!({"env":"A","model":"res.partner","ids":[1],"limit":1}),
    ] {
        assert_eq!(code_of(&f, &reader, "read", bad).await, "invalid_arguments");
    }
    // fields requires textual q and page sizes 1–1000.
    for bad in [
        json!({"env":"A"}),
        json!({"env":"A","model":"res.partner","q":1}),
        json!({"env":"A","model":"res.partner","limit":0}),
        json!({"env":"A","model":"res.partner","fields":["name"]}),
    ] {
        assert_eq!(
            code_of(&f, &reader, "fields", bad).await,
            "invalid_arguments"
        );
    }
    // name_search requires textual name and offers no offset.
    for bad in [
        json!({"env":"A","model":"res.partner"}),
        json!({"env":"A","model":"res.partner","name":1}),
        json!({"env":"A","model":"res.partner","name":"al","offset":1}),
        json!({"env":"A","model":"res.partner","name":"al","domain":[["name"]]}),
    ] {
        assert_eq!(
            code_of(&f, &reader, "name_search", bad).await,
            "invalid_arguments"
        );
    }
    // whoami rejects model arguments and non-object context.
    for bad in [
        json!({}),
        json!({"env":"A","model":"res.users"}),
        json!({"env":"A","context":"lang=es"}),
    ] {
        assert_eq!(
            code_of(&f, &reader, "whoami", bad).await,
            "invalid_arguments"
        );
    }
    for tool in ["read", "fields", "name_search", "whoami"] {
        let arguments = json!({"env":"B","model":"res.partner","ids":[1],"name":"al"});
        let mut arguments = arguments.as_object().unwrap().clone();
        match tool {
            "whoami" => arguments.retain(|k, _| k == "env"),
            "fields" => arguments.retain(|k, _| k == "env" || k == "model"),
            "read" => {
                arguments.remove("name");
            }
            _ => {
                arguments.remove("ids");
            }
        }
        assert_eq!(
            code_of(&f, &reader, tool, Value::Object(arguments)).await,
            "environment_unavailable",
            "{tool}"
        );
    }
    assert_eq!(
        f.sim.counts.queries(),
        queries,
        "validation errors do not reach Odoo"
    );

    // Flag every missing read ID; empty results cannot imply complete success.
    let missing = f
        .core
        .run_tool(
            &reader,
            "read",
            json!({"env":"A","model":"res.partner","ids":[8,9]}),
        )
        .await
        .unwrap();
    assert_eq!(missing.data, json!([]));
    assert_eq!(missing.meta["missing_ids"], json!([8, 9]));

    // Empty fields q is equivalent to omission; page stably by name.
    let all = f
        .core
        .run_tool(
            &reader,
            "fields",
            json!({"env":"A","model":"res.partner","q":"","limit":2}),
        )
        .await
        .unwrap();
    let names: Vec<_> = all
        .data
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].clone())
        .collect();
    assert_eq!(names, [json!("company_id"), json!("email")]);
    assert_eq!(
        all.meta["page"],
        json!({"limit":2,"offset":0,"returned":2,"has_more":true,"next_offset":2})
    );
    let rest = f
        .core
        .run_tool(
            &reader,
            "fields",
            json!({"env":"A","model":"res.partner","offset":2}),
        )
        .await
        .unwrap();
    assert_eq!(rest.data[0]["name"], "name");
    assert_eq!(rest.data[0]["stored"], true);
    assert_eq!(rest.meta["page"]["has_more"], false);

    // Identify missing models/access denial without leaking secrets.
    let broken = f
        .core
        .run_tool(&reader, "fields", json!({"env":"A","model":"broken.model"}))
        .await
        .unwrap_err();
    assert_eq!(
        (broken.code.as_str(), broken.outcome),
        ("upstream_error", odx_core::Outcome::Failed)
    );
    assert!(broken.message.contains("broken.model"));
    for (tool, arguments) in [
        ("read", json!({"env":"A","model":"res.partner","ids":[1]})),
        (
            "name_search",
            json!({"env":"A","model":"res.partner","name":"al"}),
        ),
        ("whoami", json!({"env":"A"})),
    ] {
        f.sim
            .counts
            .fail_next_execute("Access Denied by ACLs for operation: read");
        let err = f.core.run_tool(&reader, tool, arguments).await.unwrap_err();
        assert_eq!(
            (err.code.as_str(), err.outcome),
            ("upstream_error", odx_core::Outcome::Failed),
            "{tool}"
        );
        assert!(err.message.contains("Access Denied") && !err.message.contains("fixture-secret"));
    }
}

#[tokio::test]
async fn create_validates_values_before_policy_and_sending() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let (writer, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    let one = json!({"env":"A","model":"res.partner","values":{"name":"x"}});

    // Read-only/missing capabilities return forbidden without dispatch.
    assert_eq!(
        code_of(&f, &writer, "create", one.clone()).await,
        "forbidden"
    );
    assert_eq!(
        code_of(&f, &reader, "create", one.clone()).await,
        "forbidden"
    );

    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    let batch: Vec<Value> = (0..1001).map(|i| json!({"name": i})).collect();
    for bad in [
        json!({"env":"A","model":"res.partner"}),
        json!({"env":"A","model":"res.partner","values":{}}),
        json!({"env":"A","model":"res.partner","values":[]}),
        json!({"env":"A","model":"res.partner","values":[{}]}),
        json!({"env":"A","model":"res.partner","values":[{"name":"x"},"y"]}),
        json!({"env":"A","model":"res.partner","values":"name=x"}),
        json!({"env":"A","model":"res.partner","values":batch}),
        json!({"env":"A","model":"res.partner","values":{"name":"x"},"ids":[1]}),
        json!({"env":"A","values":{"name":"x"}}),
    ] {
        assert_eq!(
            code_of(&f, &writer, "create", bad).await,
            "invalid_arguments"
        );
    }
    assert_eq!(
        code_of(
            &f,
            &writer,
            "create",
            json!({"env":"B","model":"res.partner","values":{"name":"x"}})
        )
        .await,
        "environment_unavailable"
    );
    assert_eq!(f.sim.counts.writes(), 0);
    assert!(f.core.approvals().await.unwrap().is_empty());

    // Homogeneous batch returns IDs in upstream order.
    let created = f
        .core
        .run_tool(
            &writer,
            "create",
            json!({"env":"A","model":"res.partner","values":[{"name":"a"},{"name":"b"}]}),
        )
        .await
        .unwrap();
    assert_eq!(created.data, json!([7, 8]));
    assert_eq!(f.sim.counts.writes(), 1);
}

#[tokio::test]
async fn compact_output_truncates_long_text_by_default_and_json_keeps_types() {
    use odx_core::output::{MAX_OUTPUT, fit};
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let read = |extra: Value| {
        let mut arguments = json!({"env":"A","model":"x.types"});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (core, reader) = (f.core.clone(), reader.clone());
        async move { core.run_tool(&reader, "search_read", arguments).await }
    };
    let long = "ñ€😀".repeat(100);

    // Default trunc=200 preserves 200 whole characters and a marker; numbers stay intact.
    let out = read(json!({})).await.unwrap();
    assert_eq!(out.trunc, 200);
    let (_, rendered) = fit(out).unwrap();
    let row: Vec<&str> = rendered.text.lines().nth(1).unwrap().split('\t').collect();
    let header: Vec<&str> = rendered.text.lines().next().unwrap().split('\t').collect();
    let cell = |name: &str| row[header.iter().position(|h| *h == name).unwrap()];
    let expected: String = long.chars().take(200).chain(['…']).collect();
    assert_eq!(cell("name"), expected);
    assert_eq!(cell("flag"), "false");
    assert_eq!(cell("zero"), "0");
    assert_eq!(cell("empty"), "");
    assert_eq!(cell("none"), "null");
    assert_eq!(cell("big"), u64::MAX.to_string());
    assert_eq!(cell("float"), json!(1.5e300).to_string());
    assert_eq!(cell("nested"), r#"{"a":[1,{"b":"ç"}]}"#);
    assert!(rendered.text.len() <= MAX_OUTPUT);

    // trunc=0 preserves full text.
    let (_, full) = fit(read(json!({"trunc":0})).await.unwrap()).unwrap();
    assert!(full.text.contains(&long));

    // JSON preserves values/types even with default truncation settings.
    let (json_out, rendered) = fit(read(json!({"format":"json"})).await.unwrap()).unwrap();
    assert!(json_out.meta.get("truncated").is_none());
    let parsed: Value = serde_json::from_str(&rendered.text).unwrap();
    assert_eq!(parsed, rendered.structured.unwrap());
    let row = &parsed["data"][0];
    assert_eq!(row["name"], json!(long));
    assert_eq!(
        (&row["flag"], &row["zero"], &row["empty"], &row["none"]),
        (&json!(false), &json!(0), &json!(""), &Value::Null)
    );
    assert_eq!(row["big"], json!(u64::MAX));
    assert_eq!(row["float"], json!(1.5e300));
    assert_eq!(row["m2o"], json!([1, "Main"]));

    // Explicitly fail unserializable Odoo fields and non-JSON values.
    let err = f
        .core
        .run_tool(
            &reader,
            "search_read",
            json!({"env":"A","model":"x.unserializable"}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        (err.code.as_str(), err.outcome),
        ("upstream_error", odx_core::Outcome::Failed)
    );
    assert!(err.message.contains("not JSON serializable"));
    let err = f
        .core
        .run_tool(&reader, "search_read", json!({"env":"A","model":"x.nan"}))
        .await
        .unwrap_err();
    assert_eq!(err.outcome, odx_core::Outcome::Failed);
    assert_eq!(err.code.as_str(), "upstream_network");
    assert!(err.message.contains("invalid"));
}

#[tokio::test]
async fn every_published_tool_is_routed_and_enforces_its_access() {
    let f = fixture().await;
    let (all, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    // A grant needs at least one capability, so each single-capability client stands for "lacks the other".
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let (writer, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    let write_only = [
        "approval_status",
        "batch_write",
        "copy_changes",
        "create",
        "dashboard_delete",
        "dashboard_patch_widget",
        "plugin_delete",
        "theme_delete",
        "unlink",
        "upload",
        "write",
    ];
    let forbidden = |r: &Result<odx_core::ToolOutput, odx_core::ToolError>| matches!(r, Err(e) if e.code == "forbidden");
    for def in odx_core::tool_definitions() {
        let routed = tokio::time::timeout(
            Duration::from_secs(5),
            f.core.run_tool(&all, def.name, json!({})),
        )
        .await
        .expect(def.name);
        assert!(
            !matches!(&routed, Err(e) if e.message.starts_with("unknown tool")),
            "{}",
            def.name
        );
        // envs and guide (Access::Any) and call (read or write) never require one specific grant.
        let any = ["envs", "guide", "call"].contains(&def.name);
        let by_reader = f.core.run_tool(&reader, def.name, json!({})).await;
        let by_writer = f.core.run_tool(&writer, def.name, json!({})).await;
        assert_eq!(
            forbidden(&by_reader),
            write_only.contains(&def.name),
            "{}",
            def.name
        );
        assert_eq!(
            forbidden(&by_writer),
            !any && !write_only.contains(&def.name),
            "{}",
            def.name
        );
    }
}

#[tokio::test]
async fn credential_methods_are_forbidden_in_every_mode_without_approval() {
    let f = fixture().await;
    let (both, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    let attempts = [
        (
            "call",
            json!({"env":"A","model":"res.users.apikeys","method":"generate",
                   "args":[],"kwargs":{"key":"k","scope":null,"name":"n","expiration_date":"2030-01-01"}}),
        ),
        (
            "call",
            json!({"env":"A","model":"res.users.apikeys.description","method":"make_key","args":[[1]]}),
        ),
        (
            "call",
            json!({"env":"A","model":"res.users","method":"api_key_wizard","args":[[2]]}),
        ),
        (
            "call",
            json!({"env":"A","model":"res.users.apikeys.show","method":"read","args":[[1],["key"]]}),
        ),
        (
            "create",
            json!({"env":"A","model":"res.users.apikeys.description","values":{"name":"n"}}),
        ),
        (
            "search_read",
            json!({"env":"A","model":"res.users.apikeys.show","fields":["key"]}),
        ),
    ];
    let modes = [
        WriteMode::ReadOnly,
        WriteMode::Approval,
        WriteMode::Temporary,
        WriteMode::Permanent,
    ];
    for mode in modes {
        if mode == WriteMode::Temporary {
            f.core
                .set_write_mode(&f.a, WriteMode::Temporary, Some(5))
                .await
                .unwrap();
        } else {
            f.core.set_write_mode(&f.a, mode, None).await.unwrap();
        }
        for (tool, arguments) in &attempts {
            let err = tokio::time::timeout(
                Duration::from_secs(5),
                f.core.run_tool(&both, tool, arguments.clone()),
            )
            .await
            .expect("reject without awaiting approval")
            .unwrap_err();
            assert_eq!(
                (err.code.as_str(), err.outcome),
                ("forbidden", odx_core::Outcome::NotSent),
                "{tool} {arguments}"
            );
            assert!(err.message.contains("API keys"), "{}", err.message);
        }
        assert!(f.core.approvals().await.unwrap().is_empty());
    }
    assert_eq!(f.sim.counts.queries(), 0);
    assert_eq!(f.sim.counts.writes(), 0);
    assert_eq!(f.sim.counts.logins(), 0);
    let activity = f
        .core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap();
    let denied = activity
        .events
        .iter()
        .filter(|e| e.outcome == "denied")
        .count();
    assert_eq!(denied, attempts.len() * modes.len());
}

#[tokio::test]
async fn x2many_shorthand_clear_or_set_needs_approval_even_in_free_write_mode() {
    let f = fixture().await;
    let (writer, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    // A plain false on a scalar field is an ordinary write.
    f.core
        .run_tool(
            &writer,
            "write",
            json!({"env":"A","model":"res.partner","ids":[1],"values":{"name":false}}),
        )
        .await
        .unwrap();
    assert_eq!(f.sim.counts.writes(), 1);
    assert!(f.core.approvals().await.unwrap().is_empty());
    // Odoo reads false as Command.clear() and [3] as Command.set([3]) on a many2many.
    // Odoo only checks that the first item is not a list: [3.0] and ["3"] are Command.set too.
    // Shorthand inside an update command clears the comodel's x2many as well.
    for values in [
        json!({"tag_ids": false}),
        json!({"tag_ids": [3]}),
        json!({"tag_ids": [3.0]}),
        json!({"tag_ids": ["3"]}),
        json!({"tag_ids": [[1, 5, {"tag_ids": false}]]}),
        json!({"tag_ids": [[2, 12]]}),
    ] {
        let core = f.core.clone();
        let w = writer.clone();
        let pending = tokio::spawn(async move {
            core.run_tool(
                &w,
                "write",
                json!({"env":"A","model":"res.partner","ids":[1],"values":values}),
            )
            .await
        });
        let approval = wait_pending(&f.core).await;
        assert_eq!(approval["method"], "write");
        // The app warns about a delete although the method is a write.
        assert_eq!(approval["effect"], "delete");
        f.core
            .decide(approval["id"].as_str().unwrap(), false)
            .await
            .unwrap();
        assert_eq!(
            pending.await.unwrap().unwrap_err().code,
            "approval_rejected"
        );
    }
    assert_eq!(f.sim.counts.writes(), 1);
    // A new child's x2many shorthand removes nothing: an ordinary write, on any number of records.
    f.core
        .run_tool(
            &writer,
            "write",
            json!({"env":"A","model":"res.partner","ids":[1,2],"values":{"tag_ids":[[0, 0, {"tag_ids": [3]}]]}}),
        )
        .await
        .unwrap();
    assert_eq!(f.sim.counts.writes(), 2);
    // Shorthand on several records is refused like an explicit relational delete.
    let error = f
        .core
        .run_tool(
            &writer,
            "write",
            json!({"env":"A","model":"res.partner","ids":[1,2],"values":{"tag_ids":false}}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "invalid_arguments");
}

#[tokio::test]
async fn relational_deletes_in_the_call_context_are_refused() {
    let f = fixture().await;
    let (writer, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    // Odoo's default_get would apply this DELETE to the partner being created.
    for (tool, arguments) in [
        (
            "create",
            json!({"env":"A","model":"res.partner","values":{"name":"x"},"context":{"default_child_ids":[[2, 42]]}}),
        ),
        (
            "call",
            json!({"env":"A","model":"res.partner","method":"name_create","args":["x"],"kwargs":{"context":{"default_child_ids":[[5, 0, 0]]}}}),
        ),
    ] {
        let error = f.core.run_tool(&writer, tool, arguments).await.unwrap_err();
        assert_eq!(error.code.as_str(), "invalid_arguments", "{tool}");
    }
    assert_eq!(f.sim.counts.writes(), 0);
    assert!(f.core.approvals().await.unwrap().is_empty());
}

#[tokio::test]
async fn relational_paths_are_read_per_hop_and_keyed_by_their_path() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let out = f
        .core
        .run_tool(
            &reader,
            "search_read",
            json!({"env":"A","model":"nest.order","format":"json","fields":[
                "name","partner_id.country_id.code","partner_id.name","line_ids.qty","line_ids.partner_id.name"]}),
        )
        .await
        .unwrap();
    assert_eq!(
        out.data,
        json!([
            {"id":1,"name":"S1","partner_id.country_id.code":"ES","partner_id.name":"Acme",
             "line_ids.qty":[2,5],"line_ids.partner_id.name":["Acme",null]},
            {"id":2,"name":"S2","partner_id.country_id.code":null,"partner_id.name":null,
             "line_ids.qty":[],"line_ids.partner_id.name":[]},
        ])
    );
    // The last page knows the total without a search_count.
    assert_eq!(out.meta["page"]["total"], 2);
    let calls = f.sim.counts.calls();
    assert!(!calls.iter().any(|call| call[4] == "search_count"));
    // One read per related model and hop, never one per row.
    for (model, reads) in [("nest.partner", 2), ("nest.country", 1), ("nest.line", 1)] {
        let count = calls
            .iter()
            .filter(|call| call[3] == model && call[4] == "search_read")
            .count();
        assert_eq!(count, reads, "{model}");
    }

    // A requested head stays in the row; read resolves paths too.
    let out = f
        .core
        .run_tool(
            &reader,
            "read",
            json!({"env":"A","model":"nest.line","ids":[100],"format":"json","fields":["partner_id","partner_id.name"]}),
        )
        .await
        .unwrap();
    assert_eq!(
        out.data,
        json!([{"id":100,"partner_id":[10,"Acme"],"partner_id.name":"Acme"}])
    );

    let before = f.sim.counts.calls().len();
    for fields in [json!(["a.b.c.d.e"]), json!(["partner_id..name"])] {
        let error = f
            .core
            .run_tool(
                &reader,
                "search_read",
                json!({"env":"A","model":"nest.order","fields":fields}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code.as_str(), "invalid_arguments");
    }
    assert_eq!(
        f.sim.counts.calls().len(),
        before,
        "rejected before sending"
    );
    let error = f
        .core
        .run_tool(
            &reader,
            "search_read",
            json!({"env":"A","model":"nest.order","fields":["name.code"]}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "invalid_arguments");
}

#[tokio::test]
async fn totals_all_pages_and_date_placeholders() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let page = |arguments: Value| {
        let core = f.core.clone();
        let reader = reader.clone();
        async move { core.run_tool(&reader, "search_read", arguments).await }
    };
    let out = page(json!({"env":"A","model":"pages.many","limit":10}))
        .await
        .unwrap();
    assert_eq!(out.meta["page"]["has_more"], true);
    assert!(
        out.meta["page"].get("total").is_none(),
        "no extra call unless asked"
    );
    let out = page(json!({"env":"A","model":"pages.many","limit":10,"count":true}))
        .await
        .unwrap();
    assert_eq!(out.meta["page"]["total"], 2500);
    assert!(odx_core::output::render(&out).text.contains("total=2500"));
    let out = page(json!({"env":"A","model":"pages.many","limit":1000,"offset":2000}))
        .await
        .unwrap();
    assert_eq!(out.meta["page"]["total"], 2500);

    for arguments in [
        json!({"env":"A","model":"pages.many","all_pages":true}),
        json!({"env":"A","model":"pages.many","all_pages":true,"to_file":true,"limit":5}),
    ] {
        assert_eq!(page(arguments).await.unwrap_err().code, "invalid_arguments");
    }
    let out = page(json!({"env":"A","model":"pages.many","all_pages":true,"to_file":true}))
        .await
        .unwrap();
    assert_eq!(out.data["rows"], 2500);
    assert_eq!(out.meta["page"]["has_more"], false);
    assert_eq!(out.meta["page"]["total"], 2500);
    let file = std::fs::read_to_string(out.data["path"].as_str().unwrap()).unwrap();
    assert_eq!(file.lines().count(), 2501, "header plus every row");
    assert!(file.ends_with("2500\trow-2500\n"));
    // In id order every page after the first continues after the last id, at offset 0.
    let pages: Vec<Value> = f
        .sim
        .counts
        .calls()
        .into_iter()
        .filter(|call| call[3] == "pages.many" && call[4] == "search_read")
        .rev()
        .take(3)
        .collect();
    assert_eq!(pages[0][6]["domain"], json!([["id", ">", 2000]]));
    assert_eq!(pages[0][6]["offset"], 0);
    assert_eq!(pages[2][6]["domain"], json!([]));

    page(json!({"env":"A","model":"res.partner","domain":[["create_date",">=","{{days_ago:0}}"],["name","=","{{unknown}}"]]}))
        .await
        .unwrap();
    let sent = f.sim.counts.calls().last().unwrap()[6]["domain"].clone();
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    assert_eq!(
        sent,
        json!([["create_date", ">=", today], ["name", "=", "{{unknown}}"]])
    );
}

#[tokio::test]
async fn unreadable_relations_become_null_with_warnings_and_xmlids_are_added() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let out = f
        .core
        .run_tool(
            &reader,
            "search_read",
            json!({"env":"A","model":"nest.order","format":"json","xmlid":true,
                   "fields":["name","hidden_id.name","denied_id.name"]}),
        )
        .await
        .unwrap();
    assert_eq!(out.data[0]["hidden_id.name"], Value::Null);
    assert_eq!(out.data[0]["denied_id.name"], Value::Null);
    assert_eq!(
        out.data[0]["xmlid"], "base.order_one",
        "the oldest XML ID wins"
    );
    assert_eq!(out.data[1]["xmlid"], Value::Null);
    let warnings = out.meta["warnings"].to_string();
    assert!(
        warnings.contains("1 nest.hidden records not visible"),
        "{warnings}"
    );
    assert!(warnings.contains("nest.denied not readable"), "{warnings}");

    // Field metadata is reused: a second call asks fields_get nothing it already knows.
    let metadata = |f: &Fixture| {
        f.sim
            .counts
            .calls()
            .iter()
            .filter(|call| call[4] == "fields_get" && call[3] == "nest.order")
            .count()
    };
    let before = metadata(&f);
    f.core
        .run_tool(
            &reader,
            "search_read",
            json!({"env":"A","model":"nest.order","fields":["hidden_id.name"]}),
        )
        .await
        .unwrap();
    assert_eq!(metadata(&f), before);
}

#[tokio::test]
async fn odoo_errors_reach_clients_with_their_exception() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    f.sim
        .counts
        .fail_next_execute("Invalid field 'no_existe' on model 'res.partner'");
    let error = f
        .core
        .run_tool(
            &reader,
            "search_read",
            json!({"env":"A","model":"res.partner","fields":["no_existe"]}),
        )
        .await
        .unwrap_err();
    let envelope = error.envelope("r")["error"].clone();
    assert_eq!(
        envelope["details"]["exception"],
        "odoo.exceptions.AccessError"
    );
    assert_eq!(envelope["details"]["kind"], "access");
    assert_eq!(
        envelope["details"]["message"],
        "Invalid field 'no_existe' on model 'res.partner'"
    );
    assert_eq!(envelope["retryable"], false);
}

#[tokio::test]
async fn dry_run_previews_detached_writes_wait_and_read_back_returns_records() {
    let f = fixture().await;
    let (writer, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    f.core
        .set_write_mode(&f.a, WriteMode::Approval, None)
        .await
        .unwrap();
    let preview = f
        .core
        .run_tool(
            &writer,
            "write",
            json!({"env":"A","model":"res.partner","ids":[1,9],"values":{"display_name":"record-1","name":"Nuevo"},
                   "dry_run":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert_eq!(preview.data["authorization"], "approval");
    assert_eq!(preview.data["missing_ids"], json!([9]));
    assert_eq!(
        preview.data["records"][0]["changes"],
        json!({"name": {"old": null, "new": "Nuevo"}}),
        "unchanged display_name is left out"
    );
    assert!(f.core.approvals().await.unwrap().is_empty());
    assert_eq!(f.sim.counts.writes(), 0);
    assert_eq!(
        f.core
            .run_tool(&writer, "call", json!({"env":"A","model":"res.partner","method":"action_confirm","args":[[1]],"dry_run":true}))
            .await
            .unwrap_err()
            .code,
        "invalid_arguments"
    );

    let pending = f
        .core
        .run_tool(
            &writer,
            "write",
            json!({"env":"A","model":"res.partner","ids":[1],"values":{"name":"Nuevo"},"wait_approval":false}),
        )
        .await
        .unwrap();
    assert_eq!(pending.data["status"], "pending");
    let id = pending.data["approval_id"].as_str().unwrap().to_owned();
    let status = |ids: Value| {
        let core = f.core.clone();
        let writer = writer.clone();
        async move {
            core.run_tool(&writer, "approval_status", json!({"ids": ids}))
                .await
                .unwrap()
                .data
        }
    };
    assert_eq!(status(json!([id])).await[0]["status"], "pending");
    // Nothing cancels it once the call returned; the human decides later.
    let waiting = tokio::spawn({
        let (core, writer, id) = (f.core.clone(), writer.clone(), id.clone());
        async move {
            core.run_tool(
                &writer,
                "approval_status",
                json!({"ids":[id],"wait_seconds":5}),
            )
            .await
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    f.core.decide(&id, true).await.unwrap();
    let decided = std::time::Instant::now();
    let done = waiting.await.unwrap().unwrap().data;
    assert!(
        decided.elapsed() < Duration::from_millis(600),
        "the outcome wakes the wait instead of its next poll"
    );
    assert_eq!(done[0]["status"], "executed");
    assert_eq!(done[0]["result"], true);
    assert_eq!(f.sim.counts.writes(), 1);
    // Another client sees nothing of it.
    let (other, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    let foreign = f
        .core
        .run_tool(&other, "approval_status", json!({"ids":[id]}))
        .await
        .unwrap()
        .data;
    assert_eq!(foreign[0]["status"], "unknown");

    let rejected = f
        .core
        .run_tool(
            &writer,
            "write",
            json!({"env":"A","model":"res.partner","ids":[1],"values":{"name":"No"},"wait_approval":false}),
        )
        .await
        .unwrap();
    let id = rejected.data["approval_id"].as_str().unwrap().to_owned();
    f.core.reject(&id, Some("no".into())).await.unwrap();
    let done = f
        .core
        .run_tool(
            &writer,
            "approval_status",
            json!({"ids":[id],"wait_seconds":5}),
        )
        .await
        .unwrap()
        .data;
    assert_eq!(done[0]["status"], "rejected");
    assert_eq!(done[0]["error"]["code"], "approval_rejected");

    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    let back = f
        .core
        .run_tool(
            &writer,
            "write",
            json!({"env":"A","model":"res.partner","ids":[1],"values":{"name":"Nuevo"},"read_back":true,"format":"json"}),
        )
        .await
        .unwrap();
    assert_eq!(back.meta["result"], true);
    assert_eq!(back.data[0]["id"], 1);
    assert_eq!(back.data[0]["display_name"], "record-1");
}

/// Block or field rule as the desktop saves it: global, for reads, on one model.
fn read_rule(model: &str, fields: Option<&[&str]>) -> odx_core::RuleDraft {
    serde_json::from_value(json!({"environment_id":"", "model":model, "method":"all",
        "kind": if fields.is_some() { "fields" } else { "method" }, "action":"block",
        "scope":{"kind":"global"}, "operations":["read"], "model_selector":{"kind":"exact","value":model},
        "fields":fields, "context":{}, "max_records":0}))
    .unwrap()
}

#[tokio::test]
async fn paths_read_back_and_onchange_respect_block_and_field_rules() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let (writer, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    f.core
        .save_rule(read_rule("nest.partner", Some(&["name"])))
        .await
        .unwrap();
    f.core
        .save_rule(read_rule("nest.country", None))
        .await
        .unwrap();
    f.core
        .save_rule(read_rule("res.partner", Some(&["name"])))
        .await
        .unwrap();
    f.core
        .save_rule(read_rule("sale.order", Some(&["note"])))
        .await
        .unwrap();
    let run = |client: &ClientIdentity, tool: &'static str, args: Value| {
        let core = f.core.clone();
        let client = client.clone();
        async move { core.run_tool(&client, tool, args).await }
    };
    // A protected field of a related model is redacted in the path, like in a direct read.
    let protected = run(
        &reader,
        "search_read",
        json!({"env":"A","model":"nest.order","format":"json","fields":["partner_id.name"]}),
    )
    .await
    .unwrap();
    assert_eq!(protected.data[0]["partner_id.name"], "[REDACTED]");
    // A blocked related model refuses the whole read.
    let blocked = run(&reader, "search_read",
        json!({"env":"A","model":"nest.order","format":"json","fields":["partner_id.country_id.code"]})).await.unwrap_err();
    assert_eq!(blocked.code, "forbidden");
    // read_back is a read: the written but protected field comes back redacted.
    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    let back = run(&writer, "write",
        json!({"env":"A","model":"res.partner","ids":[1],"values":{"name":"Nuevo"},"read_back":true,"format":"json"})).await.unwrap();
    assert_eq!(back.data[0]["name"], "[REDACTED]");
    // onchange values cannot be filtered: refused under field protection.
    let onchange = run(&reader, "onchange",
        json!({"env":"A","model":"sale.order","values":{"partner_id":7},"changed":["partner_id"],"fields":["note"]})).await.unwrap_err();
    assert_eq!(onchange.code, "forbidden");
}

#[tokio::test]
async fn saved_views_resolve_relational_paths() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    f.core
        .run_tool(
            &reader,
            "view_save",
            json!({"name":"Pedidos","model":"nest.order","fields":["name","partner_id.country_id.code"]}),
        )
        .await
        .unwrap();
    let out = f
        .core
        .run_tool(
            &reader,
            "view_run",
            json!({"view":"Pedidos","env":"A","format":"json"}),
        )
        .await
        .unwrap();
    let rows = out.data.clone();
    assert_eq!(rows[0]["partner_id.country_id.code"], "ES", "{out:?}");
    assert_eq!(rows[1]["partner_id.country_id.code"], Value::Null);
    assert!(
        rows[0].get("partner_id").is_none(),
        "helper fields are dropped"
    );
}

#[tokio::test]
async fn onchange_runs_as_a_read_with_the_signature_of_the_odoo_version() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let out = f
        .core
        .run_tool(
            &reader,
            "onchange",
            json!({"env":"A","model":"sale.order","values":{"partner_id":7},"changed":["partner_id"],
                   "fields":["pricelist_id"],"format":"json"}),
        )
        .await
        .unwrap();
    assert_eq!(out.data["value"]["pricelist_id"]["display_name"], "Public");
    let filled = f
        .core
        .run_tool(
            &reader,
            "onchange",
            json!({"env":"A","model":"sale.order","values":{"partner_id":7,"note":"x"},"changed":["partner_id"],
                   "fields":["pricelist_id","payment_term_id","note"],"format":"json"}),
        )
        .await
        .unwrap();
    assert_eq!(
        filled.data["value"]["payment_term_id"], false,
        "left alone and never given: empty"
    );
    assert_eq!(
        filled.data["value"]["note"], "x",
        "left alone: keeps the given value"
    );
    assert_eq!(filled.meta["unchanged"], json!(["payment_term_id", "note"]));
    assert_eq!(out.meta["odoo_version"], 17);
    assert_eq!(
        out.data["asked"],
        json!({"values":{"partner_id":7},"field_names":["partner_id"],
               "fields_spec":{"pricelist_id":{},"partner_id":{}}})
    );
    assert_eq!(out.data["ids"], json!([]), "a new record");
    assert_eq!(f.sim.counts.writes(), 0);
    let defaults = f
        .core
        .run_tool(
            &reader,
            "onchange",
            json!({"env":"A","model":"sale.order","changed":[],"fields":["date_order"],"format":"json"}),
        )
        .await
        .unwrap();
    assert_eq!(defaults.data["asked"]["field_names"], json!([]));
    let error = f
        .core
        .run_tool(&reader, "onchange", json!({"env":"A","model":"sale.order"}))
        .await
        .unwrap_err();
    assert_eq!(error.code.as_str(), "invalid_arguments");
}

#[tokio::test]
async fn dashboard_tools_hide_and_refuse_ungranted_environments() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let pinned = json!({"id": "t", "title": "Orders", "environment_id": f._b,
                        "spec": {"kind": "table", "model": "nest.order", "fields": ["name"]}});
    let saved = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Ops".into(),
            description: String::new(),
            tags: vec![],
            widgets: vec![serde_json::from_value(pinned.clone()).unwrap()],
            schedule: Some(odx_core::ViewScheduleDraft {
                enabled: true,
                environment_ids: vec![f.a.clone(), f._b.clone()],
                interval_minutes: 60,
                alert_on: odx_core::AlertCondition::AnyRows,
            }),
            monitor_widget_id: None,
            expected_updated_at: None,
        })
        .await
        .unwrap();

    let got = f
        .core
        .run_tool(
            &reader,
            "dashboard_get",
            json!({"dashboard": "Ops", "format": "json"}),
        )
        .await
        .unwrap();
    assert_eq!(got.data["schedule"]["environment_ids"], json!([f.a]));

    let pin_b = json!({"id": "x", "title": "X", "environment_id": f._b,
                       "spec": {"kind": "markdown", "content": "hi"}});
    assert!(
        f.core
            .run_tool(
                &reader,
                "dashboard_save",
                json!({"name": "Mine", "widgets": [pin_b]})
            )
            .await
            .is_err(),
        "a client cannot pin a widget to an ungranted environment"
    );
    let update = json!({"id": saved.id, "name": "Ops", "widgets": [pinned]});
    let err = f
        .core
        .run_tool(&reader, "dashboard_save", update.clone())
        .await
        .unwrap_err();
    assert_eq!(
        err.code.as_str(),
        "forbidden",
        "a reader cannot overwrite a dashboard"
    );
    let err = f
        .core
        .run_tool(
            &reader,
            "view_save",
            json!({"id": saved.id, "name": "Ops", "model": "nest.order"}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.code.as_str(),
        "forbidden",
        "nor through the legacy view tool"
    );
    // Sending back a pin the desktop set is not a new grant.
    let (editor, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    f.core
        .run_tool(&editor, "dashboard_save", update)
        .await
        .unwrap();
    let after = f.core.dashboards().await.unwrap().remove(0);
    assert_eq!(after.widgets[0].environment_ids, vec![f._b.clone()]);
    assert!(
        after.schedule.is_some(),
        "the desktop schedule survives an MCP save"
    );
    // The agent's save kept the version it replaced; restoring it brings that version back.
    let revisions = f.core.dashboard_revisions(&saved.id).await.unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].replaced_by, "agent");
    let at = revisions[0].replaced_at.to_rfc3339();
    let restored = f
        .core
        .restore_dashboard_revision(&saved.id, &at)
        .await
        .unwrap();
    assert_eq!(restored.widgets, revisions[0].dashboard.widgets);
    let revisions = f.core.dashboard_revisions(&saved.id).await.unwrap();
    assert_eq!(
        (revisions.len(), revisions[0].replaced_by.as_str()),
        (1, "restore"),
        "a restore can be undone too"
    );
    assert!(
        f.core
            .restore_dashboard_revision(&saved.id, &at)
            .await
            .is_err()
    );

    assert!(
        f.core
            .run_tool(&reader, "dashboard_delete", json!({"dashboard": "Ops"}))
            .await
            .is_err(),
        "deleting needs odoo:write-request"
    );
}

#[tokio::test]
async fn agents_change_only_what_their_environments_cover() {
    let f = fixture().await;
    let (editor, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    let draft = |name: &str, widgets: Value, params: Value| odx_core::DashboardDraft {
        pages: vec![],
        params: serde_json::from_value(params).unwrap(),
        id: None,
        name: name.into(),
        description: String::new(),
        tags: vec![],
        widgets: serde_json::from_value(widgets).unwrap(),
        schedule: None,
        monitor_widget_id: None,
        expected_updated_at: None,
    };
    let on_a = json!({"id": "a", "title": "A", "environment_ids": [f.a],
                      "spec": {"kind": "table", "model": "nest.order", "fields": ["id"],
                               "columns": [{"name": "x", "expr": "1"}]}});
    let on_b = json!({"id": "b", "title": "B", "environment_ids": [f._b],
                      "spec": {"kind": "table", "model": "nest.order", "fields": ["id"]}});
    let who_b = json!([{"id": "who", "label": "Who", "kind": "record", "model": "res.users",
                        "environment_id": f._b}]);
    let mixed = f
        .core
        .save_dashboard(draft("Mixed", json!([on_a, on_b]), who_b))
        .await
        .unwrap();
    let only_b = f
        .core
        .save_dashboard(draft("Only B", json!([on_b]), json!([])))
        .await
        .unwrap();
    let run = |tool: &'static str, args: Value| {
        let (core, editor) = (f.core.clone(), editor.clone());
        async move { core.run_tool(&editor, tool, args).await }
    };

    // Reading: specs, parameter environments and dashboards wholly on B stay hidden.
    let list = run("dashboards", json!({"format": "json"})).await.unwrap();
    let names: Vec<&str> = list
        .data
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Mixed"]);
    assert!(
        run("dashboards", json!({"dashboard": "Only B"}))
            .await
            .is_err()
    );
    let both = run("dashboards", json!({"dashboard": "Mixed", "tag": "x"}))
        .await
        .unwrap_err();
    assert!(both.message.contains("cannot be used with dashboard"));
    let got = run(
        "dashboard_get",
        json!({"dashboard": "Mixed", "format": "json"}),
    )
    .await
    .unwrap()
    .data;
    assert_eq!(got["widgets"][1]["spec"], json!({"kind": "table"}));
    assert!(got["widgets"][1]["hidden"].is_string());
    assert_eq!(got["widgets"][0]["spec"]["model"], "nest.order");
    assert_eq!(got["params"][0]["environment_id"], "");
    assert!(!got.to_string().contains(&f._b), "{got}");

    // Writing: B's widget keeps its spec, survives being left out and cannot be removed or deleted.
    let changed_b = json!({"id": "b", "title": "B", "environment_ids": [f._b],
                           "spec": {"kind": "table", "model": "res.partner", "fields": ["name"]}});
    let err = run(
        "dashboard_save",
        json!({"id": mixed.id, "name": "Mixed", "widgets": [changed_b]}),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code.as_str(), "forbidden", "{}", err.message);
    let mut a2 = got["widgets"][0].clone();
    a2["title"] = json!("A2");
    run(
        "dashboard_save",
        json!({"id": mixed.id, "name": "Mixed", "widgets": [a2], "params": got["params"],
               "expected_updated_at": got["updated_at"]}),
    )
    .await
    .unwrap();
    let after = f.core.dashboards().await.unwrap().remove(0);
    let ids: Vec<&str> = after.widgets.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"], "the hidden widget stays");
    assert_eq!(after.widgets[0].title, "A2");
    assert_eq!(
        after.params, mixed.params,
        "the hidden parameter stays as it was"
    );
    let stale = run(
        "dashboard_save",
        json!({"id": mixed.id, "name": "Mixed", "widgets": [], "expected_updated_at": got["updated_at"]}),
    )
    .await
    .unwrap_err();
    assert_eq!(stale.ui_code, Some("validation.dashboard.conflict"));
    let patch = |args: Value| run("dashboard_patch_widget", args);
    let err = patch(json!({"dashboard": "Mixed", "action": "remove", "widget_id": "b"}))
        .await
        .unwrap_err();
    assert_eq!(err.code.as_str(), "forbidden");
    let err = run("dashboard_delete", json!({"dashboard": "Mixed"}))
        .await
        .unwrap_err();
    assert_eq!(err.code.as_str(), "forbidden");

    // Patching: index is a checked integer, positions clamp, moves and removes work.
    let err =
        patch(json!({"dashboard": "Mixed", "action": "move", "widget_id": "b", "index": "0"}))
            .await
            .unwrap_err();
    assert_eq!(err.code.as_str(), "invalid_arguments");
    let note = json!({"id": "n", "title": "N", "spec": {"kind": "markdown", "content": "hi"}});
    patch(json!({"dashboard": "Mixed", "action": "upsert", "widget": note, "index": 99}))
        .await
        .unwrap();
    patch(json!({"dashboard": "Mixed", "action": "move", "widget_id": "n", "index": 0}))
        .await
        .unwrap();
    patch(json!({"dashboard": "Mixed", "action": "move", "widget_id": "b", "index": 7}))
        .await
        .unwrap();
    let order =
        |d: &odx_core::Dashboard| d.widgets.iter().map(|w| w.id.clone()).collect::<Vec<_>>();
    assert_eq!(
        order(&f.core.dashboards().await.unwrap()[0]),
        ["n", "a", "b"]
    );
    patch(json!({"dashboard": "Mixed", "action": "remove", "widget_id": "n"}))
        .await
        .unwrap();
    assert_eq!(order(&f.core.dashboards().await.unwrap()[0]), ["a", "b"]);

    // Desktop saves: a stale expected_updated_at is a conflict, a current one or none is not.
    let current = f.core.dashboards().await.unwrap().remove(0);
    let mut edit = draft("Mixed", json!([on_a, on_b]), json!([]));
    edit.id = Some(current.id.clone());
    edit.expected_updated_at = Some(mixed.updated_at.to_rfc3339());
    let err = f.core.save_dashboard(edit.clone()).await.unwrap_err();
    assert_eq!(err.code(), "validation.dashboard.conflict");
    edit.expected_updated_at = Some(current.updated_at.to_rfc3339());
    f.core.save_dashboard(edit.clone()).await.unwrap();
    edit.expected_updated_at = None;
    f.core.save_dashboard(edit).await.unwrap();

    // The legacy view tool keeps computed columns and the replaced version.
    let mine = f
        .core
        .save_dashboard(draft("Mine", json!([on_a]), json!([])))
        .await
        .unwrap();
    run(
        "view_save",
        json!({"id": mine.id, "name": "Mine", "model": "nest.order", "limit": 10}),
    )
    .await
    .unwrap();
    let saved = f.core.dashboard_revisions(&mine.id).await.unwrap();
    assert_eq!(saved.len(), 1);
    let now = f
        .core
        .dashboards()
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.id == mine.id)
        .unwrap();
    assert!(
        matches!(&now.widgets[0].spec, odx_core::WidgetSpec::Table { columns, limit: 10, .. } if columns.len() == 1),
        "{:?}",
        now.widgets[0].spec
    );
    let err = run(
        "view_save",
        json!({"id": mixed.id, "name": "Mixed", "model": "res.partner"}),
    )
    .await;
    assert!(err.is_ok(), "the view of Mixed is its first table, on A");
    let err = run(
        "view_save",
        json!({"id": only_b.id, "name": "Only B", "model": "res.partner"}),
    )
    .await
    .unwrap_err();
    assert_eq!(
        err.code.as_str(),
        "forbidden",
        "a table on B keeps its query"
    );

    // An agent's delete keeps the last version, and restoring it brings the dashboard back.
    run("dashboard_delete", json!({"dashboard": "Mine"}))
        .await
        .unwrap();
    let kept = f.core.dashboard_revisions(&mine.id).await.unwrap();
    assert_eq!(kept.len(), 2);
    f.core
        .restore_dashboard_revision(&mine.id, &kept[0].replaced_at.to_rfc3339())
        .await
        .unwrap();
    assert!(
        f.core
            .dashboards()
            .await
            .unwrap()
            .iter()
            .any(|d| d.id == mine.id)
    );
}

#[tokio::test]
async fn an_environment_that_does_not_answer_holds_the_monitors_up_once() {
    let f = fixture().await;
    // Two accept connections and never answer; on one of them a rule also blocks the check's read.
    // The third cuts each connection after a while, a network error instead of a timeout.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cutting = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut down = Vec::new();
    for (name, server) in [("Hung", &silent), ("Ruled", &silent), ("Cut", &cutting)] {
        let draft = EnvironmentDraft {
            name: name.into(),
            url: format!("http://{}", server.local_addr().unwrap()),
            database: "base-a".into(),
            login: "fixture-user".into(),
            protocol: Protocol::LegacyJsonrpc,
            context: json!({}),
            secret: "fixture-secret".into(),
            credential_provider: None,
        };
        down.push(f.core.save_environment(draft).await.unwrap().id);
    }
    tokio::spawn(async move {
        while let Ok((connection, _)) = cutting.accept().await {
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(5200)).await;
                drop(connection);
            });
        }
    });
    f.core
        .save_rule(
            serde_json::from_value(json!({"environment_id": down[1], "model": "res.users",
                "method": "all", "kind": "method", "action": "block",
                "scope": {"kind": "environment"}, "operations": ["read"],
                "model_selector": {"kind": "exact", "value": "res.users"}, "fields": null,
                "context": {}, "max_records": 0}))
            .unwrap(),
        )
        .await
        .unwrap();
    f.core
        .save_settings(odx_core::Settings {
            upstream_timeout_secs: 6,
            ..Default::default()
        })
        .await
        .unwrap();
    for name in ["One", "Two", "Three"] {
        let widget = json!({"id": "t", "title": "T", "environment_ids": [f.a],
            "spec": {"kind": "table", "model": "pages.many", "fields": ["display_name"]}});
        f.core
            .save_dashboard(odx_core::DashboardDraft {
                pages: vec![],
                params: vec![],
                id: None,
                name: name.into(),
                description: String::new(),
                tags: vec![],
                widgets: vec![serde_json::from_value(widget).unwrap()],
                schedule: Some(odx_core::ViewScheduleDraft {
                    enabled: true,
                    environment_ids: down.iter().chain([&f.a]).cloned().collect(),
                    interval_minutes: 60,
                    alert_on: odx_core::AlertCondition::AnyRows,
                }),
                monitor_widget_id: None,
                expected_updated_at: None,
            })
            .await
            .unwrap();
    }
    let started = std::time::Instant::now();
    let alerts = f.core.run_due_views().await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(24),
        "one monitor and one check time out, not {:?}: {alerts:?}",
        started.elapsed()
    );
    let seen: Vec<_> = alerts
        .iter()
        .map(|a| {
            (
                a.view_name.as_str(),
                down.contains(&a.environment_id),
                a.error.is_some(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        ["One", "Two", "Three"]
            .iter()
            .flat_map(|name| {
                [
                    (*name, true, true),
                    (*name, true, true),
                    (*name, true, true),
                    (*name, false, false),
                ]
            })
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn monitor_runs_do_not_move_updated_at() {
    let f = fixture().await;
    let widget = json!({"id": "t", "title": "Pages", "environment_ids": [f.a],
                        "spec": {"kind": "table", "model": "pages.many", "fields": ["display_name"]}});
    let dash = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Watched".into(),
            description: String::new(),
            tags: vec![],
            widgets: vec![serde_json::from_value(widget).unwrap()],
            schedule: Some(odx_core::ViewScheduleDraft {
                enabled: true,
                environment_ids: vec![f.a.clone()],
                interval_minutes: 60,
                alert_on: odx_core::AlertCondition::AnyRows,
            }),
            monitor_widget_id: None,
            expected_updated_at: None,
        })
        .await
        .unwrap();
    f.core.run_due_views().await.unwrap();
    let after = f.core.dashboards().await.unwrap().remove(0);
    let schedule = after.schedule.as_ref().unwrap();
    assert!(schedule.last_run_at.is_some(), "the monitor ran");
    assert_eq!(after.updated_at, dash.updated_at, "a run is not an edit");
    assert!(
        f.core
            .dashboard_revisions(&dash.id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn views_of_other_environments_stay_hidden_and_a_run_is_audited_as_the_client() {
    let f = fixture().await;
    let widget = |env: &str| {
        serde_json::from_value(json!({"id": "main", "title": "T", "environment_ids": [env],
            "spec": {"kind": "table", "model": "res.partner", "fields": ["name"]}}))
        .unwrap()
    };
    for (name, env) in [("Mine", &f.a), ("Theirs", &f._b)] {
        f.core
            .save_dashboard(odx_core::DashboardDraft {
                pages: vec![],
                params: vec![],
                id: None,
                name: name.into(),
                description: String::new(),
                tags: vec![],
                widgets: vec![widget(env)],
                schedule: None,
                monitor_widget_id: None,
                expected_updated_at: None,
            })
            .await
            .unwrap();
    }
    let issued = f
        .core
        .create_client(
            "only-a",
            odx_core::ClientScope::Only(vec![f.a.clone()]),
            vec![odx_core::Capability::OdooRead],
        )
        .await
        .unwrap();
    let client = f.core.authenticate_client(&issued.token).await.unwrap();
    let views = f.core.run_tool(&client, "views", json!({})).await.unwrap();
    let names: Vec<_> = views
        .data
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].clone())
        .collect();
    assert_eq!(names, ["Mine"]);
    let env = f
        .core
        .environments()
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.id == f.a)
        .unwrap()
        .name;
    let run = |view: &str| json!({"env": env, "view": view});
    assert!(
        f.core
            .run_tool(&client, "view_run", run("Theirs"))
            .await
            .is_err()
    );
    f.core
        .run_tool(&client, "view_run", run("Mine"))
        .await
        .unwrap();
    let events = f
        .core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap()
        .events;
    assert!(
        events
            .iter()
            .any(|e| e.operation == "search_read:res.partner"
                && e.client_id.as_deref() == Some(client.client_id.as_str())),
        "{events:?}"
    );
}

#[tokio::test]
async fn artifact_queries_page_and_stay_within_declared_models() {
    let f = fixture().await;
    let widget = json!({"id": "art", "title": "Live", "environment_ids": [f.a], "spec": {
        "kind": "artifact", "html": "<div></div>", "datasets": [],
        "allowed_models": ["pages.many"]}});
    let dash = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Live".into(),
            description: String::new(),
            tags: vec![],
            widgets: vec![serde_json::from_value(widget).unwrap()],
            schedule: None,
            monitor_widget_id: None,
            expected_updated_at: None,
        })
        .await
        .unwrap();
    let query = |q: Value| serde_json::from_value::<odx_core::ArtifactQuery>(q).unwrap();
    let first = f
        .core
        .artifact_query(
            &dash.id,
            "art",
            query(json!({"model": "pages.many", "fields": ["display_name"], "limit": 2})),
        )
        .await
        .unwrap();
    assert_eq!(first["rows"].as_array().unwrap().len(), 2, "{first}");
    assert_eq!(
        first["total_count"], 2500,
        "a full page asks for the real count"
    );
    let second = f
        .core
        .artifact_query(
            &dash.id,
            "art",
            query(
                json!({"model": "pages.many", "fields": ["display_name"], "limit": 2, "offset": 2}),
            ),
        )
        .await
        .unwrap();
    assert_eq!(second["rows"][0]["id"], 3, "offset pages: {second}");
    assert_eq!(second["total_count"], 2500);
    let err = f
        .core
        .artifact_query(&dash.id, "art", query(json!({"model": "res.partner"})))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not allowed"), "{err}");
}

#[tokio::test]
async fn widgets_compare_their_own_environments() {
    let f = fixture().await;
    let both = json!([f.a, f._b]);
    let widgets = json!([
        {"id": "kpi", "title": "Pages", "environment_ids": both,
         "spec": {"kind": "kpi", "model": "pages.many"}},
        {"id": "bars", "title": "Per environment", "environment_ids": both,
         "spec": {"kind": "chart", "model": "pages.many", "groupby": ""}},
        {"id": "rows", "title": "Rows", "environment_ids": both,
         "spec": {"kind": "table", "model": "pages.many", "fields": ["display_name"], "limit": 2}},
        {"id": "art", "title": "Live", "environment_ids": both, "spec": {
            "kind": "artifact", "html": "<div></div>", "allowed_models": ["pages.many"],
            "datasets": [{"name": "b_count", "kind": "search_count", "model": "pages.many", "environment_id": f._b}]}},
        {"id": "none", "title": "Unset", "spec": {"kind": "kpi", "model": "pages.many"}}
    ]);
    let dash = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Compare".into(),
            description: String::new(),
            tags: vec![],
            widgets: serde_json::from_value(widgets).unwrap(),
            schedule: None,
            monitor_widget_id: None,
            expected_updated_at: None,
        })
        .await
        .unwrap();
    let run = serde_json::to_value(
        f.core
            .run_dashboard(&dash.id, &Default::default())
            .await
            .unwrap(),
    )
    .unwrap();
    let w = |id: &str| {
        run["widgets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["widget_id"] == id)
            .unwrap()
            .clone()
    };

    let kpi = w("kpi");
    assert_eq!(
        kpi["data"]["values"],
        json!([
            {"environment": "A", "value": 2500.0, "count": 2500},
            {"environment": "B", "value": 2500.0, "count": 2500}
        ]),
        "{kpi}"
    );
    let bars = w("bars");
    let labels: Vec<&str> = bars["data"]["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        labels,
        ["A", "B"],
        "no groupby: one bar per environment: {bars}"
    );
    let rows = w("rows");
    let envs: Vec<&str> = rows["data"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["_environment"].as_str().unwrap())
        .collect();
    assert_eq!(envs, ["A", "A", "B", "B"], "{rows}");
    assert_eq!(rows["data"]["total_count"], 5000);
    assert_eq!(w("art")["data"]["datasets"]["b_count"], 2500);
    assert!(
        w("none")["error"]
            .as_str()
            .unwrap()
            .contains("no environment")
    );

    let query = |q: Value| serde_json::from_value::<odx_core::ArtifactQuery>(q).unwrap();
    let on_b = f
        .core
        .artifact_query(
            &dash.id,
            "art",
            query(json!({"model": "pages.many", "kind": "search_count", "environment": "b"})),
        )
        .await
        .unwrap();
    assert_eq!(on_b, 2500, "an environment by name, case-insensitive");
    let other = f
        .core
        .artifact_query(
            &dash.id,
            "art",
            query(json!({"model": "pages.many", "environment": "elsewhere"})),
        )
        .await
        .unwrap_err();
    assert!(other.to_string().contains("environment_ids"), "{other}");
}

#[tokio::test]
async fn native_widgets_bind_params_and_compute() {
    let f = fixture().await;
    let widgets = json!([
        {"id": "kpi", "title": "Pages", "environment_ids": [f.a], "page": "summary",
         "spec": {"kind": "kpi", "model": "pages.many", "compare_param": "month",
                  "domain": [["create_date", ">=", "{{param:month.start}}"], ["user_id", "=", "{{param:who}}"]]}},
        {"id": "rows", "title": "Rows", "environment_ids": [f.a], "page": "detail",
         "action": {"kind": "set_param", "param": "who", "field": "id", "page": "summary"},
         "spec": {"kind": "table", "model": "pages.many", "fields": ["display_name"], "limit": 2,
                  "columns": [{"name": "double", "expr": "id * 2", "format": "number",
                               "tone": "if(double > 2, 'warn', 'ok')"}]}},
        {"id": "msg", "title": "Summary", "environment_ids": [f.a], "spec": {
            "kind": "text",
            "template": "{{param:month}}: {{late}} late\n{{#each late}}- {{display_name}}\n{{/each}}",
            "datasets": [{"name": "late", "kind": "search_read", "model": "pages.many",
                          "fields": ["display_name"], "limit": 2}]}}
    ]);
    let params = json!([
        {"id": "month", "label": "Month", "kind": "month"},
        {"id": "who", "label": "Person", "kind": "record", "model": "res.users", "environment_id": f.a}
    ]);
    let draft = |widgets: Value| odx_core::DashboardDraft {
        id: None,
        name: "Native".into(),
        description: String::new(),
        tags: vec![],
        pages: serde_json::from_value(
            json!([{"id": "summary", "title": "Summary"}, {"id": "detail", "title": "Detail"}]),
        )
        .unwrap(),
        params: serde_json::from_value(params.clone()).unwrap(),
        widgets: serde_json::from_value(widgets).unwrap(),
        schedule: None,
        monitor_widget_id: None,
        expected_updated_at: None,
    };
    let dash = f.core.save_dashboard(draft(widgets.clone())).await.unwrap();
    let given = std::collections::BTreeMap::from([("month".to_owned(), json!("2026-11"))]);
    let run = serde_json::to_value(f.core.run_dashboard(&dash.id, &given).await.unwrap()).unwrap();
    let w = |id: &str| {
        run["widgets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["widget_id"] == id)
            .unwrap()
            .clone()
    };
    let kpi = w("kpi");
    assert_eq!(kpi["data"]["values"][0]["previous"], 2500.0, "{kpi}");
    let rows = w("rows");
    assert_eq!(rows["data"]["rows"][1]["double"], 4.0, "{rows}");
    assert_eq!(rows["data"]["rows"][1]["_tone:double"], "warn", "{rows}");
    assert_eq!(rows["data"]["rows"][0]["_tone:double"], "ok", "{rows}");
    let msg = w("msg");
    assert_eq!(
        msg["data"]["content"], "2026-11: 2500 late\n- row-1\n- row-2\n",
        "{msg}"
    );

    let options = f.core.param_options(&dash.id, "who", "al").await.unwrap();
    assert_eq!(options.len(), 3);
    assert_eq!(
        (options[0].value.as_str(), options[0].label.as_str()),
        ("1", "Alpha")
    );
    assert!(
        f.core.param_options(&dash.id, "month", "").await.is_err(),
        "only record params search"
    );

    let mut broken = widgets;
    broken[0]["page"] = json!("missing");
    let err = f
        .core
        .save_dashboard(draft(broken.clone()))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("page"), "{err}");
    broken[0]["page"] = json!("summary");
    broken[1]["spec"]["columns"][0]["expr"] = json!("id *");
    let err = f.core.save_dashboard(draft(broken)).await.unwrap_err();
    assert!(err.to_string().contains("double"), "{err}");
}

#[tokio::test]
async fn sum_kpi_monitor_alerts_evaluate_metric_value() {
    let f = fixture().await;
    // res.partner read_group returns __count=15, amount_total=150.
    // Threshold 50 is above count (15) but below sum (150), proving value is used instead of count.
    let widget = json!({
        "id": "sum-kpi",
        "title": "Total Amount",
        "environment_ids": [f.a],
        "spec": {
            "kind": "kpi",
            "model": "res.partner",
            "aggregate": {"kind": "sum", "field": "amount_total"}
        }
    });
    let dash = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Sum Alert".into(),
            description: String::new(),
            tags: vec![],
            widgets: vec![serde_json::from_value(widget).unwrap()],
            schedule: Some(odx_core::ViewScheduleDraft {
                enabled: true,
                environment_ids: vec![f.a.clone()],
                interval_minutes: 60,
                alert_on: odx_core::AlertCondition::CountAbove { threshold: 50 },
            }),
            monitor_widget_id: Some("sum-kpi".into()),
            expected_updated_at: None,
        })
        .await
        .unwrap();

    let alerts = f.core.run_due_views().await.unwrap();
    assert_eq!(alerts.len(), 1, "Sum KPI (150 > 50) must alert: {alerts:?}");
    assert_eq!(alerts[0].view_id, dash.id);
    assert_eq!(alerts[0].count, 150);
    assert!(alerts[0].error.is_none());
}

#[tokio::test]
async fn mcp_dashboard_run_audits_client_enforces_revision_and_supports_offset() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let dash = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Paged".into(),
            description: String::new(),
            tags: vec![],
            widgets: vec![serde_json::from_value(json!({
                "id": "tbl",
                "title": "Pages",
                "environment_ids": [f.a],
                "spec": {"kind": "table", "model": "pages.many", "fields": ["display_name"], "limit": 2}
            }))
            .unwrap()],
            schedule: None,
            monitor_widget_id: None,
            expected_updated_at: None,
        })
        .await
        .unwrap();

    // offset without widget_id is rejected.
    let err = f
        .core
        .run_tool(
            &reader,
            "dashboard_run",
            json!({"dashboard": dash.id, "offset": 2}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code.as_str(), "invalid_arguments");

    // offset with widget_id paginates Table rows.
    let page2 = f
        .core
        .run_tool(
            &reader,
            "dashboard_run",
            json!({"dashboard": dash.id, "widget_id": "tbl", "offset": 2, "format": "json"}),
        )
        .await
        .unwrap();
    assert_eq!(page2.data["data"]["rows"][0]["id"], 3, "{}", page2.data);

    // Activity audit records the MCP client actor (not desktop).
    let activity = f
        .core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap();
    assert!(
        activity.events.iter().any(|e| {
            e.client_id.as_deref() == Some(reader.client_id.as_str())
                && e.operation.contains("pages.many")
        }),
        "expected MCP client actor {} in activity: {:?}",
        reader.client_id,
        activity.events
    );

    // A stale ClientIdentity after token rotation is rejected.
    f.core
        .replace_client_token(&reader.client_id)
        .await
        .unwrap();
    let rotated_err = f
        .core
        .run_tool(
            &reader,
            "dashboard_run",
            json!({"dashboard": dash.id, "widget_id": "tbl", "format": "json"}),
        )
        .await
        .unwrap_err();
    assert_eq!(rotated_err.code.as_str(), "unauthenticated");
}

#[tokio::test]
async fn artifact_and_text_widgets_tolerate_partial_dataset_failures() {
    let f = fixture().await;
    f.core
        .save_rule(read_rule("blocked.model", None))
        .await
        .unwrap();
    let dash = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Partial".into(),
            description: String::new(),
            tags: vec![],
            widgets: vec![
                serde_json::from_value(json!({
                    "id": "art",
                    "title": "Artifact",
                    "environment_ids": [f.a],
                    "spec": {
                        "kind": "artifact",
                        "html": "<div/>",
                        "datasets": [
                            {"name": "good", "kind": "search_count", "model": "pages.many"},
                            {"name": "bad", "kind": "search_count", "model": "blocked.model"}
                        ]
                    }
                }))
                .unwrap(),
                serde_json::from_value(json!({
                    "id": "txt",
                    "title": "Text",
                    "environment_ids": [f.a],
                    "spec": {
                        "kind": "text",
                        "template": "{{good}}|{{bad}}|{{#each bad}}x{{/each}}",
                        "datasets": [
                            {"name": "good", "kind": "search_count", "model": "pages.many"},
                            {"name": "bad", "kind": "search_read", "model": "blocked.model", "fields": ["name"]}
                        ]
                    }
                }))
                .unwrap(),
                serde_json::from_value(json!({
                    "id": "all_bad",
                    "title": "All Bad",
                    "environment_ids": [f.a],
                    "spec": {
                        "kind": "artifact",
                        "html": "<div/>",
                        "datasets": [
                            {"name": "bad", "kind": "search_count", "model": "blocked.model"}
                        ]
                    }
                }))
                .unwrap(),
            ],
            schedule: None,
            monitor_widget_id: None,
            expected_updated_at: None,
        })
        .await
        .unwrap();

    let run = f
        .core
        .run_dashboard(&dash.id, &Default::default())
        .await
        .unwrap();
    let w = |id: &str| run.widgets.iter().find(|w| w.widget_id == id).unwrap();

    let art = w("art");
    assert!(art.error.is_none(), "{art:?}");
    assert_eq!(art.warnings.len(), 1);
    let Some(odx_core::WidgetRunData::Artifact { datasets, .. }) = &art.data else {
        panic!("{art:?}");
    };
    assert_eq!(datasets["good"], 2500);
    assert_eq!(datasets["bad"], 0);

    let txt = w("txt");
    assert!(txt.error.is_none(), "{txt:?}");
    assert_eq!(txt.warnings.len(), 1);
    let Some(odx_core::WidgetRunData::Text { content }) = &txt.data else {
        panic!("{txt:?}");
    };
    assert_eq!(content, "2500|0|");

    let all_bad = w("all_bad");
    assert!(all_bad.data.is_none());
    assert!(all_bad.error.is_some());
}

#[tokio::test]
async fn artifact_widgets_run_the_code_of_a_widget_plugin() {
    let f = fixture().await;
    let draft = |placements: Value| -> odx_core::PluginDraft {
        serde_json::from_value(json!({
            "name": "Counter", "html": "<p>shared</p>", "placements": placements
        }))
        .unwrap()
    };
    let page = f.core.save_plugin(draft(json!([]))).await.unwrap();
    let shared = f
        .core
        .save_plugin(draft(json!(["widget", "page"])))
        .await
        .unwrap();
    assert_eq!(
        shared.placements,
        [
            odx_core::PluginPlacement::Page,
            odx_core::PluginPlacement::Widget
        ]
    );
    let widget = |id: &str, plugin: &str| -> odx_core::DashboardWidget {
        serde_json::from_value(json!({
            "id": id, "title": id, "environment_ids": [f.a],
            "spec": {"kind": "artifact", "html": "", "plugin": plugin,
                "datasets": [{"name": "n", "kind": "search_count", "model": "pages.many"}]}
        }))
        .unwrap()
    };
    let dash = f
        .core
        .save_dashboard(odx_core::DashboardDraft {
            pages: vec![],
            params: vec![],
            id: None,
            name: "Shared".into(),
            description: String::new(),
            tags: vec![],
            widgets: vec![widget("shared", &shared.id), widget("page", &page.id)],
            schedule: None,
            monitor_widget_id: None,
            expected_updated_at: None,
        })
        .await
        .unwrap();
    let html = |run: &odx_core::DashboardRunResult, id: &str| {
        let w = run.widgets.iter().find(|w| w.widget_id == id).unwrap();
        match &w.data {
            Some(odx_core::WidgetRunData::Artifact { html, .. }) => Ok(html.clone()),
            _ => Err(w.error.clone().unwrap_or_default()),
        }
    };
    let run = f
        .core
        .run_dashboard(&dash.id, &Default::default())
        .await
        .unwrap();
    assert!(
        html(&run, "shared").is_err(),
        "off until the user turns it on"
    );
    f.core.set_plugin_enabled(&shared.id, true).await.unwrap();
    f.core.set_plugin_enabled(&page.id, true).await.unwrap();
    let run = f
        .core
        .run_dashboard(&dash.id, &Default::default())
        .await
        .unwrap();
    assert_eq!(html(&run, "shared").unwrap(), "<p>shared</p>");
    assert!(
        html(&run, "page")
            .unwrap_err()
            .contains("not placed in widgets"),
        "a page-only plugin does not run in widgets"
    );
}

#[tokio::test]
async fn plugin_calls_go_through_odx_to_listed_hosts_only() {
    let f = fixture().await;
    let draft = |hosts: Value| -> odx_core::PluginDraft {
        serde_json::from_value(json!({
            "name": "Carrier", "html": "<p/>", "permissions": ["net"], "hosts": hosts,
            "actions": [{"id": "track", "label": "Track", "model": "stock.picking"}, {"id": "sync", "label": "Sync"}]
        }))
        .unwrap()
    };
    let plugin = f
        .core
        .save_plugin(draft(json!(["odx-test.invalid"])))
        .await
        .unwrap();
    assert_eq!(plugin.actions.len(), 2);
    let call = |url: &str| -> odx_core::PluginFetch {
        serde_json::from_value(json!({
            "url": url, "headers": {"Authorization": "Bearer {{secret:TOKEN}}"}
        }))
        .unwrap()
    };
    assert!(
        f.core
            .plugin_fetch(&plugin.id, call("https://odx-test.invalid/x"))
            .await
            .is_err(),
        "off until the user turns it on"
    );
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    for url in [
        "http://odx-test.invalid/x",
        "https://other.invalid/x",
        "https://odx-test.invalid:8443/x",
        "https://user:pw@odx-test.invalid/x",
    ] {
        let err = f
            .core
            .plugin_fetch(&plugin.id, call(url))
            .await
            .unwrap_err();
        assert!(!err.to_string().is_empty(), "{url}");
    }
    let err = f
        .core
        .plugin_fetch(&plugin.id, call("https://odx-test.invalid/x"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("TOKEN"), "{err}");
    let names = f
        .core
        .set_plugin_secrets(
            &plugin.id,
            std::collections::BTreeMap::from([(
                "TOKEN".to_owned(),
                Some("fixture-token".to_owned()),
            )]),
        )
        .await
        .unwrap();
    assert_eq!(names, ["TOKEN"]);
    // The name does not resolve: the call is made, fails, and is recorded without the secret.
    assert!(
        f.core
            .plugin_fetch(&plugin.id, call("https://odx-test.invalid/x"))
            .await
            .is_err()
    );
    let events = f
        .core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap()
        .events;
    let recorded: Vec<_> = events
        .iter()
        .filter(|e| e.operation == "fetch:odx-test.invalid")
        .collect();
    assert_eq!(recorded.len(), 1, "only the call that was made: {events:?}");
    assert_eq!(recorded[0].outcome, "failed");
    assert!(!format!("{events:?}").contains("fixture-token"));
    // New hosts turn it off; deleting it drops its secrets.
    let moved = f
        .core
        .save_plugin(odx_core::PluginDraft {
            id: Some(plugin.id.clone()),
            ..draft(json!(["odx-test.invalid", "other.invalid"]))
        })
        .await
        .unwrap();
    assert!(!moved.enabled);
    f.core.delete_plugin(&plugin.id).await.unwrap();
    assert!(
        f.core
            .plugin_secret_names(&plugin.id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn batch_write_queues_heterogeneous_ops_and_executes_in_parallel() {
    let f = fixture().await;
    let (writer, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    f.core
        .set_write_mode(&f.a, WriteMode::Approval, None)
        .await
        .unwrap();

    // Queue write + create + call + unlink in a single batch_write call (defaults to wait_approval=false).
    let queued = f
        .core
        .run_tool(
            &writer,
            "batch_write",
            json!({
                "env": "A",
                "format": "json",
                "operations": [
                    {"op": "write", "model": "res.partner", "ids": [1], "values": {"name": "Ada"}},
                    {"op": "create", "model": "res.partner", "values": {"name": "Grace"}},
                    {"op": "call", "model": "sale.order", "method": "action_confirm", "ids": [3, 5]},
                    {"op": "unlink", "model": "res.partner", "ids": [9]}
                ]
            }),
        )
        .await
        .unwrap();

    assert_eq!(
        queued.data["summary"],
        json!({"executed": 0, "pending": 4, "failed": 0})
    );
    let pending_ids: Vec<String> = queued.data["pending_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(pending_ids.len(), 4);
    assert!(queued.data["hint"].as_str().is_some());
    assert_eq!(f.sim.counts.writes(), 0);

    // All 4 approvals appear in core.approvals().
    let approvals = f.core.approvals().await.unwrap();
    assert_eq!(approvals.len(), 4);
    for approval in &approvals {
        let expected = if approval.method == "unlink" {
            "delete"
        } else {
            "write"
        };
        assert_eq!(json!(approval)["effect"], expected, "{}", approval.method);
    }

    // Approve all 4 in parallel and check approval_status reports all executed.
    let handles: Vec<_> = pending_ids
        .iter()
        .map(|id| {
            let core = f.core.clone();
            let id = id.clone();
            tokio::spawn(async move { core.decide(&id, true).await })
        })
        .collect();
    for h in handles {
        h.await.unwrap().unwrap();
    }

    let settled = f
        .core
        .run_tool(
            &writer,
            "approval_status",
            json!({"ids": pending_ids, "wait_seconds": 5}),
        )
        .await
        .unwrap();
    let rows = settled.data.as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert_eq!(row["status"], "executed", "{row:?}");
    }
    assert_eq!(f.sim.counts.writes(), 4);

    // Mixed batch: invalid operation or blocked rule fails per-operation without aborting valid ops.
    f.core
        .save_rule(
            serde_json::from_value(json!({
                "environment_id": f.a,
                "model": "x.blocked",
                "method": "all",
                "kind": "method",
                "action": "block",
                "scope": {"kind": "environment", "environment_id": f.a},
                "operations": ["write"],
                "model_selector": {"kind": "exact", "value": "x.blocked"},
                "context": {},
                "max_records": 0
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let mixed = f
        .core
        .run_tool(
            &writer,
            "batch_write",
            json!({
                "env": "A",
                "operations": [
                    {"op": "create", "model": "res.partner", "vals_list": [{"name": "A"}, {"name": "B"}]},
                    {"op": "write", "model": "res.partner", "ids": [0], "values": {"name": "BadId"}},
                    {"op": "write", "model": "x.blocked", "ids": [1], "values": {"name": "Blocked"}},
                    {"op": "call", "model": "res.partner", "method": "search_read"}
                ]
            }),
        )
        .await
        .unwrap();
    assert_eq!(
        mixed.data["summary"],
        json!({"executed": 0, "pending": 1, "failed": 3})
    );
    assert_eq!(mixed.data["results"][0]["status"], "pending");
    assert_eq!(mixed.data["results"][1]["status"], "error");
    assert_eq!(
        mixed.data["results"][1]["error"]["code"],
        "invalid_arguments"
    );
    assert_eq!(mixed.data["results"][2]["status"], "error");
    assert_eq!(mixed.data["results"][2]["error"]["code"], "forbidden");
    assert_eq!(mixed.data["results"][3]["status"], "error");
    assert_eq!(
        mixed.data["results"][3]["error"]["code"],
        "invalid_arguments"
    );
    let mixed_id = mixed.data["pending_ids"][0].as_str().unwrap().to_owned();
    f.core.cancel_approval(&mixed_id).await.unwrap();

    // Free-write mode executes create/write/call immediately while still requiring approval for unlink;
    // wait_approval=true waits for the pending unlink to settle.
    f.core
        .set_write_mode(&f.a, WriteMode::Permanent, None)
        .await
        .unwrap();
    let core = f.core.clone();
    let w = writer.clone();
    let task = tokio::spawn(async move {
        core.run_tool(
            &w,
            "batch_write",
            json!({
                "env": "A",
                "wait_approval": true,
                "wait_seconds": 5,
                "operations": [
                    {"op": "create", "model": "res.partner", "values": {"name": "Auto"}},
                    {"op": "unlink", "model": "res.partner", "ids": [2]}
                ]
            }),
        )
        .await
    });
    let approval = wait_pending(&f.core).await;
    assert_eq!(approval["method"], "unlink");
    f.core
        .decide(approval["id"].as_str().unwrap(), true)
        .await
        .unwrap();
    let waited = task.await.unwrap().unwrap();
    assert_eq!(
        waited.data["summary"],
        json!({"executed": 2, "pending": 0, "failed": 0})
    );
    assert_eq!(waited.data["pending_ids"], json!([]));
    assert!(waited.data.get("hint").is_none());
    assert_eq!(waited.data["results"][0]["status"], "executed");
    assert_eq!(waited.data["results"][0]["result"], json!([7]));
    assert_eq!(waited.data["results"][1]["status"], "executed");
    assert_eq!(waited.data["results"][1]["result"], json!(true));

    // Credential calls inside batch_write remain forbidden even in free-write mode.
    let cred_err = f
        .core
        .run_tool(
            &writer,
            "batch_write",
            json!({
                "env": "A",
                "operations": [
                    {"op": "create", "model": "res.users.apikeys.description", "values": {"name": "k"}}
                ]
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(cred_err.code, "forbidden");
}

#[tokio::test]
async fn plugins_keep_versions_scopes_and_code_updates() {
    let f = fixture().await;
    let draft = |html: &str, models: &[&str]| -> odx_core::PluginDraft {
        serde_json::from_value(json!({
            "name": "Scoped", "html": html, "permissions": ["odoo:read"], "models": models, "environments": ["A"]
        }))
        .unwrap()
    };
    let plugin = f
        .core
        .save_plugin(draft("<p>1</p>", &["res.partner"]))
        .await
        .unwrap();
    assert_eq!(plugin.environments, std::slice::from_ref(&f.a));
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    let query = |env: &str| -> odx_core::ArtifactQuery {
        serde_json::from_value(
            json!({"model": "res.partner", "environment": env, "fields": ["name"], "limit": 2}),
        )
        .unwrap()
    };
    assert!(f.core.plugin_query(&plugin.id, query("A")).await.is_ok());
    let err = f
        .core
        .plugin_query(&plugin.id, query("B"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("outside"), "{err}");
    // Reads by method: only the ones Odx treats as reads.
    let call = |method: &str| -> odx_core::ShellCall {
        serde_json::from_value(
            json!({"environment_id": f.a, "model": "res.partner", "method": method, "args": [[]]}),
        )
        .unwrap()
    };
    assert!(
        f.core
            .plugin_call(&plugin.id, call("search_count"))
            .await
            .is_ok()
    );
    let err = f
        .core
        .plugin_call(&plugin.id, call("action_archive"))
        .await
        .unwrap_err();
    assert!(err.message.contains("not a read method"), "{}", err.message);
    // New code turns it off, unless the user lets it take code updates; a wider reach always does.
    let saved = f
        .core
        .save_plugin(odx_core::PluginDraft {
            id: Some(plugin.id.clone()),
            ..draft("<p>2</p>", &["res.partner"])
        })
        .await
        .unwrap();
    assert!(!saved.enabled);
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    f.core
        .set_plugin_code_updates(&plugin.id, true)
        .await
        .unwrap();
    let saved = f
        .core
        .save_plugin(odx_core::PluginDraft {
            id: Some(plugin.id.clone()),
            ..draft("<p>3</p>", &["res.partner"])
        })
        .await
        .unwrap();
    assert!(saved.enabled && saved.code_updates);
    let saved = f
        .core
        .save_plugin(odx_core::PluginDraft {
            id: Some(plugin.id.clone()),
            ..draft("<p>4</p>", &["res.partner", "res.users"])
        })
        .await
        .unwrap();
    assert!(!saved.enabled && !saved.code_updates);
    // Each save kept the version it replaced; restoring the first is a new save.
    let revisions = f.core.plugin_revisions(&plugin.id).await.unwrap();
    assert_eq!(
        revisions
            .iter()
            .map(|p| p.html.as_str())
            .collect::<Vec<_>>(),
        ["<p>3</p>", "<p>2</p>", "<p>1</p>"]
    );
    let first = revisions[2].updated_at.to_rfc3339();
    let restored = f
        .core
        .restore_plugin_revision(&plugin.id, &first, None)
        .await
        .unwrap();
    assert_eq!(restored.html, "<p>1</p>");
    assert_eq!(restored.models, ["res.partner"]);
    assert!(f.core.plugin_revisions("%").await.unwrap().is_empty());
    // A client on the plugin's environments alone may read its logs.
    let (on_a, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    f.core.plugin_log(&plugin.id, "info", "hello");
    let logs = f
        .core
        .run_tool(&on_a, "plugin_logs", json!({"id": plugin.id}))
        .await
        .unwrap();
    assert_eq!(logs.data["logs"][0]["message"], "hello");
    // A wider reach forgets what it logged under the old one.
    f.core
        .save_plugin(odx_core::PluginDraft {
            id: Some(plugin.id.clone()),
            ..serde_json::from_value(json!({
                "name": "Scoped", "html": "<p>1</p>", "permissions": ["odoo:read"], "models": ["res.partner"]
            }))
            .unwrap()
        })
        .await
        .unwrap();
    let err = f
        .core
        .run_tool(&on_a, "plugin_logs", json!({"id": plugin.id}))
        .await
        .unwrap_err();
    assert!(err.message.contains("every environment"), "{}", err.message);
    let (everywhere, _) = client(&f, &[&f.a, &f._b], &[Capability::OdooRead]).await;
    let logs = f
        .core
        .run_tool(&everywhere, "plugin_logs", json!({"id": plugin.id}))
        .await
        .unwrap();
    assert_eq!(logs.data["logs"], json!([]));
    // Now on every environment: a client on A alone may not change its code.
    let err = f
        .core
        .run_tool(
            &on_a,
            "plugin_save",
            json!({"id": plugin.id, "name": "Scoped", "html": "<p>x</p>", "permissions": ["odoo:read"], "models": ["res.partner"]}),
        )
        .await
        .unwrap_err();
    assert!(err.message.contains("every environment"), "{}", err.message);
    // Turning on takes the reviewed version only.
    let current = f
        .core
        .plugins()
        .await
        .unwrap()
        .into_iter()
        .find(|p| p.id == plugin.id)
        .unwrap();
    assert!(
        f.core
            .enable_reviewed_plugin(&plugin.id, "2020-01-01T00:00:00Z")
            .await
            .is_err()
    );
    let reviewed = serde_json::to_value(current.updated_at).unwrap();
    assert!(
        f.core
            .enable_reviewed_plugin(&plugin.id, reviewed.as_str().unwrap())
            .await
            .unwrap()
            .enabled
    );
}

#[tokio::test]
async fn guide_gives_each_format_and_refused_saves_point_to_it() {
    let f = fixture().await;
    let (agent, _) = client(
        &f,
        &[&f.a],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    for (topic, marker) in [
        ("plugin", "window.odx"),
        ("dashboard", "horizontal_bar"),
        ("theme", "data-part=header"),
    ] {
        let out = f
            .core
            .run_tool(&agent, "guide", json!({"topic": topic}))
            .await
            .unwrap();
        assert!(out.data.as_str().unwrap().contains(marker), "{topic}");
    }
    for (tool, args, topic) in [
        // Refused while parsing the arguments, and by the core's own validation.
        ("plugin_save", json!({"name": "X", "links": [{}]}), "plugin"),
        (
            "plugin_save",
            json!({"name": "X", "placements": ["page"]}),
            "plugin",
        ),
        (
            "dashboard_save",
            json!({"name": "X", "widgets": [{}]}),
            "dashboard",
        ),
        (
            "theme_save",
            json!({"name": "X", "tokens": {"nope": "#fff"}}),
            "theme",
        ),
    ] {
        let err = f.core.run_tool(&agent, tool, args).await.unwrap_err();
        assert!(
            err.message.contains(&format!("guide(\"{topic}\")")),
            "{err:?}"
        );
    }
    let err = f
        .core
        .run_tool(&agent, "guide", json!({"topic": "nope"}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_arguments");
}

#[tokio::test]
async fn themes_save_for_agents_and_plugins_wait_for_the_user() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a], &[Capability::OdooRead]).await;
    let (writer, _) = client(
        &f,
        &[&f.a, &f._b],
        &[Capability::OdooRead, Capability::OdooWriteRequest],
    )
    .await;
    let run = |client: &ClientIdentity, name: &'static str, args: Value| {
        let core = f.core.clone();
        let client = client.clone();
        async move { core.run_tool(&client, name, args).await }
    };

    let saved = run(
        &reader,
        "theme_save",
        json!({
            "name": "Sunset", "base": "light", "tokens": {"accent": "#ff7a59", "widget-radius": "14px"},
            "background": {"image": "linear-gradient(#fff, #fec)", "animation": "drift"},
            "widget_css": ":scope { border-color: gold }",
            "icons": {"server": "M4 10h16v10H4z"},
            "zone_css": {"sidebar": ":scope { background: #300 }", "statusbar": " "}
        }),
    )
    .await
    .unwrap();
    let theme = saved.data["id"].as_str().unwrap().to_owned();
    assert_eq!(saved.data["applied"], false);
    let listed = run(&reader, "themes", json!({})).await.unwrap();
    assert_eq!(listed.data["themes"][0]["tokens"]["accent"], "#ff7a59");
    assert_eq!(
        listed.data["themes"][0]["widget_css"],
        ":scope { border-color: gold }"
    );
    assert_eq!(
        listed.data["themes"][0]["icons"]["server"],
        "M4 10h16v10H4z"
    );
    assert_eq!(
        listed.data["themes"][0]["zone_css"],
        json!({"sidebar": ":scope { background: #300 }"})
    );
    assert!(
        listed.data["builtin"]
            .as_array()
            .unwrap()
            .contains(&json!("dark"))
    );
    // No window in this fixture: applying reports it instead of pretending.
    let err = run(&reader, "theme_apply", json!({"id": theme}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "unavailable", "{err:?}");
    let err = run(&reader, "theme_apply", json!({"id": "nope"}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_arguments", "{err:?}");
    for bad in [
        json!({"name": "X", "tokens": {"bg": "url(https://example.com/x.png)"}}),
        json!({"name": "X", "tokens": {"nope": "#fff"}}),
        json!({"name": "X", "background": {"image": "url(https://example.com/x.png)"}}),
        json!({"name": "X", "id": "not-a-theme"}),
        json!({"name": "X", "widget_css": "a { background: url(https://example.com/x.png) }"}),
        json!({"name": "X", "icons": {"server": "<path/>"}}),
        json!({"name": "X", "zone_css": {"main": "a { color: red }"}}),
    ] {
        assert!(
            run(&reader, "theme_save", bad.clone()).await.is_err(),
            "{bad}"
        );
    }
    assert!(
        run(&reader, "theme_delete", json!({"id": theme}))
            .await
            .is_err()
    );
    run(&writer, "theme_delete", json!({"id": theme}))
        .await
        .unwrap();
    assert!(f.core.themes().await.unwrap().is_empty());

    let html = "<script>odx.query({environment: 'A', model: 'res.partner'})</script>";
    let saved = run(&reader, "plugin_save", json!({
        "name": "Partners", "html": html, "permissions": ["odoo:read"], "models": ["res.partner"]
    }))
    .await
    .unwrap();
    let plugin = saved.data["id"].as_str().unwrap().to_owned();
    assert_eq!(saved.data["enabled"], false);
    assert!(saved.data["note"].is_string());
    // The agent learns why a save is refused.
    let refused = run(
        &reader,
        "plugin_save",
        json!({"name": "Net", "html": html, "permissions": ["net"]}),
    )
    .await
    .unwrap_err();
    assert!(refused.message.contains("hosts"), "{}", refused.message);
    let query = |model: &str| -> odx_core::ArtifactQuery {
        serde_json::from_value(
            json!({"model": model, "environment": "A", "fields": ["name"], "limit": 2}),
        )
        .unwrap()
    };
    assert!(
        f.core
            .plugin_query(&plugin, query("res.partner"))
            .await
            .is_err(),
        "off until the user turns it on"
    );
    assert!(
        f.core
            .set_plugin_enabled(&plugin, true)
            .await
            .unwrap()
            .enabled
    );
    let rows = f
        .core
        .plugin_query(&plugin, query("res.partner"))
        .await
        .unwrap();
    assert!(rows["rows"].is_array(), "{rows}");
    let fields = f
        .core
        .plugin_fields(&plugin, "A", "res.partner")
        .await
        .unwrap();
    assert!(
        fields
            .iter()
            .any(|field| field.name == "name" && field.required),
        "{fields:?}"
    );
    assert!(
        f.core
            .plugin_fields(&plugin, "A", "res.users")
            .await
            .is_err(),
        "not among its models"
    );
    // Logs: only a client allowed on every environment reads them; clear forgets them.
    f.core.plugin_log(&plugin, "error", "boom");
    let refused = run(&reader, "plugin_logs", json!({"id": plugin}))
        .await
        .unwrap_err();
    assert!(
        refused.message.contains("every environment"),
        "{}",
        refused.message
    );
    let (everywhere, _) = client(&f, &[&f.a, &f._b], &[Capability::OdooRead]).await;
    let logs = run(
        &everywhere,
        "plugin_logs",
        json!({"id": plugin, "clear": true}),
    )
    .await
    .unwrap();
    assert_eq!(logs.data["logs"][0]["message"], "boom");
    assert_eq!(logs.data["logs"][0]["level"], "error");
    let logs = run(&everywhere, "plugin_logs", json!({"id": plugin}))
        .await
        .unwrap();
    assert_eq!(logs.data["logs"], json!([]));
    let err = run(
        &everywhere,
        "plugin_run",
        json!({"id": plugin, "tool": "nope"}),
    )
    .await
    .unwrap_err();
    assert!(err.message.contains("no tool"), "{}", err.message);
    assert!(
        f.core
            .plugin_query(&plugin, query("res.users"))
            .await
            .is_err(),
        "not among its models"
    );
    assert!(
        f.core.plugin_storage(&plugin).await.is_err(),
        "no storage permission"
    );
    // A rename keeps it on; new code turns it off. Changing it takes a client allowed on its environments.
    let refused = run(&reader, "plugin_save", json!({
        "id": plugin, "name": "Partners 2", "html": html, "permissions": ["odoo:read"], "models": ["res.partner"]
    }))
    .await
    .unwrap_err();
    assert!(
        refused.message.contains("every environment"),
        "{}",
        refused.message
    );
    let renamed = run(&everywhere, "plugin_save", json!({
        "id": plugin, "name": "Partners 2", "html": html, "permissions": ["odoo:read"], "models": ["res.partner"]
    }))
    .await
    .unwrap();
    assert_eq!(renamed.data["enabled"], true);
    let changed = run(&everywhere, "plugin_save", json!({
        "id": plugin, "name": "Partners 2", "html": "<p>new</p>", "permissions": ["odoo:read"], "models": ["res.partner"]
    }))
    .await
    .unwrap();
    assert_eq!(changed.data["enabled"], false);
    let full = run(&reader, "plugins", json!({"id": plugin}))
        .await
        .unwrap();
    assert_eq!(full.data["html"], "<p>new</p>");
    assert!(
        run(&reader, "plugin_delete", json!({"id": plugin}))
            .await
            .is_err()
    );
    run(&writer, "plugin_delete", json!({"id": plugin}))
        .await
        .unwrap();
    assert!(f.core.plugins().await.unwrap().is_empty());
}

#[tokio::test]
async fn plugin_writes_name_the_plugin_in_activity() {
    let f = fixture().await;
    let plugin = f
        .core
        .save_plugin(
            serde_json::from_value(json!({
                "name": "Writer", "html": "<p/>", "permissions": ["odoo:write"],
                "models": ["res.partner"], "environments": ["A"]
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    f.core
        .set_write_mode(&f.a, WriteMode::Approval, None)
        .await
        .unwrap();
    let call: odx_core::ShellCall = serde_json::from_value(json!({
        "environment_id": f.a, "model": "res.partner", "method": "write",
        "args": [[1], {"name": "N"}], "confirmed": true
    }))
    .unwrap();
    f.core.plugin_write(&plugin.id, call).await.unwrap();
    let event = f
        .core
        .activity(None, odx_core::ActivityFilter::default())
        .await
        .unwrap()
        .events
        .into_iter()
        .find(|e| e.write && e.client_id.is_none())
        .expect("the write is recorded");
    let details = f
        .core
        .activity_details(event.request_id.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(
        details
            .request
            .unwrap()
            .text
            .contains("\"plugin\": \"Writer\""),
        "the write names its plugin"
    );
}

#[tokio::test]
async fn plugins_that_write_need_the_write_grant() {
    let f = fixture().await;
    let (reader, _) = client(&f, &[&f.a, &f._b], &[Capability::OdooRead]).await;
    let (writer_on_a, _) = client(&f, &[&f.a], &[Capability::OdooWriteRequest]).await;
    let writes = json!({"name": "W", "html": "<p/>", "permissions": ["odoo:write"], "models": ["res.partner"], "tools": [{"name": "x", "description": "X"}]});
    let err = f
        .core
        .run_tool(&reader, "plugin_save", writes.clone())
        .await
        .unwrap_err();
    assert_eq!(err.code, "forbidden", "{}", err.message);
    let plugin = f
        .core
        .save_plugin(serde_json::from_value(writes).unwrap())
        .await
        .unwrap();
    f.core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    // The list names the tools plugin_run takes.
    let listed = f
        .core
        .run_tool(&reader, "plugins", json!({}))
        .await
        .unwrap();
    assert_eq!(
        listed.data[0]["tools"],
        json!([{"name": "x", "description": "X"}])
    );
    // Nor may it drop odoo:write from an existing one, or run it.
    let err = f
        .core
        .run_tool(
            &reader,
            "plugin_save",
            json!({"id": plugin.id, "name": "W", "html": "<p/>"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "forbidden", "{}", err.message);
    let err = f
        .core
        .run_tool(&reader, "plugin_run", json!({"id": plugin.id, "tool": "x"}))
        .await
        .unwrap_err();
    assert_eq!(err.code, "forbidden", "{}", err.message);
    // Deleting takes a client allowed on every environment the plugin may use.
    let err = f
        .core
        .run_tool(&writer_on_a, "plugin_delete", json!({"id": plugin.id}))
        .await
        .unwrap_err();
    assert!(err.message.contains("every environment"), "{}", err.message);
}
