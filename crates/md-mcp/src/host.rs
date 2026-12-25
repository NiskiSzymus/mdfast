use super::*;
use md_bridge::{Effect, MAX_DOCUMENT, Panel, Reply};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Default)]
pub struct Host {
    documents: BTreeMap<String, Shared>,
}

#[derive(Default)]
struct Shared {
    id: String,
    session: String,
    agent: String,
    project: String,
    kind: String,
    title: String,
    path: Option<PathBuf>,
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
        json!({"document_id":self.id,"title":self.title,"kind":self.kind,"project":self.project})
    }
    fn panel(&self) -> Panel {
        Panel {
            id: self.id.clone(),
            heading: format!("{} / {}", self.agent, self.title),
            lines: vec![
                format!("{} · {}", self.project, self.kind),
                "Open only".into(),
            ],
            buttons: vec![("detach".into(), "Detach".into())],
        }
    }
}

impl Host {
    pub fn handle(&mut self, event: Event) -> Reply {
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
            Event::Changed(_) => Reply::default(),
            Event::Action { id, action, .. } => {
                let mut reply = Reply::default();
                if action == "detach" {
                    self.documents.remove(&id);
                    reply.effect = Some(Effect::Detach(id));
                    reply.panel = Some(self.workspace());
                } else if let Some(doc) = self.documents.get(&action) {
                    reply.effect = Some(Effect::Focus(action));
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
                format!("{} shared documents", self.documents.len()),
            ],
            ..Panel::default()
        };
        for doc in self.documents.values() {
            panel.buttons.push((
                doc.id.clone(),
                format!("{} / {} / {}", doc.project, doc.agent, doc.title),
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
                    .filter(|d| d.session == call.session)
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
                let doc = Shared {
                    id: id.clone(),
                    session: call.session,
                    agent: call.agent,
                    project: label(&args["project"], "Workspace"),
                    kind: label(&args["kind"], "Markdown"),
                    title: title.clone(),
                    path: path.clone(),
                };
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
                    .get(id)
                    .filter(|d| d.session == call.session)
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
                    _ => Err("Unsupported tool".into()),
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
