use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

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
    #[serde(default = "default_true")]
    pub automatic_updates: bool,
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
            automatic_updates: default_true(),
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
    #[serde(default)]
    pub disk_fingerprint: Option<u64>,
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

pub fn load_session() -> Option<SessionState> {
    let raw = fs::read_to_string(session_file_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

static SESSION_IO_LOCK: Mutex<()> = Mutex::new(());
static SESSION_GEN: AtomicU64 = AtomicU64::new(0);

pub struct PendingBackup {
    pub state: SessionState,
    pub snapshots: Vec<(usize, md_core::Rope)>,
    generation: u64,
}

fn owned_draft(dir: &Path, path: &Path) -> bool {
    path.parent() == Some(dir)
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("draft-") && n.ends_with(".bak"))
}

fn matches_draft(dir: &Path, path: &Path, rope: &md_core::Rope) -> bool {
    // Neither tab order nor a revision number proves that a persisted draft
    // is still current. Only reuse a regular file with identical UTF-8 bytes.
    owned_draft(dir, path)
        && path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == rope.byte_len() as u64)
        && fs::read_to_string(path).is_ok_and(|text| rope == text.as_str())
}

impl PendingBackup {
    pub fn new(state: SessionState, snapshots: Vec<(usize, md_core::Rope)>) -> Self {
        Self {
            state,
            snapshots,
            generation: SESSION_GEN.fetch_add(1, Ordering::AcqRel) + 1,
        }
    }

    pub fn flush(self) -> Result<(), String> {
        let _guard = SESSION_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if self.generation < SESSION_GEN.load(Ordering::Acquire) {
            return Err("Superseded session".into());
        }
        self.commit(&config_dir(), md_core::write_atomic)
            .map_err(|e| e.to_string())
    }

    fn commit(
        mut self,
        root: &Path,
        write: impl Fn(&Path, &[u8]) -> Result<(), md_core::CoreError>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let manifest = root.join("session.json");
        let previous: Option<SessionState> = match fs::read(&manifest) {
            Ok(raw) => Some(serde_json::from_slice(&raw)?),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };
        fs::create_dir_all(root)?;
        let dir = root.join("backups");
        if !self.snapshots.is_empty() {
            fs::create_dir_all(&dir)?;
        }
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let mut staged = Vec::new();
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            for (index, rope) in self.snapshots {
                if let Some(file) = previous
                    .as_ref()
                    .and_then(|state| state.tabs.get(index))
                    .and_then(|tab| tab.backup_file.as_ref())
                    .filter(|file| matches_draft(&dir, file, &rope))
                {
                    // Keep reused files out of rollback cleanup if manifest writing fails.
                    self.state.tabs[index].backup_file = Some(file.clone());
                    continue;
                }
                let file = dir.join(format!(
                    "draft-{stamp}-{}-{}-{index}.bak",
                    std::process::id(),
                    self.generation
                ));
                write(&file, rope.to_string().as_bytes())?;
                staged.push(file.clone());
                self.state.tabs[index].backup_file = Some(file);
            }
            write(&manifest, &serde_json::to_vec_pretty(&self.state)?)?;
            Ok(())
        })();
        if result.is_err() {
            for file in staged {
                let _ = fs::remove_file(file);
            }
            return result;
        }
        // Only retire drafts owned by the previous committed session.
        if let Some(old) = previous {
            let retained: std::collections::HashSet<_> = self
                .state
                .tabs
                .iter()
                .filter_map(|tab| tab.backup_file.as_ref())
                .collect();
            for file in old.tabs.into_iter().filter_map(|tab| tab.backup_file) {
                if owned_draft(&dir, &file) && !retained.contains(&file) {
                    let _ = fs::remove_file(file);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn locked_windows_manifest_keeps_the_last_recoverable_draft() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!(
            "mdfast-lock-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let manifest = dir.join("session.json");
        let state = SessionState {
            tabs: vec![SessionTab {
                path: None,
                backup_file: None,
                disk_fingerprint: None,
                dirty: true,
                line_ending: "CRLF".into(),
                encoding: "UTF-8".into(),
                has_bom: false,
                scroll_y: 0.0,
            }],
            ..SessionState::default()
        };
        let save = |text: &str| {
            PendingBackup::new(state.clone(), vec![(0, md_core::Rope::from(text))])
                .commit(&dir, md_core::write_atomic)
        };
        save("before").unwrap();
        let json = fs::read(&manifest).unwrap();
        let original: SessionState = serde_json::from_slice(&json).unwrap();
        let draft = original.tabs[0].backup_file.as_ref().unwrap();
        // Allow reads but deny the replacement rename, as in the original audit.
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&manifest)
            .unwrap();
        assert!(save("after").is_err());
        drop(lock);
        assert_eq!(fs::read(&manifest).unwrap(), json);
        assert_eq!(fs::read(draft).unwrap(), b"before");
        save("after").unwrap();
        assert!(!draft.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_writes_preserve_previous_manifest_and_draft_until_retry() {
        let dir = std::env::temp_dir().join(format!(
            "mdfast-recovery-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let snapshot = |text: &str| {
            let tab = SessionTab {
                disk_fingerprint: None,
                path: None,
                backup_file: None,
                dirty: true,
                line_ending: "LF".into(),
                encoding: "UTF-8".into(),
                has_bom: false,
                scroll_y: 0.,
            };
            PendingBackup::new(
                SessionState {
                    tabs: vec![tab],
                    ..SessionState::default()
                },
                vec![(0, md_core::Rope::from(text))],
            )
        };
        let manifest = dir.join("session.json");
        let draft = || {
            serde_json::from_slice::<SessionState>(&fs::read(&manifest).unwrap())
                .unwrap()
                .tabs[0]
                .backup_file
                .clone()
                .unwrap()
        };
        snapshot("saved")
            .commit(&dir, md_core::write_atomic)
            .unwrap();
        let original = draft();
        for fail in [true, false] {
            let result = snapshot("saved").commit(&dir, |path, data| {
                assert_eq!(path, manifest, "unchanged draft must be reused");
                if fail {
                    return Err(std::io::Error::other("manifest unavailable").into());
                }
                md_core::write_atomic(path, data)
            });
            assert_eq!(result.is_err(), fail);
            assert_eq!(draft(), original);
            assert_eq!(fs::read(&original).unwrap(), b"saved");
        }
        for fail_manifest in [false, true] {
            let res = snapshot("edited").commit(&dir, |path, data| {
                if (path == manifest) == fail_manifest {
                    return Err(std::io::Error::other("simulated failure").into());
                }
                md_core::write_atomic(path, data)
            });
            assert!(res.is_err());
            assert_eq!(draft(), original);
            assert_eq!(fs::read_to_string(&original).unwrap(), "saved");
            assert_eq!(fs::read_dir(dir.join("backups")).unwrap().count(), 1);
        }
        // A same-size externally modified draft cannot be reused.
        fs::write(&original, b"other").unwrap();
        snapshot("saved")
            .commit(&dir, md_core::write_atomic)
            .unwrap();
        assert!(!original.exists());
        assert_eq!(fs::read(draft()).unwrap(), b"saved");
        snapshot("").commit(&dir, md_core::write_atomic).unwrap();
        assert_eq!(fs::read(draft()).unwrap(), b"");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn session_json_roundtrip_preserves_encoding_and_bom() {
        let state = SessionState {
            active_tab: 1,
            tabs: vec![SessionTab {
                disk_fingerprint: Some(42),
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
            automatic_updates: false,
            recent_files: vec![PathBuf::from("notes.md")],
        };
        let json = serde_json::to_string(&state).unwrap();
        let parsed: SessionState = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, state);
    }
}
