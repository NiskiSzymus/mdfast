//! User-scoped registrations, written only after a local UI action.
use super::*;
use md_bridge::{Effect, Panel, Reply};
use std::fs;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table, value};

const MANAGED: &str = "--managed-v1";
const CLIENTS: [(&str, &str); 3] = [
    ("codex", "Codex"),
    ("claude", "Claude Code"),
    ("agy", "Antigravity"),
];

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub review: bool,
    plans: bool,
    tasks: bool,
    walks: bool,
}

pub fn data_root() -> Option<PathBuf> {
    // Match md-app's per-user session directory, including portable test profiles.
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|dir| dir.join(".config")));
    root.filter(|dir| dir.is_absolute())
        .map(|p| p.join("mdfast/ai"))
}

fn prefs_file() -> io::Result<PathBuf> {
    Ok(data_root()
        .ok_or(io::ErrorKind::NotFound)?
        .join("preferences.json"))
}

fn original(path: &Path) -> io::Result<Option<String>> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(m) if m.is_file() && m.len() < 16 * 1024 * 1024 => fs::read_to_string(path).map(Some),
        Ok(_) => Err(io::Error::other(
            "Expected a regular configuration file up to 16 MiB",
        )),
        Err(e) => Err(e),
    }
}

fn save(path: &Path, previous: Option<String>, body: &str) -> io::Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(body.as_bytes())?;
    tmp.as_file().sync_all()?;
    if previous.is_none() {
        tmp.persist_noclobber(path).map_err(|e| e.error)?;
    } else {
        if original(path)? != previous {
            return Err(io::Error::other("Configuration changed. Reload first."));
        }
        tmp.persist(path).map_err(|e| e.error)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Absent,
    Managed,
    Other,
}
struct Registration {
    path: PathBuf,
    command: String,
    codex: bool,
}

impl Registration {
    fn local(client: &str) -> io::Result<Self> {
        let home = dirs::home_dir().ok_or(io::ErrorKind::NotFound)?;
        let path = match client {
            "codex" => std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
            "claude" => std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(|dir| PathBuf::from(dir).join(".claude.json"))
                .unwrap_or_else(|| home.join(".claude.json")),
            "agy" => home.join(".gemini/config/mcp_config.json"),
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            path,
            command: std::env::current_exe()?.to_string_lossy().to_string(),
            codex: client == "codex",
        })
    }

    fn edit(&self, operation: &str) -> io::Result<State> {
        let previous = original(&self.path)?;
        let (state, updated) = if self.codex {
            self.toml(previous.as_deref().unwrap_or(""), operation)?
        } else {
            self.json(previous.as_deref().unwrap_or("{}"), operation)?
        };
        let Some(updated) = updated else {
            return Ok(state);
        };
        save(&self.path, previous, &updated)?;
        if self.edit("check")? != state {
            return Err(io::Error::other("Could not verify the entry after writing"));
        }
        Ok(state)
    }

    fn toml(&self, src: &str, op: &str) -> io::Result<(State, Option<String>)> {
        let mut doc = src
            .parse::<DocumentMut>()
            .map_err(|_| io::Error::other("Invalid TOML"))?;
        if !doc.contains_key("mcp_servers") {
            doc["mcp_servers"] = Item::Table(Table::new());
        }
        let servers = doc["mcp_servers"]
            .as_table_mut()
            .ok_or(io::ErrorKind::InvalidData)?;
        let state = match servers.get("mdfast") {
            None => State::Absent,
            Some(item)
                if item.as_table().is_some_and(|t| t.len() == 2)
                    && item.get("command").and_then(Item::as_str).is_some()
                    && item.get("args").and_then(Item::as_array).is_some_and(|a| {
                        a.len() == 1 && a.get(0).and_then(|v| v.as_str()) == Some(MANAGED)
                    }) =>
            {
                State::Managed
            }
            _ => State::Other,
        };
        match (state, op) {
            (State::Absent, "add") => {
                let mut entry = Table::new();
                entry["command"] = value(&self.command);
                let mut args = toml_edit::Array::new();
                args.push(MANAGED);
                entry["args"] = value(args);
                servers.insert("mdfast", Item::Table(entry));
                Ok((State::Managed, Some(doc.to_string())))
            }
            (State::Managed, "remove") => {
                servers.remove("mdfast");
                Ok((State::Absent, Some(doc.to_string())))
            }
            _ => Ok((state, None)),
        }
    }

    fn json(&self, src: &str, op: &str) -> io::Result<(State, Option<String>)> {
        let mut doc: Value =
            serde_json::from_str(src).map_err(|_| io::Error::other("Invalid JSON"))?;
        let servers = doc
            .as_object_mut()
            .ok_or(io::ErrorKind::InvalidData)?
            .entry("mcpServers")
            .or_insert(json!({}))
            .as_object_mut()
            .ok_or(io::ErrorKind::InvalidData)?;
        let state = match servers.get("mdfast") {
            None => State::Absent,
            Some(v)
                if v.as_object().is_some_and(|entry| {
                    entry.len() == 2
                        && entry.get("command").and_then(Value::as_str).is_some()
                        && entry
                            .get("args")
                            .and_then(Value::as_array)
                            .is_some_and(|args| {
                                args.len() == 1 && args[0].as_str() == Some(MANAGED)
                            })
                }) =>
            {
                State::Managed
            }
            _ => State::Other,
        };
        let state = match (state, op) {
            (State::Absent, "add") => {
                servers.insert(
                    "mdfast".into(),
                    json!({"command":self.command,"args":[MANAGED]}),
                );
                State::Managed
            }
            (State::Managed, "remove") => {
                servers.remove("mdfast");
                State::Absent
            }
            _ => return Ok((state, None)),
        };
        Ok((state, Some(serde_json::to_string_pretty(&doc)?)))
    }
}

pub fn unregister() -> io::Result<()> {
    let mut result = Ok(());
    for (client, _) in CLIENTS {
        if let Err(e) = Registration::local(client).and_then(|r| r.edit("remove")) {
            result = Err(e);
        }
    }
    result
}

impl Preferences {
    pub fn load() -> Self {
        prefs_file()
            .ok()
            .and_then(|p| fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn instructions(&self) -> String {
        let mut auto = vec![];
        if self.plans {
            auto.push("implementation_plan");
        }
        if self.tasks {
            auto.push("task_list");
        }
        if self.walks {
            auto.push("walkthrough");
        }
        let mut instructions = String::from(
            "Open Markdown in MDFast only on explicit user request. Prefer mdfast_open_file with the known absolute path, or mdfast_open_markdown for chat-only content. Never search private agent storage. Set kind to implementation_plan, task_list, walkthrough or markdown.",
        );
        if !auto.is_empty() {
            instructions.push_str(&format!(
                " Exception: automatically open newly generated documents of these kinds: {}.",
                auto.join(", ")
            ));
        }
        if self.review {
            instructions.push_str(" When an implementation plan is opened, wait for the user to approve the latest revision via mdfast_get_review_status. Return control while pending. Check submitted feedback with mdfast_get_comments. Never treat a decision as permission for unrelated actions.");
        } else {
            instructions.push_str(" Review tools are disabled.");
        }
        instructions
    }

    pub fn handle(&mut self, action: &str) -> io::Result<Reply> {
        let mut reply = Reply::default();
        let mut panel = Panel {
            heading: "Manage integrations".into(),
            lines: vec!["User settings · Restart your agent after changes.".into()],
            ..Panel::default()
        };
        if let Some(key) = action.strip_prefix("config-toggle-") {
            let path = prefs_file()?;
            let old = original(&path)?;
            let mut next = Self::load();
            let flag = match key {
                "review" => &mut next.review,
                "plans" => &mut next.plans,
                "tasks" => &mut next.tasks,
                "walks" => &mut next.walks,
                _ => return Err(io::ErrorKind::InvalidInput.into()),
            };
            *flag = !*flag;
            save(&path, old, &serde_json::to_string(&next)?)?;
            *self = next;
        }
        if action == "config-copy" {
            reply.effect = Some(Effect::Copy(serde_json::to_string_pretty(
                &json!({"mcpServers":{"mdfast":{"command":std::env::current_exe()?,"args":[]}}}),
            )?));
            reply.message = Some("MCP configuration copied".into());
        }
        for (client, name) in CLIENTS {
            let reg = Registration::local(client)?;
            let op = if action == format!("config-add-{client}") {
                "add"
            } else if action == format!("config-remove-{client}") {
                "remove"
            } else {
                "check"
            };
            let state = reg.edit(op);
            let (operation, label) = match state {
                Ok(State::Absent) => ("add", "Connect"),
                Ok(State::Managed) => ("remove", "Disconnect"),
                Ok(State::Other) => {
                    panel
                        .lines
                        .push(format!("{name}: existing custom entry preserved"));
                    continue;
                }
                Err(e) => {
                    panel.lines.push(format!("{name}: {e}"));
                    continue;
                }
            };
            if action == format!("config-show-{client}") {
                panel.lines.push(format!(
                    "{label} {name} via the mdfast entry in {}",
                    reg.path.display()
                ));
                panel.buttons.push((
                    format!("config-{operation}-{client}"),
                    format!("Confirm · {label} {name}"),
                ));
                panel.buttons.push(("config-open".into(), "Cancel".into()));
                reply.panel = Some(panel);
                return Ok(reply);
            }
            panel
                .buttons
                .push((format!("config-show-{client}"), format!("{label} {name}")));
        }
        panel.buttons.push((
            "config-copy".into(),
            "Copy generic MCP configuration".into(),
        ));
        for (key, label, on) in [
            ("plans", "Auto-open plans", self.plans),
            ("tasks", "Auto-open task lists", self.tasks),
            ("walks", "Auto-open walkthroughs", self.walks),
            ("review", "Enable plan reviews", self.review),
        ] {
            panel.buttons.push((
                format!("config-toggle-{key}"),
                format!("{}  {label}", if on { "[x]" } else { "[ ]" }),
            ));
        }
        panel
            .buttons
            .push(("workspace".into(), "Back to AI Workspace".into()));
        reply.panel = Some(panel);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_remove_exact_registrations_and_preserve_unrelated_settings() {
        let dir = tempfile::tempdir().unwrap();
        for codex in [true, false] {
            let reg = Registration {
                path: dir
                    .path()
                    .join(if codex { "config.toml" } else { "config.json" }),
                codex,
                command: r"C:\Test dir\żółć.exe".into(),
            };
            let initial = if codex {
                "# keep\n[mcp_servers.other]\ncommand = 'other'\n"
            } else {
                r#"{"mcpServers":{"other":{"command":"other"}},"palette":"dark"}"#
            };
            fs::write(&reg.path, initial).unwrap();
            assert_eq!(reg.edit("add").unwrap(), State::Managed);
            assert_eq!(reg.edit("remove").unwrap(), State::Absent);
            let after = fs::read_to_string(&reg.path).unwrap();
            assert!(
                after.contains("other") && after.contains(if codex { "# keep" } else { "dark" })
            );
            let custom = initial.replace("other", "mdfast");
            fs::write(&reg.path, &custom).unwrap();
            for op in ["add", "remove"] {
                assert_eq!(reg.edit(op).unwrap(), State::Other);
            }
            assert_eq!(fs::read_to_string(&reg.path).unwrap(), custom);
        }
    }
    #[test]
    fn default_is_on_demand() {
        let settings = Preferences::default();
        assert!(!settings.review && !settings.instructions().contains("Exception:"));
    }

    #[test]
    fn managed_registration_stays_disconnectable_after_the_build_moves() {
        let dir = tempfile::tempdir().unwrap();
        for codex in [true, false] {
            let reg = Registration {
                path: dir
                    .path()
                    .join(if codex { "moved.toml" } else { "moved.json" }),
                codex,
                command: r"C:\New build\mdfast-mcp.exe".into(),
            };
            let stale = r"C:\Previous build\mdfast-mcp.exe";
            let initial = if codex {
                format!(
                    "[mcp_servers.other]\ncommand = 'other'\n\n[mcp_servers.mdfast]\ncommand = '{stale}'\nargs = ['{MANAGED}']\n"
                )
            } else {
                json!({"mcpServers":{"other":{"command":"other"},"mdfast":{"command":stale,"args":[MANAGED]}},"palette":"dark"}).to_string()
            };
            fs::write(&reg.path, initial).unwrap();
            assert_eq!(reg.edit("check").unwrap(), State::Managed);
            assert_eq!(reg.edit("remove").unwrap(), State::Absent);
            let after = fs::read_to_string(&reg.path).unwrap();
            assert!(after.contains("other"));
            if !codex {
                assert!(after.contains("dark"));
            }
        }
    }
}
