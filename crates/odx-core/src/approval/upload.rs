//! The local file a pending write sends: only from folders the user authorized, and read again when sending. An approval
//! holds its path and hash, not its content.
use crate::{
    error::{OdxError, Result},
    execution::Core,
    limits::DownloadPermit,
};
use serde_json::Value;
use std::{
    ffi::CString,
    fs,
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FOLDERS: usize = 20;

/// The file a pending write sends, and the field it fills.
#[derive(Debug, Clone)]
pub(crate) struct Upload {
    pub(crate) path: PathBuf,
    pub(crate) sha256: String,
    pub(crate) field: String,
}

pub(crate) struct LocalFile {
    pub(crate) path: PathBuf,
    pub(crate) content: Vec<u8>,
    pub(crate) sha256: String,
}

/// Open `relative` inside `folder` one step at a time, following no link: nobody can swap a part of the path in between.
fn open_inside(folder: &Path, relative: &Path) -> io::Result<fs::File> {
    let mut at = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(folder)?;
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part.as_os_str().as_bytes())?;
        let kind = if parts.peek().is_some() {
            libc::O_DIRECTORY
        } else {
            // A pipe must not block the open; it is refused below.
            libc::O_NONBLOCK
        };
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | kind;
        // SAFETY: `at` is an open directory and `name` a NUL-terminated string, both alive during the call.
        let fd = unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned this descriptor and nothing else owns it.
        at = unsafe { fs::File::from_raw_fd(fd) };
    }
    Ok(at)
}

fn unreadable(path: &Path, why: impl std::fmt::Display) -> OdxError {
    OdxError::validation(
        "validation.upload.unreadable",
        format!("cannot read {}: {why}", path.display()),
    )
}

/// Read a file the user allows to upload: inside one of `folders` once links are resolved, and not hidden there.
fn read_file(folders: &[String], path: &Path) -> Result<LocalFile> {
    if folders.is_empty() {
        return Err(OdxError::validation(
            "validation.upload.no_folders",
            "the user has not authorized any folder for uploads; they can add one in Odx, Settings > Security > Files agents can upload",
        ));
    }
    if !path.is_absolute() {
        return Err(unreadable(path, "the path must be absolute"));
    }
    let real = fs::canonicalize(path).map_err(|error| unreadable(path, error))?;
    let hidden = |part: Component| part.as_os_str().as_bytes().starts_with(b".");
    let (folder, relative) = folders
        .iter()
        .filter_map(|folder| {
            let folder = fs::canonicalize(folder).ok()?;
            let relative = real.strip_prefix(&folder).ok()?.to_owned();
            Some((folder, relative))
        })
        .find(|(_, relative)| !relative.components().any(hidden))
        .ok_or_else(|| {
            OdxError::validation(
                "validation.upload.outside",
                format!(
                    "{} is outside the folders the user authorized for uploads, or hidden in them: {}",
                    real.display(),
                    folders.join(", ")
                ),
            )
        })?;
    let file = open_inside(&folder, &relative).map_err(|error| unreadable(&real, error))?;
    let size = file.metadata().map_err(|error| unreadable(&real, error))?;
    if !size.is_file() {
        return Err(unreadable(&real, "not a regular file"));
    }
    let mut content = Vec::with_capacity(size.len().min(MAX_BYTES) as usize);
    // It may grow after the check: never read past the limit.
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut content)
        .map_err(|error| unreadable(&real, error))?;
    if content.is_empty() {
        return Err(unreadable(&real, "the file is empty"));
    }
    if content.len() as u64 > MAX_BYTES {
        return Err(OdxError::validation(
            "validation.upload.too_large",
            format!("{} exceeds the 32 MiB upload limit", real.display()),
        ));
    }
    libsodium_rs::ensure_init().map_err(|_| OdxError::Persistence)?;
    let sha256 = libsodium_rs::utils::bin2hex(&libsodium_rs::crypto_hash::hash_sha256(&content));
    Ok(LocalFile {
        path: real,
        content,
        sha256,
    })
}

impl Core {
    pub async fn upload_folders(&self) -> Result<Vec<String>> {
        Ok(self
            .inner
            .lock()
            .await
            .vault()?
            .data()
            .upload_folders
            .clone())
    }
    /// Folders agents may upload files from, subfolders included. None by default.
    pub async fn save_upload_folders(&self, mut folders: Vec<String>) -> Result<Vec<String>> {
        folders.sort();
        folders.dedup();
        let mut s = self.inner.lock().await;
        let vault = s.vault_mut()?;
        let known = &vault.data().upload_folders;
        // One already saved may be a disk that is not mounted now.
        let valid = |folder: &String| {
            let path = Path::new(folder);
            known.contains(folder)
                || (path.is_absolute() && path.is_dir() && path.parent().is_some())
        };
        if folders.len() > MAX_FOLDERS || !folders.iter().all(valid) {
            return Err(OdxError::validation(
                "validation.upload.folder_invalid",
                "upload folders must be existing folders other than the root, 20 at most",
            ));
        }
        vault.update(|data| {
            data.upload_folders = folders.clone();
            Ok(())
        })?;
        Ok(folders)
    }
    pub(crate) async fn upload_file(&self, path: PathBuf) -> Result<LocalFile> {
        let folders = self.upload_folders().await?;
        tokio::task::spawn_blocking(move || read_file(&folders, &path))
            .await
            .map_err(|_| OdxError::Persistence)?
    }
    /// The arguments with the content in place, and a permit to hold while they are in memory. The file must still be the
    /// one requested, in a folder still authorized.
    pub(crate) async fn fill_upload(
        &self,
        upload: &Upload,
        method: &str,
        mut args: Value,
    ) -> Result<(Value, DownloadPermit)> {
        let permit = self.limits.download_permit().await?;
        let file = self.upload_file(upload.path.clone()).await?;
        if file.sha256 != upload.sha256 {
            return Err(OdxError::validation(
                "validation.upload.changed",
                format!("{} changed after the request", file.path.display()),
            ));
        }
        let encoded = tokio::task::spawn_blocking(move || {
            libsodium_rs::utils::bin2base64(
                &file.content,
                libsodium_rs::utils::BASE64_VARIANT_ORIGINAL,
            )
        })
        .await
        .map_err(|_| OdxError::Persistence)?;
        args[usize::from(method == "write")][upload.field.as_str()] = Value::String(encoded);
        Ok((args, permit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_visible_regular_files_inside_the_folders_are_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let (open, other) = (root.join("open"), root.join("open-not"));
        fs::create_dir_all(open.join("sub/.ssh")).unwrap();
        fs::create_dir_all(&other).unwrap();
        for file in [
            "open/sub/a.txt",
            "open/sub/.ssh/key",
            "open/.env",
            "open-not/b.txt",
        ] {
            fs::write(root.join(file), "hello").unwrap();
        }
        fs::write(open.join("empty"), "").unwrap();
        std::os::unix::fs::symlink(other.join("b.txt"), open.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(open.join("sub/a.txt"), other.join("in.txt")).unwrap();
        let folders = [open.to_string_lossy().into_owned()];
        let read = |path: PathBuf| {
            read_file(&folders, &path)
                .map(|file| (file.path, file.content))
                .map_err(|error| error.code())
        };
        let good = (open.join("sub/a.txt"), b"hello".to_vec());
        assert_eq!(read(open.join("sub/a.txt")), Ok(good.clone()));
        assert_eq!(read(open.join("sub/../sub/a.txt")), Ok(good.clone()));
        // A link counts as the file it points to, both ways.
        assert_eq!(read(other.join("in.txt")), Ok(good));
        for outside in [
            open.join("link.txt"),
            other.join("b.txt"),
            open.join("../open-not/b.txt"),
            open.join(".env"),
            open.join("sub/.ssh/key"),
        ] {
            assert_eq!(read(outside), Err("validation.upload.outside"));
        }
        for unreadable in [
            open.join("sub"),
            open.join("empty"),
            open.join("none"),
            PathBuf::from("a.txt"),
        ] {
            assert_eq!(read(unreadable), Err("validation.upload.unreadable"));
        }
        let big = fs::File::create(open.join("big")).unwrap();
        big.set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(read(open.join("big")), Err("validation.upload.too_large"));
        assert!(matches!(
            read_file(&[], &open.join("sub/a.txt")).map_err(|e| e.code()),
            Err("validation.upload.no_folders")
        ));
        // A link put in place of a part of the path after it was resolved is not followed.
        assert!(open_inside(&open, Path::new("link.txt")).is_err());
    }
}
