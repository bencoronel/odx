//! The encrypted vault's stored JSON is a compatibility contract: a refactor of the in-memory types must not change it.
use odx_core::Core;
use serde_json::{Value, json};
use std::collections::BTreeMap;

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

/// Everything an older Odx would load and save again: the configuration, the dashboards and the extension rows.
const STORED: [&str; 6] = [
    "StoredVaultData",
    "Dashboard",
    "DashboardRevision",
    "EventRoute",
    "Plugin",
    "Theme",
];

/// Source text without attributes other than serde's, comments, visibility and module paths.
fn bare(source: &str) -> String {
    let mut clean = String::new();
    let mut rest = source;
    while let Some(start) = rest.find("#[") {
        let (before, attribute) = rest.split_at(start);
        clean.push_str(before);
        let mut depth = 0;
        let end = attribute
            .char_indices()
            .find_map(|(i, c)| {
                depth += i32::from(c == '[') - i32::from(c == ']');
                (c == ']' && depth == 0).then_some(i + 1)
            })
            .expect("closed attribute");
        if attribute.starts_with("#[serde") {
            clean.push_str(&attribute[..end]);
        }
        rest = &attribute[end..];
    }
    clean.push_str(rest);
    let noise = regex::Regex::new(r"pub(\([a-z]+\))? |\b([a-z_0-9]+::)+").unwrap();
    noise
        .replace_all(&clean, "")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n  ")
}

/// Every struct and enum of the crate, by name; the few that share a name go together.
fn definitions(dir: &std::path::Path, found: &mut BTreeMap<String, String>) {
    let item = regex::Regex::new(
        r"(?ms)^(?:pub(?:\([a-z]+\))? )?(?:struct|enum) (\w+)[^{(;]*(?:\{\}|\{.*?^\}|\(.*?\);|;)",
    )
    .unwrap();
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            definitions(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            let text = text.split("#[cfg(test)]\nmod ").next().unwrap();
            for item in item.captures_iter(text) {
                let whole = item.get(0).unwrap();
                // Its own attributes (`rename_all`, `default`…) start after the previous item.
                let before = &text[..whole.start()];
                let start = ["\n\n", "\n}\n", ";\n"]
                    .iter()
                    .filter_map(|end| before.rfind(end).map(|at| at + end.len()))
                    .max()
                    .unwrap_or(0);
                let definition = found.entry(item[1].to_owned()).or_default();
                definition.push_str(&bare(&text[start..whole.end()]));
                definition.push('\n');
            }
        }
    }
}

/// The stored types and all they contain. Any change needs a higher `database::VERSION`: an older Odx ignores a new
/// field and loses it on its next save, and cannot read a new enum value at all.
#[test]
fn a_change_of_the_stored_types_raises_the_vault_version() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = BTreeMap::new();
    definitions(&root.join("src"), &mut all);
    // Names in a type's place or quoted in serde's `from`; a variant may share its name with an unrelated type.
    let name = regex::Regex::new(r#"[:<(,"] ?([A-Z]\w+)"#).unwrap();
    let mut stored = BTreeMap::new();
    let mut pending: Vec<String> = STORED.map(str::to_owned).to_vec();
    for root in STORED {
        assert!(all.contains_key(root), "{root} was renamed: update STORED");
    }
    while let Some(next) = pending.pop() {
        if let Some(definition) = all.get(&next)
            && stored.insert(next, definition.as_str()).is_none()
        {
            pending.extend(name.captures_iter(definition).map(|m| m[1].to_owned()));
        }
    }
    let types = stored.into_values().collect::<Vec<_>>().join("\n");

    let database = std::fs::read_to_string(root.join("src/database.rs")).unwrap();
    let version: u32 = regex::Regex::new(r"const VERSION: i64 = (\d+);")
        .unwrap()
        .captures(&database)
        .expect("database::VERSION")[1]
        .parse()
        .unwrap();
    let path = root.join("tests/it/fixtures/vault_types.txt");
    let saved = std::fs::read_to_string(&path).unwrap_or_else(|_| "version 0\n\n".into());
    let (header, saved_types) = saved.split_once("\n\n").unwrap();
    let saved_version: u32 = header.strip_prefix("version ").unwrap().parse().unwrap();
    if saved_version == version && saved_types == types {
        return;
    }
    if version <= saved_version {
        let (old, new): (Vec<_>, Vec<_>) = (saved_types.lines().collect(), types.lines().collect());
        let changed: Vec<_> = (new
            .iter()
            .filter(|l| !old.contains(l))
            .map(|l| format!("+{l}")))
        .chain(
            old.iter()
                .filter(|l| !new.contains(l))
                .map(|l| format!("-{l}")),
        )
        .collect();
        panic!(
            "the vault's stored types changed: raise VERSION in src/database.rs above {saved_version}\n{}",
            changed.join("\n")
        );
    }
    std::fs::write(&path, format!("version {version}\n\n{types}")).unwrap();
    panic!("vault_types.txt now describes version {version}: commit it and run the test again");
}
