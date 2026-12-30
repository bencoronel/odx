//! The upload tool: a local file becomes an attachment or a binary field, as a write like any other. Only files in
//! folders the user authorized. An approval holds the file's path and hash, not its content, which is read again when sending.
use super::{
    args::{Args, common, is_identifier, kw, model, record_id},
    write::Mutation,
};
use crate::{
    approval::{Handling, Submitted},
    clients::{Capability, ClientIdentity},
    error::{OdxError, Result},
    execution::{Core, Upstream},
    limits::DownloadPermit,
    output::{ToolError, ToolOutput},
    policed::CallSpec,
    policy::Effect,
};
use serde_json::{Map, Value, json};
use std::{
    ffi::CString,
    fs,
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FOLDERS: usize = 20;

/// The file a pending write sends, and the field it fills.
#[derive(Debug, Clone)]
pub(crate) struct Upload {
    path: PathBuf,
    sha256: String,
    field: String,
}

struct LocalFile {
    path: PathBuf,
    content: Vec<u8>,
    sha256: String,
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
    async fn upload_file(&self, path: PathBuf) -> Result<LocalFile> {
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

    pub(super) async fn tool_upload(
        self: &Arc<Self>,
        client: &ClientIdentity,
        arguments: Value,
    ) -> std::result::Result<ToolOutput, ToolError> {
        let mut args = Args::for_tool("upload", arguments)?;
        let (format, trunc) = common(&mut args)?;
        let wait_approval = !args.has("wait_approval") || args.bool("wait_approval")?;
        let env_name = args.str("env")?;
        let path = PathBuf::from(args.str("path")?);
        let call_context = args.object("context")?;
        let model = model(&mut args)?;
        let id = record_id(&mut args)?;
        let field = args.str_opt("field")?;
        let name = args.str_opt("name")?;
        if field.is_some() && name.is_some() {
            return Err(ToolError::invalid(
                "name is the attachment's name; a binary field has none",
            ));
        }
        let target = self
            .target(client, &env_name, Capability::OdooWriteRequest)
            .await?;
        let mut up = Upstream::start();
        if let Some(field) = &field {
            if !is_identifier(field, false) {
                return Err(ToolError::invalid(format!("invalid field: {field}")));
            }
            let described = self
                .read_call(
                    CallSpec::read(
                        client,
                        &target,
                        &model,
                        "fields_get",
                        json!([]),
                        kw(&[
                            ("allfields", json!([field])),
                            ("attributes", json!(["type"])),
                        ]),
                        &Value::Object(call_context.clone()),
                    ),
                    &mut up,
                )
                .await?;
            if described[field]["type"] != "binary" {
                return Err(ToolError::invalid(format!(
                    "{model}.{field} is not a binary field"
                )));
            }
        }
        let file = {
            let _permit = self.limits.download_permit().await?;
            let mut file = self.upload_file(path).await?;
            let bytes = file.content.len();
            file.content = Vec::new();
            json!({"file": file.path.to_string_lossy(), "bytes": bytes, "sha256": file.sha256})
        };
        let upload = Upload {
            path: PathBuf::from(file["file"].as_str().unwrap_or_default()),
            sha256: file["sha256"].as_str().unwrap_or_default().to_owned(),
            field: field.clone().unwrap_or_else(|| "datas".into()),
        };
        let (written, method, positional) = match &field {
            Some(field) => (
                json!({"model": model, "id": id, "field": field}),
                "write",
                vec![json!([id]), json!({field: file})],
            ),
            None => {
                let name = name.unwrap_or_else(|| {
                    let name = upload.path.file_name().unwrap_or_default();
                    name.to_string_lossy().into_owned()
                });
                (
                    json!({"model": "ir.attachment", "field": "datas"}),
                    "create",
                    vec![json!({"name": name, "res_model": model, "res_id": id, "datas": file})],
                )
            }
        };
        let call = Mutation {
            model: written["model"].as_str().unwrap_or_default().to_owned(),
            method: method.into(),
            positional,
            kwargs: Map::new(),
            call_context,
        };
        let handling = Handling {
            detach: !wait_approval,
            upload: Some(upload),
            ..Handling::default()
        };
        let submitted = self
            .submit_mutation(client, &target, call, Effect::Write, handling)
            .await?;
        let mut meta = Map::new();
        let data = match submitted {
            Submitted::Pending { id, expires_at } => {
                json!({"approval_id": id, "status": "pending", "expires_at": expires_at})
            }
            Submitted::Done(result, sent, wait, corrected) => {
                up.absorb(&sent);
                meta.insert("approval_wait_ms".into(), json!(wait.as_millis() as u64));
                if let Some(values) = corrected {
                    meta.insert(crate::approval::CORRECTED.into(), values);
                }
                let mut written = written;
                if method == "create" {
                    // Odoo answers a created id alone or in a list, by protocol.
                    written["id"] = result.get(0).cloned().unwrap_or(result);
                }
                written["bytes"] = file["bytes"].clone();
                written
            }
        };
        up.write_meta(&mut meta);
        Ok(ToolOutput {
            data,
            meta,
            format,
            trunc,
        })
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
