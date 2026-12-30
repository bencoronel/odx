//! Events plugins emit: the queue agents read and the programs the user sends them to.
use crate::support;
use odx_core::{
    ActivityFilter, Capability, ClientIdentity, Core, MAX_EVENT_DATA, MAX_QUEUED_EVENTS, Plugin,
    PluginDraft,
};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

fn draft(id: Option<&str>, html: &str, events: Value) -> PluginDraft {
    serde_json::from_value(json!({
        "id": id, "name": "Board", "html": html, "environments": ["A"], "events": events
    }))
    .unwrap()
}

struct Setup {
    core: Arc<Core>,
    plugin: Plugin,
    tmp: tempfile::TempDir,
    envs: Vec<String>,
    _sim: support::Simulator,
}

async fn setup() -> Setup {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let mut envs = vec![];
    for name in ["A", "B"] {
        let draft = support::draft_with_secret(name, &sim.url, "fixture-secret");
        envs.push(core.save_environment(draft).await.unwrap().id);
    }
    let plugin = core
        .save_plugin(draft(None, "<p>1</p>", json!([{"name": "order-ready"}])))
        .await
        .unwrap();
    let plugin = core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    Setup {
        core,
        plugin,
        tmp,
        envs,
        _sim: sim,
    }
}

async fn client(core: &Core, envs: &[String]) -> ClientIdentity {
    let issued = core
        .create_client(
            &format!("agent-{}", envs[0]),
            envs.to_vec(),
            vec![Capability::OdooRead],
        )
        .await
        .unwrap();
    core.authenticate_client(&issued.token).await.unwrap()
}

async fn events(core: &Arc<Core>, client: &ClientIdentity, args: Value) -> Value {
    core.run_tool(client, "plugin_events", args)
        .await
        .unwrap()
        .data
}

/// The outcomes Activity holds for `operation`, once there are `count` of them.
async fn outcomes(core: &Core, operation: &str, count: usize) -> Vec<String> {
    for _ in 0..200 {
        let page = core
            .activity(None, ActivityFilter::default())
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        let found: Vec<String> = page["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["operation"] == operation)
            .map(|e| e["outcome"].as_str().unwrap().to_owned())
            .collect();
        if found.len() >= count && !found.iter().any(|o| o == "attempted") {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{operation} did not reach {count} outcomes");
}

#[tokio::test]
async fn only_declared_events_of_a_plugin_that_is_on_are_queued() {
    let Setup { core, plugin, .. } = setup().await;
    let id = plugin.id.as_str();
    let queued = async || core.plugin_events_view(id).await.unwrap().queued;

    assert!(core.emit_plugin_event(id, "other", json!(1)).await.is_err());
    let long = json!("x".repeat(MAX_EVENT_DATA));
    assert!(
        core.emit_plugin_event(id, "order-ready", long)
            .await
            .is_err()
    );
    assert_eq!(queued().await, 0);

    for n in 0..MAX_QUEUED_EVENTS + 3 {
        let emitted = core.emit_plugin_event(id, "order-ready", json!(n)).await;
        assert!(emitted.unwrap().route.is_none());
    }
    assert_eq!(queued().await, MAX_QUEUED_EVENTS, "the newest ones stay");

    // New code with the same reach keeps the queue; another list of events drops it and turns it off.
    core.set_plugin_code_updates(id, true).await.unwrap();
    let same = draft(Some(id), "<p>2</p>", json!([{"name": "order-ready"}]));
    assert!(core.save_plugin(same).await.unwrap().enabled);
    assert_eq!(queued().await, MAX_QUEUED_EVENTS);
    let more = json!([{"name": "order-ready"}, {"name": "more"}]);
    let saved = core.save_plugin(draft(Some(id), "<p>2</p>", more)).await;
    assert!(!saved.unwrap().enabled);
    assert_eq!(queued().await, 0);
    assert!(
        core.emit_plugin_event(id, "order-ready", json!(1))
            .await
            .is_err(),
        "it is off"
    );

    for bad in [
        json!([{"name": "Card"}]),
        json!([{"name": "a"}, {"name": "a"}]),
        json!([{"name": ""}]),
    ] {
        let bad = draft(None, "<p>1</p>", bad);
        assert!(core.save_plugin(bad).await.is_err());
    }
    assert!(
        core.save_plugin(draft(None, "", json!([{"name": "a"}])))
            .await
            .is_err(),
        "events need a page"
    );
}

#[tokio::test]
async fn agents_wait_for_events_and_mark_them_as_received() {
    let Setup {
        core, plugin, envs, ..
    } = setup().await;
    let agent = client(&core, &envs[..1]).await;
    let elsewhere = client(&core, &envs[1..]).await;
    assert_eq!(events(&core, &agent, json!({})).await["events"], json!([]));

    let waiting = {
        let (core, agent) = (core.clone(), agent.clone());
        tokio::spawn(async move { events(&core, &agent, json!({"wait_seconds": 30})).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!waiting.is_finished());
    let data = json!({"order": 7, "priority": "high"});
    core.emit_plugin_event(&plugin.id, "order-ready", data.clone())
        .await
        .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got["events"][0]["data"], data);
    assert_eq!(got["events"][0]["event"], "order-ready");
    assert_eq!(got["events"][0]["plugin"]["name"], "Board");

    // A client without the plugin's environments neither reads it nor takes it from the queue.
    let id = got["events"][0]["id"].clone();
    let hidden = events(&core, &elsewhere, json!({"received": [id]})).await;
    assert_eq!(hidden["events"], json!([]));
    assert_eq!(hidden["received"], 0);
    assert!(hidden["note"].is_string());
    let unknown = json!({"plugin": "nope", "wait_seconds": 30});
    assert!(
        core.run_tool(&agent, "plugin_events", unknown)
            .await
            .is_err()
    );
    let named = json!({"plugin": plugin.id});
    assert!(
        core.run_tool(&elsewhere, "plugin_events", named)
            .await
            .is_err()
    );

    assert_eq!(
        events(&core, &agent, json!({})).await["events"][0]["id"],
        id,
        "reading does not take it"
    );
    let after = events(&core, &agent, json!({"received": [id]})).await;
    assert_eq!(
        (&after["received"], &after["events"]),
        (&json!(1), &json!([]))
    );
    assert_eq!(core.plugin_events_view(&plugin.id).await.unwrap().queued, 0);

    // What a plugin that is off left in the queue does not reach agents.
    core.emit_plugin_event(&plugin.id, "order-ready", json!(1))
        .await
        .unwrap();
    core.set_plugin_enabled(&plugin.id, false).await.unwrap();
    assert_eq!(events(&core, &agent, json!({})).await["events"], json!([]));

    // A grant taken away during the wait gives nothing.
    core.set_plugin_enabled(&plugin.id, true).await.unwrap();
    core.clear_plugin_events(&plugin.id).await.unwrap();
    let waiting = {
        let (core, agent) = (core.clone(), agent.clone());
        tokio::spawn(async move {
            core.run_tool(&agent, "plugin_events", json!({"wait_seconds": 30}))
                .await
                .map(|o| o.data)
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    core.revoke_client(&agent.client_id).await.unwrap();
    let emitted = core.emit_plugin_event(&plugin.id, "order-ready", json!(1));
    emitted.await.unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(5), waiting).await;
    assert!(refused.unwrap().unwrap().is_err());
}

#[tokio::test]
async fn an_event_reaches_the_program_the_user_confirmed() {
    let Setup {
        core, plugin, tmp, ..
    } = setup().await;
    let id = plugin.id.as_str();
    let script = |name: &str, body: &str| {
        let path = tmp.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let out = tmp.path().join("out");
    let save = script("save", "printf '%s\\n' \"$2\" > \"$1\"; cat >> \"$1\"");
    let args = vec![out.to_str().unwrap().to_owned(), "$(id) {data}".to_owned()];
    let emit = async || {
        core.emit_plugin_event(id, "order-ready", json!({"text": "`id`"}))
            .await
            .unwrap()
    };

    // Only an executable file by its absolute path, for an event the plugin declares.
    let plain = tmp.path().join("plain");
    std::fs::write(&plain, "x").unwrap();
    let folder = tmp.path().to_str().unwrap();
    for bad in ["save", "", "/nope", folder, plain.to_str().unwrap()] {
        assert!(
            core.set_event_route(id, "order-ready", bad, vec![])
                .await
                .is_err()
        );
    }
    assert!(
        core.set_event_route(id, "other", &save, vec![])
            .await
            .is_err()
    );
    core.set_event_route(id, "order-ready", &save, args.clone())
        .await
        .unwrap();

    let first = emit().await;
    assert!(first.ask);
    assert!(!out.exists(), "nothing runs before the user confirms");
    assert!(
        core.run_plugin_event(&first.id, &save, &[], false)
            .await
            .is_err(),
        "other arguments than the saved ones"
    );
    core.run_plugin_event(&first.id, &save, &args, false)
        .await
        .unwrap();
    assert_eq!(
        outcomes(&core, "event_program:order-ready", 1).await,
        ["succeeded"]
    );
    let written = std::fs::read_to_string(&out).unwrap();
    let (argument, input) = written.split_once('\n').unwrap();
    assert_eq!(argument, "$(id) {data}", "no shell and no placeholders");
    let input: Value = serde_json::from_str(input).unwrap();
    assert_eq!(input["data"], json!({"text": "`id`"}));
    assert_eq!(input["id"], first.id);
    assert_eq!(input["event"], "order-ready");
    assert_eq!(
        core.plugin_events_view(id).await.unwrap().queued,
        1,
        "agents still get it"
    );

    // Declined, then confirmed for good: until the plugin or the destination changes.
    core.decline_plugin_event(&emit().await.id).await.unwrap();
    let next = emit().await;
    assert!(next.ask, "one yes is for one event");
    core.run_plugin_event(&next.id, &save, &args, true)
        .await
        .unwrap();
    let remembered = emit().await;
    assert!(!remembered.ask);
    let seen = outcomes(&core, "event_program:order-ready", 3).await;
    assert_eq!(seen.iter().filter(|o| *o == "rejected").count(), 1);
    core.set_plugin_code_updates(id, true).await.unwrap();
    let new_code = draft(Some(id), "<p>2</p>", json!([{"name": "order-ready"}]));
    assert!(core.save_plugin(new_code).await.unwrap().enabled);
    assert!(
        core.run_plugin_event(&remembered.id, &save, &args, false)
            .await
            .is_err(),
        "an event of the earlier version"
    );
    let next = emit().await;
    assert!(next.ask, "new code asks again");
    core.run_plugin_event(&next.id, &save, &args, true)
        .await
        .unwrap();
    assert!(!emit().await.ask);

    // Another destination asks again; its failure is in Activity with its errors.
    let fail = script("fail", "echo broken >&2; exit 3");
    core.set_event_route(id, "order-ready", &fail, vec![])
        .await
        .unwrap();
    let failing = emit().await;
    assert!(failing.ask);
    outcomes(&core, "event_program:order-ready", 4).await;
    core.run_plugin_event(&failing.id, &fail, &[], false)
        .await
        .unwrap();
    let seen = outcomes(&core, "event_program:order-ready", 5).await;
    assert_eq!(seen.iter().filter(|o| *o == "failed").count(), 1);

    // A program that is gone fails at once.
    std::fs::remove_file(&fail).unwrap();
    assert!(
        core.run_plugin_event(&failing.id, &fail, &[], false)
            .await
            .is_err()
    );
    core.delete_event_route(id, "order-ready").await.unwrap();
    assert!(emit().await.route.is_none());

    // Deleting the plugin leaves nothing of it.
    core.set_event_route(id, "order-ready", &save, vec![])
        .await
        .unwrap();
    core.delete_plugin(id).await.unwrap();
    let left = core.plugin_events_view(id).await.unwrap();
    assert_eq!((left.queued, left.routes.len()), (0, 0));
}
