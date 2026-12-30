//! OS file and browser helpers for the desktop commands: open URLs, Odoo record links, Terminal exports.
use crate::error::AppError;

/// `value` of a path list without the entries under `appdir`; None when nothing else is left.
fn without_appdir(value: &str, appdir: &str) -> Option<String> {
    let kept: Vec<&str> = value
        .split(':')
        .filter(|entry| !std::path::Path::new(entry).starts_with(appdir))
        .collect();
    (!kept.iter().all(|entry| entry.is_empty())).then(|| kept.join(":"))
}

/// A command for a program of the system. From the AppImage, it would inherit variables that point into
/// the bundle (LD_LIBRARY_PATH, GTK_PATH, PYTHONHOME...) and load Odx's libraries instead of its own.
pub(crate) fn host_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    if let Ok(appdir) = std::env::var("APPDIR") {
        for (name, value) in std::env::vars_os() {
            let Some(value) = value.to_str().filter(|value| value.contains(&appdir)) else {
                continue;
            };
            match without_appdir(value, &appdir) {
                Some(kept) => command.env(name, kept),
                None => command.env_remove(name),
            };
        }
    }
    command
}

pub fn xdg_open(url: &str) -> Result<(), AppError> {
    let mut child = host_command("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| AppError::new("system.browser_open_failed"))?;
    // Reap the child asynchronously to avoid zombies.
    tauri::async_runtime::spawn_blocking(move || child.wait());
    Ok(())
}
/// A record to open in the Odoo web client.
#[derive(Debug, serde::Deserialize)]
pub struct RecordRef {
    pub(crate) model: String,
    pub(crate) id: u64,
}

pub(crate) const MAX_EXPORT: usize = 16 * 1024 * 1024;

/// Plain file names only (no paths), as CSV or JSON: what agents may write.
pub(crate) fn export_name(name: &str) -> Option<(&str, &str)> {
    export_name_with(name, &["csv", "json"])
}

/// Plain file names only (no paths), with one of the given extensions.
pub(crate) fn export_name_with<'a>(
    name: &'a str,
    extensions: &[&str],
) -> Option<(&'a str, &'a str)> {
    let (stem, ext) = name.rsplit_once('.')?;
    let valid = !stem.is_empty()
        && stem.len() <= 100
        && !stem.starts_with('.')
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (valid && extensions.contains(&ext)).then_some((stem, ext))
}

/// XDG download directory from user-dirs.dirs, else ~/Downloads, else home.
pub(crate) fn downloads_dir(
    home: &std::path::Path,
    config: &std::path::Path,
) -> std::path::PathBuf {
    let configured = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let value = line
                    .trim()
                    .strip_prefix("XDG_DOWNLOAD_DIR=")?
                    .trim_matches('"');
                Some(match value.strip_prefix("$HOME") {
                    Some(rest) => home.join(rest.trim_start_matches('/')),
                    None => std::path::PathBuf::from(value),
                })
            })
        });
    [configured, Some(home.join("Downloads"))]
        .into_iter()
        .flatten()
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| home.to_owned())
}

/// Create `stem.ext`, or `stem-1.ext`… when taken; never overwrite.
pub(crate) fn write_new(
    dir: &std::path::Path,
    stem: &str,
    ext: &str,
    content: &[u8],
) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    for n in 0..100 {
        let file = if n == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{n}.{ext}")
        };
        let path = dir.join(file);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => return f.write_all(content).map(|()| path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod shell_file_tests {
    use super::*;

    /// Temporary home removed when the test ends.
    struct Home(std::path::PathBuf);
    impl Home {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn exports_go_to_the_xdg_download_dir_and_never_overwrite() {
        let root = std::env::temp_dir().join(format!("odx-export-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let home = Home(root);
        let config = home.path().join(".config");
        std::fs::create_dir_all(home.path().join("Descargas")).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("user-dirs.dirs"),
            "XDG_DESKTOP_DIR=\"$HOME/Escritorio\"\nXDG_DOWNLOAD_DIR=\"$HOME/Descargas\"\n",
        )
        .unwrap();
        let dir = downloads_dir(home.path(), &config);
        assert_eq!(dir, home.path().join("Descargas"));
        let first = write_new(&dir, "odx", "csv", b"one").unwrap();
        let second = write_new(&dir, "odx", "csv", b"two").unwrap();
        assert_eq!(first, dir.join("odx.csv"));
        assert_eq!(second, dir.join("odx-1.csv"));
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        // A configured folder that does not exist falls back to the home directory.
        std::fs::remove_file(&first).unwrap();
        std::fs::remove_file(&second).unwrap();
        std::fs::remove_dir(home.path().join("Descargas")).unwrap();
        assert_eq!(downloads_dir(home.path(), &config), home.path());
    }

    #[test]
    fn export_names_are_plain_files_with_known_extensions() {
        assert_eq!(
            export_name("odx-res.partner-1.csv"),
            Some(("odx-res.partner-1", "csv"))
        );
        for name in [
            "../x.csv",
            "a/b.json",
            ".hidden.csv",
            "x.exe",
            "x",
            "x.csv/",
        ] {
            assert!(export_name(name).is_none(), "{name}");
        }
        // HTML snapshots come from the desktop only; agents keep to data formats.
        assert!(export_name("report.html").is_none());
        assert_eq!(
            export_name_with("report.html", &["csv", "json", "html"]),
            Some(("report", "html"))
        );
    }
}

#[cfg(test)]
mod host_command_tests {
    use super::*;
    #[test]
    fn programs_of_the_system_do_not_get_paths_inside_the_appimage() {
        let clean = |value| without_appdir(value, "/tmp/.mount_odx");
        assert_eq!(clean("/tmp/.mount_odx/usr/lib:/tmp/.mount_odx/lib:"), None);
        assert_eq!(
            clean("/tmp/.mount_odx/usr/share:/usr/share").as_deref(),
            Some("/usr/share")
        );
        assert_eq!(
            clean("/tmp/.mount_odx2/lib").as_deref(),
            Some("/tmp/.mount_odx2/lib")
        );
    }
}
