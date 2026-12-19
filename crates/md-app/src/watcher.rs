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
