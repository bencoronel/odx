//! Vault backups, the folders agents can upload from, and the system dialog that picks a folder or a backup.
use super::AppError;
use odx_core::{BackupFile, BackupView, Core};
use std::sync::Arc;
use tauri::State;
use zeroize::Zeroizing;

#[tauri::command]
pub async fn backups_get(core: State<'_, Arc<Core>>) -> Result<BackupView, AppError> {
    core.backups().await.map_err(AppError::from)
}
/// Backups beside the vault, for the lock screen.
#[tauri::command]
pub async fn backups_local(core: State<'_, Arc<Core>>) -> Result<Vec<BackupFile>, AppError> {
    let core = core.inner().clone();
    super::blocking(move || core.local_backups()).await
}
#[tauri::command]
pub async fn backup_settings_set(
    enabled: bool,
    folder: Option<String>,
    core: State<'_, Arc<Core>>,
) -> Result<BackupView, AppError> {
    core.save_backup_settings(enabled, folder)
        .await
        .map_err(AppError::from)
}
#[tauri::command]
pub async fn backup_now(core: State<'_, Arc<Core>>) -> Result<BackupView, AppError> {
    core.backup_now().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn backup_restore(
    path: String,
    password: String,
    core: State<'_, Arc<Core>>,
) -> Result<(), AppError> {
    let password = Zeroizing::new(password);
    core.restore_backup(&path, &password)
        .await
        .map_err(AppError::from)
}

#[tauri::command]
pub async fn upload_folders_get(core: State<'_, Arc<Core>>) -> Result<Vec<String>, AppError> {
    core.upload_folders().await.map_err(AppError::from)
}
#[tauri::command]
pub async fn upload_folders_set(
    folders: Vec<String>,
    core: State<'_, Arc<Core>>,
) -> Result<Vec<String>, AppError> {
    core.save_upload_folders(folders)
        .await
        .map_err(AppError::from)
}

/// Ask for a folder, or for a file when `folder` is false; `None` when the user cancels.
#[cfg(target_os = "linux")]
#[tauri::command]
pub async fn path_pick(
    folder: bool,
    title: String,
    window: tauri::WebviewWindow,
) -> Result<Option<String>, AppError> {
    use gtk::prelude::{FileChooserExt, NativeDialogExt};
    let (send, picked) = tokio::sync::oneshot::channel();
    let parent = window.clone();
    window
        .run_on_main_thread(move || {
            let action = if folder {
                gtk::FileChooserAction::SelectFolder
            } else {
                gtk::FileChooserAction::Open
            };
            let dialog = gtk::FileChooserNative::new(
                Some(&title),
                parent.gtk_window().ok().as_ref(),
                action,
                None,
                None,
            );
            // The handler keeps the dialog alive until it answers.
            let open = std::cell::RefCell::new(Some((send, dialog.clone())));
            dialog.connect_response(move |_, response| {
                if let Some((send, dialog)) = open.take() {
                    let path = (response == gtk::ResponseType::Accept)
                        .then(|| dialog.filename())
                        .flatten();
                    let _ = send.send(path);
                    dialog.destroy();
                }
            });
            dialog.show();
        })
        .map_err(|_| AppError::new("system.operation_failed"))?;
    let path = picked
        .await
        .map_err(|_| AppError::new("system.operation_failed"))?;
    path.map(|path| path.into_os_string().into_string())
        .transpose()
        .map_err(|_| AppError::new("app.invalid_input"))
}
