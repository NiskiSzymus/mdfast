use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Non-destructive filesystem watcher alerting the UI when an open file changes externally.
pub struct FileWatcher {
    watcher: Option<RecommendedWatcher>,
    watched_dirs: HashSet<PathBuf>,
    rx: Receiver<PathBuf>,
}

impl Default for FileWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl FileWatcher {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            if let Ok(event) = res
                && matches!(
                    event.kind,
                    EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
                )
            {
                for path in event.paths {
                    let _ = tx.send(path);
                }
            }
        })
        .ok();

        Self {
            watcher,
            watched_dirs: HashSet::new(),
            rx,
        }
    }

    pub fn watch_file(&mut self, path: &Path) {
        let Some(parent) = path.parent() else {
            return;
        };
        if self.watched_dirs.contains(parent) {
            return;
        }
        if let Some(watcher) = self.watcher.as_mut()
            && watcher.watch(parent, RecursiveMode::NonRecursive).is_ok()
        {
            self.watched_dirs.insert(parent.to_path_buf());
        }
    }

    /// Releases OS watch handles for directories that no longer host any open tab.
    pub fn sync_watched_dirs(&mut self, open_paths: &[PathBuf]) {
        let needed: HashSet<PathBuf> = open_paths
            .iter()
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        let stale: Vec<PathBuf> = self
            .watched_dirs
            .iter()
            .filter(|dir| !needed.contains(*dir))
            .cloned()
            .collect();
        for dir in stale {
            if let Some(watcher) = self.watcher.as_mut() {
                let _ = watcher.unwatch(&dir);
            }
            self.watched_dirs.remove(&dir);
        }
    }

    pub fn poll_changed(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        while let Ok(path) = self.rx.try_recv() {
            if !out.contains(&path) {
                out.push(path);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, Instant};

    #[test]
    fn detects_external_file_modification_and_unwatches_closed_dirs() {
        let dir = std::env::temp_dir().join(format!("mdfast-watch-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.md");
        fs::write(&file, "initial").unwrap();

        let mut watcher = FileWatcher::new();
        watcher.watch_file(&file);
        assert_eq!(watcher.watched_dirs.len(), 1);

        fs::write(&file, "modified").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_change = false;
        while Instant::now() < deadline {
            if watcher.poll_changed().iter().any(|p| p == &file) {
                saw_change = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(saw_change, "expected watcher to report modification");

        watcher.sync_watched_dirs(&[]);
        assert!(watcher.watched_dirs.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
