use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Persisted Notepad++-style session state (open tabs + crash-safe scratch backups).
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SessionState {
    pub active_tab: usize,
    pub tabs: Vec<SessionTab>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionTab {
    pub path: Option<PathBuf>,
    pub backup_file: Option<PathBuf>,
    pub dirty: bool,
    pub line_ending: String,
    pub scroll_y: f64,
}

pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("mdfast");
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("mdfast");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("mdfast");
        }
    }
    std::env::temp_dir().join("mdfast")
}

pub fn session_file_path() -> PathBuf {
    config_dir().join("session.json")
}

pub fn backup_dir() -> PathBuf {
    config_dir().join("backups")
}

pub fn load_session() -> Option<SessionState> {
    let raw = fs::read_to_string(session_file_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_session(state: &SessionState) {
    let dir = config_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = md_core::write_atomic(&session_file_path(), json.as_bytes());
    }
}

pub fn write_backup(tab_id: u64, path: Option<&std::path::Path>, contents: &str) -> Option<PathBuf> {
    let dir = backup_dir();
    fs::create_dir_all(&dir).ok()?;
    let mut hasher = DefaultHasher::new();
    tab_id.hash(&mut hasher);
    if let Some(p) = path {
        p.hash(&mut hasher);
    }
    let file = dir.join(format!("draft-{:016x}.bak", hasher.finish()));
    md_core::write_atomic(&file, contents.as_bytes()).ok()?;
    Some(file)
}

pub fn clear_old_backups(keep: &[PathBuf]) {
    let Ok(entries) = fs::read_dir(backup_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !keep.iter().any(|k| k == &path) {
            let _ = fs::remove_file(&path);
        }
    }
}
