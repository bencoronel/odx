//! Diagnostic log: what Odx could not do, in a local file the user can export. Callers must not pass it record values,
//! credentials or call arguments; those belong in the encrypted Activity.
use std::{
    fmt::Display,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

/// The file is set aside as `.old` at this size, so the log never takes more than twice this.
const MAX_BYTES: u64 = 1024 * 1024;
static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

fn file() -> MutexGuard<'static, Option<PathBuf>> {
    FILE.lock().unwrap_or_else(PoisonError::into_inner)
}
fn old(path: &Path) -> PathBuf {
    path.with_extension("old")
}
fn append(path: &Path, line: &str) -> std::io::Result<()> {
    if fs::metadata(path).is_ok_and(|meta| meta.len() >= MAX_BYTES) {
        fs::rename(path, old(path))?;
    }
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(line.as_bytes())
}
fn read(path: &Path) -> String {
    [old(path), path.to_owned()]
        .iter()
        .filter_map(|path| fs::read(path).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .collect()
}

/// Write the log to `path` from now on, panics included: only where they happened, as their message may quote data.
pub fn start_log(path: PathBuf) {
    *file() = Some(path);
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        if let Some(at) = info.location() {
            log(format_args!("panic at {at}"));
        }
    }));
}
/// Report on stderr and, once started, in the log file.
pub fn log(message: impl Display) {
    // Before the lock: formatting may panic, and the panic hook logs too.
    let message = message.to_string();
    // Not eprintln!: it panics when the terminal is gone, and inside the panic hook that ends the app.
    let _ = writeln!(std::io::stderr(), "odx: {message}");
    if let Some(path) = &*file() {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        // A log that cannot be written has nowhere to say so.
        let _ = append(path, &format!("{now} {message}\n"));
    }
}
/// The log, oldest line first; empty when nothing was written.
pub fn log_text() -> String {
    file().as_deref().map(read).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_keeps_the_previous_file_and_stays_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("odx.log");
        assert_eq!(read(&path), "");
        append(&path, "first\n").unwrap();
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path).unwrap().permissions())
                & 0o777,
            0o600
        );
        append(&path, &"x".repeat(MAX_BYTES as usize)).unwrap();
        append(&path, "\nlast\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"\nlast\n");
        let text = read(&path);
        assert!(text.starts_with("first\n") && text.ends_with("\nlast\n"));
    }
}
