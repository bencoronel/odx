use crate::{
    config::{Environment, Settings},
    database::Database,
    error::{OdxError, Result},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Serialize in-process create, reset and open operations sharing temporary/destination paths.
static OPENING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Default)]
pub(crate) struct VaultData {
    pub global_disabled_context: serde_json::Map<String, Value>,
    pub global_headers: Vec<crate::headers::HeaderEntry>,
    pub environments: Vec<Environment>,
    pub global_context: Value,
    pub clients: Vec<crate::clients::ClientGrant>,
    pub rules: Vec<crate::policy::Rule>,
    /// Plugin rule packs enabled by the user (globally or per environment).
    pub enabled_rule_packs: Vec<crate::extensions::EnabledRulePack>,
    pub dashboards: Vec<crate::dashboards::Dashboard>,
    /// Versions of dashboards an agent replaced, to restore.
    pub dashboard_revisions: Vec<crate::dashboards::DashboardRevision>,
    pub settings: Settings,
    /// Named outbound proxies.
    pub proxies: Vec<crate::proxy::ProxyProfile>,
    /// Proxy for environments that use the default; `None` means direct.
    pub default_proxy: Option<String>,
    /// Lowercase tag → color name; tags without one use the default look.
    pub tag_colors: std::collections::BTreeMap<String, String>,
    /// Saved expiry clock floor, restored on unlock.
    pub clock_floor: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) backup: crate::backup::BackupSettings,
    /// Folders agents may upload files from.
    pub(crate) upload_folders: Vec<String>,
    /// MCP tools answer in JSON (with structuredContent) when a call does not choose a format.
    pub mcp_json: bool,
}

impl VaultData {
    /// The stored environment `id`; `EnvironmentNotFound` otherwise.
    pub(crate) fn environment(&self, id: &str) -> Result<&Environment> {
        self.environments
            .iter()
            .find(|e| e.id == id)
            .ok_or(OdxError::EnvironmentNotFound)
    }
    /// `name_exists` unless no environment but `except` uses `name`.
    pub(crate) fn check_environment_name(&self, name: &str, except: Option<&str>) -> Result<()> {
        if self
            .environments
            .iter()
            .any(|e| e.name == name && Some(e.id.as_str()) != except)
        {
            return Err(OdxError::validation(
                "validation.environment.name_exists",
                "an environment with this name already exists",
            ));
        }
        Ok(())
    }
    /// Bump the revision of the given environments, invalidating their pending approvals; optionally forget the detected protocol.
    pub(crate) fn touch(&mut self, ids: &[String], reset_protocol: bool) {
        for env in self.environments.iter_mut().filter(|e| ids.contains(&e.id)) {
            env.revision += 1;
            if reset_protocol {
                env.detected_protocol = None;
            }
        }
    }
    pub(crate) fn environment_mut(&mut self, id: &str) -> Result<&mut Environment> {
        self.environments
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or(OdxError::EnvironmentNotFound)
    }
}

/// Saved settings, dropping ones this version no longer has: a vault written by another version must still
/// open. The window's own input keeps rejecting unknown settings.
fn stored_settings<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Settings, D::Error> {
    let mut saved = serde_json::Map::<String, Value>::deserialize(deserializer)?;
    let known = Settings::bounds();
    saved.retain(|name, _| known.contains_key(name.as_str()));
    serde_json::from_value(Value::Object(saved)).map_err(serde::de::Error::custom)
}

#[derive(Serialize, Deserialize)]
struct StoredVaultData {
    #[serde(default)]
    global_disabled_context: serde_json::Map<String, Value>,
    #[serde(default)]
    global_headers: Vec<crate::headers::HeaderEntry>,
    environments: Vec<Environment>,
    global_context: Value,
    #[serde(default)]
    clients: Vec<crate::clients::ClientGrant>,
    #[serde(default)]
    rules: Vec<crate::policy::Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    enabled_rule_packs: Vec<crate::extensions::EnabledRulePack>,
    #[serde(default)]
    dashboards: Vec<crate::dashboards::Dashboard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    dashboard_revisions: Vec<crate::dashboards::DashboardRevision>,
    /// Legacy single-query saved views, migrated into `dashboards` on load.
    #[serde(default, skip_serializing)]
    views: Vec<crate::views::SavedView>,
    #[serde(default, deserialize_with = "stored_settings")]
    settings: Settings,
    #[serde(default)]
    backup: crate::backup::BackupSettings,
    #[serde(default)]
    upload_folders: Vec<String>,
    #[serde(default)]
    mcp_json: bool,
    #[serde(default)]
    proxies: Vec<crate::proxy::ProxyProfile>,
    #[serde(default)]
    default_proxy: Option<String>,
    #[serde(default)]
    tag_colors: std::collections::BTreeMap<String, String>,
    /// Old single global proxy, migrated to `proxies` on load.
    #[serde(default, skip_serializing)]
    proxy: Option<crate::proxy::ProxySettings>,
    #[serde(default)]
    clock_floor: Option<chrono::DateTime<chrono::Utc>>,
}

impl Serialize for VaultData {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        StoredVaultData {
            global_disabled_context: self.global_disabled_context.clone(),
            global_headers: self.global_headers.clone(),
            environments: self.environments.clone(),
            global_context: self.global_context.clone(),
            clients: self.clients.clone(),
            rules: self.rules.clone(),
            enabled_rule_packs: self.enabled_rule_packs.clone(),
            dashboards: Vec::new(),
            dashboard_revisions: Vec::new(),
            views: Vec::new(),
            settings: self.settings,
            backup: self.backup.clone(),
            upload_folders: self.upload_folders.clone(),
            mcp_json: self.mcp_json,
            proxies: self.proxies.clone(),
            default_proxy: self.default_proxy.clone(),
            tag_colors: self.tag_colors.clone(),
            proxy: None,
            clock_floor: self.clock_floor,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for VaultData {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let stored = StoredVaultData::deserialize(deserializer)?;
        let mut dashboards = stored.dashboards;
        for d in &mut dashboards {
            d.move_default_environment_into_widgets();
        }
        for legacy in stored.views {
            if !dashboards.iter().any(|d| d.id == legacy.id) {
                dashboards.push(crate::dashboards::Dashboard::from_saved_view(legacy));
            }
        }
        let mut data = Self {
            global_disabled_context: stored.global_disabled_context,
            global_headers: stored.global_headers,
            environments: stored.environments,
            global_context: stored.global_context,
            clients: stored.clients,
            rules: stored.rules,
            enabled_rule_packs: stored.enabled_rule_packs,
            dashboards,
            dashboard_revisions: stored.dashboard_revisions,
            settings: stored.settings,
            backup: stored.backup,
            upload_folders: stored.upload_folders,
            mcp_json: stored.mcp_json,
            proxies: stored.proxies,
            default_proxy: stored.default_proxy,
            tag_colors: stored.tag_colors,
            clock_floor: stored.clock_floor,
        };
        data.migrate_legacy_proxies(stored.proxy);
        Ok(data)
    }
}

pub struct Vault {
    pub(crate) database: Arc<Database>,
    pub(crate) data: VaultData,
    pub(crate) clock: crate::config::Clock,
    pub(crate) generation: u64,
    /// Parsed plugins, dropped with the vault; every write to a plugin row clears it.
    pub(crate) plugins: Mutex<Option<Arc<Vec<crate::extensions::Plugin>>>>,
}
impl Vault {
    pub(crate) fn exists(path: &Path) -> bool {
        path.exists()
    }
    /// Move the vault files into `reset-<unix nanoseconds>/` beside them, still encrypted, so a new vault can be created.
    /// Synchronous I/O; call outside Tokio worker threads.
    pub fn reset(path: impl AsRef<Path>) -> Result<()> {
        let _opening = OPENING.lock().unwrap_or_else(|e| e.into_inner());
        Self::set_aside(path.as_ref())
    }
    fn set_aside(path: &Path) -> Result<()> {
        let parent = path.parent().ok_or(OdxError::Persistence)?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| OdxError::Persistence)?
            .as_nanos();
        // Nanoseconds: two resets in the same second must not collide on the folder name.
        let aside = parent.join(format!("reset-{nanos}"));
        fs::create_dir(&aside)?;
        // Keep original names so the SQLite journal/WAL still pair with their database if restored by hand.
        // A WAL left by an unclean exit would otherwise be replayed into the new vault, which has another key.
        // Move the live database last: a failure before it leaves the current vault usable.
        let sidecar = |suffix: &str| PathBuf::from(format!("{}-{suffix}", path.display()));
        for file in [
            sidecar("journal"),
            sidecar("wal"),
            sidecar("shm"),
            path.to_owned(),
        ] {
            let Some(name) = file.file_name() else {
                continue;
            };
            match fs::rename(&file, aside.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        File::open(parent)?.sync_all()?;
        Ok(())
    }
    /// Put a backup in the place of the vault, whose files are set aside as `reset` does. The backup is only read.
    /// Synchronous I/O and KDF; call outside Tokio worker threads.
    pub(crate) fn restore(path: &Path, backup: &Path, password: &str) -> Result<()> {
        let _opening = OPENING.lock().unwrap_or_else(|e| e.into_inner());
        fs::create_dir_all(path.parent().ok_or(OdxError::Persistence)?)?;
        let temp = path.with_extension("sqlite3.creating");
        remove_stale(&temp)?;
        let checked = (|| {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut copy = options.open(&temp)?;
            std::io::copy(&mut File::open(backup)?, &mut copy)?;
            copy.sync_all()?;
            // Everything that could refuse it happens before the current vault moves.
            let database = Database::open(&temp, password, None)?;
            crate::policy::validate_persisted_rules(&database.load()?.rules)?;
            database.close_as_file()
        })();
        if let Err(error) = checked {
            let _ = remove_stale(&temp);
            return Err(error);
        }
        if Self::exists(path) {
            Self::set_aside(path)?;
        }
        publish(&temp, path)
    }
    /// Synchronous I/O and KDF; call outside Tokio worker threads.
    pub fn create(path: impl AsRef<Path>, password: &str) -> Result<Self> {
        let _opening = OPENING.lock().unwrap_or_else(|e| e.into_inner());
        let path = path.as_ref();
        if Self::exists(path) {
            return Err(OdxError::validation(
                "validation.vault.already_exists",
                "vault already exists",
            ));
        }
        let data = VaultData {
            global_context: serde_json::json!({}),
            clients: vec![crate::clients::new_stdio_grant()],
            ..Default::default()
        };
        // Build in a temporary file and publish atomically to avoid partial databases.
        let temp = path.with_extension("sqlite3.creating");
        remove_stale(&temp)?;
        drop(Database::create(&temp, password, &data)?);
        publish(&temp, path)?;
        // Reopen the final name so its journal belongs to the destination.
        let database = Database::open_live(path, password)?;
        Ok(Self {
            database: Arc::new(database),
            data,
            clock: crate::config::Clock::new(None),
            generation: 0,
            plugins: Mutex::new(None),
        })
    }
    /// Synchronous I/O and KDF; call outside Tokio worker threads.
    pub fn unlock(path: impl AsRef<Path>, password: &str) -> Result<Self> {
        let _opening = OPENING.lock().unwrap_or_else(|e| e.into_inner());
        let database = Arc::new(Database::open_live(path.as_ref(), password)?);
        let data = database.load()?;
        crate::policy::validate_persisted_rules(&data.rules)?;
        // Initialize the expiry clock from the latest configuration/history timestamp.
        let last_event: Option<i64> = database.transaction(|tx| {
            Ok(tx.query_row("SELECT MAX(at) FROM activity", [], |row| row.get(0))?)
        })?;
        let floor = data
            .clock_floor
            .max(last_event.and_then(chrono::DateTime::from_timestamp_micros));
        let mut vault = Self {
            database,
            data,
            clock: crate::config::Clock::new(floor),
            generation: 0,
            plugins: Mutex::new(None),
        };
        // Add the reserved local profile once to older vaults without changing existing grants, and keep its label.
        let stdio = |g: &crate::clients::ClientGrant| g.id == crate::clients::STDIO_CLIENT_ID;
        let missing = !vault.data.clients.iter().any(stdio);
        let relabel = vault
            .data
            .clients
            .iter()
            .any(|g| stdio(g) && g.label != crate::clients::STDIO_CLIENT_LABEL);
        if missing || relabel {
            vault.update(|data| {
                if missing {
                    data.clients.push(crate::clients::new_stdio_grant());
                }
                for grant in data.clients.iter_mut().filter(|g| stdio(g)) {
                    grant.label = crate::clients::STDIO_CLIENT_LABEL.into();
                }
                Ok(())
            })?;
        }
        vault.database.transaction(crate::audit::prune)?;
        Ok(vault)
    }
    pub(crate) fn data(&self) -> &VaultData {
        &self.data
    }
    #[cfg(test)]
    pub(crate) fn data_mut(&mut self) -> &mut VaultData {
        &mut self.data
    }
    /// Only configuration mutation path: copy, apply, save. Restore the copy on failure to keep memory and disk consistent.
    pub(crate) fn update<T>(
        &mut self,
        apply: impl FnOnce(&mut VaultData) -> Result<T>,
    ) -> Result<T> {
        let before = self.data.clone();
        let result = apply(&mut self.data).and_then(|value| self.save().map(|()| value));
        if result.is_err() {
            self.data = before;
        }
        result
    }
    /// Dashboard and revision mutation path: copy, apply, and sync dedicated SQLite tables without rewriting `config`.
    pub(crate) fn update_dashboards<T>(
        &mut self,
        apply: impl FnOnce(&mut VaultData) -> Result<T>,
    ) -> Result<T> {
        let before = self.data.clone();
        let result = apply(&mut self.data).and_then(|value| {
            let dashboards = &self.data.dashboards;
            let revisions = &self.data.dashboard_revisions;
            crate::database::blocking(|| self.database.sync_dashboards(dashboards, revisions))?;
            self.generation = self.generation.wrapping_add(1);
            Ok(value)
        });
        if result.is_err() {
            self.data = before;
        }
        result
    }
    /// Store a monitor's last results, writing only that dashboard's row.
    pub(crate) fn record_monitor_run(
        &mut self,
        id: &str,
        at: chrono::DateTime<chrono::Utc>,
        runs: Vec<crate::dashboards::ViewRunSummary>,
    ) -> Result<()> {
        let Some(dashboard) = self.data.dashboards.iter_mut().find(|d| d.id == id) else {
            return Ok(());
        };
        let Some(schedule) = dashboard.schedule.as_mut() else {
            return Ok(());
        };
        let before = schedule.clone();
        schedule.last_run_at = Some(at);
        schedule.last_runs = runs;
        let saved = crate::database::blocking(|| self.database.update_dashboard(dashboard));
        match saved {
            Ok(()) => self.generation = self.generation.wrapping_add(1),
            Err(_) => dashboard.schedule = Some(before),
        }
        saved
    }
    /// Nondecreasing expiry clock for temporary modes and rules.
    pub(crate) fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.clock.now()
    }
    pub(crate) fn save(&mut self) -> Result<()> {
        self.data.clock_floor = Some(self.clock.now());
        let clear = crate::database::encode_config(&self.data)?;
        // Dashboards live in their own tables, written only by `update_dashboards`.
        // Async callers retain their state guard but yield the worker thread.
        crate::database::blocking(|| {
            self.database.transaction(|tx| {
                tx.execute("UPDATE config SET data=?1 WHERE id=1", [clear.as_slice()])?;
                Ok(())
            })
        })?;
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }
}

/// Orphaned temporary files and journals must not block retries.
pub(crate) fn remove_stale(temp: &Path) -> Result<()> {
    for file in [
        temp.to_owned(),
        PathBuf::from(format!("{}-journal", temp.display())),
    ] {
        match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}
/// hard_link publishes without replacing another process's database.
fn publish(temp: &Path, path: &Path) -> Result<()> {
    fs::hard_link(temp, path)?;
    fs::remove_file(temp)?;
    File::open(path.parent().ok_or(OdxError::Persistence)?)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::MAX_SHELL_SESSIONS;

    #[test]
    fn shell_sessions_survive_reopening_and_reject_oversized_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        let vault = Vault::create(&path, "fictional password").unwrap();
        assert_eq!(vault.shell_sessions().unwrap(), None);
        vault.shell_sessions_save(r#"{"tabs":[1]}"#).unwrap();
        vault.shell_sessions_save(r#"{"tabs":[2]}"#).unwrap();
        let big = format!("\"{}\"", "x".repeat(MAX_SHELL_SESSIONS));
        assert!(vault.shell_sessions_save(&big).is_err());
        drop(vault);
        let vault = Vault::unlock(&path, "fictional password").unwrap();
        assert_eq!(
            vault.shell_sessions().unwrap().as_deref(),
            Some(r#"{"tabs":[2]}"#)
        );
    }

    #[test]
    fn v3_databases_gain_the_shell_sessions_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        drop(Vault::create(&path, "fictional password").unwrap());
        {
            let database =
                crate::database::Database::open(&path, "fictional password", None).unwrap();
            database
                .lock()
                .unwrap()
                .execute_batch("DROP TABLE shell_sessions; PRAGMA user_version=3;")
                .unwrap();
        }
        let vault = Vault::unlock(&path, "fictional password").unwrap();
        vault.shell_sessions_save("[]").unwrap();
        assert_eq!(vault.shell_sessions().unwrap().as_deref(), Some("[]"));
    }

    #[test]
    fn an_older_vault_is_copied_before_migrating_and_a_newer_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        let set_version = |version: i64| {
            let database = Database::open(&path, "fictional password", None).unwrap();
            let conn = database.lock().unwrap();
            conn.pragma_update(None, "user_version", version).unwrap();
        };
        let copies = || match fs::read_dir(crate::backup::folder_beside(&path)) {
            Ok(files) => files.map(|f| f.unwrap().path()).collect(),
            Err(_) => vec![],
        };
        drop(Vault::create(&path, "fictional password").unwrap());
        drop(Vault::unlock(&path, "fictional password").unwrap());
        assert!(copies().is_empty(), "nothing to migrate");

        set_version(5);
        assert!(Vault::unlock(&path, "another password").is_err());
        assert!(copies().is_empty(), "a wrong password copies nothing");
        drop(Vault::unlock(&path, "fictional password").unwrap());
        drop(Vault::unlock(&path, "fictional password").unwrap());
        let files = copies();
        assert_eq!(files.len(), 1);
        // The copy keeps the version it had, so the Odx that wrote it can still open it.
        let conn = rusqlite::Connection::open(&files[0]).unwrap();
        conn.pragma_update(None, "key", "fictional password")
            .unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 5);

        // Without its copy the vault is not migrated.
        set_version(5);
        let folder = crate::backup::folder_beside(&path);
        fs::remove_dir_all(&folder).unwrap();
        fs::write(&folder, b"not a folder").unwrap();
        assert!(matches!(
            Vault::unlock(&path, "fictional password"),
            Err(OdxError::Validation {
                code: "validation.vault.copy_failed",
                ..
            })
        ));
        fs::remove_file(&folder).unwrap();
        drop(Vault::unlock(&path, "fictional password").unwrap());
        assert_eq!(copies().len(), 1, "it was still version 5");

        set_version(crate::database::VERSION + 1);
        assert!(matches!(
            Vault::unlock(&path, "fictional password"),
            Err(OdxError::Validation {
                code: "validation.vault.version_unsupported",
                ..
            })
        ));
    }

    #[test]
    fn unlock_adds_a_missing_stdio_profile_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        let mut vault = Vault::create(&path, "fictional password").unwrap();
        // Simulate a vault predating the permanent local profile.
        vault
            .update(|data| {
                data.clients.clear();
                Ok(())
            })
            .unwrap();
        drop(vault);
        let mut vault = Vault::unlock(&path, "fictional password").unwrap();
        assert_eq!(vault.data.clients.len(), 1);
        assert_eq!(vault.data.clients[0].id, crate::clients::STDIO_CLIENT_ID);
        let created = vault.data.clients[0].created_at;
        vault
            .update(|data| {
                data.clients[0].label = "Old name".into();
                data.clients[0].capabilities = vec![crate::clients::Capability::OdooRead];
                Ok(())
            })
            .unwrap();
        drop(vault);
        let vault = Vault::unlock(&path, "fictional password").unwrap();
        assert_eq!(vault.data.clients.len(), 1);
        assert_eq!(vault.data.clients[0].created_at, created);
        assert_eq!(
            vault.data.clients[0].label,
            crate::clients::STDIO_CLIENT_LABEL
        );
        assert_eq!(
            vault.data.clients[0].capabilities,
            vec![crate::clients::Capability::OdooRead]
        );
    }

    #[test]
    fn create_publishes_atomically_and_ignores_an_orphaned_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        let temp = path.with_extension("sqlite3.creating");
        fs::write(&temp, b"interrupted attempt").unwrap();
        fs::write(format!("{}-journal", temp.display()), b"stale journal").unwrap();
        drop(Vault::create(&path, "fixture password").unwrap());
        assert!(!temp.exists());
        assert!(!Path::new(&format!("{}-journal", temp.display())).exists());
        assert!(Vault::unlock(&path, "fixture password").is_ok());
        assert!(Vault::create(&path, "fixture password").is_err());
    }

    #[test]
    fn existing_broken_database_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        fs::write(&path, b"incomplete encrypted database").unwrap();
        assert!(Vault::unlock(&path, "fixture password").is_err());
        assert!(Vault::create(&path, "fixture password").is_err());
        assert_eq!(fs::read(path).unwrap(), b"incomplete encrypted database");
    }

    #[test]
    fn reset_sets_aside_a_wal_left_by_an_unclean_exit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        let mut vault = Vault::create(&path, "fixture password").unwrap();
        vault.data_mut().global_context = serde_json::json!({"tz": "UTC"});
        vault.save().unwrap();
        // Copy the WAL while open: closing checkpoints and deletes it, a crash would not.
        let sidecars = ["vault.sqlite3-wal", "vault.sqlite3-shm"];
        let saved: Vec<_> = sidecars
            .iter()
            .map(|name| fs::read(dir.path().join(name)).unwrap())
            .collect();
        assert!(!saved[0].is_empty());
        drop(vault);
        for (name, bytes) in sidecars.iter().zip(&saved) {
            fs::write(dir.path().join(name), bytes).unwrap();
        }
        Vault::reset(&path).unwrap();
        for name in sidecars {
            assert!(!dir.path().join(name).exists());
        }
        drop(Vault::create(&path, "another password").unwrap());
        let vault = Vault::unlock(&path, "another password").unwrap();
        assert_eq!(vault.data().global_context, serde_json::json!({}));
    }

    #[test]
    fn v4_databases_migrate_dashboards_and_revisions_to_dedicated_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        drop(Vault::create(&path, "fictional password").unwrap());
        {
            let database =
                crate::database::Database::open(&path, "fictional password", None).unwrap();
            let v4_config = serde_json::json!({
                "environments": [],
                "global_context": {},
                "dashboards": [{
                    "id": "dash-1",
                    "name": "Ops",
                    "default_environment_id": "env-1",
                    "widgets": [{
                        "id": "w-1",
                        "title": "Orders",
                        "spec": {"kind": "kpi", "model": "sale.order"}
                    }],
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-02T00:00:00Z"
                }],
                "dashboard_revisions": [{
                    "dashboard_id": "dash-1",
                    "replaced_at": "2026-01-02T00:00:00Z",
                    "replaced_by": "user",
                    "dashboard": {
                        "id": "dash-1",
                        "name": "Ops v0",
                        "widgets": [],
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-01-01T00:00:00Z"
                    }
                }],
                "views": [{
                    "id": "view-1",
                    "name": "Legacy View",
                    "model": "res.partner",
                    "domain": [],
                    "fields": ["name"],
                    "limit": 20,
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-01T00:00:00Z"
                }]
            });
            let encoded = serde_json::to_vec(&v4_config).unwrap();
            let conn = database.lock().unwrap();
            conn.execute_batch(
                "DROP TABLE dashboards; DROP TABLE dashboard_revisions; PRAGMA user_version=4;",
            )
            .unwrap();
            conn.execute("UPDATE config SET data=?1 WHERE id=1", [encoded.as_slice()])
                .unwrap();
        }

        let mut vault = Vault::unlock(&path, "fictional password").unwrap();
        assert_eq!(vault.data().dashboards.len(), 2);
        assert_eq!(vault.data().dashboards[0].id, "dash-1");
        assert_eq!(
            vault.data().dashboards[0].widgets[0].environment_ids,
            ["env-1"]
        );
        assert_eq!(vault.data().dashboards[1].id, "view-1");
        assert_eq!(vault.data().dashboard_revisions.len(), 1);
        assert_eq!(vault.data().dashboard_revisions[0].dashboard.name, "Ops v0");

        {
            let conn = vault.database.lock().unwrap();
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, crate::database::VERSION);
            let dash_rows: i64 = conn
                .query_row("SELECT count(*) FROM dashboards", [], |r| r.get(0))
                .unwrap();
            let rev_rows: i64 = conn
                .query_row("SELECT count(*) FROM dashboard_revisions", [], |r| r.get(0))
                .unwrap();
            assert_eq!((dash_rows, rev_rows), (2, 1));
            let raw_config: Vec<u8> = conn
                .query_row("SELECT data FROM config WHERE id=1", [], |r| r.get(0))
                .unwrap();
            let stored_json: serde_json::Value = serde_json::from_slice(&raw_config).unwrap();
            assert_eq!(stored_json["dashboards"], serde_json::json!([]));
            assert!(stored_json.get("dashboard_revisions").is_none());
            assert!(stored_json.get("views").is_none());
        }

        // Dashboards can exceed the 16 MiB config blob limit without failing save().
        let big_html = "x".repeat(500_000);
        for i in 0..36 {
            let dash: crate::dashboards::Dashboard = serde_json::from_value(serde_json::json!({
                "id": format!("big-{i}"),
                "name": format!("Big {i}"),
                "widgets": [{
                    "id": "art",
                    "title": "Art",
                    "environment_ids": ["env-1"],
                    "spec": { "kind": "artifact", "html": big_html, "datasets": [] }
                }],
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:00Z"
            }))
            .unwrap();
            vault.data_mut().dashboards.push(dash);
        }
        vault.save().unwrap();
        vault
            .database
            .sync_dashboards(&vault.data().dashboards, &vault.data().dashboard_revisions)
            .unwrap();
        drop(vault);

        let reopened = Vault::unlock(&path, "fictional password").unwrap();
        assert_eq!(reopened.data().dashboards.len(), 38);
        assert_eq!(reopened.data().dashboard_revisions.len(), 1);
        drop(reopened);

        // A settings update leaves the dashboard tables alone.
        let mut vault = Vault::unlock(&path, "fictional password").unwrap();
        vault.data_mut().dashboards.clear();
        vault
            .update(|data| {
                data.mcp_json = true;
                Ok(())
            })
            .unwrap();
        drop(vault);
        let reopened = Vault::unlock(&path, "fictional password").unwrap();
        assert!(reopened.data().mcp_json);
        assert_eq!(reopened.data().dashboards.len(), 38);
    }

    #[test]
    fn a_vault_with_settings_from_another_version_still_opens() {
        let mut saved = serde_json::to_value(VaultData::default()).unwrap();
        saved["settings"]["production_concurrency"] = serde_json::json!(2);
        saved["settings"]["approval_minutes"] = serde_json::json!(3);
        let data: VaultData = serde_json::from_value(saved).unwrap();
        assert_eq!(data.settings.approval_minutes, 3, "known settings are kept");
        // The window still gets an error for a setting that does not exist.
        assert!(
            serde_json::from_value::<Settings>(serde_json::json!({"production_concurrency": 2}))
                .is_err()
        );
    }
}
