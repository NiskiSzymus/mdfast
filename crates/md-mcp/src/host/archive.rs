//! Local recovery is separate from sharing. Session credentials and read grants
//! are deliberately skipped by serde, even when a pending review is restored.
use super::*;
use std::fs;
use std::io::{BufWriter, Write};
use std::time::SystemTime;

const MAX_BYTES: u64 = 100 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(30 * 86400);

pub(super) struct Archive {
    root: PathBuf,
    enabled: bool,
    entries: Vec<(String, String)>,
}

impl Archive {
    pub fn new(root: PathBuf) -> Self {
        let mut store = Self {
            enabled: !root.join("disabled").exists(),
            root,
            entries: vec![],
        };
        let _ = store.prune();
        store
    }

    fn path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }
    fn read(&self, id: &str) -> io::Result<Shared> {
        let path = self.path(id);
        if fs::metadata(&path)?.len() > MAX_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    fn prune(&mut self) -> io::Result<()> {
        if !self.root.is_dir() {
            return Ok(());
        }
        let mut files = vec![];
        for item in fs::read_dir(&self.root)? {
            let entry = item?;
            let path = entry.path();
            let Some(name) = path.file_stem().and_then(|v| v.to_str()) else {
                continue;
            };
            if path.extension().is_none_or(|v| v != "json")
                || Uuid::parse_str(name).is_err()
                || !entry.file_type()?.is_file()
            {
                continue;
            }
            let m = entry.metadata()?;
            files.push((m.modified()?, m.len(), name.to_owned()));
        }
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        let mut size = 0;
        let old = std::mem::take(&mut self.entries);
        for (time, len, id) in files {
            if SystemTime::now().duration_since(time).unwrap_or_default() > MAX_AGE
                || len > MAX_BYTES - size
                || self.entries.len() >= 100
            {
                fs::remove_file(self.path(&id))?;
                continue;
            }
            size += len;
            if let Some(pair) = old.iter().find(|p| p.0 == id) {
                self.entries.push(pair.clone());
            } else if let Ok(doc) = self.read(&id) {
                self.entries.push((id, doc.title));
            }
        }
        Ok(())
    }

    pub fn save(&mut self, doc: &mut Shared) -> io::Result<()> {
        if !self.enabled || doc.session.is_empty() {
            return Ok(());
        }
        fs::create_dir_all(&self.root)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        {
            let mut writer = BufWriter::with_capacity(64 * 1024, &mut file);
            serde_json::to_writer(&mut writer, doc)?;
            writer.flush()?;
        }
        file.as_file().sync_all()?;
        file.persist(self.path(&doc.id)).map_err(|e| e.error)?;
        self.prune()?;
        doc.archive_dirty = false;
        Ok(())
    }

    pub fn buttons(&self, panel: &mut Panel) {
        panel.buttons.push((
            "archive-toggle".into(),
            if self.enabled {
                "Disable local history"
            } else {
                "Enable local history"
            }
            .into(),
        ));
        if !self.entries.is_empty() {
            panel.buttons.push((
                "archive-list".into(),
                format!("Local history ({})", self.entries.len()),
            ));
        }
    }
}

impl Host {
    pub(super) fn archive_action(&mut self, action: &str) -> Reply {
        self.archive_request(action).unwrap_or_else(|e| Reply {
            message: Some(format!("History unavailable: {e}")),
            ..Reply::default()
        })
    }
    fn archive_request(&mut self, action: &str) -> io::Result<Reply> {
        let mut reply = Reply::default();
        let store = self.archive.as_mut().ok_or(io::ErrorKind::NotFound)?;
        match action {
            "archive-toggle" => {
                let marker = store.root.join("disabled");
                if store.enabled {
                    fs::create_dir_all(&store.root)?;
                    fs::write(marker, [])?;
                } else {
                    fs::remove_file(marker)?;
                }
                store.enabled = !store.enabled;
                reply.panel = Some(self.workspace());
            }
            "archive-list" => {
                let mut panel = Panel {
                    heading: "Local review history".into(),
                    lines: vec!["Recovered copies are private. Restore as a new tab.".into()],
                    ..Panel::default()
                };
                panel
                    .buttons
                    .push(("workspace".into(), "Back to workspace".into()));
                for (id, title) in &store.entries {
                    panel
                        .buttons
                        .push((format!("archive-load-{id}"), format!("Recover {title}")));
                    panel.buttons.push((
                        format!("archive-delete-{id}"),
                        format!("Delete {title} history"),
                    ));
                }
                reply.panel = Some(panel);
            }
            _ => {
                let (_, id) = action[8..]
                    .split_once('-')
                    .ok_or(io::ErrorKind::InvalidInput)?;
                if !store.entries.iter().any(|entry| entry.0 == id) {
                    return Err(io::ErrorKind::NotFound.into());
                }
                if action.starts_with("archive-delete-") {
                    fs::remove_file(store.path(id))?;
                    store.entries.retain(|v| v.0 != id);
                    reply.panel = Some(self.workspace());
                } else {
                    let mut doc = store.read(id)?;
                    doc.id = Uuid::new_v4().to_string();
                    doc.agent = "Local recovery".into();
                    let content = doc.review.latest().unwrap_or("").to_string();
                    if !content.is_empty() {
                        doc.path = None;
                    }
                    reply.effect = Some(Effect::Open {
                        id: doc.id.clone(),
                        path: doc.path.clone(),
                        title: doc.title.clone(),
                        content,
                    });
                    reply.panel = Some(doc.panel());
                    self.documents.insert(doc.id.clone(), doc);
                }
            }
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_skips_clean_history_and_retries_failed_or_deferred_writes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("archive");
        let mut host = Host {
            archive: Some(Archive::new(root.clone())),
            ..Host::default()
        };
        let call = |tool: &str, args: Value| {
            Event::Call(json!({"session":"a","agent":"test","tool":tool,"args":args}).to_string())
        };
        let text = "Zażółć\r\n".repeat(12_000);
        let opened = host.handle(call("mdfast_open_markdown", json!({"content":text})));
        let id = opened.panel.unwrap().id;
        let focus = || call("mdfast_focus_document", json!({"document_id":id}));
        let path = root.join(format!("{id}.json"));
        assert_eq!(
            host.archive
                .as_ref()
                .unwrap()
                .read(&id)
                .unwrap()
                .review
                .latest(),
            Some(text.as_str())
        );
        // A clean focus must not replace the file or refresh its retention timestamp.
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        let modified = file.metadata().unwrap().modified().unwrap();
        drop(file);
        assert!(host.handle(focus()).message.is_none());
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);

        host.handle(Event::Changed(id.clone()));
        host.archive.as_mut().unwrap().enabled = false;
        host.handle(focus());
        assert!(host.documents[&id].archive_dirty);
        host.archive.as_mut().unwrap().enabled = true;
        host.archive.as_mut().unwrap().root = path.clone();
        assert!(host.handle(focus()).message.is_some());
        assert!(host.documents[&id].archive_dirty);
        host.archive.as_mut().unwrap().root = root;
        assert!(host.handle(focus()).message.is_none());
        assert!(!host.documents[&id].archive_dirty);
        let saved = host.archive.as_ref().unwrap().read(&id).unwrap();
        assert_eq!(saved.review.status()["revision"], 1);
    }

    #[test]
    fn recovery_never_restores_credentials_or_shared_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Archive::new(dir.path().into());
        let mut doc = Shared {
            id: Uuid::new_v4().to_string(),
            session: "private-session".into(),
            ..Shared::default()
        };
        doc.review
            .action(
                "doc",
                "approve-share",
                "version".into(),
                (0, 0),
                String::new(),
            )
            .unwrap();
        store.save(&mut doc).unwrap();
        let mut restored = store.read(&doc.id).unwrap();
        assert_eq!(restored.review.latest(), Some("version"));
        assert!(restored.session.is_empty());
        assert!(
            restored
                .review
                .call("mdfast_get_document", &json!({}))
                .is_err()
        );
    }
}
