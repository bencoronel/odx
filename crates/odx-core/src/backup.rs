//! Encrypted copies of the vault: one a day while it is unlocked, and any the user asks for.
use crate::{
    error::{OdxError, Result},
    execution::Core,
    vault::Vault,
};
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Days with a backup that are kept; every backup of those days stays.
const KEPT_DAYS: usize = 7;
/// A failed daily backup (a disk that is not mounted) waits this long to try again.
const RETRY: Duration = Duration::from_secs(3600);
const PREFIX: &str = "odx-vault-";
const SUFFIX: &str = ".sqlite3";

/// The user's choices, kept in the vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    pub enabled: bool,
    /// `backups` beside the vault when empty.
    pub folder: Option<String>,
    pub last_at: Option<DateTime<Utc>>,
}
impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            folder: None,
            last_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct BackupFile {
    pub path: String,
    pub name: String,
    #[cfg_attr(test, ts(as = "String"))]
    pub at: DateTime<Utc>,
    #[cfg_attr(test, ts(type = "number"))]
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    test,
    derive(ts_rs::TS),
    ts(export, export_to = "../../../apps/desktop/src/bindings/")
)]
pub struct BackupView {
    pub enabled: bool,
    /// Where backups go now.
    pub folder: String,
    /// The user chose the folder.
    pub custom: bool,
    /// Newest first.
    pub files: Vec<BackupFile>,
    /// Code of the last failure, until one succeeds.
    #[cfg_attr(test, ts(optional = nullable))]
    pub error: Option<String>,
}

/// The last failure and when it happened.
pub(crate) type BackupFailure = std::sync::Mutex<Option<(Instant, &'static str)>>;

/// The day in a backup's name (`odx-vault-2026-12-23-154000.sqlite3`); `None` for any other file.
fn day(name: &str) -> Option<&str> {
    let stamp = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d-%H%M%S").ok()?;
    stamp.get(..10)
}

/// The backups in `folder`, newest first; none when it cannot be read.
fn list(folder: &Path) -> Vec<BackupFile> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            day(&name)?;
            let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some(BackupFile {
                path: entry.path().to_str()?.to_owned(),
                name,
                at: meta.modified().ok()?.into(),
                bytes: meta.len(),
            })
        })
        .collect();
    files.sort_by(|a, b| b.name.cmp(&a.name));
    files
}

/// Copy the vault into `folder` and drop the backups of older days.
fn write(vault: &crate::database::Database, folder: &Path, now: DateTime<Local>) -> Result<()> {
    let partial = folder.join(format!("{PREFIX}partial"));
    crate::vault::remove_stale(&partial)?;
    let copied = vault.copy_to(&partial).and_then(|()| {
        let name = format!("{PREFIX}{}{SUFFIX}", now.format("%Y-%m-%d-%H%M%S"));
        Ok(fs::rename(&partial, folder.join(name))?)
    });
    if copied.is_err() {
        let _ = fs::remove_file(&partial);
        return copied;
    }
    let files = list(folder);
    let days: BTreeSet<&str> = files.iter().filter_map(|f| day(&f.name)).collect();
    let kept: BTreeSet<&str> = days.into_iter().rev().take(KEPT_DAYS).collect();
    for old in files
        .iter()
        .filter(|f| day(&f.name).is_some_and(|d| !kept.contains(d)))
    {
        // The new copy is safe already: an old one that stays is no reason to report a failure.
        let _ = fs::remove_file(&old.path);
    }
    Ok(())
}

/// The default folder: `backups` beside the vault.
pub(crate) fn folder_beside(vault: &Path) -> PathBuf {
    vault
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
}
fn create_folder(folder: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    Ok(builder.recursive(true).create(folder)?)
}
/// Copy the vault into the default `folder`, as a daily backup.
pub(crate) fn write_beside(vault: &crate::database::Database, folder: &Path) -> Result<()> {
    create_folder(folder)?;
    write(vault, folder, Local::now())
}

fn folder_missing() -> OdxError {
    OdxError::validation(
        "validation.backup.folder_missing",
        "the backup folder does not exist or cannot be written",
    )
}

impl Core {
    fn default_backup_folder(&self) -> PathBuf {
        folder_beside(&self.path)
    }
    /// The folder in use, ready to write. A chosen one is never created: it may be a disk that is not mounted.
    fn backup_folder(&self, settings: &BackupSettings) -> Result<PathBuf> {
        let Some(folder) = &settings.folder else {
            let folder = self.default_backup_folder();
            create_folder(&folder)?;
            return Ok(folder);
        };
        let folder = PathBuf::from(folder);
        if !folder.is_absolute() || !folder.is_dir() {
            return Err(folder_missing());
        }
        Ok(folder)
    }
    /// Backups the lock screen can offer: the chosen folder is inside the vault, so only the default one is known.
    pub fn local_backups(&self) -> Vec<BackupFile> {
        list(&self.default_backup_folder())
    }
    pub async fn backups(&self) -> Result<BackupView> {
        let settings = self.inner.lock().await.vault()?.data().backup.clone();
        let folder = match &settings.folder {
            Some(folder) => PathBuf::from(folder),
            None => self.default_backup_folder(),
        };
        Ok(BackupView {
            enabled: settings.enabled,
            custom: settings.folder.is_some(),
            files: list(&folder),
            folder: folder.display().to_string(),
            error: self
                .backup_failure
                .lock()
                .ok()
                .and_then(|failure| failure.map(|(_, code)| code.to_owned())),
        })
    }
    /// Turn the daily backup on or off and choose its folder (`None`: beside the vault).
    pub async fn save_backup_settings(
        &self,
        enabled: bool,
        folder: Option<String>,
    ) -> Result<BackupView> {
        let folder = folder.filter(|folder| !folder.trim().is_empty());
        let mut s = self.inner.lock().await;
        let vault = s.vault_mut()?;
        let next = BackupSettings {
            enabled,
            folder,
            last_at: vault.data().backup.last_at,
        };
        self.backup_folder(&next)?;
        vault.update(|data| {
            data.backup = next;
            Ok(())
        })?;
        drop(s);
        self.set_backup_failure(None);
        self.backups().await
    }
    fn set_backup_failure(&self, failure: Option<(Instant, &'static str)>) {
        *self
            .backup_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = failure;
    }
    /// Copy the vault now.
    pub async fn backup_now(&self) -> Result<BackupView> {
        let (database, settings) = {
            let s = self.inner.lock().await;
            let vault = s.vault()?;
            (vault.database.clone(), vault.data().backup.clone())
        };
        let result = async {
            let folder = self.backup_folder(&settings)?;
            tokio::task::spawn_blocking(move || write(&database, &folder, Local::now()))
                .await
                .map_err(|_| OdxError::Persistence)?
        }
        .await;
        if let Err(error) = result {
            self.set_backup_failure(Some((Instant::now(), error.code())));
            return Err(error);
        }
        self.set_backup_failure(None);
        self.inner.lock().await.vault_mut()?.update(|data| {
            data.backup.last_at = Some(Utc::now());
            Ok(())
        })?;
        self.backups().await
    }
    /// The backup of today, when there is none yet. `Err` only the first time it fails, so it is told once.
    pub async fn backup_if_due(&self) -> Result<()> {
        let today = Local::now().date_naive();
        {
            let s = self.inner.lock().await;
            let Ok(vault) = s.vault() else { return Ok(()) };
            let backup = &vault.data().backup;
            let done = backup
                .last_at
                .is_some_and(|at| at.with_timezone(&Local).date_naive() == today);
            if !backup.enabled || done {
                return Ok(());
            }
        }
        let failed = *self
            .backup_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if failed.is_some_and(|(at, _)| at.elapsed() < RETRY) {
            return Ok(());
        }
        match self.backup_now().await {
            // Locked meanwhile: not a failure of the backup.
            Err(error) if failed.is_none() && !matches!(error, OdxError::Locked) => Err(error),
            _ => Ok(()),
        }
    }
    /// Replace a locked or missing vault with a backup, opened with the password it had then. The current files are
    /// set aside as in `reset`; a wrong password or a damaged file changes nothing.
    pub async fn restore_backup(&self, file: &str, password: &str) -> Result<()> {
        let mut s = self.inner.lock().await;
        if s.vault.is_some() {
            return Err(OdxError::validation(
                "validation.vault.already_unlocked",
                "vault already unlocked",
            ));
        }
        let (path, file, password) = (
            self.path.clone(),
            PathBuf::from(file),
            zeroize::Zeroizing::new(password.to_owned()),
        );
        tokio::task::spawn_blocking(move || Vault::restore(&path, &file, &password))
            .await
            .map_err(|_| OdxError::Persistence)??;
        // Supersede an unlock still running its KDF on the old files.
        s.session = s.session.wrapping_add(1);
        self.session_watch.send_replace(s.session);
        self.clear_all_credential_profiles();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn core(dir: &Path) -> std::sync::Arc<Core> {
        let core = Core::new(dir.join("vault.sqlite3")).unwrap();
        core.create("fixture password").await.unwrap();
        core
    }

    #[tokio::test]
    async fn a_backup_is_encrypted_and_restores_what_it_held() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let file = core.backup_now().await.unwrap().files[0].clone();
        let bytes = fs::read(&file.path).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3"));
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &fs::metadata(&file.path).unwrap().permissions()
            ) & 0o777,
            0o600
        );
        core.set_mcp_json(true).await.unwrap();
        // Only a locked vault is replaced.
        assert!(
            core.restore_backup(&file.path, "fixture password")
                .await
                .is_err()
        );
        core.change_password("fixture password", "another password")
            .await
            .unwrap();
        core.lock().await;

        assert!(matches!(
            core.restore_backup(&file.path, "another password").await,
            Err(OdxError::UnlockFailed)
        ));
        core.unlock("another password").await.unwrap();
        assert!(core.mcp_json().await.unwrap(), "untouched");
        core.lock().await;

        assert_eq!(core.local_backups().len(), 1);
        core.restore_backup(&file.path, "fixture password")
            .await
            .unwrap();
        assert!(core.unlock("another password").await.is_err());
        core.unlock("fixture password").await.unwrap();
        assert!(!core.mcp_json().await.unwrap());
        // The replaced vault is still there, and so is the backup.
        assert!(fs::read_dir(dir.path()).unwrap().any(|e| {
            let e = e.unwrap();
            e.file_name().to_string_lossy().starts_with("reset-")
                && e.path().join("vault.sqlite3").is_file()
        }));
        assert!(Path::new(&file.path).is_file());
    }

    #[tokio::test]
    async fn a_missing_vault_can_start_from_a_backup() {
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = core(old.path()).await.backup_now().await.unwrap().files[0].clone();
        let fresh = Core::new(new.path().join("vault.sqlite3")).unwrap();
        fresh
            .restore_backup(&file.path, "fixture password")
            .await
            .unwrap();
        fresh.unlock("fixture password").await.unwrap();
    }

    #[tokio::test]
    async fn one_a_day_and_a_failure_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.backup_if_due().await.unwrap();
        core.backup_if_due().await.unwrap();
        assert_eq!(core.backups().await.unwrap().files.len(), 1);

        // A chosen folder has to exist, and is not created when it goes away.
        let disk = tempfile::tempdir().unwrap();
        let chosen = disk.path().join("usb");
        let folder = Some(chosen.display().to_string());
        assert!(
            core.save_backup_settings(true, folder.clone())
                .await
                .is_err()
        );
        fs::create_dir(&chosen).unwrap();
        core.save_backup_settings(true, folder).await.unwrap();
        fs::remove_dir(&chosen).unwrap();
        core.inner
            .lock()
            .await
            .vault_mut()
            .unwrap()
            .data_mut()
            .backup
            .last_at = None;
        assert!(core.backup_if_due().await.is_err());
        assert!(core.backup_if_due().await.is_ok());
        assert!(!chosen.exists());
        let view = core.backups().await.unwrap();
        assert_eq!(
            view.error.as_deref(),
            Some("validation.backup.folder_missing")
        );
        // Turned off, or fixed: no failure left.
        assert_eq!(
            core.save_backup_settings(false, None).await.unwrap().error,
            None
        );
        core.backup_if_due().await.unwrap();
        assert_eq!(core.backups().await.unwrap().files.len(), 1);
    }

    #[tokio::test]
    async fn seven_days_stay_and_other_files_are_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let folder = dir.path().join("backups");
        fs::create_dir(&folder).unwrap();
        let old: Vec<_> = (1..=8)
            .map(|d| format!("odx-vault-2020-01-0{d}-101010.sqlite3"))
            .collect();
        for name in old.iter().map(String::as_str).chain([
            "odx-vault-2020-01-08-202020.sqlite3",
            "odx-vault-mine.sqlite3",
            "notes.txt",
        ]) {
            fs::write(folder.join(name), "x").unwrap();
        }
        // Today and the six newest days, with both copies of the 8th.
        assert_eq!(core.backup_now().await.unwrap().files.len(), 8);
        assert!(!folder.join(&old[1]).exists());
        assert!(folder.join(&old[2]).exists());
        assert!(
            folder.join("odx-vault-mine.sqlite3").exists() && folder.join("notes.txt").exists()
        );
    }
}
