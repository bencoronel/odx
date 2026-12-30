//! Starting programs of the system from Odx.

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
pub fn host_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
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

#[cfg(test)]
mod tests {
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
