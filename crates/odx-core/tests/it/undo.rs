//! What a write replaced can be put back from Activity.
use crate::{flow, support};
use odx_core::{ActivityFilter, Core, EnvironmentView, RuleDraft, WriteMode};
use serde_json::{Value, json};
use std::sync::Arc;

struct Fixture {
    sim: support::Simulator,
    core: Arc<Core>,
    env: EnvironmentView,
    _tmp: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let sim = support::simulator().await;
    let core = support::unlocked_core(&tmp).await;
    let env = core
        .save_environment(support::draft("A", &sim.url))
        .await
        .unwrap();
    core.set_write_mode(&env.id, WriteMode::Permanent, None)
        .await
        .unwrap();
    sim.counts.store.put(
        1,
        json!({"name":"One","active":true,"partner_id":7,"tag_ids":[1,2],"amount":2.5}),
    );
    sim.counts
        .store
        .put(2, json!({"name":"Two","active":true,"tag_ids":[]}));
    Fixture {
        sim,
        core,
        env,
        _tmp: tmp,
    }
}

impl Fixture {
    async fn write(&self, ids: Value, values: Value) -> String {
        let client = flow::client(&self.core).await;
        self.core
            .run_tool(
                &client,
                "write",
                json!({"env":"A","model":"x.store","ids":ids,"values":values}),
            )
            .await
            .unwrap();
        self.last_write().await
    }
    async fn last_write(&self) -> String {
        let filter = ActivityFilter {
            writes_only: true,
            ..Default::default()
        };
        self.core.activity(None, filter).await.unwrap().events[0]
            .request_id
            .clone()
            .unwrap()
    }
    async fn undoable(&self, id: &str) -> bool {
        let details = self.core.activity_details(id.to_owned()).await.unwrap();
        details.unwrap().undoable
    }
}

#[tokio::test]
async fn a_write_is_put_back_exactly_even_when_records_differed() {
    let f = fixture().await;
    let id = f
        .write(
            json!([1, 2]),
            json!({"name":"Same","active":false,"partner_id":9,"tag_ids":[[4,5]]}),
        )
        .await;
    assert!(f.undoable(&id).await);
    let preview = f.core.undo_preview(id.clone()).await.unwrap();
    assert_eq!(
        (preview.changes.len(), preview.missing.len()),
        (8, 0),
        "{preview:?}"
    );
    assert!(preview.changes.iter().all(|change| !change.changed_since));

    assert_eq!(
        f.core.undo_write(id.clone(), &preview.seen).await.unwrap(),
        2
    );
    let (one, two) = (f.sim.counts.store.get(1), f.sim.counts.store.get(2));
    assert_eq!(
        one,
        json!({"name":"One","active":true,"partner_id":7,"tag_ids":[1,2],"amount":2.5})
    );
    assert_eq!(
        two,
        json!({"name":"Two","active":true,"partner_id":false,"tag_ids":[]})
    );
    // Nothing left to undo, and the restore itself can be undone.
    assert!(
        f.core
            .undo_preview(id.clone())
            .await
            .unwrap()
            .changes
            .is_empty()
    );
    let restore = f.last_write().await;
    assert_ne!(restore, id);
    assert!(f.undoable(&restore).await);
}

#[tokio::test]
async fn later_changes_are_reported_and_never_overwritten_unseen() {
    let f = fixture().await;
    let id = f.write(json!([1, 2]), json!({"name":"Agent"})).await;
    let shown = f.core.undo_preview(id.clone()).await.unwrap();
    f.sim.counts.store.put(1, json!({"name":"Person"}));
    let error = f
        .core
        .undo_write(id.clone(), &shown.seen)
        .await
        .unwrap_err();
    assert_eq!(error.ui_code, Some("validation.undo.changed"));
    assert_eq!(f.sim.counts.store.get(1)["name"], "Person");
    let again = f.core.undo_preview(id.clone()).await.unwrap();
    let since: Vec<_> = again
        .changes
        .iter()
        .map(|c| (c.id, c.changed_since))
        .collect();
    assert_eq!(since, [(1, true), (2, false)]);

    // A record deleted since is named; the rest can still be restored.
    f.sim.counts.store.0.lock().unwrap().remove(&1);
    let left = f.core.undo_preview(id.clone()).await.unwrap();
    assert_eq!((left.missing.as_slice(), left.changes.len()), (&[1][..], 1));
    assert_eq!(f.core.undo_write(id, &left.seen).await.unwrap(), 1);
    assert_eq!(f.sim.counts.store.get(2)["name"], "Two");
}

#[tokio::test]
async fn an_undo_obeys_the_write_mode_and_the_rules() {
    let f = fixture().await;
    let id = f.write(json!([1]), json!({"name":"Agent"})).await;
    let seen = f.core.undo_preview(id.clone()).await.unwrap().seen;
    f.core
        .set_write_mode(&f.env.id, WriteMode::ReadOnly, None)
        .await
        .unwrap();
    assert!(f.core.undo_write(id, &seen).await.is_err());
    assert_eq!(f.sim.counts.store.get(1)["name"], "Agent");
}

#[tokio::test]
async fn what_cannot_be_put_back_or_may_not_be_read_is_not_kept() {
    let f = fixture().await;
    let block: RuleDraft = serde_json::from_value(json!({
        "action":"block","scope":{"kind":"global"},"environment_id":"","model":"x.store","model_selector":{"kind":"exact","value":"x.store"},
        "method":"all","kind":"fields","operations":["read"],"field_selectors":[{"kind":"exact","value":"x_code"}],"context":{},"max_records":0
    }))
    .unwrap();
    f.core.save_rule(block).await.unwrap();
    for values in [
        json!({"x_code":"hidden"}),
        json!({"password":"fictional"}),
        json!({"tag_ids":[[0,0,{"name":"new"}]]}),
    ] {
        let id = f.write(json!([1]), values.clone()).await;
        assert!(!f.undoable(&id).await, "{values}");
        assert!(f.core.undo_preview(id).await.is_err());
    }
    // A failed read never stops the write.
    let id = f.write(json!([1, 99]), json!({"name":"Agent"})).await;
    assert!(!f.undoable(&id).await);
    assert_eq!(f.sim.counts.store.get(1)["name"], "Agent");
}

#[tokio::test]
async fn an_uncertain_write_can_be_checked_and_undone() {
    let f = fixture().await;
    f.sim.counts.lose_next_response();
    let client = flow::client(&f.core).await;
    let sent = f
        .core
        .run_tool(
            &client,
            "write",
            json!({"env":"A","model":"x.store","ids":[1],"values":{"amount":9}}),
        )
        .await;
    assert!(sent.is_err());
    let id = f.last_write().await;
    let preview = f.core.undo_preview(id.clone()).await.unwrap();
    f.core.undo_write(id, &preview.seen).await.unwrap();
    assert_eq!(f.sim.counts.store.get(1)["amount"], 2.5);
}
