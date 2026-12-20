use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Persisted Notepad++-style session state (open tabs, crash-safe scratch backups, and UI prefs).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionState {
    pub active_tab: usize,
    pub tabs: Vec<SessionTab>,
    #[serde(default = "default_remote_images_auto")]
    pub remote_images_auto: bool,
    #[serde(default = "default_true")]
    pub soft_wrap: bool,
    #[serde(default = "default_true")]
    pub show_line_numbers: bool,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default = "default_view_mode")]
    pub default_view_mode: String,
    #[serde(default)]
    pub recent_files: Vec<PathBuf>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            active_tab: 0,
            tabs: Vec::new(),
            remote_images_auto: false,
            soft_wrap: true,
            show_line_numbers: true,
            font_size: default_font_size(),
            theme_mode: default_theme_mode(),
            default_view_mode: default_view_mode(),
            recent_files: Vec::new(),
        }
    }
}

fn default_remote_images_auto() -> bool {
    false
}

fn default_true() -> bool {
    true
}

fn default_font_size() -> f32 {
    14.0
}

fn default_theme_mode() -> String {
    "auto".to_owned()
}

fn default_view_mode() -> String {
    "live".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionTab {
    pub path: Option<PathBuf>,
    pub backup_file: Option<PathBuf>,
    pub dirty: bool,
    pub line_ending: String,
    #[serde(default = "default_encoding_label")]
    pub encoding: String,
    #[serde(default)]
    pub has_bom: bool,
    pub scroll_y: f64,
}

fn default_encoding_label() -> String {
    "UTF-8".to_owned()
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

pub fn backup_file_path(tab_id: u64, path: Option<&Path>) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    tab_id.hash(&mut hasher);
    if let Some(p) = path {
        p.hash(&mut hasher);
    }
    backup_dir().join(format!("draft-{:016x}.bak", hasher.finish()))
}

pub fn write_backup_at(file: &Path, contents: &str) -> bool {
    let Some(dir) = file.parent() else {
        return false;
    };
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    md_core::write_atomic(file, contents.as_bytes()).is_ok()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_json_roundtrip_preserves_encoding_and_bom() {
        let state = SessionState {
            active_tab: 1,
            tabs: vec![SessionTab {
                path: Some(PathBuf::from("polish.md")),
                backup_file: Some(PathBuf::from("draft-1.bak")),
                dirty: true,
                line_ending: "CRLF".to_owned(),
                encoding: "Windows-1250".to_owned(),
                has_bom: true,
                scroll_y: 42.5,
            }],
            remote_images_auto: false,
            soft_wrap: false,
            show_line_numbers: false,
            font_size: 16.0,
            theme_mode: "dark".to_owned(),
            default_view_mode: "raw".to_owned(),
            recent_files: vec![PathBuf::from("notes.md")],
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed: SessionState = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, state);
    }
}
