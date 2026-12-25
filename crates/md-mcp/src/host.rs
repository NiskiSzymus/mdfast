use super::*;
mod archive;
mod review;
use md_bridge::{Effect, MAX_DOCUMENT, Panel, Reply};
use review::Review;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Default)]
pub struct Host {
    documents: BTreeMap<String, Shared>,
    archive: Option<archive::Archive>,
    preferences: config::Preferences,
}

#[derive(Default, Serialize, Deserialize)]
struct Shared {
    id: String,
    #[serde(skip)]
    archive_dirty: bool,
    #[serde(skip)]
    session: String,
    agent: String,
    project: String,
    kind: String,
    title: String,
    path: Option<PathBuf>,
    review: Review,
}

fn label(value: &Value, default: &str) -> String {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default)
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect()
}

fn markdown_path(raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() || raw.starts_with(r"\\") || raw.starts_with("//") {
        return Err("Supply an absolute local path".into());
    }
    let path = path.canonicalize().map_err(|_| "File unavailable")?;
    #[cfg(windows)]
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::VerbatimDisk(_)|std::path::Prefix::Disk(_)))
    {
        return Err("Only local disk files are supported".into());
    }
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("md") || s.eq_ignore_ascii_case("markdown"))
        || !path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_DOCUMENT as u64)
    {
        return Err("Expected a Markdown file up to 1 MiB".into());
    }
    Ok(path)
}

impl Shared {
    fn info(&self) -> Value {
        json!({"document_id":self.id,"title":self.title,"kind":self.kind,"project":self.project,"review":self.review.status()})
    }
    fn panel(&self) -> Panel {
        let mut panel = Panel {
            id: self.id.clone(),
            heading: format!("{} / {}", self.agent, self.title),
            lines: vec![format!(
                "{} · {}",
                self.project,
                self.kind.replace('_', " ")
            )],
            ..Panel::default()
        };
        self.review.render(&mut panel);
        panel.buttons.push(("detach".into(), "Detach".into()));
        panel
    }
}

impl Host {
    pub fn local() -> Self {
        Self {
            archive: config::data_root().map(archive::Archive::new),
            preferences: config::Preferences::load(),
            ..Self::default()
        }
    }

    pub fn handle(&mut self, event: Event) -> Reply {
        let persist = matches!(&event, Event::Action { .. } | Event::Call(_));
        let mut reply = self.dispatch(event);
        if persist
            && let Some(panel) = &reply.panel
            && let Some(doc) = self.documents.get_mut(&panel.id)
            && doc.archive_dirty
            && let Some(archive) = &mut self.archive
            && let Err(e) = archive.save(doc)
        {
            reply.message = Some(format!("Review backup failed: {e}"));
        }
        reply
    }

    fn dispatch(&mut self, event: Event) -> Reply {
        match event {
            Event::Call(raw) => {
                let mut reply = Reply::default();
                let result = serde_json::from_str::<Call>(&raw)
                    .map_err(|_| "Invalid bridge request".to_owned())
                    .and_then(|call| self.call(call, &mut reply));
                reply.result = Some(match result {
                    Ok(v) => v.to_string(),
                    Err(msg) => json!({"error":msg}).to_string(),
                });
                reply
            }
            Event::Workspace => Reply {
                panel: Some(self.workspace()),
                ..Reply::default()
            },
            Event::Closed(id) => {
                self.documents.remove(&id);
                Reply::default()
            }
            Event::Changed(id) => {
                if let Some(doc) = self.documents.get_mut(&id) {
                    doc.review.changed();
                    doc.archive_dirty = true;
                    return Reply {
                        refresh_only: true,
                        panel: Some(doc.panel()),
                        ..Reply::default()
                    };
                }
                Reply::default()
            }
            Event::Action {
                id,
                action,
                text,
                selection,
                comment,
            } => {
                let mut reply = Reply::default();
                if id.is_empty() && action.starts_with("config-") {
                    return self.preferences.handle(&action).unwrap_or_else(|e| Reply {
                        message: Some(format!("Configuration unchanged: {e}")),
                        ..Reply::default()
                    });
                }
                if action.starts_with("archive-") {
                    return self.archive_action(&action);
                }
                if action == "detach" {
                    self.documents.remove(&id);
                    reply.effect = Some(Effect::Detach(id));
                    reply.panel = Some(self.workspace());
                } else if let Some(doc) = self.documents.get(&action) {
                    reply.effect = Some(Effect::Focus(action));
                    reply.panel = Some(doc.panel());
                } else if let Some(doc) = self.documents.get_mut(&id) {
                    // Even a rejected action may have captured a new private snapshot.
                    doc.archive_dirty = true;
                    match doc.review.action(&id, &action, text, selection, comment) {
                        Ok(effect) => reply.effect = effect,
                        Err(message) => reply.message = Some(message),
                    }
                    reply.panel = Some(doc.panel());
                }
                reply
            }
        }
    }

    fn workspace(&self) -> Panel {
        let mut panel = Panel {
            heading: "AI Integrations".into(),
            lines: vec![
                "MDFast AI Bridge · Local".into(),
                match self.documents.len() {
                    1 => "1 shared document".into(),
                    count => format!("{count} shared documents"),
                },
            ],
            ..Panel::default()
        };
        panel
            .buttons
            .push(("config-open".into(), "Manage agents and automation".into()));
        if let Some(archive) = &self.archive {
            archive.buttons(&mut panel);
        }
        for doc in self.documents.values() {
            panel.buttons.push((
                doc.id.clone(),
                format!(
                    "{} / {} / {} · {}",
                    doc.project,
                    doc.agent,
                    doc.title,
                    doc.review.status()["status"].as_str().unwrap_or("open")
                ),
            ));
        }
        panel
    }

    fn call(&mut self, call: Call, reply: &mut Reply) -> Result<Value, String> {
        let args = &call.args;
        match call.tool.as_str() {
            "mdfast_list_documents" => Ok(json!(
                self.documents
                    .values()
                    .filter(|d| !d.session.is_empty() && d.session == call.session)
                    .map(Shared::info)
                    .collect::<Vec<_>>()
            )),
            "mdfast_open_file" | "mdfast_open_markdown" => {
                let path = if call.tool == "mdfast_open_file" {
                    Some(markdown_path(args["path"].as_str().ok_or("Missing path")?)?)
                } else {
                    None
                };
                if let Some(existing) = self
                    .documents
                    .values()
                    .find(|doc| path.is_some() && doc.path == path)
                {
                    if existing.session != call.session {
                        return Err("Already attached to another session".into());
                    }
                    reply.effect = Some(Effect::Focus(existing.id.clone()));
                    reply.panel = Some(existing.panel());
                    return Ok(existing.info());
                }
                if self.documents.len() >= 64 {
                    return Err("Close or detach unused documents first".into());
                }
                let content = args["content"].as_str().unwrap_or_default();
                if content.len() > MAX_DOCUMENT || (path.is_none() && content.is_empty()) {
                    return Err("Expected 1 byte to 1 MiB of Markdown".into());
                }
                let title = path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| label(&args["title"], "Plan.md"));
                let id = Uuid::new_v4().to_string();
                let mut doc = Shared {
                    id: id.clone(),
                    archive_dirty: true,
                    session: call.session,
                    agent: call.agent,
                    project: label(&args["project"], "Workspace"),
                    kind: label(&args["kind"], "Markdown"),
                    title: title.clone(),
                    path: path.clone(),
                    review: Review::default(),
                };
                if path.is_none() {
                    doc.review.remember(content);
                }
                if self.preferences.review && doc.kind == "implementation_plan" {
                    doc.review.call("mdfast_request_review", &json!({}))?;
                }
                reply.effect = Some(Effect::Open {
                    id: id.clone(),
                    path,
                    title,
                    content: content.into(),
                });
                reply.panel = Some(doc.panel());
                let info = doc.info();
                self.documents.insert(id, doc);
                Ok(info)
            }
            _ => {
                let id = args["document_id"].as_str().ok_or("Missing document_id")?;
                let doc = self
                    .documents
                    .get_mut(id)
                    .filter(|d| !d.session.is_empty() && d.session == call.session)
                    .ok_or("Document unavailable")?;
                match call.tool.as_str() {
                    "mdfast_focus_document" => {
                        reply.effect = Some(Effect::Focus(id.into()));
                        reply.panel = Some(doc.panel());
                        Ok(doc.info())
                    }
                    "mdfast_detach_document" => {
                        self.documents.remove(id);
                        reply.effect = Some(Effect::Detach(id.into()));
                        Ok(json!({"detached":true}))
                    }
                    tool => {
                        if !self.preferences.review {
                            return Err("Turn on reviews in MDFast > AI Integrations > Manage agents and automation.".into());
                        }
                        let outcome = doc.review.call(tool, args)?;
                        if matches!(
                            tool,
                            "mdfast_request_review"
                                | "mdfast_update_document"
                                | "mdfast_resolve_comment"
                        ) {
                            doc.archive_dirty = true;
                            reply.panel = Some(doc.panel());
                            reply.effect = Some(Effect::Focus(id.into()));
                        }
                        Ok(outcome)
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn call(session: &str, tool: &str, args: Value) -> Call {
        Call {
            session: session.into(),
            agent: "test".into(),
            tool: format!("mdfast_{tool}"),
            args,
        }
    }
    #[test]
    fn only_originating_session_can_access_an_attached_document() {
        let mut host = Host::default();
        let reply = &mut Reply::default();
        let doc = host
            .call(
                call(
                    "a",
                    "open_markdown",
                    json!({"title":"Żółć","content":"# Plan"}),
                ),
                reply,
            )
            .unwrap();
        let args = json!({"document_id":doc["document_id"]});
        assert!(
            host.call(call("b", "focus_document", args.clone()), reply)
                .is_err()
        );
        assert_eq!(
            host.call(call("b", "list_documents", json!({})), reply)
                .unwrap(),
            json!([])
        );
        assert!(
            host.call(call("a", "detach_document", args.clone()), reply)
                .is_ok()
        );
        assert!(host.call(call("a", "focus_document", args), reply).is_err());
    }
    #[test]
    fn reject_other_paths() {
        for file in ["relative.md", r"\\server\share\a.md", file!()] {
            assert!(markdown_path(file).is_err());
        }
        assert!(markdown_path(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).is_err());
    }
}
