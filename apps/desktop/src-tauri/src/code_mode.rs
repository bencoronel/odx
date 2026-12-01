//! Claude Code's Code Mode, seen from the MCP page: whether the installed Claude Code can run it and has it on, and
//! turning it on or off in the user's Claude Code settings, the only settings file that may enable it.
use crate::services::{Agent, run};
use serde::Serialize;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

const VARIABLE: &str = "CLAUDE_CODE_EXPERIMENTAL_CODE_MODE";
/// First Claude Code version with Code Mode.
const MIN_VERSION: (u32, u32, u32) = (2, 1, 323);
/// Managed settings on Linux; a "0" there keeps Code Mode off whatever the user sets.
const MANAGED: &str = "/etc/claude-code/managed-settings.json";

#[derive(Serialize, PartialEq, Debug)]
#[serde(tag = "state", rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = "../../src/bindings/"))]
pub enum CodeMode {
    NoCli,
    TooOld {
        version: String,
    },
    /// The organization's managed settings turn it off.
    Blocked,
    Off,
    On,
}

/// `~/.claude/settings.json`, or under `CLAUDE_CONFIG_DIR` when Claude Code is pointed elsewhere.
fn settings_path() -> Option<PathBuf> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| odx_core::home_dir().map(|home| home.join(".claude")))?;
    Some(dir.join("settings.json"))
}

fn read(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn variable(settings: &Value) -> Option<&str> {
    settings.get("env")?.get(VARIABLE)?.as_str()
}

/// `2.1.330 (Claude Code)` → (2, 1, 330).
fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text
        .split_whitespace()
        .next()?
        .split('.')
        .map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// Blocking: runs `claude --version` and reads the settings files.
pub fn code_mode_state() -> CodeMode {
    let Some(cli) = Agent::Claude.cli() else {
        return CodeMode::NoCli;
    };
    let version = run(&cli, &["--version"])
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default();
    if parse_version(&version).is_some_and(|v| v < MIN_VERSION) {
        return CodeMode::TooOld { version };
    }
    state_from(
        read(Path::new(MANAGED)).ok().flatten().as_ref(),
        settings_path()
            .and_then(|p| read(&p).ok().flatten())
            .as_ref(),
    )
}

fn state_from(managed: Option<&Value>, user: Option<&Value>) -> CodeMode {
    if managed.and_then(variable) == Some("0") {
        return CodeMode::Blocked;
    }
    if user.and_then(variable) == Some("1") {
        CodeMode::On
    } else {
        CodeMode::Off
    }
}

/// The settings with Code Mode set on or removed; every other key and its order stay as they were.
pub(crate) fn with_code_mode(settings: Option<Value>, on: bool) -> Result<Value, String> {
    let mut settings = settings.unwrap_or_else(|| Value::Object(Map::new()));
    let Value::Object(root) = &mut settings else {
        return Err("Claude Code settings are not a JSON object".into());
    };
    let env = root
        .entry("env")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(env) = env else {
        return Err("\"env\" in the Claude Code settings is not an object".into());
    };
    if on {
        env.insert(VARIABLE.into(), Value::String("1".into()));
    } else {
        env.shift_remove(VARIABLE);
    }
    Ok(settings)
}

/// Blocking: turn Code Mode on or off in the user's Claude Code settings. A file that is not valid JSON is left
/// untouched; the new content replaces the old one atomically, keeping its permissions.
pub fn code_mode_set(on: bool) -> Result<CodeMode, String> {
    let path = settings_path().ok_or("no home directory")?;
    // A symlinked settings file (dotfiles) is updated where it lives instead of being replaced by a copy.
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    let updated = with_code_mode(read(&path)?, on)?;
    let mut text = serde_json::to_string_pretty(&updated).map_err(|e| e.to_string())?;
    text.push('\n');
    let dir = path.parent().ok_or("invalid settings path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let temp = dir.join(".settings.json.odx-tmp");
    std::fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
    if let Ok(meta) = std::fs::metadata(&path) {
        let _ = std::fs::set_permissions(&temp, meta.permissions());
    }
    std::fs::rename(&temp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("{}: {e}", path.display())
    })?;
    Ok(code_mode_state())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn turning_code_mode_on_and_off_keeps_the_rest_of_the_settings() {
        let settings =
            json!({"model": "opus", "env": {"OTHER": "x"}, "permissions": {"allow": []}});
        let on = with_code_mode(Some(settings.clone()), true).unwrap();
        assert_eq!(on["env"], json!({"OTHER": "x", VARIABLE: "1"}));
        assert_eq!(
            on.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["model", "env", "permissions"]
        );
        assert_eq!(with_code_mode(Some(on), false).unwrap(), settings);
        assert_eq!(
            with_code_mode(None, true).unwrap(),
            json!({"env": {VARIABLE: "1"}})
        );
        assert!(with_code_mode(Some(json!([])), true).is_err());
        assert!(with_code_mode(Some(json!({"env": "x"})), true).is_err());
    }

    #[test]
    fn state_follows_versions_and_managed_settings() {
        assert_eq!(parse_version("2.1.330 (Claude Code)"), Some((2, 1, 330)));
        assert!(parse_version("2.1.322 (Claude Code)").unwrap() < MIN_VERSION);
        assert_eq!(parse_version("garbage"), None);
        let on = json!({"env": {VARIABLE: "1"}});
        assert_eq!(state_from(None, Some(&on)), CodeMode::On);
        assert_eq!(state_from(None, None), CodeMode::Off);
        assert_eq!(
            state_from(Some(&json!({"env": {VARIABLE: "0"}})), Some(&on)),
            CodeMode::Blocked
        );
    }
}
