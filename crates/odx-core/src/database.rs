//! Shared SQLCipher connection for configuration and audit while unlocked.
use crate::{
    config::VaultData,
    error::{OdxError, Result},
};
use rusqlite::{Connection, OpenFlags, Transaction};
use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use zeroize::Zeroizing;

/// Run synchronous SQLCipher I/O without releasing the guard. Yield Tokio workers on multithreaded runtimes; run directly elsewhere.
pub(crate) fn blocking<T>(f: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(f)
        }
        _ => f(),
    }
}

pub(crate) struct Database {
    pub path: PathBuf,
    connection: Mutex<Connection>,
}
/// Storage version. Raise it also when the stored JSON only gains a field: an older Odx would open the vault, ignore
/// the field and lose it on its next save, instead of refusing the vault. tests/it/vault_format.rs checks it.
pub(crate) const VERSION: i64 = 6;
/// Largest serialized configuration, written and read.
const MAX_CONFIG_BYTES: usize = 16 * 1024 * 1024;
/// Serialize the configuration, enforcing the size limit.
pub(crate) fn encode_config(data: &VaultData) -> Result<Zeroizing<Vec<u8>>> {
    let clear = Zeroizing::new(serde_json::to_vec(data)?);
    if clear.len() > MAX_CONFIG_BYTES {
        return Err(OdxError::validation(
            "validation.settings.config_too_large",
            "configuration exceeds 16 MiB",
        ));
    }
    Ok(clear)
}
impl Database {
    pub fn create(path: &Path, password: &str, data: &VaultData) -> Result<Self> {
        if password.is_empty() {
            return Err(OdxError::validation(
                "validation.vault.password_empty",
                "password cannot be empty",
            ));
        }
        fs::create_dir_all(path.parent().ok_or(OdxError::Persistence)?)?;
        OpenOptions::new().write(true).create_new(true).open(path)?;
        let result = (|| {
            let mut connection = Self::connection(path, password)?;
            // Use rollback journal until publication so the temporary database is a single file.
            connection
                .execute_batch("PRAGMA journal_mode=DELETE; PRAGMA auto_vacuum=INCREMENTAL;")?;
            let tx = connection.transaction()?;
            tx.execute_batch(include_str!("storage.sql"))?;
            let clear = encode_config(data)?;
            tx.execute(
                "INSERT INTO config(id,data) VALUES(1,?1)",
                [clear.as_slice()],
            )?;
            sync_dashboards_tx(&tx, &data.dashboards, &data.dashboard_revisions)?;
            tx.commit()?;
            Ok(Self {
                path: path.to_owned(),
                connection: Mutex::new(connection),
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }
    /// Open and migrate. An older vault is first copied into `backups`, if given: the version that wrote it cannot
    /// open the migrated one.
    pub fn open(path: &Path, password: &str, backups: Option<&Path>) -> Result<Self> {
        let database = Self {
            path: path.to_owned(),
            connection: Mutex::new(Self::connection(path, password)?),
        };
        let version: i64 = database
            .lock()?
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        // v3 shipped in 0.1.0-alpha.1; older storage never left development.
        if !(3..=VERSION).contains(&version) {
            return Err(OdxError::validation(
                "validation.vault.version_unsupported",
                "the vault was saved by a newer version of Odx",
            ));
        }
        if version < VERSION {
            if let Some(folder) = backups {
                crate::backup::write_beside(&database, folder).map_err(|error| {
                    crate::log(format_args!(
                        "the vault was not copied before its migration: {error}"
                    ));
                    OdxError::validation(
                        "validation.vault.copy_failed",
                        "the vault could not be copied before updating it",
                    )
                })?;
            }
            // Failure preserves the original database.
            database.transaction(|tx| {
                if version == 3 {
                    migrate_v4(tx)?;
                }
                if version <= 4 {
                    migrate_v5(tx)?;
                }
                // v5→v6: no table changes; alpha.12 added fields that older versions drop.
                tx.pragma_update(None, "user_version", VERSION)?;
                Ok(())
            })?;
        }
        // Not a version bump: older binaries ignore extra indexes and tables. Built once on databases that predate them.
        database.lock()?.execute_batch(
            "CREATE INDEX IF NOT EXISTS activity_environment_date ON activity(environment_id,at DESC,activity_key DESC);
            CREATE INDEX IF NOT EXISTS activity_client_date ON activity(client_id,at DESC,activity_key DESC);
            CREATE TABLE IF NOT EXISTS extensions (id TEXT PRIMARY KEY, kind TEXT NOT NULL, updated_at TEXT NOT NULL, data BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS undo (activity_key TEXT PRIMARY KEY, data BLOB NOT NULL);
            CREATE TRIGGER IF NOT EXISTS undo_added AFTER INSERT ON undo BEGIN UPDATE metadata SET history_bytes=history_bytes+length(new.data) WHERE id=1; END;
            CREATE TRIGGER IF NOT EXISTS undo_removed AFTER DELETE ON undo BEGIN UPDATE metadata SET history_bytes=history_bytes-length(old.data) WHERE id=1; END;
            CREATE TRIGGER IF NOT EXISTS undo_forgotten AFTER DELETE ON activity BEGIN DELETE FROM undo WHERE activity_key=old.activity_key; END;",
        )?;
        Ok(database)
    }
    /// Published vault connection: encrypted WAL with full synchronization per commit.
    pub fn open_live(path: &Path, password: &str) -> Result<Self> {
        let folder = crate::backup::folder_beside(path);
        let database = Self::open(path, password, Some(&folder))?;
        database.set_journal("WAL")?;
        Ok(database)
    }
    fn set_journal(&self, mode: &str) -> Result<()> {
        let applied: String =
            self.lock()?
                .query_row(&format!("PRAGMA journal_mode={mode}"), [], |r| r.get(0))?;
        if !applied.eq_ignore_ascii_case(mode) {
            return Err(OdxError::Persistence);
        }
        Ok(())
    }
    fn connection(path: &Path, password: &str) -> Result<Connection> {
        if password.is_empty() {
            return Err(OdxError::UnlockFailed);
        }
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let password = crate::security::Secret::new(password)?;
        let length = i32::try_from(password.as_str().len()).map_err(|_| OdxError::UnlockFailed)?;
        // SAFETY: exclusive connection and valid UTF-8 buffer during the call; SQLCipher copies the key.
        let keyed = unsafe {
            rusqlite::ffi::sqlite3_key(
                connection.handle(),
                password.as_str().as_ptr().cast(),
                length,
            )
        };
        if keyed != rusqlite::ffi::SQLITE_OK {
            return Err(OdxError::UnlockFailed);
        }
        let cipher: String = connection.query_row("PRAGMA cipher_version", [], |r| r.get(0))?;
        if cipher.is_empty() {
            return Err(OdxError::Persistence);
        }
        connection.execute_batch("PRAGMA cipher_compatibility=4; PRAGMA cipher_memory_security=ON; PRAGMA temp_store=MEMORY;")?;
        connection
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|_| OdxError::UnlockFailed)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;
            PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA max_page_count=98304;",
        )?;
        Ok(connection)
    }
    pub fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.connection.lock().map_err(|_| OdxError::Persistence)
    }
    pub fn transaction<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let mut connection = self.lock()?;
        let tx = connection.transaction()?;
        let result = f(&tx)?;
        tx.commit()?;
        Ok(result)
    }
    /// A compact copy of the whole database at `target` (a new file), encrypted with the same password.
    pub fn copy_to(&self, target: &Path) -> Result<()> {
        // SQLite would create it readable by others; it accepts an empty file.
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(target)?;
        self.lock()?
            .execute(
                "VACUUM INTO ?1",
                [target.to_str().ok_or(OdxError::Persistence)?],
            )
            .map_err(|error| {
                // OdxError keeps no cause, and a full disk is the usual one.
                crate::log(format_args!("the vault could not be copied: {error}"));
                OdxError::Persistence
            })?;
        file.sync_all()?;
        Ok(())
    }
    /// Close this database leaving a single file, with no journal beside it.
    pub fn close_as_file(self) -> Result<()> {
        self.set_journal("DELETE")
    }
    pub fn load(&self) -> Result<VaultData> {
        let conn = self.lock()?;
        let clear = Zeroizing::new(conn.query_row(
            "SELECT data FROM config WHERE id=1",
            [],
            |r| r.get::<_, Vec<u8>>(0),
        )?);
        if clear.len() > MAX_CONFIG_BYTES {
            return Err(OdxError::Persistence);
        }
        let mut data: VaultData =
            serde_json::from_slice(&clear).map_err(crate::security::decode_error)?;
        let config_dashboards = std::mem::take(&mut data.dashboards);
        let config_revisions = std::mem::take(&mut data.dashboard_revisions);

        let mut dash_stmt = conn.prepare("SELECT data FROM dashboards ORDER BY rowid ASC")?;
        let dash_rows = dash_stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        for row in dash_rows {
            let blob = row?;
            let mut dash: crate::dashboards::Dashboard =
                serde_json::from_slice(&blob).map_err(crate::security::decode_error)?;
            dash.move_default_environment_into_widgets();
            data.dashboards.push(dash);
        }
        for dash in config_dashboards {
            if !data
                .dashboards
                .iter()
                .any(|existing| existing.id == dash.id)
            {
                data.dashboards.push(dash);
            }
        }

        let mut rev_stmt = conn.prepare("SELECT data FROM dashboard_revisions ORDER BY id ASC")?;
        let rev_rows = rev_stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        for row in rev_rows {
            let blob = row?;
            let rev: crate::dashboards::DashboardRevision =
                serde_json::from_slice(&blob).map_err(crate::security::decode_error)?;
            data.dashboard_revisions.push(rev);
        }
        for rev in config_revisions {
            if !data.dashboard_revisions.iter().any(|existing| {
                existing.dashboard_id == rev.dashboard_id && existing.replaced_at == rev.replaced_at
            }) {
                data.dashboard_revisions.push(rev);
            }
        }

        Ok(data)
    }
    pub fn sync_dashboards(
        &self,
        dashboards: &[crate::dashboards::Dashboard],
        revisions: &[crate::dashboards::DashboardRevision],
    ) -> Result<()> {
        self.transaction(|tx| sync_dashboards_tx(tx, dashboards, revisions))
    }
    /// Rewrite one stored dashboard; the others and every revision stay as they are.
    pub(crate) fn update_dashboard(&self, dashboard: &crate::dashboards::Dashboard) -> Result<()> {
        let data = serde_json::to_vec(dashboard)?;
        self.transaction(|tx| {
            tx.execute(
                "UPDATE dashboards SET updated_at=?2, data=?3 WHERE id=?1",
                rusqlite::params![
                    dashboard.id,
                    dashboard.updated_at.to_rfc3339(),
                    data.as_slice()
                ],
            )?;
            Ok(())
        })
    }
    pub fn rekey(&self, current: &str, new: &str) -> Result<()> {
        if new.is_empty() {
            return Err(OdxError::validation(
                "validation.vault.password_empty",
                "password cannot be empty",
            ));
        }
        // Verify the current password without retaining or logging it.
        drop(Self::open(&self.path, current, None)?);
        let password = crate::security::Secret::new(new)?;
        let length = i32::try_from(password.as_str().len()).map_err(|_| OdxError::Persistence)?;
        let connection = self.lock()?;
        // SQLCipher does not document WAL rekey; checkpoint and switch to rollback journal.
        connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        let applied: String =
            connection.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
        if !applied.eq_ignore_ascii_case("delete") {
            return Err(OdxError::Persistence);
        }
        // SAFETY: the mutex excludes other connection users; the key lives through rekey.
        let rekeyed = unsafe {
            rusqlite::ffi::sqlite3_rekey(
                connection.handle(),
                password.as_str().as_ptr().cast(),
                length,
            )
        };
        drop(connection);
        // The new password is in force from here: a failed WAL restore must not report the change as failed,
        // or the user keeps the old password and is locked out.
        let restored = self.set_journal("WAL");
        if rekeyed != rusqlite::ffi::SQLITE_OK {
            return Err(OdxError::Persistence);
        }
        if let Err(error) = restored {
            crate::log(format_args!(
                "password changed, but WAL could not be restored: {error}"
            ));
        }
        Ok(())
    }
}

/// Insert dashboards and revisions into their dedicated tables within `tx`.
fn insert_dashboards_tx(
    tx: &Transaction<'_>,
    dashboards: &[crate::dashboards::Dashboard],
    revisions: &[crate::dashboards::DashboardRevision],
) -> Result<()> {
    if !dashboards.is_empty() {
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO dashboards(id, updated_at, data) VALUES(?1, ?2, ?3)",
        )?;
        for dash in dashboards {
            let data = serde_json::to_vec(dash)?;
            stmt.execute(rusqlite::params![
                dash.id,
                dash.updated_at.to_rfc3339(),
                data.as_slice()
            ])?;
        }
    }
    if !revisions.is_empty() {
        let mut stmt = tx.prepare(
            "INSERT INTO dashboard_revisions(dashboard_id, replaced_at, replaced_by, bytes, data) VALUES(?1, ?2, ?3, ?4, ?5)",
        )?;
        for rev in revisions {
            let data = serde_json::to_vec(rev)?;
            let bytes = i64::try_from(data.len()).map_err(|_| OdxError::Persistence)?;
            stmt.execute(rusqlite::params![
                rev.dashboard_id,
                rev.replaced_at.to_rfc3339(),
                rev.replaced_by,
                bytes,
                data.as_slice()
            ])?;
        }
    }
    Ok(())
}

/// Persist all dashboards and revisions in their dedicated tables within `tx`.
pub(crate) fn sync_dashboards_tx(
    tx: &Transaction<'_>,
    dashboards: &[crate::dashboards::Dashboard],
    revisions: &[crate::dashboards::DashboardRevision],
) -> Result<()> {
    tx.execute("DELETE FROM dashboards", [])?;
    tx.execute("DELETE FROM dashboard_revisions", [])?;
    insert_dashboards_tx(tx, dashboards, revisions)
}

/// v3→v4: persisted Shell sessions.
fn migrate_v4(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE shell_sessions (id INTEGER PRIMARY KEY CHECK(id=1), data BLOB NOT NULL);
        PRAGMA user_version=4;",
    )?;
    Ok(())
}

/// v4→v5: dedicated tables for dashboards and dashboard revisions.
fn migrate_v5(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS dashboards (
            id TEXT PRIMARY KEY,
            updated_at TEXT NOT NULL,
            data BLOB NOT NULL
        );
        CREATE TABLE IF NOT EXISTS dashboard_revisions (
            id INTEGER PRIMARY KEY,
            dashboard_id TEXT NOT NULL,
            replaced_at TEXT NOT NULL,
            replaced_by TEXT NOT NULL,
            bytes INTEGER NOT NULL,
            data BLOB NOT NULL
        );
        CREATE INDEX IF NOT EXISTS dashboard_revisions_dash ON dashboard_revisions(dashboard_id, replaced_at DESC);
        CREATE INDEX IF NOT EXISTS dashboard_revisions_time ON dashboard_revisions(replaced_at ASC);",
    )?;
    let clear = Zeroizing::new(tx.query_row("SELECT data FROM config WHERE id=1", [], |r| {
        r.get::<_, Vec<u8>>(0)
    })?);
    if clear.len() > MAX_CONFIG_BYTES {
        return Err(OdxError::Persistence);
    }
    let data: VaultData = serde_json::from_slice(&clear).map_err(crate::security::decode_error)?;
    insert_dashboards_tx(tx, &data.dashboards, &data.dashboard_revisions)?;
    let stripped = encode_config(&data)?;
    tx.execute(
        "UPDATE config SET data=?1 WHERE id=1",
        [stripped.as_slice()],
    )?;
    tx.execute_batch("PRAGMA user_version=5;")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        audit::{AuditEvent, AuditLog},
        vault::Vault,
    };

    fn counters(vault: &Vault) -> (i64, i64) {
        vault
            .database
            .lock()
            .unwrap()
            .query_row(
                "SELECT history_bytes,(SELECT SUM(bytes) FROM audit_events) FROM metadata",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }

    fn journal(vault: &Vault) -> String {
        let mode: String = vault
            .database
            .lock()
            .unwrap()
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        mode
    }

    #[test]
    fn a_shell_command_inserts_a_row_without_rewriting_the_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::create(dir.path().join("vault.sqlite3"), "fixture password").unwrap();
        let config = || -> Vec<u8> {
            vault
                .database
                .lock()
                .unwrap()
                .query_row("SELECT data FROM config", [], |r| r.get(0))
                .unwrap()
        };
        let before = config();
        vault.shell_history_add("count res.partner", None).unwrap();
        assert_eq!(config(), before);
        let rows: i64 = vault
            .database
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM shell_history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn published_vault_uses_wal_and_rekey_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        let mut vault = Vault::create(&path, "fixture password").unwrap();
        assert_eq!(journal(&vault), "wal");
        vault.data_mut().global_context = serde_json::json!({"tz": "UTC"});
        vault.save().unwrap();
        vault
            .database
            .rekey("fixture password", "new fixture password")
            .unwrap();
        assert_eq!(journal(&vault), "wal");
        vault.data_mut().global_context = serde_json::json!({"tz": "Europe/Madrid"});
        vault.save().unwrap();
        drop(vault);
        // Closing the last connection leaves no WAL beside the vault.
        assert!(!dir.path().join("vault.sqlite3-wal").exists());
        assert!(Vault::unlock(&path, "fixture password").is_err());
        let vault = Vault::unlock(&path, "new fixture password").unwrap();
        assert_eq!(journal(&vault), "wal");
        assert_eq!(vault.data().global_context["tz"], "Europe/Madrid");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn save_inside_a_multi_thread_runtime_uses_block_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut vault =
            Vault::create(dir.path().join("vault.sqlite3"), "fixture password").unwrap();
        // Verify block_in_place on a multithreaded runtime.
        vault.data_mut().global_context = serde_json::json!({"tz": "UTC"});
        vault.save().unwrap();
        assert_eq!(
            vault.database.load().unwrap().global_context,
            serde_json::json!({"tz": "UTC"})
        );
    }

    #[test]
    fn retention_counts_audit_content_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.sqlite3");
        let vault = Vault::create(&path, "fixture password").unwrap();
        let event = AuditEvent {
            request_id: Some("fixture".into()),
            details: None,
            at: chrono::Utc::now(),
            client_id: None,
            environment_id: "fixture".into(),
            operation: "write:res.partner".into(),
            outcome: crate::audit::AuditOutcome::Pending.as_str().into(),
        };
        let audit = AuditLog::for_vault(&vault);
        audit.append(&event).unwrap();
        audit.append(&event).unwrap();
        let (counted, stored) = counters(&vault);
        assert_eq!(
            counted, stored,
            "exclude the activity projection from the total"
        );
    }
}
