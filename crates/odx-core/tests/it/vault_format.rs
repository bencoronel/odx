//! The encrypted vault's stored JSON is a compatibility contract: a refactor of the in-memory types must not change it.
use odx_core::Core;
use serde_json::{Value, json};

const PASSWORD: &str = "fictional master password";
const GOLDEN: &str = include_str!("fixtures/vault_current.json");

fn open(path: &std::path::Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    db.pragma_update(None, "key", PASSWORD).unwrap();
    db
}
fn stored(path: &std::path::Path) -> Value {
    let data: Vec<u8> = open(path)
        .query_row("SELECT data FROM config WHERE id=1", [], |r| r.get(0))
        .unwrap();
    serde_json::from_slice(&data).unwrap()
}
/// Replace the stored configuration of a freshly created vault with `json`, unlock it and save once.
async fn load_and_save(json: &str) -> (Value, Value) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("vault.sqlite3");
    Core::new(path.clone())
        .unwrap()
        .create(PASSWORD)
        .await
        .unwrap();
    open(&path)
        .execute("UPDATE config SET data=?1 WHERE id=1", [json.as_bytes()])
        .unwrap();
    let core = Core::new(path.clone()).unwrap();
    core.unlock(PASSWORD).await.unwrap();
    core.set_mcp_json(true).await.unwrap();
    let after = stored(&path);
    assert_eq!(after["mcp_json"], true, "the save must have happened");
    (serde_json::from_str(json).unwrap(), after)
}
fn comparable(mut v: Value) -> Value {
    let o = v.as_object_mut().unwrap();
    o.remove("mcp_json");
    o.remove("clock_floor");
    v
}

#[tokio::test]
async fn current_vault_json_survives_load_and_save_unchanged() {
    let (before, after) = load_and_save(GOLDEN).await;
    let env = &before["environments"][0];
    // The fixture really exercises every persisted field.
    for key in [
        "disabled_context",
        "headers",
        "proxy",
        "detected_protocol",
        "write_until",
        "tags",
        "project",
        "stage",
        "notes",
        "secret",
    ] {
        assert!(!env[key].is_null(), "fixture lacks {key}");
    }
    assert_eq!(comparable(before), comparable(after));
}

#[tokio::test]
async fn alpha7_vault_json_loads_and_saves_with_defaults() {
    // alpha.7 wrote no tags, project, stage, detected_protocol, headers, disabled_context or per-environment proxy.
    let alpha7 = json!({
        "environments": [{
            "id": "env-1", "name": "legacy", "url": "http://localhost:1", "database": "db",
            "login": "user", "protocol": "legacy_jsonrpc", "context": {"lang": "es_ES"},
            "write_mode": "read_only", "revision": 3, "secret": "legacy-secret"
        }],
        "global_context": {}
    })
    .to_string();
    let (_, after) = load_and_save(&alpha7).await;
    let env = &after["environments"][0];
    assert_eq!(env["id"], "env-1");
    assert_eq!(env["secret"], "legacy-secret");
    assert_eq!(env["revision"], 3);
    assert_eq!(env["context"], json!({"lang": "es_ES"}));
    assert_eq!(env["headers"], json!([]));
    assert_eq!(env["disabled_context"], json!({}));
    assert_eq!(env["tags"], json!([]));
    assert!(env.get("project").is_none() && env.get("stage").is_none());
}
