//! Native surface for the optional companion. No process runs until first use.
use super::*;
use gpui_kit::StatefulInteractiveElement;
use md_bridge::{Effect, Event, HOST_ARG, MAX_DOCUMENT, MAX_LINE, Panel, Reply};
use std::collections::BTreeMap;
use std::io::{self, BufReader, BufWriter};
use std::process::{Command, Stdio};

fn executable() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name(format!("mdfast-mcp{}", std::env::consts::EXE_SUFFIX)))
}

pub fn installed() -> bool {
    executable().is_ok_and(|p| p.is_file())
}

type Responder = Option<mpsc::Sender<String>>;

struct Worker {
    tx: mpsc::SyncSender<(Event, Responder)>,
    rx: mpsc::Receiver<(Reply, Responder)>,
    pending: usize,
}

impl Worker {
    fn enqueue(&mut self, event: Event, respond: Responder) -> Result<(), String> {
        self.tx
            .try_send((event, respond))
            .map_err(|_| "Bridge busy or disconnected".to_owned())?;
        self.pending += 1;
        Ok(())
    }

    fn start() -> io::Result<Self> {
        let mut command = Command::new(executable()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .arg(HOST_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = BufWriter::with_capacity(64 * 1024, child.stdin.take().unwrap());
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (tx, requests) = mpsc::sync_channel::<(Event, Responder)>(24);
        let (results, rx) = mpsc::sync_channel(24);
        std::thread::Builder::new()
            .name("mdfast-companion".into())
            .spawn(move || {
                for (event, reply) in requests {
                    if md_bridge::send(&mut input, &event).is_err() {
                        break;
                    }
                    let Ok(Some(line)) = md_bridge::line(&mut output, MAX_LINE) else {
                        break;
                    };
                    let Ok(result) = serde_json::from_str::<Reply>(&line) else {
                        break;
                    };
                    if results.send((result, reply)).is_err() {
                        break;
                    }
                }
                drop(input);
                let _ = child.wait();
            })?;
        Ok(Self { tx, rx, pending: 0 })
    }
}

#[derive(Default)]
pub struct Bridge {
    worker: Option<Worker>,
    panel: Option<Panel>,
    pub comment: Option<String>,
    pub available: bool,
    tabs: BTreeMap<String, (u64, u64)>,
}

impl Bridge {
    pub fn has_pending(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| worker.pending > 0)
    }

    fn submit(&mut self, event: Event, respond: Responder) -> Result<(), String> {
        if self.worker.is_none() {
            if !installed() {
                return Err("Install the optional MDFast AI Bridge first.".into());
            }
            self.worker = Some(Worker::start().map_err(|e| e.to_string())?);
            self.available = true;
        }
        self.worker.as_mut().unwrap().enqueue(event, respond)
    }
    pub fn workspace(&mut self, message: &mut Option<String>) {
        self.available = installed();
        *message = self.submit(Event::Workspace, None).err();
    }
    pub fn close(&mut self, tab: u64) {
        if let Some((id, _)) = self.tabs.iter().find(|(_, v)| v.0 == tab) {
            let id = id.clone();
            self.tabs.remove(&id);
            if self.panel.as_ref().is_some_and(|p| p.id == id) {
                self.panel = None;
                self.comment = None;
            }
            let _ = self.submit(Event::Closed(id), None);
        }
    }
}

impl WorkspaceView {
    pub fn poll_bridge(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(worker) = &mut self.bridge.worker {
            for (id, (tab, version)) in &mut self.bridge.tabs {
                let Some(t) = self.tabs.iter().find(|t| t.id == *tab) else {
                    continue;
                };
                if *version != t.doc.version()
                    && worker.enqueue(Event::Changed(id.clone()), None).is_ok()
                {
                    *version = t.doc.version();
                }
            }
        }
        while let Some(req) = self
            .ipc_server
            .as_ref()
            .and_then(|s| s.bridge_receiver().try_recv().ok())
        {
            if let Err(e) = self
                .bridge
                .submit(Event::Call(req.payload), Some(req.reply.clone()))
            {
                let _ = req.reply.send(e);
            }
        }
        let mut changed = false;
        while let Some(worker) = &mut self.bridge.worker {
            let (reply, respond) = match worker.rx.try_recv() {
                Ok(pair) => pair,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.bridge = Bridge::default();
                    self.status_message =
                        Some("Bridge disconnected. Reopen AI Integrations to reconnect.".into());
                    return true;
                }
            };
            worker.pending -= 1;
            let result = reply.result.unwrap_or_default();
            changed |= reply.effect.is_some();
            if let Some(effect) = reply.effect
                && let Err(message) = self.apply_effect(effect, cx)
            {
                self.status_message = Some(message.clone());
                if let Some(respond) = respond {
                    let _ = respond.send(message);
                }
                changed = true;
                continue;
            }
            // A background edit only refreshes its visible panel. Do not reopen
            // a dismissed panel or steal a comment draft from a different tab.
            if let Some(panel) = reply.panel
                && (!reply.refresh_only
                    || self.bridge.panel.as_ref().is_some_and(|p| p.id == panel.id))
            {
                if self.bridge.panel.as_ref().is_none_or(|p| p.id != panel.id) {
                    self.bridge.comment = None;
                }
                self.bridge.panel = Some(panel);
                changed = true;
            }
            if let Some(message) = reply.message {
                self.status_message = Some(message);
                changed = true;
            }
            if let Some(respond) = respond {
                let _ = respond.send(result);
            }
        }
        changed
    }

    fn bridge_tab(&self, id: &str) -> Result<usize, String> {
        self.bridge
            .tabs
            .get(id)
            .and_then(|(tab, _)| self.tabs.iter().position(|t| t.id == *tab))
            .ok_or_else(|| "Document closed".into())
    }

    fn apply_effect(&mut self, effect: Effect, cx: &mut Context<Self>) -> Result<(), String> {
        match effect {
            Effect::Open {
                id,
                path,
                title,
                content,
            } => {
                if let Some(path) = path {
                    let recent = std::mem::take(&mut self.recent_files);
                    self.open_path(&path);
                    self.recent_files = recent;
                    let Some(idx) = open_tab_for(&self.tabs, &path) else {
                        let _ = self.bridge.submit(Event::Closed(id), None);
                        return Err("Cannot open Markdown file".into());
                    };
                    if self
                        .bridge
                        .tabs
                        .values()
                        .any(|(tab, _)| *tab == self.tabs[idx].id)
                    {
                        let _ = self.bridge.submit(Event::Closed(id), None);
                        return Err("This document is already attached.".into());
                    }
                    self.active_tab = idx;
                } else {
                    let mut buf = self.make_buffer(Document::new_empty());
                    buf.title_override = Some(title);
                    buf.insert_text(&content);
                    buf.scroll_y = 0.;
                    let _ = buf
                        .doc
                        .set_selection(md_core::Selection { anchor: 0, head: 0 });
                    if self.is_single_untouched_empty() {
                        self.tabs[0] = buf;
                    } else {
                        self.tabs.push(buf);
                        self.active_tab = self.tabs.len() - 1;
                    }
                }
                self.active_tab_mut().remote_image_policy = RemoteImagePolicy::ClickToLoad;
                let tab = self.active_tab();
                self.bridge.tabs.insert(id, (tab.id, tab.doc.version()));
            }
            Effect::Focus(id) => self.active_tab = self.bridge_tab(&id)?,
            Effect::Detach(id) => {
                self.bridge.tabs.remove(&id);
                if self.bridge.panel.as_ref().is_some_and(|p| p.id == id) {
                    self.bridge.panel = None;
                }
            }
            Effect::Replace {
                id,
                expected,
                content,
            } => {
                let idx = self.bridge_tab(&id)?;
                let tab = &mut self.tabs[idx];
                if tab.read_only || tab.doc.rope() != expected.as_str() || tab.doc.disk_changed() {
                    return Err("Document has changed. Check the latest edits first.".into());
                }
                let scroll = tab.scroll_y;
                tab.select_all();
                if content.is_empty() {
                    tab.backspace();
                } else {
                    tab.insert_text(&content);
                }
                tab.scroll_y = scroll;
                self.active_tab = idx;
            }
            Effect::Preview { title, content } => {
                let mut buf = self.make_buffer(Document::from_str_preserving(&content));
                buf.title_override = Some(title);
                buf.read_only = true;
                buf.view_mode = ViewMode::Raw;
                buf.soft_wrap = false;
                buf.remote_image_policy = RemoteImagePolicy::ClickToLoad;
                self.tabs.push(buf);
                self.active_tab = self.tabs.len() - 1;
            }
            Effect::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        }
        self.request_active_highlight();
        Ok(())
    }

    pub fn handle_review_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = &event.keystroke;
        if key.modifiers.control
            && key.modifiers.shift
            && key.key == "m"
            && self
                .bridge
                .panel
                .as_ref()
                .is_some_and(|p| p.buttons.iter().any(|b| b.0 == "comment"))
        {
            self.bridge_action("comment".into(), cx);
            return true;
        }
        let Some(comment) = &mut self.bridge.comment else {
            return false;
        };
        match key.key.as_str() {
            "escape" => self.bridge.comment = None,
            "enter" => self.bridge_action("save-comment".into(), cx),
            "backspace" => {
                comment.pop();
            }
            _ if !key.modifiers.control && !key.modifiers.alt => {
                if let Some(text) = &key.key_char
                    && !text.chars().any(char::is_control)
                    && comment.len() + text.len() <= 2048
                {
                    comment.push_str(text);
                }
            }
            _ => {}
        }
        cx.notify();
        true
    }

    fn bridge_action(&mut self, action: String, cx: &mut Context<Self>) {
        if action != "save-comment" {
            self.bridge.comment = None;
        }
        if action == "hide" {
            self.bridge.panel = None;
        } else if action == "workspace" {
            self.bridge.workspace(&mut self.status_message);
        } else if let Some(panel) = &self.bridge.panel {
            let id = panel.id.clone();
            let mut text = String::new();
            let mut selection = (0, 0);
            if !id.is_empty() {
                let Ok(idx) = self.bridge_tab(&id) else {
                    return;
                };
                if idx != self.active_tab {
                    self.active_tab = idx;
                    self.status_message = Some("Check this document before continuing.".into());
                    cx.notify();
                    return;
                }
                let doc = &self.tabs[idx].doc;
                if action == "comment" {
                    self.bridge.comment = Some(String::new());
                    cx.notify();
                    return;
                }
                if matches!(action.as_str(), "approve" | "approve-share") && doc.disk_changed() {
                    self.status_message =
                        Some("Resolve the external change before approving.".into());
                    cx.notify();
                    return;
                }
                if doc.byte_len() > MAX_DOCUMENT && action != "detach" {
                    self.status_message = Some("Review limit is 1 MiB.".into());
                    cx.notify();
                    return;
                }
                if action != "detach" {
                    text = doc.rope().to_string();
                    selection = doc.selection().range();
                }
            }
            if let Some((_, version)) = self.bridge.tabs.get_mut(&id)
                && let Some(worker) = &mut self.bridge.worker
                && *version != self.tabs[self.active_tab].doc.version()
                && worker.enqueue(Event::Changed(id.clone()), None).is_ok()
            {
                *version = self.tabs[self.active_tab].doc.version();
            }
            let event = Event::Action {
                id,
                action: if action == "save-comment" {
                    "comment".into()
                } else {
                    action
                },
                text,
                selection,
                comment: self.bridge.comment.take().unwrap_or_default(),
            };
            self.status_message = self.bridge.submit(event, None).err();
        }
        cx.notify();
    }

    pub fn bridge_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let panel = self.bridge.panel.as_ref()?;
        let theme = self.theme;
        let mut surface = div()
            .id("bridge-panel")
            .w(px(288.))
            .h_full()
            .overflow_y_scroll()
            .bg(theme.chrome_bg)
            .border_l_1()
            .border_color(theme.border)
            .p(px(12.))
            .text_size(px(13.))
            .child(div().text_color(theme.fg).child(panel.heading.clone()));
        for line in &panel.lines {
            surface = surface.child(
                div()
                    .py(px(5.))
                    .text_color(theme.fg_muted)
                    .child(line.clone()),
            );
        }
        let mut actions = panel.buttons.clone();
        if let Some(input) = &self.bridge.comment {
            surface = surface.child(
                div()
                    .py(px(8.))
                    .text_color(theme.accent)
                    .child(format!("Comment · Enter to save, Esc to cancel\n{input}│")),
            );
            actions = vec![("save-comment".into(), "Save draft".into())];
        }
        if !panel.id.is_empty() {
            actions.push(("workspace".into(), "AI Workspace".into()));
        }
        actions.push(("hide".into(), "Hide panel".into()));
        for (i, (action, label)) in actions.into_iter().enumerate() {
            surface = surface.child(
                div()
                    .id(("bridge-button", i))
                    .mt(px(6.))
                    .p(px(7.))
                    .rounded_md()
                    .text_color(theme.accent)
                    .bg(theme.window_bg)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.tab_hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, _, _, cx| v.bridge_action(action.clone(), cx)),
                    )
                    .child(label),
            );
        }
        Some(surface)
    }
}
