#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod bridge;
mod session;
mod tab_strip;
mod watcher;

mod editor_layer;

use std::borrow::Cow;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, AppContext, ClipboardItem, Context, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, PathPromptOptions, Render, ScrollDelta,
    ScrollEvent, SharedString, Styled, TaskExt, Window, WindowAppearance, WindowBounds,
    WindowOptions, actions, div, prelude::FluentBuilder, px, size,
};
use md_core::{Document, LineEnding, TextEncoding};
use md_editor::{
    DiagramCache, EditorBuffer, EditorTheme, HighlightWorker, ImageCache, RemoteImagePolicy,
    SelectionDrag, ViewMode, export_markdown_to_html,
};
use md_ipc::{ForwardResult, IpcRequest, IpcServer, default_endpoint_name, try_forward};

use crate::session::{PendingBackup, SessionState, SessionTab, load_session};
use crate::watcher::FileWatcher;

const POLL_ACTIVE_INTERVAL: Duration = Duration::from_millis(16);
const POLL_IDLE_INTERVAL: Duration = Duration::from_millis(150);
fn poll_interval(active: bool, loading_fonts: bool) -> Duration {
    if active || loading_fonts {
        POLL_ACTIVE_INTERVAL
    } else {
        POLL_IDLE_INTERVAL
    }
}

const BACKUP_INTERVAL: Duration = Duration::from_secs(3);
const HELP_MARKDOWN: &str = include_str!("help.md");
const HELP_TITLE: &str = "Help.md";
const PALETTE_VISIBLE_ROWS: usize = 10;
const MAX_RECENT_FILES: usize = 10;
const DEFAULT_FONT_SIZE: f32 = 14.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThemeMode {
    Auto,
    Light,
    Dark,
}

impl ThemeMode {
    fn from_str(s: &str) -> Self {
        match s {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::Auto,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Theme: Auto",
            Self::Light => "Theme: Light",
            Self::Dark => "Theme: Dark",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Auto => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::Auto,
        }
    }

    fn resolve(self, os: WindowAppearance) -> EditorTheme {
        match self {
            Self::Auto => EditorTheme::from_appearance(os),
            Self::Light => EditorTheme::light(),
            Self::Dark => EditorTheme::dark(),
        }
    }
}

actions!(
    mdfast,
    [
        NewTab,
        OpenFile,
        OpenFolder,
        SaveFile,
        SaveFileAs,
        CloseTab,
        NextTab,
        PrevTab,
        ToggleFind,
        ToggleReplace,
        FindNext,
        FindPrev,
        ToggleMode,
        ToggleOutline,
        ToggleFolderTree,
        ToggleCommandPalette,
        ToggleWrap,
        ToggleLineNumbers,
        ExportHtml,
        OpenHelp,
        Bold,
        Italic,
        InsertLink,
        OpenRecent,
        GoToLine,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        CycleTheme,
        Undo,
        Redo,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Quit,
    ]
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum FindField {
    Find,
    Replace,
}

#[derive(Clone, Copy)]
enum PaletteCommand {
    Integrations,
    NewTab,
    OpenFile,
    OpenFolder,
    SaveFile,
    SaveFileAs,
    CloseTab,
    ToggleMode,
    ToggleRemoteImages,
    ToggleOutline,
    ToggleFolderTree,
    ToggleFind,
    ToggleReplace,
    ToggleWrap,
    ToggleLineNumbers,
    ExportHtml,
    OpenHelp,
    Bold,
    Italic,
    InsertLink,
    OpenRecent,
    GoToLine,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    CycleTheme,
    ReopenUtf8,
    ReopenWin1250,
    ReopenIso88592,
    ToggleLineEnding,
    Quit,
}

impl PaletteCommand {
    const ALL: &'static [(Self, &'static str, &'static str)] = &[
        (Self::Integrations, "AI: Integrations and Workspace", ""),
        (Self::NewTab, "File: New Tab", "Ctrl+T"),
        (Self::OpenFile, "File: Open File...", "Ctrl+O"),
        (Self::OpenRecent, "File: Open Recent...", ""),
        (Self::OpenFolder, "File: Open Folder (Lazy Tree)...", ""),
        (Self::SaveFile, "File: Save", "Ctrl+S"),
        (Self::SaveFileAs, "File: Save As...", "Ctrl+Shift+S"),
        (Self::CloseTab, "File: Close Tab", "Ctrl+W"),
        (Self::ExportHtml, "File: Export as HTML...", ""),
        (Self::ReopenUtf8, "Encoding: Reopen as UTF-8", ""),
        (Self::ReopenWin1250, "Encoding: Reopen as Windows-1250", ""),
        (Self::ReopenIso88592, "Encoding: Reopen as ISO-8859-2", ""),
        (Self::ToggleLineEnding, "Line Ending: Toggle CRLF / LF", ""),
        (
            Self::ToggleMode,
            "View: Toggle Live Preview / Raw",
            "Ctrl+E",
        ),
        (
            Self::ToggleRemoteImages,
            "Images: Toggle Remote Auto-Load / Click-to-Load",
            "",
        ),
        (
            Self::ToggleOutline,
            "View: Toggle Heading Outline",
            "Ctrl+Shift+O",
        ),
        (
            Self::ToggleFolderTree,
            "View: Toggle Folder Sidebar",
            "Ctrl+Shift+E",
        ),
        (Self::ToggleWrap, "View: Toggle Soft Wrap", "Alt+Z"),
        (
            Self::ToggleLineNumbers,
            "View: Toggle Line Numbers",
            "Alt+L",
        ),
        (Self::ZoomIn, "View: Zoom In", "Ctrl++"),
        (Self::ZoomOut, "View: Zoom Out", "Ctrl+-"),
        (Self::ZoomReset, "View: Reset Zoom", "Ctrl+0"),
        (
            Self::CycleTheme,
            "View: Cycle Theme (Auto / Light / Dark)",
            "",
        ),
        (Self::GoToLine, "Edit: Go to Line...", "Ctrl+G"),
        (Self::ToggleFind, "Edit: Find", "Ctrl+F"),
        (Self::ToggleReplace, "Edit: Find and Replace", "Ctrl+H"),
        (Self::Bold, "Format: Bold", "Ctrl+B"),
        (Self::Italic, "Format: Italic", "Ctrl+I"),
        (Self::InsertLink, "Format: Insert Link", "Ctrl+K"),
        (Self::OpenHelp, "Help: Open Help", "F1"),
        (Self::Quit, "App: Quit", "Ctrl+Q"),
    ];
}

struct StartupArgs {
    files: Vec<PathBuf>,
    startup_stats: bool,
    exit_after_frame1: bool,
}

fn parse_args() -> StartupArgs {
    let mut files = Vec::new();
    let mut startup_stats = false;
    let mut exit_after_frame1 = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--startup-stats" {
            startup_stats = true;
        } else if arg == "--benchmark-frame1" {
            startup_stats = true;
            exit_after_frame1 = true;
        } else {
            files.push(PathBuf::from(arg));
        }
    }
    StartupArgs {
        files,
        startup_stats,
        exit_after_frame1,
    }
}

#[cfg(target_os = "windows")]
fn attach_parent_console_for_diagnostics() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "AttachConsole"]
        fn attach_console(process_id: u32) -> i32;
    }

    // ATTACH_PARENT_PROCESS uses an existing console and never opens a new one.
    // A GUI launch may have no parent console, so failure is harmless.
    unsafe {
        attach_console(u32::MAX);
    }
}

type SessionSignature = Vec<(u64, u64, bool, usize, Option<PathBuf>)>;
type BackupResult = Result<SessionSignature, String>;

fn open_tab_for(tabs: &[EditorBuffer], path: &Path) -> Option<usize> {
    tabs.iter()
        .position(|tab| tab.doc.path().is_some_and(|p| paths_match(p, path)))
}

#[derive(Debug, PartialEq)]
enum DraftTarget {
    New,
    Replace(usize),
    Detached,
}

fn draft_target(tabs: &[EditorBuffer], path: Option<&Path>) -> DraftTarget {
    match path.and_then(|p| open_tab_for(tabs, p)) {
        Some(i) if tabs[i].doc.is_dirty() => DraftTarget::Detached,
        Some(i) => DraftTarget::Replace(i),
        None => DraftTarget::New,
    }
}

fn needs_recovery(tab: &EditorBuffer) -> bool {
    !tab.read_only && tab.doc.is_dirty()
}

struct FolderEntry {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

#[derive(Clone, Copy)]
enum PendingAction {
    Close,
    Reload(Option<TextEncoding>),
}

struct WorkspaceView {
    bridge: bridge::Bridge,
    tabs: Vec<EditorBuffer>,
    active_tab: usize,
    next_doc_id: u64,
    theme: EditorTheme,
    theme_mode: ThemeMode,
    os_appearance: WindowAppearance,
    pref_soft_wrap: bool,
    pref_line_numbers: bool,
    pref_font_size: f32,
    pref_view_mode: ViewMode,
    recent_files: Vec<PathBuf>,
    goto_open: bool,
    goto_query: String,
    recent_open: bool,
    recent_selected: usize,
    focus_handle: FocusHandle,
    highlighter: HighlightWorker,
    watcher: FileWatcher,
    ipc_server: Option<Rc<IpcServer>>,
    find_open: bool,
    find_input_focused: bool,
    replace_open: bool,
    find_field: FindField,
    find_edit: LineEditState,
    replace_edit: LineEditState,
    outline_open: bool,
    outline_scroll: usize,
    folder_open: bool,
    folder_scroll: usize,
    folder_root: Option<PathBuf>,
    folder_entries: Vec<FolderEntry>,
    palette_open: bool,
    palette_query: String,
    palette_edit: LineEditState,
    palette_selected: usize,
    palette_scroll: usize,
    tab_strip: tab_strip::TabStrip,
    cached_editor: Option<editor_layer::CachedEditor>,
    status_message: Option<String>,
    pending_action: Option<(u64, PendingAction)>,
    selection_drag: Option<SelectionDrag>,
    scrollbar_drag_offset: Option<f32>,
    hovering_scrollbar: bool,
    last_backup_at: Instant,
    last_session_sig: SessionSignature,
    pending_write: Option<mpsc::Receiver<BackupResult>>,
    image_cache: Rc<RefCell<ImageCache>>,
    diagram_cache: Rc<RefCell<DiagramCache>>,
    remote_image_policy: RemoteImagePolicy,
    remote_image_policy_ready: bool,
    saw_font_db_ready: bool,
    pending_session_restore: bool,
    persist_session: bool,
    startup_origin: Instant,
    startup_stats: bool,
    exit_after_frame1: bool,
    reported_frame1: bool,
}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

// Windows reports AltGr as Ctrl+Alt. GPUI tells us when the layout used
// those modifiers to produce text instead of a shortcut.
fn text_input_event(event: &KeyDownEvent) -> Cow<'_, KeyDownEvent> {
    let key = &event.keystroke;
    if event.prefer_character_input
        && key.modifiers.alt
        && !key.modifiers.platform
        && key
            .key_char
            .as_deref()
            .is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_control))
    {
        let mut input = event.clone();
        input.keystroke.modifiers.control = false;
        input.keystroke.modifiers.alt = false;
        return Cow::Owned(input);
    }
    Cow::Borrowed(event)
}

impl WorkspaceView {
    fn new(
        initial_files: Vec<PathBuf>,
        ipc_server: Option<IpcServer>,
        startup_origin: Instant,
        startup_stats: bool,
        exit_after_frame1: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let os_appearance = window.appearance();
        let theme_mode = ThemeMode::Auto;
        let theme = theme_mode.resolve(os_appearance);
        let focus_handle = cx.focus_handle();
        let highlighter = HighlightWorker::spawn();
        let had_cli_files = !initial_files.is_empty();

        let mut view = Self {
            bridge: bridge::Bridge::default(),
            tabs: Vec::new(),
            active_tab: 0,
            next_doc_id: 1,
            theme,
            theme_mode,
            os_appearance,
            pref_soft_wrap: true,
            pref_line_numbers: true,
            pref_font_size: DEFAULT_FONT_SIZE,
            pref_view_mode: ViewMode::Live,
            recent_files: Vec::new(),
            goto_open: false,
            goto_query: String::new(),
            recent_open: false,
            recent_selected: 0,
            focus_handle,
            highlighter,
            watcher: FileWatcher::new(),
            ipc_server: ipc_server.map(Rc::new),
            find_open: false,
            find_input_focused: false,
            replace_open: false,
            find_field: FindField::Find,
            find_edit: LineEditState::default(),
            replace_edit: LineEditState::default(),
            outline_open: false,
            outline_scroll: 0,
            folder_open: false,
            folder_scroll: 0,
            folder_root: None,
            folder_entries: Vec::new(),
            palette_open: false,
            palette_query: String::new(),
            palette_edit: LineEditState::default(),
            palette_selected: 0,
            palette_scroll: 0,
            tab_strip: Default::default(),
            cached_editor: None,
            status_message: None,
            pending_action: None,
            selection_drag: None,
            scrollbar_drag_offset: None,
            hovering_scrollbar: false,
            last_backup_at: Instant::now(),
            last_session_sig: Vec::new(),
            pending_write: None,
            image_cache: Rc::new(RefCell::new(ImageCache::new())),
            diagram_cache: Rc::new(RefCell::new(DiagramCache::new())),
            remote_image_policy: RemoteImagePolicy::ClickToLoad,
            remote_image_policy_ready: exit_after_frame1,
            saw_font_db_ready: DiagramCache::is_font_db_ready(),
            pending_session_restore: !exit_after_frame1,
            persist_session: !exit_after_frame1,
            startup_origin,
            startup_stats,
            exit_after_frame1,
            reported_frame1: false,
        };

        if had_cli_files {
            for path in initial_files {
                if path.is_dir() {
                    view.set_folder_root(path);
                    view.folder_open = true;
                } else {
                    view.open_path(&path);
                }
            }
        }
        if view.tabs.is_empty() {
            view.push_new_empty_tab();
        }

        view.request_active_highlight();
        window.focus(&view.focus_handle, cx);

        cx.observe_window_appearance(window, |this, window, cx| {
            this.os_appearance = window.appearance();
            this.theme = this.theme_mode.resolve(this.os_appearance);
            cx.notify();
        })
        .detach();

        // Background poll loop: highlights, IPC, external file watcher, deferred session restore, and periodic scratch backups.
        cx.spawn(async move |this, cx| {
            let mut next_delay = POLL_ACTIVE_INTERVAL;
            loop {
                cx.background_executor().timer(next_delay).await;
                let mut async_backup = None;
                let mut stay_active = false;
                let keep_going = cx.update(|cx| {
                    this.update(cx, |view, cx| {
                        let mut changed = false;

                        // Restore previous Notepad++-style session cleanly AFTER Frame 1.
                        if view.pending_session_restore && view.reported_frame1 {
                            view.pending_session_restore = false;
                            view.bridge.available = bridge::installed();
                            let restored = view.restore_session_tabs();
                            if restored {
                                view.request_active_highlight();
                            }
                            changed = true;
                        }

                        for res in view.highlighter.poll_latest() {
                            let active = res.doc_id == view.active_tab().id;
                            if let Some(tab) = view.tabs.iter_mut().find(|t| t.id == res.doc_id) {
                                changed |= tab.apply_highlight(res) && active;
                            }
                        }

                        for changed_path in view.watcher.poll_changed() {
                            let canonical_changed =
                                fs::canonicalize(&changed_path).unwrap_or(changed_path);
                            for tab in &mut view.tabs {
                                let matches = tab
                                    .doc
                                    .path()
                                    .is_some_and(|p| paths_match(p, &canonical_changed));
                                if matches && !tab.external_change_pending && tab.doc.disk_changed()
                                {
                                    tab.external_change_pending = true;
                                    changed = true;
                                }
                            }
                        }

                        let incoming: Vec<IpcRequest> = view
                            .ipc_server
                            .as_ref()
                            .map(|srv| {
                                let mut msgs = Vec::new();
                                while let Ok(req) = srv.receiver().try_recv() {
                                    msgs.push(req);
                                }
                                msgs
                            })
                            .unwrap_or_default();

                        for req in incoming {
                            match req {
                                IpcRequest::Focus => changed = true,
                                IpcRequest::OpenFiles(paths) => {
                                    for path in paths {
                                        if path.is_dir() {
                                            view.set_folder_root(path);
                                            view.folder_open = true;
                                        } else {
                                            view.open_path(&path);
                                        }
                                    }
                                    view.request_active_highlight();
                                    changed = true;
                                }
                            }
                        }

                        if !view.pending_session_restore {
                            changed |= view.poll_bridge(cx);
                        }
                        if !view.saw_font_db_ready && DiagramCache::is_font_db_ready() {
                            view.saw_font_db_ready = true;
                            view.cached_editor = None;
                            changed = true;
                        }

                        if view.diagram_cache.borrow_mut().poll_ready() {
                            view.cached_editor = None;
                            changed = true;
                        }

                        if view.image_cache.borrow_mut().poll_ready() {
                            view.cached_editor = None;
                            changed = true;
                        }

                        if let Some(rx) = &view.pending_write {
                            match rx.try_recv() {
                                Err(mpsc::TryRecvError::Empty) => (),
                                result => {
                                    view.pending_write = None;
                                    view.finish_backup(
                                        result.unwrap_or_else(|_| {
                                            Err("Session writer stopped".into())
                                        }),
                                    );
                                    changed = true;
                                }
                            }
                        }
                        if view.persist_session
                            && !view.pending_session_restore
                            && view.pending_write.is_none()
                            && view.last_backup_at.elapsed() >= BACKUP_INTERVAL
                        {
                            view.last_backup_at = Instant::now();
                            async_backup = view.take_pending_backup_if_changed();
                        }

                        // A viewport can change during paint after the input handler ran.
                        // Only the active tab can have a new visible range to request.
                        if view.active_tab().needs_highlight() {
                            view.request_active_highlight();
                            stay_active = true;
                        }
                        stay_active |= changed
                            || view.bridge.has_pending()
                            || view.pending_session_restore
                            || view.diagram_cache.borrow().has_pending()
                            || view.image_cache.borrow().has_pending();

                        if changed {
                            cx.notify();
                        }
                    })
                    .is_ok()
                });
                if !keep_going {
                    break;
                }
                if let Some((backup, sig, tx)) = async_backup {
                    cx.background_executor()
                        .spawn(async move {
                            let _ = tx.send(backup.flush().map(|_| sig));
                        })
                        .detach();
                }
                next_delay = poll_interval(stay_active, DiagramCache::is_font_db_loading());
            }
        })
        .detach();

        view
    }

    fn active_tab(&self) -> &EditorBuffer {
        &self.tabs[self.active_tab.min(self.tabs.len().saturating_sub(1))]
    }

    fn active_tab_mut(&mut self) -> &mut EditorBuffer {
        let idx = self.active_tab.min(self.tabs.len().saturating_sub(1));
        &mut self.tabs[idx]
    }

    fn make_buffer(&mut self, doc: Document) -> EditorBuffer {
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        let mut buf = EditorBuffer::new(id, doc);
        buf.set_image_cache(Rc::clone(&self.image_cache));
        buf.set_diagram_cache(Rc::clone(&self.diagram_cache));
        buf.remote_image_policy = self.remote_image_policy;
        buf.remote_image_policy_ready = self.remote_image_policy_ready;
        buf.soft_wrap = self.pref_soft_wrap;
        buf.show_line_numbers = self.pref_line_numbers;
        buf.view_mode = self.pref_view_mode;
        buf.set_font_size(self.pref_font_size);
        buf
    }

    fn record_recent_file(&mut self, path: &Path) {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.recent_files.retain(|p| p != &canonical);
        self.recent_files.insert(0, canonical);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    fn cycle_theme_mode(&mut self) {
        self.theme_mode = self.theme_mode.next();
        self.theme = self.theme_mode.resolve(self.os_appearance);
        if self.persist_session {
            self.persist_session_state();
        }
    }

    fn set_font_size_all(&mut self, size_px: f32) {
        let clamped = size_px.clamp(10.0, 32.0);
        self.pref_font_size = clamped;
        for tab in &mut self.tabs {
            tab.set_font_size(clamped);
        }
        self.status_message = Some(format!("Font size: {:.0} px", clamped));
        if self.persist_session {
            self.persist_session_state();
        }
    }

    fn toggle_remote_image_policy(&mut self) {
        self.remote_image_policy = self.remote_image_policy.toggle();
        if self.remote_image_policy == RemoteImagePolicy::ClickToLoad {
            self.image_cache.borrow_mut().clear_allowed_remote();
        }
        for tab in &mut self.tabs {
            tab.remote_image_policy = self.remote_image_policy;
        }
        if self.persist_session {
            self.persist_session_state();
        }
    }

    fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let trimmed = url.trim();
        if !md_editor::live_preview::is_safe_url(trimmed) {
            self.status_message = Some(format!("Blocked unsafe link: {trimmed}"));
            return;
        }
        if md_editor::live_preview::is_safe_external_url(trimmed) {
            cx.open_url(trimmed);
            self.status_message = Some(format!("Opened {trimmed}"));
            return;
        }
        if let Some(anchor) = trimmed.strip_prefix('#') {
            let target = anchor.to_lowercase();
            let line = self
                .active_tab_mut()
                .outline_headings()
                .iter()
                .find(|h| {
                    let slug: String = h
                        .text
                        .to_lowercase()
                        .chars()
                        .map(|c| if c.is_alphanumeric() { c } else { '-' })
                        .collect();
                    slug.trim_matches('-') == target
                })
                .map(|h| h.line);
            if let Some(line) = line {
                self.active_tab_mut().jump_to_line(line);
                self.request_active_highlight();
            } else {
                self.status_message = Some(format!("Heading not found: #{anchor}"));
            }
            return;
        }
        let path_part = trimmed
            .split('#')
            .next()
            .unwrap_or(trimmed)
            .split('?')
            .next()
            .unwrap_or(trimmed);
        if md_editor::live_preview::is_unc_or_network_path(path_part)
            || !md_editor::live_preview::is_safe_local_path(path_part)
        {
            self.status_message = Some(format!("Blocked unsafe path: {trimmed}"));
            return;
        }
        let base_dir = self
            .active_tab()
            .doc
            .path()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.folder_root.clone());
        let candidate = Path::new(path_part);
        let resolved = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else if let Some(dir) = base_dir {
            dir.join(candidate)
        } else {
            candidate.to_path_buf()
        };
        if !md_editor::live_preview::is_allowed_markdown_link_path(&resolved) {
            self.status_message = Some(format!("Blocked non-Markdown link target: {trimmed}"));
            return;
        }
        if resolved.is_file() {
            self.open_path(&resolved);
            self.request_active_highlight();
        } else {
            self.status_message = Some(format!("Link target not found: {trimmed}"));
        }
    }

    fn push_new_empty_tab(&mut self) {
        let buf = self.make_buffer(Document::new_empty());
        self.tabs.push(buf);
        self.active_tab = self.tabs.len() - 1;
    }

    fn open_help_tab(&mut self) {
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|t| t.read_only && t.title_override.as_deref() == Some(HELP_TITLE))
        {
            self.active_tab = existing;
            self.status_message = None;
            return;
        }

        let mut buf = self.make_buffer(Document::from_str_preserving(HELP_MARKDOWN));
        buf.read_only = true;
        buf.title_override = Some(HELP_TITLE.to_owned());
        buf.clear_active_line();
        if self.is_single_untouched_empty() {
            self.tabs[0] = buf;
            self.active_tab = 0;
        } else {
            self.tabs.push(buf);
            self.active_tab = self.tabs.len() - 1;
        }
        self.status_message = None;
    }

    fn is_single_untouched_empty(&self) -> bool {
        self.tabs.len() == 1
            && self.tabs[0].doc.path().is_none()
            && !self.tabs[0].doc.is_dirty()
            && self.tabs[0].doc.byte_len() == 0
    }

    fn open_path(&mut self, path: &Path) {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(existing) = open_tab_for(&self.tabs, &canonical) {
            self.active_tab = existing;
            self.status_message = None;
            return;
        }

        match Document::open(&canonical) {
            Ok(doc) => {
                self.watcher.watch_file(&canonical);
                self.record_recent_file(&canonical);
                if self.is_single_untouched_empty() {
                    self.tabs[0] = self.make_buffer(doc);
                    self.active_tab = 0;
                } else {
                    let buf = self.make_buffer(doc);
                    self.tabs.push(buf);
                    self.active_tab = self.tabs.len() - 1;
                }
                self.status_message = None;
            }
            Err(err) => {
                self.status_message = Some(format!("Open failed: {err}"));
            }
        }
    }

    fn set_folder_root(&mut self, dir: PathBuf) {
        let mut entries = Vec::new();
        if let Ok(read_dir) = fs::read_dir(&dir) {
            for item in read_dir.flatten() {
                let path = item.path();
                let name = item.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let is_dir = path.is_dir();
                let is_text = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "md" | "markdown" | "mdown" | "txt" | "mdx"
                        )
                    });
                if is_dir || is_text {
                    entries.push(FolderEntry { path, name, is_dir });
                }
            }
        }
        entries.sort_by_cached_key(|entry| (!entry.is_dir, entry.name.to_lowercase()));
        self.folder_root = Some(dir);
        self.folder_entries = entries;
        self.folder_scroll = 0;
    }

    fn restore_session_tabs(&mut self) -> bool {
        let state = load_session();
        self.remote_image_policy_ready = true;
        if let Some(ref s) = state {
            self.remote_image_policy = RemoteImagePolicy::from_bool(s.remote_images_auto);
            self.pref_soft_wrap = s.soft_wrap;
            self.pref_line_numbers = s.show_line_numbers;
            self.pref_font_size = s.font_size.clamp(10.0, 32.0);
            self.theme_mode = ThemeMode::from_str(&s.theme_mode);
            self.theme = self.theme_mode.resolve(self.os_appearance);
            self.pref_view_mode = if s.default_view_mode == "raw" {
                ViewMode::Raw
            } else {
                ViewMode::Live
            };
            self.recent_files = s
                .recent_files
                .iter()
                .take(MAX_RECENT_FILES)
                .cloned()
                .collect();
        }
        for tab in &mut self.tabs {
            tab.remote_image_policy = self.remote_image_policy;
            tab.remote_image_policy_ready = true;
            tab.soft_wrap = self.pref_soft_wrap;
            tab.show_line_numbers = self.pref_line_numbers;
            tab.set_font_size(self.pref_font_size);
        }
        let Some(state) = state else {
            return false;
        };
        let keep_empty_only = !self.is_single_untouched_empty();
        let cli_active = self.active_tab;
        let mut restored_any = false;
        for tab in state.tabs {
            if let Some(backup) = tab.backup_file.as_ref().filter(|p| p.exists())
                && let Ok(raw) = fs::read(backup)
            {
                let path = tab
                    .path
                    .as_ref()
                    .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()));
                let destination = draft_target(&self.tabs, path.as_deref());
                let path = if destination == DraftTarget::Detached {
                    self.status_message =
                        Some("Conflicting draft restored as an untitled copy.".into());
                    None
                } else {
                    path
                };
                let restored_encoding = match tab.encoding.as_str() {
                    "Windows-1250" => TextEncoding::Windows1250,
                    "ISO-8859-2" => TextEncoding::Iso88592,
                    _ => TextEncoding::Utf8,
                };
                let restored_eol = if tab.line_ending == "CRLF" {
                    LineEnding::CrLf
                } else if tab.line_ending == "LF" {
                    LineEnding::Lf
                } else {
                    LineEnding::os_default()
                };
                let mut doc = Document::from_backup_bytes(
                    &raw,
                    path.clone(),
                    restored_encoding,
                    tab.has_bom,
                    restored_eol,
                    tab.dirty,
                );
                doc.restore_disk_fingerprint(tab.disk_fingerprint);
                if let Some(p) = &path {
                    self.watcher.watch_file(p);
                }
                let mut buf = self.make_buffer(doc);
                buf.external_change_pending = buf.doc.disk_changed();
                buf.scroll_y = tab.scroll_y;
                if let DraftTarget::Replace(index) = destination {
                    self.tabs[index] = buf;
                } else if !keep_empty_only && self.is_single_untouched_empty() && !restored_any {
                    self.tabs[0] = buf;
                } else {
                    self.tabs.push(buf);
                }
                restored_any = true;
            } else if let Some(path) = tab.path.as_ref().filter(|p| p.exists()) {
                let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                if open_tab_for(&self.tabs, &canonical).is_none() {
                    self.open_path(&canonical);
                    self.active_tab_mut().scroll_y = tab.scroll_y;
                    restored_any = true;
                }
            }
        }
        if keep_empty_only {
            self.active_tab = cli_active;
        } else if restored_any && state.active_tab < self.tabs.len() {
            self.active_tab = state.active_tab;
        }
        restored_any
    }

    fn session_signature(&self) -> SessionSignature {
        self.tabs
            .iter()
            .map(|t| {
                (
                    t.id,
                    t.doc.version(),
                    t.doc.is_dirty(),
                    self.active_tab,
                    t.doc.path().map(Path::to_owned),
                )
            })
            .collect()
    }

    fn take_pending_backup_if_changed(
        &mut self,
    ) -> Option<(PendingBackup, SessionSignature, mpsc::Sender<BackupResult>)> {
        let sig = self.session_signature();
        if sig == self.last_session_sig {
            return None;
        }
        let backup = self.build_pending_backup();
        let (tx, rx) = mpsc::channel();
        self.pending_write = Some(rx);
        Some((backup, sig, tx))
    }

    fn build_pending_backup(&self) -> PendingBackup {
        let mut saved_tabs = Vec::with_capacity(self.tabs.len());
        let mut snapshots = Vec::new();
        let mut saved_active_tab = 0;
        for (idx, tab) in self.tabs.iter().enumerate() {
            if tab.read_only {
                continue;
            }
            if idx == self.active_tab {
                saved_active_tab = saved_tabs.len();
            }
            if needs_recovery(tab) {
                snapshots.push((saved_tabs.len(), tab.doc.snapshot()));
            }
            saved_tabs.push(SessionTab {
                path: tab.doc.path().map(Path::to_path_buf),
                backup_file: None,
                disk_fingerprint: tab.doc.disk_fingerprint(),
                dirty: tab.doc.is_dirty(),
                line_ending: tab.doc.line_ending().label().to_owned(),
                encoding: tab.doc.encoding().label().to_owned(),
                has_bom: tab.doc.has_bom(),
                scroll_y: tab.scroll_y,
            });
        }
        PendingBackup::new(
            SessionState {
                active_tab: saved_active_tab,
                tabs: saved_tabs,
                remote_images_auto: self.remote_image_policy.is_auto(),
                soft_wrap: self.pref_soft_wrap,
                show_line_numbers: self.pref_line_numbers,
                font_size: self.pref_font_size,
                theme_mode: self.theme_mode.as_str().to_owned(),
                default_view_mode: match self.pref_view_mode {
                    ViewMode::Live => "live",
                    ViewMode::Raw => "raw",
                }
                .to_owned(),
                recent_files: self.recent_files.clone(),
            },
            snapshots,
        )
    }

    fn finish_backup(&mut self, result: BackupResult) -> bool {
        match result {
            Ok(sig) => {
                self.last_session_sig = sig;
                true
            }
            Err(err) => {
                self.last_session_sig.clear();
                self.status_message =
                    Some(format!("Session save failed: {err}. Retry or use Save As."));
                false
            }
        }
    }

    fn persist_session_state(&mut self) -> bool {
        if self.pending_session_restore {
            return false;
        }
        self.pending_write = None;
        let result = self
            .build_pending_backup()
            .flush()
            .map(|_| self.session_signature());
        self.finish_backup(result)
    }

    fn can_exit(&mut self) -> bool {
        !self.persist_session
            || self.persist_session_state()
            || !self.tabs.iter().any(needs_recovery)
    }

    fn request_active_highlight(&mut self) {
        if self.tabs.is_empty() {
            return;
        }
        let req = {
            let tab = self.active_tab_mut();
            if tab.needs_highlight() {
                let range = tab.visible_line_range();
                tab.mark_highlight_requested(range.clone());
                Some((tab.id, tab.doc.version(), tab.doc.snapshot(), range))
            } else {
                None
            }
        };
        if let Some((id, ver, snap, range)) = req {
            self.highlighter.request(id, ver, snap, range);
        }
    }

    fn request_reload(&mut self, encoding: Option<TextEncoding>) {
        let tab = self.active_tab();
        if tab.read_only {
            self.status_message = Some("Read-only tab.".to_owned());
        } else if tab.doc.path().is_some() && needs_recovery(tab) {
            self.pending_action = Some((tab.id, PendingAction::Reload(encoding)));
        } else {
            self.complete_action(self.active_tab, PendingAction::Reload(encoding), false);
        }
    }

    fn complete_action(&mut self, idx: usize, action: PendingAction, discard: bool) {
        self.pending_action = None;
        match action {
            PendingAction::Close => self.force_close_tab_at(idx),
            PendingAction::Reload(encoding) => {
                let tab = &mut self.tabs[idx];
                let result = if discard {
                    tab.discard_and_reload(encoding)
                } else if let Some(enc) = encoding {
                    tab.reload_with_encoding(enc)
                } else {
                    tab.reload_from_disk()
                };
                self.status_message = Some(match result {
                    Ok(()) => format!("Document encoding: {}", tab.doc.encoding().label()),
                    Err(err) => format!("Reload failed: {err}"),
                });
                self.request_active_highlight();
            }
        }
    }

    fn close_tab_at(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if needs_recovery(&self.tabs[idx]) {
            self.active_tab = idx;
            self.pending_action = Some((self.tabs[idx].id, PendingAction::Close));
            return;
        }
        self.force_close_tab_at(idx);
    }

    fn force_close_tab_at(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let closed_id = self.tabs[idx].id;
        self.bridge.close(closed_id);
        if self.pending_action.is_some_and(|(id, _)| id == closed_id) {
            self.pending_action = None;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.push_new_empty_tab();
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        let open_paths: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.path().map(Path::to_path_buf))
            .collect();
        self.watcher.sync_watched_dirs(&open_paths);
        self.request_active_highlight();
    }

    fn save_active_as(&mut self, cx: &mut Context<Self>) {
        let suggested = self
            .active_tab()
            .doc
            .path()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let default_name = self.active_tab().display_title();
        let rx = cx.prompt_for_new_path(&suggested, Some(&default_name));
        let tab_id = self.active_tab().id;
        let read_only_copy = self
            .active_tab()
            .read_only
            .then(|| self.active_tab().doc.rope().to_string());

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                cx.update(|cx| {
                    let _ = this.update(cx, |view, cx| {
                        let destination = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                        if view.tabs.iter().any(|t| {
                            t.id != tab_id
                                && t.doc.path().is_some_and(|p| paths_match(p, &destination))
                        }) {
                            view.status_message =
                                Some("The destination is already open in another tab.".into());
                            cx.notify();
                            return;
                        }
                        if let Some(text) = &read_only_copy {
                            match md_core::write_atomic(&path, text.as_bytes()) {
                                Ok(()) => {
                                    view.status_message =
                                        Some(format!("Saved copy to {}", path.display()));
                                }
                                Err(err) => {
                                    view.status_message = Some(format!("Save failed: {err}"));
                                }
                            }
                        } else if let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id) {
                            let target = tab
                                .doc
                                .path()
                                .filter(|p| paths_match(p, &destination))
                                .map(Path::to_owned)
                                .unwrap_or(destination);
                            match tab.save_to(&target) {
                                Ok(()) => {
                                    let canonical =
                                        fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                                    view.watcher.watch_file(&canonical);
                                    view.record_recent_file(&canonical);
                                    view.status_message =
                                        Some(format!("Saved {}", canonical.display()));
                                }
                                Err(err) => {
                                    view.status_message = Some(format!("Save failed: {err}"));
                                }
                            }
                        }
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        if self.active_tab().read_only {
            self.status_message =
                Some("Read-only tab. Use Save As (Ctrl+Shift+S) to save a copy.".to_owned());
            cx.notify();
            return;
        }
        if let Some(path) = self.active_tab().doc.path().map(Path::to_path_buf) {
            match self.active_tab_mut().save_to(&path) {
                Ok(()) => {
                    self.status_message = Some(format!("Saved {}", path.display()));
                }
                Err(err) => {
                    self.status_message = Some(format!("Save failed: {err}"));
                }
            }
            cx.notify();
        } else {
            self.save_active_as(cx);
        }
    }

    fn export_html_dialog(&mut self, cx: &mut Context<Self>) {
        let suggested = self
            .active_tab()
            .doc
            .path()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let stem = self
            .active_tab()
            .display_title()
            .trim_end_matches(".md")
            .trim_end_matches(".markdown")
            .to_owned();
        let default_name = format!("{stem}.html");
        let title = self.active_tab().display_title();
        let snap = self.active_tab().doc.snapshot();
        let is_dark = self.theme.is_dark;
        let rx = cx.prompt_for_new_path(&suggested, Some(&default_name));

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let html = export_markdown_to_html(&title, &snap, is_dark);
                let result = md_core::write_atomic(&path, html.as_bytes());
                cx.update(|cx| {
                    let _ = this.update(cx, |view, cx| {
                        view.status_message = Some(match result {
                            Ok(()) => format!("Exported {}", path.display()),
                            Err(err) => format!("Export failed: {err}"),
                        });
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn open_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open Markdown file".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                cx.update(|cx| {
                    let _ = this.update(cx, |view, cx| {
                        for path in paths {
                            view.open_path(&path);
                        }
                        view.request_active_highlight();
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn open_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open folder".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                cx.update(|cx| {
                    let _ = this.update(cx, |view, cx| {
                        view.set_folder_root(dir);
                        view.folder_open = true;
                        cx.notify();
                    });
                });
            }
        })
        .detach();
    }

    fn toggle_palette(&mut self) {
        self.palette_open = !self.palette_open;
        if self.palette_open {
            self.bridge.available = bridge::installed();
        }
        self.palette_query.clear();
        self.palette_selected = 0;
        self.palette_scroll = 0;
    }

    fn filtered_palette_commands(&self) -> Vec<(PaletteCommand, &'static str, &'static str)> {
        let q = self.palette_query.to_lowercase();
        PaletteCommand::ALL
            .iter()
            .copied()
            .filter(|(cmd, _, _)| {
                !matches!(cmd, PaletteCommand::Integrations) || self.bridge.available
            })
            .filter(|(_, label, _)| q.is_empty() || label.to_lowercase().contains(&q))
            .collect()
    }

    fn execute_palette_command(&mut self, cmd: PaletteCommand, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_edit.reset();
        self.palette_selected = 0;
        self.palette_scroll = 0;

        match cmd {
            PaletteCommand::Integrations => self.bridge.workspace(&mut self.status_message),
            PaletteCommand::NewTab => {
                self.push_new_empty_tab();
                self.request_active_highlight();
            }
            PaletteCommand::OpenFile => self.open_dialog(cx),
            PaletteCommand::OpenFolder => self.open_folder_dialog(cx),
            PaletteCommand::SaveFile => self.save_active(cx),
            PaletteCommand::SaveFileAs => self.save_active_as(cx),
            PaletteCommand::CloseTab => {
                let idx = self.active_tab;
                self.close_tab_at(idx);
            }
            PaletteCommand::ExportHtml => self.export_html_dialog(cx),
            PaletteCommand::OpenHelp => {
                self.open_help_tab();
                self.request_active_highlight();
            }
            PaletteCommand::Bold => {
                self.active_tab_mut().toggle_wrap_selection("**", "**");
                self.request_active_highlight();
            }
            PaletteCommand::Italic => {
                self.active_tab_mut().toggle_wrap_selection("*", "*");
                self.request_active_highlight();
            }
            PaletteCommand::InsertLink => {
                self.active_tab_mut().insert_markdown_link();
                self.request_active_highlight();
            }
            PaletteCommand::OpenRecent => {
                self.recent_open = true;
                self.recent_selected = 0;
            }
            PaletteCommand::GoToLine => {
                self.goto_open = true;
                self.goto_query.clear();
            }
            PaletteCommand::ZoomIn => self.set_font_size_all(self.pref_font_size + 1.0),
            PaletteCommand::ZoomOut => self.set_font_size_all(self.pref_font_size - 1.0),
            PaletteCommand::ZoomReset => self.set_font_size_all(DEFAULT_FONT_SIZE),
            PaletteCommand::CycleTheme => self.cycle_theme_mode(),
            PaletteCommand::ToggleMode => {
                self.active_tab_mut().toggle_view_mode();
                self.pref_view_mode = self.active_tab().view_mode;
                if self.persist_session {
                    self.persist_session_state();
                }
            }
            PaletteCommand::ToggleRemoteImages => self.toggle_remote_image_policy(),
            PaletteCommand::ToggleOutline => self.outline_open = !self.outline_open,
            PaletteCommand::ToggleFolderTree => {
                self.folder_open = !self.folder_open;
                if self.folder_open && self.folder_root.is_none() {
                    self.open_folder_dialog(cx);
                }
            }
            PaletteCommand::ToggleFind => {
                self.find_open = true;
                self.find_input_focused = true;
                self.replace_open = false;
                self.find_field = FindField::Find;
            }
            PaletteCommand::ToggleReplace => {
                self.find_open = true;
                self.find_input_focused = true;
                self.replace_open = true;
                self.find_field = FindField::Find;
            }
            PaletteCommand::ToggleWrap => {
                self.active_tab_mut().toggle_soft_wrap();
                self.pref_soft_wrap = self.active_tab().soft_wrap;
                if self.persist_session {
                    self.persist_session_state();
                }
            }
            PaletteCommand::ToggleLineNumbers => {
                self.active_tab_mut().toggle_line_numbers();
                self.pref_line_numbers = self.active_tab().show_line_numbers;
                if self.persist_session {
                    self.persist_session_state();
                }
            }
            PaletteCommand::ReopenUtf8 => self.request_reload(Some(TextEncoding::Utf8)),
            PaletteCommand::ReopenWin1250 => self.request_reload(Some(TextEncoding::Windows1250)),
            PaletteCommand::ReopenIso88592 => self.request_reload(Some(TextEncoding::Iso88592)),
            PaletteCommand::ToggleLineEnding => {
                if self.active_tab().read_only {
                    self.status_message = Some("Read-only tab.".to_owned());
                } else {
                    let tab = self.active_tab_mut();
                    let next = match tab.doc.line_ending() {
                        LineEnding::Lf => LineEnding::CrLf,
                        LineEnding::CrLf => LineEnding::Lf,
                    };
                    tab.set_line_ending(next);
                    self.request_active_highlight();
                    self.status_message = Some(format!("Line ending set to {}", next.label()));
                }
            }
            PaletteCommand::Quit => {
                if self.can_exit() {
                    cx.quit();
                }
            }
        }
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let event = &text_input_event(event);
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control;
        let alt = ks.modifiers.alt;
        let shift = ks.modifiers.shift;

        if self.handle_review_key(event, cx) {
            return;
        }
        // Recent Files keyboard routing
        if self.recent_open && !alt {
            let count = self.recent_files.len();
            match ks.key.as_str() {
                "escape" if !ctrl => {
                    self.recent_open = false;
                    cx.notify();
                    return;
                }
                "up" if !ctrl && count > 0 => {
                    self.recent_selected = (self.recent_selected + count - 1) % count;
                    cx.notify();
                    return;
                }
                "down" if !ctrl && count > 0 => {
                    self.recent_selected = (self.recent_selected + 1) % count;
                    cx.notify();
                    return;
                }
                "enter" if !ctrl => {
                    if let Some(path) = self.recent_files.get(self.recent_selected).cloned() {
                        self.recent_open = false;
                        self.open_path(&path);
                        self.request_active_highlight();
                    } else {
                        self.recent_open = false;
                    }
                    cx.notify();
                    return;
                }
                _ => {
                    if !ctrl {
                        return;
                    }
                }
            }
        }

        // Go to Line keyboard routing
        if self.goto_open && !alt {
            match ks.key.as_str() {
                "escape" if !ctrl => {
                    self.goto_open = false;
                    self.goto_query.clear();
                    cx.notify();
                    return;
                }
                "enter" if !ctrl => {
                    if let Ok(line_num) = self.goto_query.trim().parse::<usize>()
                        && line_num > 0
                    {
                        self.active_tab_mut().jump_to_line(line_num - 1);
                        self.request_active_highlight();
                    }
                    self.goto_open = false;
                    self.goto_query.clear();
                    cx.notify();
                    return;
                }
                "backspace" if !ctrl => {
                    self.goto_query.pop();
                    cx.notify();
                    return;
                }
                _ if !ctrl => {
                    if let Some(text) = &ks.key_char
                        && text.chars().all(|c| c.is_ascii_digit())
                        && !text.is_empty()
                    {
                        self.goto_query.push_str(text);
                        cx.notify();
                        return;
                    }
                }
                _ => {}
            }
            if !ctrl {
                return;
            }
        }

        // Command Palette keyboard routing
        if self.palette_open && !alt {
            let items = self.filtered_palette_commands();
            match ks.key.as_str() {
                "escape" if !ctrl => {
                    self.palette_open = false;
                    self.palette_query.clear();
                    self.palette_edit.reset();
                    cx.notify();
                    return;
                }
                "up" if !ctrl => {
                    if !items.is_empty() {
                        self.palette_selected =
                            (self.palette_selected + items.len() - 1) % items.len();
                        self.ensure_palette_selection_visible(items.len());
                    }
                    cx.notify();
                    return;
                }
                "down" if !ctrl => {
                    if !items.is_empty() {
                        self.palette_selected = (self.palette_selected + 1) % items.len();
                        self.ensure_palette_selection_visible(items.len());
                    }
                    cx.notify();
                    return;
                }
                "enter" if !ctrl => {
                    if let Some((cmd, _, _)) = items.get(self.palette_selected).copied() {
                        self.execute_palette_command(cmd, cx);
                    }
                    return;
                }
                "left" if !ctrl => {
                    self.palette_edit.move_left(&self.palette_query);
                    cx.notify();
                    return;
                }
                "right" if !ctrl => {
                    self.palette_edit.move_right(&self.palette_query);
                    cx.notify();
                    return;
                }
                "home" if !ctrl => {
                    self.palette_edit.move_home();
                    cx.notify();
                    return;
                }
                "end" if !ctrl => {
                    self.palette_edit.move_end(&self.palette_query);
                    cx.notify();
                    return;
                }
                "delete" if !ctrl => {
                    self.palette_edit.delete(&mut self.palette_query);
                    self.palette_selected = 0;
                    cx.notify();
                    return;
                }
                "backspace" => {
                    if ctrl {
                        self.palette_edit
                            .delete_word_backward(&mut self.palette_query);
                    } else {
                        self.palette_edit.backspace(&mut self.palette_query);
                    }
                    self.palette_selected = 0;
                    self.palette_scroll = 0;
                    cx.notify();
                    return;
                }
                _ if !ctrl => {
                    if let Some(text) = &ks.key_char
                        && !text.is_empty()
                        && !text.chars().all(char::is_control)
                    {
                        self.palette_edit.insert(&mut self.palette_query, text);
                        self.palette_selected = 0;
                        self.palette_scroll = 0;
                        cx.notify();
                        return;
                    }
                }
                _ => {}
            }
            if !ctrl {
                return;
            }
        }

        // Route typing into the inline Find / Replace bar only while one of its inputs is focused.
        if self.find_open && self.find_input_focused && !alt {
            match ks.key.as_str() {
                "escape" if !ctrl => {
                    self.find_open = false;
                    self.find_input_focused = false;
                    self.replace_open = false;
                    self.find_edit.reset();
                    self.replace_edit.reset();
                    self.active_tab_mut().clear_find();
                    cx.notify();
                    return;
                }
                "tab" if !ctrl && self.replace_open => {
                    self.find_field = match self.find_field {
                        FindField::Find => FindField::Replace,
                        FindField::Replace => FindField::Find,
                    };
                    cx.notify();
                    return;
                }
                "enter" if !ctrl => {
                    if self.find_field == FindField::Replace {
                        if shift {
                            let n = self.active_tab_mut().replace_all();
                            self.status_message = Some(format!("Replaced {n} occurrences"));
                        } else {
                            self.active_tab_mut().replace_current();
                        }
                        self.request_active_highlight();
                    } else if shift {
                        self.active_tab_mut().find_prev();
                    } else {
                        self.active_tab_mut().find_next();
                    }
                    cx.notify();
                    return;
                }
                "left" if !ctrl => {
                    match self.find_field {
                        FindField::Find => {
                            let q = self.active_tab().find_query.clone();
                            self.find_edit.move_left(&q);
                        }
                        FindField::Replace => {
                            let q = self.active_tab().replace_query.clone();
                            self.replace_edit.move_left(&q);
                        }
                    }
                    cx.notify();
                    return;
                }
                "right" if !ctrl => {
                    match self.find_field {
                        FindField::Find => {
                            let q = self.active_tab().find_query.clone();
                            self.find_edit.move_right(&q);
                        }
                        FindField::Replace => {
                            let q = self.active_tab().replace_query.clone();
                            self.replace_edit.move_right(&q);
                        }
                    }
                    cx.notify();
                    return;
                }
                "home" if !ctrl => {
                    match self.find_field {
                        FindField::Find => self.find_edit.move_home(),
                        FindField::Replace => self.replace_edit.move_home(),
                    }
                    cx.notify();
                    return;
                }
                "end" if !ctrl => {
                    match self.find_field {
                        FindField::Find => {
                            let q = self.active_tab().find_query.clone();
                            self.find_edit.move_end(&q);
                        }
                        FindField::Replace => {
                            let q = self.active_tab().replace_query.clone();
                            self.replace_edit.move_end(&q);
                        }
                    }
                    cx.notify();
                    return;
                }
                "delete" if !ctrl => {
                    match self.find_field {
                        FindField::Find => {
                            let mut q = self.active_tab().find_query.clone();
                            self.find_edit.delete(&mut q);
                            self.active_tab_mut().set_find_query(q);
                        }
                        FindField::Replace => {
                            let mut q = self.active_tab().replace_query.clone();
                            self.replace_edit.delete(&mut q);
                            self.active_tab_mut().replace_query = q;
                        }
                    }
                    cx.notify();
                    return;
                }
                "backspace" => {
                    match self.find_field {
                        FindField::Find => {
                            let mut q = self.active_tab().find_query.clone();
                            if ctrl {
                                self.find_edit.delete_word_backward(&mut q);
                            } else {
                                self.find_edit.backspace(&mut q);
                            }
                            self.active_tab_mut().set_find_query(q);
                        }
                        FindField::Replace => {
                            let mut q = self.active_tab().replace_query.clone();
                            if ctrl {
                                self.replace_edit.delete_word_backward(&mut q);
                            } else {
                                self.replace_edit.backspace(&mut q);
                            }
                            self.active_tab_mut().replace_query = q;
                        }
                    }
                    cx.notify();
                    return;
                }
                _ if !ctrl => {
                    if let Some(text) = &ks.key_char
                        && !text.is_empty()
                        && !text.chars().all(char::is_control)
                    {
                        match self.find_field {
                            FindField::Find => {
                                let mut q = self.active_tab().find_query.clone();
                                self.find_edit.insert(&mut q, text);
                                self.active_tab_mut().set_find_query(q);
                            }
                            FindField::Replace => {
                                let mut q = self.active_tab().replace_query.clone();
                                self.replace_edit.insert(&mut q, text);
                                self.active_tab_mut().replace_query = q;
                            }
                        }
                        cx.notify();
                        return;
                    }
                }
                _ => {}
            }
        }

        // Editor navigation and editing keys.
        let handled = match ks.key.as_str() {
            "left" => {
                if ctrl {
                    self.active_tab_mut().move_word_left(shift);
                } else {
                    self.active_tab_mut().move_left(shift);
                }
                true
            }
            "right" => {
                if ctrl {
                    self.active_tab_mut().move_word_right(shift);
                } else {
                    self.active_tab_mut().move_right(shift);
                }
                true
            }
            "up" => {
                self.active_tab_mut().move_vertical(-1, shift);
                true
            }
            "down" => {
                self.active_tab_mut().move_vertical(1, shift);
                true
            }
            "home" => {
                if ctrl {
                    self.active_tab_mut().move_doc_start(shift);
                } else {
                    self.active_tab_mut().move_line_start(shift);
                }
                true
            }
            "end" => {
                if ctrl {
                    self.active_tab_mut().move_doc_end(shift);
                } else {
                    self.active_tab_mut().move_line_end(shift);
                }
                true
            }
            "pageup" => {
                let page = self.active_tab().page_lines();
                self.active_tab_mut().move_vertical(-page, shift);
                true
            }
            "pagedown" => {
                let page = self.active_tab().page_lines();
                self.active_tab_mut().move_vertical(page, shift);
                true
            }
            "backspace" if !alt => {
                if ctrl {
                    self.active_tab_mut().delete_word_backward();
                } else {
                    self.active_tab_mut().backspace();
                }
                true
            }
            "delete" if !alt => {
                if ctrl {
                    self.active_tab_mut().delete_word_forward();
                } else {
                    self.active_tab_mut().delete_forward();
                }
                true
            }
            "enter" if !ctrl && !alt => {
                self.active_tab_mut().insert_newline_smart();
                true
            }
            "tab" if !ctrl && !alt => {
                if shift {
                    self.active_tab_mut().unindent_selection();
                } else {
                    self.active_tab_mut().indent_selection();
                }
                true
            }
            "escape" if self.find_open => {
                self.find_open = false;
                self.find_input_focused = false;
                self.replace_open = false;
                self.active_tab_mut().clear_find();
                true
            }
            _ => {
                if !ctrl && !alt {
                    if let Some(text) = &ks.key_char
                        && !text.is_empty()
                        && !text.chars().all(char::is_control)
                    {
                        self.active_tab_mut().insert_text(text);
                        true
                    } else if ks.key == "space" {
                        self.active_tab_mut().insert_text(" ");
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
        };

        if handled {
            self.request_active_highlight();
            cx.notify();
        }
    }

    fn ensure_palette_selection_visible(&mut self, len: usize) {
        if len <= PALETTE_VISIBLE_ROWS {
            self.palette_scroll = 0;
            return;
        }
        if self.palette_selected < self.palette_scroll {
            self.palette_scroll = self.palette_selected;
        } else if self.palette_selected >= self.palette_scroll + PALETTE_VISIBLE_ROWS {
            self.palette_scroll = self.palette_selected + 1 - PALETTE_VISIBLE_ROWS;
        }
        let max_scroll = len - PALETTE_VISIBLE_ROWS;
        self.palette_scroll = self.palette_scroll.min(max_scroll);
    }

    fn handle_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lh = self.active_tab().line_height;
        let delta_y = match event.delta {
            ScrollDelta::Lines(p) => -(p.y * lh * 3.0) as f64,
            ScrollDelta::Pixels(p) => -f32::from(p.y) as f64,
        };
        let before = self.active_tab().scroll_y;
        self.active_tab_mut().scroll_by(delta_y);
        if self.active_tab().scroll_y != before {
            self.request_active_highlight();
            cx.notify();
        }
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.startup_stats && !self.reported_frame1 {
            self.reported_frame1 = true;
            println!(
                "mdfast startup frame1: {:.2} ms",
                self.startup_origin.elapsed().as_secs_f64() * 1_000.0
            );
            if self.exit_after_frame1 {
                cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        } else if !self.reported_frame1 {
            self.reported_frame1 = true;
        }

        let theme = self.theme;
        let is_focused = !self.palette_open && self.bridge.comment.is_none();
        let active_idx = self.active_tab;

        let tab_count = self.tabs.len();
        let (capacity, tab_width) = self.tab_strip.layout(
            f32::from(window.viewport_size().width),
            tab_count,
            active_idx,
            self.tabs[active_idx].id,
        );
        let tab_scroll = self.tab_strip.first;
        let max_scroll = tab_count.saturating_sub(capacity);

        let tab_bar = div()
            .id("tab-bar")
            .flex()
            .flex_row()
            .items_center()
            .h(px(30.0))
            .w_full()
            .bg(theme.chrome_bg)
            .border_b_1()
            .border_color(theme.border)
            .overflow_x_hidden()
            .on_scroll(cx.listener(move |view, event: &ScrollEvent, _, cx| {
                let step = scroll_step_horizontal(event);
                let next = clamp_scroll_step(view.tab_strip.first, step, max_scroll);
                if next != view.tab_strip.first {
                    view.tab_strip.first = next;
                    cx.notify();
                }
            }))
            .when(tab_scroll > 0, |el| {
                el.child(
                    div()
                        .id("tab-scroll-left")
                        .flex()
                        .items_center()
                        .justify_center()
                        .h_full()
                        .w(px(22.0))
                        .text_color(theme.fg_muted)
                        .border_r_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.tab_hover_bg).text_color(theme.fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, _, _, cx| {
                                view.tab_strip.first = view.tab_strip.first.saturating_sub(1);
                                cx.notify();
                            }),
                        )
                        .child("‹"),
                )
            })
            .children(
                self.tabs
                    .iter()
                    .enumerate()
                    .skip(tab_scroll)
                    .take(capacity)
                    .map(|(idx, tab)| {
                        let is_active = idx == active_idx;
                        let title = tab.display_title();
                        let dirty = tab.doc.is_dirty();
                        let bg = if is_active {
                            theme.tab_active_bg
                        } else {
                            theme.chrome_bg
                        };
                        let fg = if is_active { theme.fg } else { theme.fg_muted };

                        div()
                            .id(("tab", tab.id))
                            .max_w(px(tab_width))
                            .when(tab_count > capacity, |el| el.w(px(tab_width)))
                            .flex_shrink_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .h_full()
                            .px(px(12.0))
                            .bg(bg)
                            .text_color(fg)
                            .text_size(px(12.5))
                            .border_r_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.tab_hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |view, _, _, cx| {
                                    view.active_tab = idx;
                                    view.request_active_highlight();
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(move |view, _, _, cx| {
                                    view.close_tab_at(idx);
                                    cx.notify();
                                }),
                            )
                            .child(div().min_w(px(0.)).truncate().child(if dirty {
                                format!("• {title}")
                            } else {
                                title
                            }))
                            .child(
                                div()
                                    .id(("tab-close", tab.id))
                                    .px(px(3.0))
                                    .text_color(theme.fg_muted)
                                    .hover(|s| s.text_color(theme.fg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |view, _, _, cx| {
                                            cx.stop_propagation();
                                            view.close_tab_at(idx);
                                            cx.notify();
                                        }),
                                    )
                                    .child("×"),
                            )
                    }),
            )
            .when(tab_scroll < max_scroll, |el| {
                el.child(
                    div()
                        .id("tab-scroll-right")
                        .flex()
                        .items_center()
                        .justify_center()
                        .h_full()
                        .w(px(22.0))
                        .text_color(theme.fg_muted)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.tab_hover_bg).text_color(theme.fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _, cx| {
                                view.tab_strip.first = (view.tab_strip.first + 1).min(max_scroll);
                                cx.notify();
                            }),
                        )
                        .child("›"),
                )
            })
            .child(
                div()
                    .id("new-tab-btn")
                    .flex()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .w(px(30.0))
                    .text_color(theme.fg_muted)
                    .text_size(px(15.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.tab_hover_bg).text_color(theme.fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.push_new_empty_tab();
                            view.request_active_highlight();
                            cx.notify();
                        }),
                    )
                    .child("+"),
            );

        let confirmation_banner = self.pending_action.and_then(|(tab_id, action)| {
            let verb = match action {
                PendingAction::Close => "closing",
                PendingAction::Reload(_) => "reloading",
            };
            let idx = self.tabs.iter().position(|t| t.id == tab_id)?;
            let title = self.tabs[idx].display_title();
            Some(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(32.0))
                    .px(px(12.0))
                    .bg(theme.table_header_bg)
                    .border_b_1()
                    .border_color(theme.match_active_bg)
                    .text_size(px(12.0))
                    .child(format!("Unsaved changes in {title}. Save before {verb}?"))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .id("close-save")
                                    .cursor_pointer()
                                    .text_color(theme.accent)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |view, _, _, cx| {
                                            view.active_tab = idx;
                                            let has_path = view.active_tab().doc.path().is_some();
                                            view.save_active(cx);
                                            if has_path && !view.active_tab().doc.is_dirty() {
                                                view.complete_action(idx, action, false);
                                            } else {
                                                view.pending_action = None;
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child("Save"),
                            )
                            .child(
                                div()
                                    .id("close-discard")
                                    .cursor_pointer()
                                    .text_color(theme.match_active_bg)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |view, _, _, cx| {
                                            view.active_tab = idx;
                                            view.complete_action(idx, action, true);
                                            cx.notify();
                                        }),
                                    )
                                    .child("Discard"),
                            )
                            .child(
                                div()
                                    .id("close-cancel")
                                    .cursor_pointer()
                                    .text_color(theme.fg_muted)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|view, _, _, cx| {
                                            view.pending_action = None;
                                            cx.notify();
                                        }),
                                    )
                                    .child("Cancel"),
                            ),
                    ),
            )
        });

        let external_banner = self.active_tab().external_change_pending.then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .h(px(30.0))
                .px(px(12.0))
                .bg(theme.table_header_bg)
                .border_b_1()
                .border_color(theme.accent)
                .text_size(px(12.0))
                .child("File changed externally on disk.")
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(12.0))
                        .child(
                            div()
                                .id("ext-copy")
                                .cursor_pointer()
                                .text_color(theme.accent)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| view.save_active_as(cx)),
                                )
                                .child("Save As…"),
                        )
                        .child(
                            div()
                                .id("ext-reload")
                                .cursor_pointer()
                                .text_color(theme.accent)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| {
                                        view.request_reload(None);
                                        cx.notify();
                                    }),
                                )
                                .child("Reload"),
                        )
                        .child(
                            div()
                                .id("ext-keep")
                                .cursor_pointer()
                                .text_color(theme.fg_muted)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| {
                                        view.active_tab_mut().external_change_pending = false;
                                        cx.notify();
                                    }),
                                )
                                .child("Keep local"),
                        ),
                )
        });

        let find_bar = self.find_open.then(|| {
            let query = self.active_tab().find_query.clone();
            let replace_q = self.active_tab().replace_query.clone();
            let case_on = self.active_tab().find_case_sensitive;
            let regex_on = self.active_tab().find_regex;
            let err = self.active_tab().find_error.clone();
            let count = self.active_tab().find_matches.len();
            let match_info = if let Some(e) = err {
                SharedString::from(format!("Regex error: {e}"))
            } else if query.is_empty() {
                SharedString::from("Type to search")
            } else if count == 0 {
                SharedString::from("No matches")
            } else {
                let current = self.active_tab().active_match.map(|i| i + 1).unwrap_or(0);
                SharedString::from(format!("{current} / {count}"))
            };

            let find_border = if self.find_input_focused && self.find_field == FindField::Find {
                theme.accent
            } else {
                theme.border
            };
            let rep_border = if self.find_input_focused && self.find_field == FindField::Replace {
                theme.accent
            } else {
                theme.border
            };

            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .px(px(12.0))
                .py(px(6.0))
                .bg(theme.chrome_bg)
                .border_b_1()
                .border_color(theme.border)
                .text_size(px(12.5))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().w(px(52.0)).text_color(theme.fg_muted).child("Find:"))
                        .child(
                            div()
                                .id("find-input")
                                .min_w(px(200.0))
                                .px(px(8.0))
                                .py(px(2.0))
                                .bg(theme.window_bg)
                                .border_1()
                                .border_color(find_border)
                                .text_color(theme.fg)
                                .cursor_text()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| {
                                        view.find_input_focused = true;
                                        view.find_field = FindField::Find;
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    if self.find_input_focused && self.find_field == FindField::Find
                                    {
                                        SharedString::from(self.find_edit.display(&query))
                                    } else if query.is_empty() {
                                        SharedString::from(" ")
                                    } else {
                                        SharedString::from(query)
                                    },
                                ),
                        )
                        .child(
                            div()
                                .id("toggle-case")
                                .px(px(6.0))
                                .py(px(2.0))
                                .border_1()
                                .border_color(if case_on { theme.accent } else { theme.border })
                                .text_color(if case_on {
                                    theme.accent
                                } else {
                                    theme.fg_muted
                                })
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| {
                                        view.active_tab_mut().toggle_case_sensitive();
                                        cx.notify();
                                    }),
                                )
                                .child("Aa"),
                        )
                        .child(
                            div()
                                .id("toggle-regex")
                                .px(px(6.0))
                                .py(px(2.0))
                                .border_1()
                                .border_color(if regex_on { theme.accent } else { theme.border })
                                .text_color(if regex_on {
                                    theme.accent
                                } else {
                                    theme.fg_muted
                                })
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| {
                                        view.active_tab_mut().toggle_regex();
                                        cx.notify();
                                    }),
                                )
                                .child(".*"),
                        )
                        .child(div().text_color(theme.fg_muted).child(match_info)),
                )
                .when(self.replace_open, |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(52.0))
                                    .text_color(theme.fg_muted)
                                    .child("Replace:"),
                            )
                            .child(
                                div()
                                    .id("replace-input")
                                    .min_w(px(200.0))
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .bg(theme.window_bg)
                                    .border_1()
                                    .border_color(rep_border)
                                    .text_color(theme.fg)
                                    .cursor_text()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|view, _, _, cx| {
                                            view.find_input_focused = true;
                                            view.find_field = FindField::Replace;
                                            cx.notify();
                                        }),
                                    )
                                    .child(
                                        if self.find_input_focused
                                            && self.find_field == FindField::Replace
                                        {
                                            SharedString::from(
                                                self.replace_edit.display(&replace_q),
                                            )
                                        } else if replace_q.is_empty() {
                                            SharedString::from(" ")
                                        } else {
                                            SharedString::from(replace_q)
                                        },
                                    ),
                            )
                            .child(
                                div()
                                    .id("replace-one")
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .border_1()
                                    .border_color(theme.border)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.tab_hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|view, _, _, cx| {
                                            view.active_tab_mut().replace_current();
                                            view.request_active_highlight();
                                            cx.notify();
                                        }),
                                    )
                                    .child("Replace"),
                            )
                            .child(
                                div()
                                    .id("replace-all")
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .border_1()
                                    .border_color(theme.border)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.tab_hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|view, _, _, cx| {
                                            let n = view.active_tab_mut().replace_all();
                                            view.status_message = Some(format!("Replaced {n}"));
                                            view.request_active_highlight();
                                            cx.notify();
                                        }),
                                    )
                                    .child("All"),
                            ),
                    )
                })
        });

        // Both sidebars use 12 px text plus vertical padding. Bound the work
        // by the whole window height, with room for a partially visible row.
        let sidebar_rows = (f32::from(window.viewport_size().height) / 12.0).ceil() as usize + 1;
        let outline_sidebar = self.outline_open.then(|| {
            let offset = self.outline_scroll;
            let headings = self.active_tab_mut().outline_headings();
            let total_headings = headings.len();
            let scroll = offset.min(total_headings.saturating_sub(1));
            let headings = headings.iter().enumerate().skip(scroll).take(sidebar_rows);

            div()
                .id("outline-sidebar")
                .flex()
                .flex_col()
                .w(px(220.0))
                .h_full()
                .bg(theme.chrome_bg)
                .border_r_1()
                .border_color(theme.border)
                .overflow_hidden()
                .on_scroll(cx.listener(move |view, event: &ScrollEvent, _, cx| {
                    let step = scroll_step_vertical(event);
                    if step != 0 {
                        let max_scroll = total_headings.saturating_sub(1);
                        view.outline_scroll =
                            clamp_scroll_step(view.outline_scroll, step, max_scroll);
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .border_b_1()
                        .border_color(theme.border)
                        .child("OUTLINE")
                        .when(scroll > 0, |el| {
                            el.child(format!("{}/{total_headings}", scroll + 1))
                        }),
                )
                .children(headings.map(|(i, heading)| {
                    let (lvl, text, line) = (heading.level, heading.text.clone(), heading.line);
                    let pad_left = 10.0 + (lvl.saturating_sub(1) as f32) * 12.0;
                    div()
                        .id(("outline-item", i))
                        .pl(px(pad_left))
                        .pr(px(8.0))
                        .py(px(4.0))
                        .text_size(px(12.0))
                        .text_color(if lvl <= 2 { theme.fg } else { theme.fg_muted })
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.tab_hover_bg).text_color(theme.accent))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _, cx| {
                                view.active_tab_mut().jump_to_line(line);
                                view.request_active_highlight();
                                cx.notify();
                            }),
                        )
                        .child(text)
                }))
        });

        let folder_sidebar = self.folder_open.then(|| {
            let root_label = self
                .folder_root
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "FILES".to_owned());
            let total_entries = self.folder_entries.len();
            let scroll = self.folder_scroll.min(total_entries.saturating_sub(1));
            let entries = self
                .folder_entries
                .iter()
                .enumerate()
                .skip(scroll)
                .take(sidebar_rows);

            div()
                .id("folder-sidebar")
                .flex()
                .flex_col()
                .w(px(210.0))
                .h_full()
                .bg(theme.chrome_bg)
                .border_r_1()
                .border_color(theme.border)
                .overflow_hidden()
                .on_scroll(cx.listener(move |view, event: &ScrollEvent, _, cx| {
                    let step = scroll_step_vertical(event);
                    if step != 0 {
                        let max_scroll = total_entries.saturating_sub(1);
                        view.folder_scroll =
                            clamp_scroll_step(view.folder_scroll, step, max_scroll);
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        .text_size(px(11.0))
                        .text_color(theme.fg_muted)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(root_label)
                        .when(
                            self.folder_root.as_ref().and_then(|p| p.parent()).is_some(),
                            |el| {
                                el.child(
                                    div()
                                        .id("folder-up")
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(theme.fg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|view, _, _, cx| {
                                                if let Some(parent) = view
                                                    .folder_root
                                                    .as_ref()
                                                    .and_then(|p| p.parent())
                                                    .map(Path::to_path_buf)
                                                {
                                                    view.set_folder_root(parent);
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                        .child("↑"),
                                )
                            },
                        ),
                )
                .children(entries.map(|(i, entry)| {
                    let (path, name, is_dir) =
                        (entry.path.clone(), entry.name.clone(), entry.is_dir);
                    let display = if is_dir { format!("▸ {name}") } else { name };
                    div()
                        .id(("folder-entry", i))
                        .px(px(10.0))
                        .py(px(3.5))
                        .text_size(px(12.0))
                        .text_color(if is_dir { theme.fg_muted } else { theme.fg })
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.tab_hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _, cx| {
                                if is_dir {
                                    view.set_folder_root(path.clone());
                                } else {
                                    view.open_path(&path);
                                    view.request_active_highlight();
                                }
                                cx.notify();
                            }),
                        )
                        .child(display)
                }))
        });

        let goto_overlay = self.goto_open.then(|| {
            let total_lines = self.active_tab().doc.line_count();
            let q = self.goto_query.clone();
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(6.0))
                .bg(theme.chrome_bg)
                .border_b_1()
                .border_color(theme.accent)
                .text_size(px(12.5))
                .child(
                    div()
                        .text_color(theme.fg_muted)
                        .child(format!("Go to line (1-{total_lines}):")),
                )
                .child(
                    div()
                        .min_w(px(100.0))
                        .px(px(8.0))
                        .py(px(2.0))
                        .bg(theme.window_bg)
                        .border_1()
                        .border_color(theme.accent)
                        .text_color(theme.fg)
                        .child(if q.is_empty() {
                            SharedString::from(" ")
                        } else {
                            SharedString::from(q)
                        }),
                )
        });

        let recent_overlay = self.recent_open.then(|| {
            let files = self.recent_files.clone();
            let selected = self.recent_selected.min(files.len().saturating_sub(1));
            div()
                .flex()
                .flex_col()
                .w_full()
                .bg(theme.chrome_bg)
                .border_b_1()
                .border_color(theme.accent)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .px(px(14.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(px(13.0))
                        .text_color(theme.fg)
                        .child("Recent files")
                        .child(
                            div()
                                .id("recent-close")
                                .cursor_pointer()
                                .text_color(theme.fg_muted)
                                .hover(|s| s.text_color(theme.fg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| {
                                        view.recent_open = false;
                                        cx.notify();
                                    }),
                                )
                                .child("Esc"),
                        ),
                )
                .when(files.is_empty(), |el| {
                    el.child(
                        div()
                            .px(px(14.0))
                            .py(px(8.0))
                            .text_size(px(12.5))
                            .text_color(theme.fg_muted)
                            .child("No recent files yet. Open a file with Ctrl+O."),
                    )
                })
                .children(files.into_iter().enumerate().map(|(i, path)| {
                    let is_sel = i == selected;
                    let display = path.display().to_string();
                    div()
                        .id(("recent", i))
                        .px(px(14.0))
                        .py(px(5.0))
                        .text_size(px(12.5))
                        .bg(if is_sel {
                            theme.tab_hover_bg
                        } else {
                            theme.chrome_bg
                        })
                        .text_color(if is_sel { theme.accent } else { theme.fg })
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.tab_hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _, cx| {
                                view.recent_open = false;
                                view.open_path(&path);
                                view.request_active_highlight();
                                cx.notify();
                            }),
                        )
                        .child(display)
                }))
        });

        let palette_overlay = self.palette_open.then(|| {
            let items = self.filtered_palette_commands();
            let total_items = items.len();
            let selected = self.palette_selected.min(total_items.saturating_sub(1));
            let max_scroll = total_items.saturating_sub(PALETTE_VISIBLE_ROWS);
            let scroll = self.palette_scroll.min(max_scroll);
            let visible_end = (scroll + PALETTE_VISIBLE_ROWS).min(total_items);
            let q = self.palette_query.clone();

            div()
                .id("palette-overlay")
                .flex()
                .flex_col()
                .w_full()
                .bg(theme.chrome_bg)
                .border_b_1()
                .border_color(theme.accent)
                .on_scroll(cx.listener(move |view, event: &ScrollEvent, _, cx| {
                    let step = scroll_step_vertical(event);
                    if step != 0 {
                        view.palette_scroll =
                            clamp_scroll_step(view.palette_scroll, step, max_scroll);
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .px(px(14.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .text_size(px(13.0))
                        .text_color(theme.fg)
                        .child(if q.is_empty() {
                            SharedString::from("Command Palette — type to filter...")
                        } else {
                            SharedString::from(format!("> {}", self.palette_edit.display(&q)))
                        })
                        .when(total_items > PALETTE_VISIBLE_ROWS, |el| {
                            el.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme.fg_muted)
                                    .child(format!("{}-{visible_end} / {total_items}", scroll + 1)),
                            )
                        }),
                )
                .children(
                    items
                        .into_iter()
                        .enumerate()
                        .skip(scroll)
                        .take(PALETTE_VISIBLE_ROWS)
                        .map(|(i, (cmd, label, shortcut))| {
                            let is_sel = i == selected;
                            div()
                                .id(("cmd", i))
                                .flex()
                                .flex_row()
                                .justify_between()
                                .px(px(14.0))
                                .py(px(5.0))
                                .text_size(px(12.5))
                                .bg(if is_sel {
                                    theme.tab_hover_bg
                                } else {
                                    theme.chrome_bg
                                })
                                .text_color(if is_sel { theme.accent } else { theme.fg })
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.tab_hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |view, _, _, cx| {
                                        view.execute_palette_command(cmd, cx);
                                    }),
                                )
                                .child(label)
                                .child(div().text_color(theme.fg_muted).child(shortcut))
                        }),
                )
        });

        let (ln, col) = self.active_tab().cursor_line_col();
        let eol = self.active_tab().doc.line_ending().label();
        let enc_label = if self.active_tab().doc.has_bom() {
            format!("{} +BOM", self.active_tab().doc.encoding().label())
        } else {
            self.active_tab().doc.encoding().label().to_owned()
        };
        let wrap_label = if self.active_tab().soft_wrap {
            "Wrap: On"
        } else {
            "Wrap: Off"
        };
        let ln_label = if self.active_tab().show_line_numbers {
            "Lines: On"
        } else {
            "Lines: Off"
        };
        let mode_label = self.active_tab().view_mode.label();
        let words = self.active_tab_mut().word_count();
        let status_msg = self.status_message.clone();

        let status_bar = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(24.0))
            .w_full()
            .px(px(12.0))
            .bg(theme.chrome_bg)
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(11.5))
            .text_color(theme.fg_muted)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .child(format!("Ln {ln}, Col {col}"))
                    .child(format!("{words} words"))
                    .when_some(status_msg, |el, msg| {
                        el.child(div().text_color(theme.accent).child(msg))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .when(self.bridge.available, |el| {
                        el.child(
                            div()
                                .id("open-integrations")
                                .cursor_pointer()
                                .hover(|style| style.text_color(theme.fg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| {
                                        view.bridge.workspace(&mut view.status_message);
                                        cx.notify();
                                    }),
                                )
                                .child("AI Integrations"),
                        )
                    })
                    .child(
                        div()
                            .id("open-palette")
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, _, _, cx| {
                                    view.toggle_palette();
                                    cx.notify();
                                }),
                            )
                            .child("Commands"),
                    )
                    .child(
                        div()
                            .id("cycle-theme")
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, _, _, cx| {
                                    view.cycle_theme_mode();
                                    cx.notify();
                                }),
                            )
                            .child(self.theme_mode.label()),
                    )
                    .child(
                        div()
                            .id("toggle-wrap")
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, _, _, cx| {
                                    view.active_tab_mut().toggle_soft_wrap();
                                    view.pref_soft_wrap = view.active_tab().soft_wrap;
                                    if view.persist_session {
                                        view.persist_session_state();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(wrap_label),
                    )
                    .child(
                        div()
                            .id("toggle-lines")
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, _, _, cx| {
                                    view.active_tab_mut().toggle_line_numbers();
                                    view.pref_line_numbers = view.active_tab().show_line_numbers;
                                    if view.persist_session {
                                        view.persist_session_state();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(ln_label),
                    )
                    .child(enc_label)
                    .child(eol)
                    .child(
                        div()
                            .id("toggle-remote-images")
                            .cursor_pointer()
                            .text_color(theme.fg_muted)
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, _, _, cx| {
                                    view.toggle_remote_image_policy();
                                    cx.notify();
                                }),
                            )
                            .child(self.remote_image_policy.label()),
                    )
                    .child(
                        div()
                            .id("toggle-mode")
                            .cursor_pointer()
                            .text_color(theme.accent)
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, _, _, cx| {
                                    view.active_tab_mut().toggle_view_mode();
                                    cx.notify();
                                }),
                            )
                            .child(mode_label),
                    )
                    .when(self.active_tab().read_only, |el| el.child("Read-only")),
            );

        let panel = self.bridge_panel(cx);
        let show_caret = is_focused && !self.active_tab().read_only;
        let canvas = self.editor_layer(show_caret, cx);

        div()
            .id("mdfast-root")
            .track_focus(&self.focus_handle)
            .key_context("Editor")
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.window_bg)
            .text_color(theme.fg)
            .on_action(cx.listener(|view, _: &NewTab, _, cx| {
                view.push_new_empty_tab();
                view.request_active_highlight();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &OpenFile, _, cx| {
                view.open_dialog(cx);
            }))
            .on_action(cx.listener(|view, _: &OpenFolder, _, cx| {
                view.open_folder_dialog(cx);
            }))
            .on_action(cx.listener(|view, _: &SaveFile, _, cx| {
                view.save_active(cx);
            }))
            .on_action(cx.listener(|view, _: &SaveFileAs, _, cx| {
                view.save_active_as(cx);
            }))
            .on_action(cx.listener(|view, _: &CloseTab, _, cx| {
                let idx = view.active_tab;
                view.close_tab_at(idx);
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &NextTab, _, cx| {
                if !view.tabs.is_empty() {
                    view.active_tab = (view.active_tab + 1) % view.tabs.len();
                    view.request_active_highlight();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|view, _: &PrevTab, _, cx| {
                if !view.tabs.is_empty() {
                    view.active_tab = (view.active_tab + view.tabs.len() - 1) % view.tabs.len();
                    view.request_active_highlight();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|view, _: &ToggleFind, _, cx| {
                if view.find_open && !view.replace_open && view.find_input_focused {
                    view.find_open = false;
                    view.find_input_focused = false;
                    view.active_tab_mut().clear_find();
                } else {
                    view.find_open = true;
                    view.find_input_focused = true;
                    view.replace_open = false;
                    view.find_field = FindField::Find;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleReplace, _, cx| {
                view.find_open = true;
                view.find_input_focused = true;
                view.replace_open = true;
                view.find_field = FindField::Find;
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &FindNext, _, cx| {
                view.active_tab_mut().find_next();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &FindPrev, _, cx| {
                view.active_tab_mut().find_prev();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleMode, _, cx| {
                view.active_tab_mut().toggle_view_mode();
                view.pref_view_mode = view.active_tab().view_mode;
                if view.persist_session {
                    view.persist_session_state();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleOutline, _, cx| {
                view.outline_open = !view.outline_open;
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleFolderTree, _, cx| {
                view.folder_open = !view.folder_open;
                if view.folder_open && view.folder_root.is_none() {
                    view.open_folder_dialog(cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleCommandPalette, _, cx| {
                view.toggle_palette();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleWrap, _, cx| {
                view.active_tab_mut().toggle_soft_wrap();
                view.pref_soft_wrap = view.active_tab().soft_wrap;
                if view.persist_session {
                    view.persist_session_state();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleLineNumbers, _, cx| {
                view.active_tab_mut().toggle_line_numbers();
                view.pref_line_numbers = view.active_tab().show_line_numbers;
                if view.persist_session {
                    view.persist_session_state();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &OpenRecent, _, cx| {
                view.recent_open = !view.recent_open;
                view.recent_selected = 0;
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &GoToLine, _, cx| {
                view.goto_open = !view.goto_open;
                view.goto_query.clear();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ZoomIn, _, cx| {
                view.set_font_size_all(view.pref_font_size + 1.0);
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ZoomOut, _, cx| {
                view.set_font_size_all(view.pref_font_size - 1.0);
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ZoomReset, _, cx| {
                view.set_font_size_all(DEFAULT_FONT_SIZE);
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &CycleTheme, _, cx| {
                view.cycle_theme_mode();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ExportHtml, _, cx| {
                view.export_html_dialog(cx);
            }))
            .on_action(cx.listener(|view, _: &OpenHelp, _, cx| {
                view.open_help_tab();
                view.request_active_highlight();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &Bold, _, cx| {
                view.active_tab_mut().toggle_wrap_selection("**", "**");
                view.request_active_highlight();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &Italic, _, cx| {
                view.active_tab_mut().toggle_wrap_selection("*", "*");
                view.request_active_highlight();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &InsertLink, _, cx| {
                view.active_tab_mut().insert_markdown_link();
                view.request_active_highlight();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &Undo, _, cx| {
                view.active_tab_mut().undo();
                view.request_active_highlight();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &Redo, _, cx| {
                view.active_tab_mut().redo();
                view.request_active_highlight();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &SelectAll, _, cx| {
                if view.palette_open {
                    view.palette_edit.select_all(&view.palette_query);
                } else if view.find_open && view.find_input_focused {
                    match view.find_field {
                        FindField::Find => {
                            let q = view.active_tab().find_query.clone();
                            view.find_edit.select_all(&q);
                        }
                        FindField::Replace => {
                            let q = view.active_tab().replace_query.clone();
                            view.replace_edit.select_all(&q);
                        }
                    }
                } else {
                    view.active_tab_mut().select_all();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &Copy, _, cx| {
                let text = if view.palette_open {
                    (!view.palette_query.is_empty()).then(|| view.palette_query.clone())
                } else if view.find_open && view.find_input_focused {
                    match view.find_field {
                        FindField::Find => {
                            let q = &view.active_tab().find_query;
                            (!q.is_empty()).then(|| q.clone())
                        }
                        FindField::Replace => {
                            let q = &view.active_tab().replace_query;
                            (!q.is_empty()).then(|| q.clone())
                        }
                    }
                } else {
                    view.active_tab().selected_text()
                };
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            .on_action(cx.listener(|view, _: &Cut, _, cx| {
                if let Some(text) = view.active_tab().selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if view.active_tab().read_only {
                        view.status_message =
                            Some("Read-only tab: copied without cutting.".to_owned());
                    } else {
                        view.active_tab_mut().backspace();
                        view.request_active_highlight();
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|view, _: &Paste, _, cx| {
                if let Some(item) = cx.read_from_clipboard()
                    && let Some(text) = item.text()
                {
                    if let Some(comment) = &mut view.bridge.comment {
                        if comment.len() + text.len() <= 2048 {
                            comment.push_str(&text);
                        }
                    } else if view.palette_open {
                        view.palette_edit.insert(&mut view.palette_query, &text);
                        view.palette_selected = 0;
                        view.palette_scroll = 0;
                    } else if view.find_open && view.find_input_focused {
                        match view.find_field {
                            FindField::Find => {
                                let mut q = view.active_tab().find_query.clone();
                                view.find_edit.insert(&mut q, &text);
                                view.active_tab_mut().set_find_query(q);
                            }
                            FindField::Replace => {
                                let mut q = view.active_tab().replace_query.clone();
                                view.replace_edit.insert(&mut q, &text);
                                view.active_tab_mut().replace_query = q;
                            }
                        }
                    } else if view.active_tab().read_only {
                        view.status_message = Some("Read-only tab.".to_owned());
                    } else {
                        view.active_tab_mut().insert_text(&text);
                        view.request_active_highlight();
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|view, _: &Quit, _, cx| {
                if view.can_exit() {
                    cx.quit();
                } else {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_drop(cx.listener(|view, paths: &ExternalPaths, _, cx| {
                for path in paths.paths() {
                    if path.is_dir() {
                        view.set_folder_root(path.clone());
                        view.folder_open = true;
                    } else {
                        view.open_path(path);
                    }
                }
                view.request_active_highlight();
                cx.notify();
            }))
            .child(tab_bar)
            .when_some(confirmation_banner, |el, b| el.child(b))
            .when_some(recent_overlay, |el, r| el.child(r))
            .when_some(goto_overlay, |el, g| el.child(g))
            .when_some(palette_overlay, |el, p| el.child(p))
            .when_some(external_banner, |el, b| el.child(b))
            .when_some(find_bar, |el, bar| el.child(bar))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .when_some(folder_sidebar, |el, sb| el.child(sb))
                    .when_some(outline_sidebar, |el, sb| el.child(sb))
                    .child(
                        div()
                            .id("editor-surface")
                            .flex_1()
                            .h_full()
                            .overflow_hidden()
                            .when(self.hovering_scrollbar, |el| el.cursor_default())
                            .when(!self.hovering_scrollbar, |el| {
                                if self.active_tab().hovering_image_action() {
                                    el.cursor_pointer()
                                } else {
                                    el.cursor_text()
                                }
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                                    window.focus(&view.focus_handle, cx);
                                    view.find_input_focused = false;
                                    view.selection_drag = None;
                                    view.scrollbar_drag_offset = None;
                                    if let Some(grab) =
                                        view.active_tab_mut().scrollbar_press(event.position)
                                    {
                                        view.scrollbar_drag_offset = Some(grab);
                                        view.request_active_highlight();
                                        cx.notify();
                                        return;
                                    }
                                    if event.modifiers.control
                                        && !event.modifiers.shift
                                        && let Some(url) =
                                            view.active_tab().link_at_point(event.position)
                                    {
                                        view.open_link(&url, cx);
                                        cx.notify();
                                        return;
                                    }
                                    view.selection_drag =
                                        view.active_tab_mut().begin_selection_drag(
                                            event.position,
                                            event.modifiers.shift,
                                            event.click_count == 2,
                                        );
                                    if view.selection_drag.is_none() {
                                        view.request_active_highlight();
                                    }
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|view, event: &MouseDownEvent, _, cx| {
                                    view.selection_drag = None;
                                    if view.active_tab_mut().toggle_checkbox_at(event.position) {
                                        view.request_active_highlight();
                                        cx.notify();
                                        return;
                                    }
                                    if view.active_tab().view_mode == md_editor::ViewMode::Live {
                                        view.active_tab_mut().clear_active_line();
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                                if !event.dragging() {
                                    view.selection_drag = None;
                                    view.scrollbar_drag_offset = None;
                                }
                                if let Some(grab) = view.scrollbar_drag_offset {
                                    let before = view.active_tab().scroll_y;
                                    view.active_tab_mut().scrollbar_drag(event.position, grab);
                                    if before != view.active_tab().scroll_y
                                        || !view.hovering_scrollbar
                                    {
                                        view.hovering_scrollbar = true;
                                        view.request_active_highlight();
                                        cx.notify();
                                    }
                                } else if let Some(drag) = view.selection_drag {
                                    let tab = view.active_tab_mut();
                                    let before = (
                                        tab.doc.selection(),
                                        tab.scroll_y,
                                        tab.live_line_unselected,
                                    );
                                    if !tab.extend_selection_drag(drag, event.position) {
                                        view.selection_drag = None;
                                    } else if before
                                        != (
                                            tab.doc.selection(),
                                            tab.scroll_y,
                                            tab.live_line_unselected,
                                        )
                                    {
                                        cx.notify();
                                    }
                                } else {
                                    let over = view.active_tab().is_over_scrollbar(event.position);
                                    let image_changed =
                                        view.active_tab_mut().update_image_hover(event.position);
                                    if image_changed || over != view.hovering_scrollbar {
                                        view.hovering_scrollbar = over;
                                        cx.notify();
                                    }
                                }
                            }))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|view, _: &MouseUpEvent, _, cx| {
                                    view.selection_drag = None;
                                    if view.scrollbar_drag_offset.take().is_some() {
                                        cx.notify();
                                    }
                                }),
                            )
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|view, _: &MouseUpEvent, _, _| {
                                    view.selection_drag = None;
                                    view.scrollbar_drag_offset = None;
                                }),
                            )
                            .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
                                view.handle_scroll(event, cx);
                            }))
                            .child(canvas),
                    )
                    .when_some(panel, |el, panel| el.child(panel)),
            )
            .child(status_bar)
    }
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .eq_ignore_ascii_case(b.to_string_lossy().trim_start_matches(r"\\?\"))
    } else {
        a == b
    }
}

fn scroll_step_vertical(event: &ScrollEvent) -> isize {
    let raw = match event.delta {
        ScrollDelta::Lines(p) => -p.y.round() as isize,
        ScrollDelta::Pixels(p) => {
            let y = f32::from(p.y);
            if y.abs() < 4.0 {
                0
            } else {
                -(y / 24.0).round() as isize
            }
        }
    };
    if raw == 0 { 0 } else { raw.clamp(-5, 5) }
}

fn scroll_step_horizontal(event: &ScrollEvent) -> isize {
    let (primary, fallback) = match event.delta {
        ScrollDelta::Lines(p) => (-p.x, -p.y),
        ScrollDelta::Pixels(p) => (-f32::from(p.x) / 40.0, -f32::from(p.y) / 40.0),
    };
    let val = if primary.abs() > 0.01 {
        primary
    } else {
        fallback
    };
    if val.abs() < 0.1 {
        0
    } else {
        val.round().clamp(-4.0, 4.0) as isize
    }
}

fn clamp_scroll_step(current: usize, step: isize, max_scroll: usize) -> usize {
    if step < 0 {
        current.saturating_sub(step.unsigned_abs())
    } else {
        current.saturating_add(step as usize).min(max_scroll)
    }
}

#[derive(Default)]
struct LineEditState {
    cursor: usize,
    select_all: bool,
}

impl LineEditState {
    fn reset(&mut self) {
        self.cursor = 0;
        self.select_all = false;
    }

    fn clamp(&mut self, text: &str) {
        let mut c = self.cursor.min(text.len());
        while c > 0 && !text.is_char_boundary(c) {
            c -= 1;
        }
        self.cursor = c;
    }

    fn move_left(&mut self, text: &str) {
        self.clamp(text);
        self.select_all = false;
        if self.cursor > 0 {
            let prev = text[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.cursor = prev;
        }
    }

    fn move_right(&mut self, text: &str) {
        self.clamp(text);
        self.select_all = false;
        if self.cursor < text.len()
            && let Some(ch) = text[self.cursor..].chars().next()
        {
            self.cursor += ch.len_utf8();
        }
    }

    fn move_home(&mut self) {
        self.cursor = 0;
        self.select_all = false;
    }

    fn move_end(&mut self, text: &str) {
        self.cursor = text.len();
        self.select_all = false;
    }

    fn select_all(&mut self, text: &str) {
        self.cursor = text.len();
        self.select_all = !text.is_empty();
    }

    fn insert(&mut self, text: &mut String, inserted: &str) {
        if self.select_all {
            text.clear();
            self.cursor = 0;
            self.select_all = false;
        }
        self.clamp(text);
        text.insert_str(self.cursor, inserted);
        self.cursor += inserted.len();
    }

    fn backspace(&mut self, text: &mut String) {
        if self.select_all {
            text.clear();
            self.cursor = 0;
            self.select_all = false;
            return;
        }
        self.clamp(text);
        if self.cursor > 0
            && let Some((prev, _)) = text[..self.cursor].char_indices().next_back()
        {
            text.replace_range(prev..self.cursor, "");
            self.cursor = prev;
        }
    }

    fn delete(&mut self, text: &mut String) {
        if self.select_all {
            text.clear();
            self.cursor = 0;
            self.select_all = false;
            return;
        }
        self.clamp(text);
        if self.cursor < text.len()
            && let Some(ch) = text[self.cursor..].chars().next()
        {
            text.replace_range(self.cursor..self.cursor + ch.len_utf8(), "");
        }
    }

    fn delete_word_backward(&mut self, text: &mut String) {
        if self.select_all {
            text.clear();
            self.cursor = 0;
            self.select_all = false;
            return;
        }
        self.clamp(text);
        let mut head = text[..self.cursor].to_owned();
        pop_last_word(&mut head);
        let new_cursor = head.len();
        text.replace_range(new_cursor..self.cursor, "");
        self.cursor = new_cursor;
    }

    fn display(&self, text: &str) -> String {
        if self.select_all && !text.is_empty() {
            return format!("[{text}]");
        }
        let mut c = self.cursor.min(text.len());
        while c > 0 && !text.is_char_boundary(c) {
            c -= 1;
        }
        format!("{}|{}", &text[..c], &text[c..])
    }
}

fn pop_last_word(s: &mut String) {
    let trimmed_end = s.trim_end().len();
    s.truncate(trimmed_end);
    if let Some((idx, ch)) = s.char_indices().rev().find(|&(_, c)| {
        let is_word = c.is_alphanumeric() || c == '_';
        !is_word
    }) {
        let end = idx + ch.len_utf8();
        if end < s.len() {
            s.truncate(end);
        } else {
            s.truncate(idx);
        }
    } else {
        s.clear();
    }
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-t", NewTab, Some("Editor")),
        KeyBinding::new("ctrl-o", OpenFile, Some("Editor")),
        KeyBinding::new("ctrl-shift-e", ToggleFolderTree, Some("Editor")),
        KeyBinding::new("ctrl-shift-o", ToggleOutline, Some("Editor")),
        KeyBinding::new("ctrl-shift-p", ToggleCommandPalette, Some("Editor")),
        KeyBinding::new("ctrl-s", SaveFile, Some("Editor")),
        KeyBinding::new("ctrl-shift-s", SaveFileAs, Some("Editor")),
        KeyBinding::new("ctrl-w", CloseTab, Some("Editor")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Editor")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("Editor")),
        KeyBinding::new("ctrl-f", ToggleFind, Some("Editor")),
        KeyBinding::new("ctrl-h", ToggleReplace, Some("Editor")),
        KeyBinding::new("ctrl-b", Bold, Some("Editor")),
        KeyBinding::new("ctrl-i", Italic, Some("Editor")),
        KeyBinding::new("ctrl-k", InsertLink, Some("Editor")),
        KeyBinding::new("f1", OpenHelp, Some("Editor")),
        KeyBinding::new("f3", FindNext, Some("Editor")),
        KeyBinding::new("shift-f3", FindPrev, Some("Editor")),
        KeyBinding::new("ctrl-e", ToggleMode, Some("Editor")),
        KeyBinding::new("alt-z", ToggleWrap, Some("Editor")),
        KeyBinding::new("alt-l", ToggleLineNumbers, Some("Editor")),
        KeyBinding::new("ctrl-g", GoToLine, Some("Editor")),
        KeyBinding::new("ctrl-=", ZoomIn, Some("Editor")),
        KeyBinding::new("ctrl-+", ZoomIn, Some("Editor")),
        KeyBinding::new("ctrl--", ZoomOut, Some("Editor")),
        KeyBinding::new("ctrl-0", ZoomReset, Some("Editor")),
        KeyBinding::new("ctrl-z", Undo, Some("Editor")),
        KeyBinding::new("ctrl-y", Redo, Some("Editor")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("Editor")),
        KeyBinding::new("ctrl-a", SelectAll, Some("Editor")),
        KeyBinding::new("ctrl-c", Copy, Some("Editor")),
        KeyBinding::new("ctrl-x", Cut, Some("Editor")),
        KeyBinding::new("ctrl-v", Paste, Some("Editor")),
        KeyBinding::new("ctrl-q", Quit, Some("Editor")),
    ]);
}

fn main() {
    let startup_origin = Instant::now();
    let args = parse_args();
    #[cfg(target_os = "windows")]
    if args.startup_stats {
        attach_parent_console_for_diagnostics();
    }
    let endpoint = default_endpoint_name();

    if !args.exit_after_frame1
        && matches!(
            try_forward(&endpoint, &args.files),
            ForwardResult::Forwarded
        )
    {
        return;
    }

    let ipc_server = if args.exit_after_frame1 {
        None
    } else {
        IpcServer::bind(&endpoint).ok()
    };

    let files = args.files;
    let startup_stats = args.startup_stats;
    let exit_after_frame1 = args.exit_after_frame1;

    gpui_kit::application().run(move |cx| {
        if startup_stats {
            println!(
                "  t+app_run      : {:.2} ms",
                startup_origin.elapsed().as_secs_f64() * 1_000.0
            );
        }
        gpui_kit::init(cx);
        bind_keys(cx);
        if startup_stats {
            println!(
                "  t+kit_init     : {:.2} ms",
                startup_origin.elapsed().as_secs_f64() * 1_000.0
            );
        }

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(
                None,
                size(px(1140.0), px(740.0)),
                cx,
            )),
            ..WindowOptions::default()
        };

        gpui_kit::open_window(options, cx, move |window, cx| {
            if startup_stats {
                println!(
                    "  t+window_cb    : {:.2} ms",
                    startup_origin.elapsed().as_secs_f64() * 1_000.0
                );
            }
            window.set_window_title("mdfast");
            let view = cx.new(|cx| {
                WorkspaceView::new(
                    files,
                    ipc_server,
                    startup_origin,
                    startup_stats,
                    exit_after_frame1,
                    window,
                    cx,
                )
            });
            // Persist session and unsaved scratch backups immediately when closing via OS button.
            let view_for_close = view.clone();
            window.on_window_should_close(cx, move |_window, cx| {
                view_for_close.update(cx, |v, cx| {
                    let close = v.can_exit();
                    if !close {
                        cx.notify();
                    }
                    close
                })
            });
            view
        })
        .detach_and_log_err(cx);
    });
}

#[test]
fn altgr_preserves_layout_text_and_leaves_shortcuts_alone() {
    for (key, letter) in "acelnosxz".chars().zip("ąćęłńóśźż".chars()) {
        for shift in [false, true] {
            let text = if shift {
                letter.to_uppercase().to_string()
            } else {
                letter.to_string()
            };
            let mut event = KeyDownEvent {
                keystroke: gpui_kit::Keystroke {
                    key: key.to_string(),
                    key_char: Some(text.clone()),
                    modifiers: gpui_kit::Modifiers {
                        control: true,
                        alt: true,
                        shift,
                        ..Default::default()
                    },
                },
                is_held: false,
                prefer_character_input: true,
            };
            let input = text_input_event(&event);
            assert_eq!(input.keystroke.key_char.as_deref(), Some(text.as_str()));
            assert!(!input.keystroke.modifiers.control && !input.keystroke.modifiers.alt);
            assert_eq!(input.keystroke.modifiers.shift, shift);
            event.prefer_character_input = false;
            assert_eq!(text_input_event(&event).as_ref(), &event);
        }
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::clamp_scroll_step;

    #[test]
    fn clamp_scroll_step_stays_in_bounds() {
        assert_eq!(clamp_scroll_step(0, -3, 10), 0);
        assert_eq!(clamp_scroll_step(8, 5, 10), 10);
        assert_eq!(clamp_scroll_step(4, -2, 10), 2);
        assert_eq!(clamp_scroll_step(4, 3, 10), 7);
    }
}

#[cfg(test)]
mod line_edit_tests {
    use super::LineEditState;

    #[test]
    fn line_edit_moves_edits_and_selects_utf8_safely() {
        let mut s = String::new();
        let mut ed = LineEditState::default();
        ed.insert(&mut s, "aż");
        assert_eq!(ed.display(&s), "aż|");
        ed.move_left(&s);
        ed.insert(&mut s, "x");
        assert_eq!(s, "axż");
        assert_eq!(ed.display(&s), "ax|ż");
        ed.delete(&mut s);
        assert_eq!(s, "ax");
        ed.move_home();
        ed.delete(&mut s);
        assert_eq!(s, "x");
        ed.select_all(&s);
        assert_eq!(ed.display(&s), "[x]");
        ed.insert(&mut s, "ok");
        assert_eq!(s, "ok");
    }

    #[test]
    fn paths_match_handles_case_on_windows() {
        use std::path::Path;
        assert!(super::paths_match(
            Path::new("notes.md"),
            Path::new("notes.md")
        ));
        if cfg!(windows) {
            assert!(super::paths_match(
                Path::new(r"C:\Notes.md"),
                Path::new(r"c:\notes.md")
            ));
        }
    }
}

#[test]
fn cleared_file_needs_both_close_confirmation_and_recovery() {
    let mut tab = EditorBuffer::new(1, Document::from_bytes(b"old", Some("a.md".into())));
    assert!(!needs_recovery(&tab));
    tab.select_all();
    tab.backspace();
    assert_eq!(tab.doc.byte_len(), 0);
    assert!(needs_recovery(&tab));
}

#[test]
fn cli_file_and_recovered_draft_share_one_writable_path() {
    let path = Path::new("notes.md");
    let mut tabs = vec![EditorBuffer::new(
        1,
        Document::from_bytes(b"disk", Some(path.into())),
    )];
    assert_eq!(draft_target(&tabs, Some(path)), DraftTarget::Replace(0));
    tabs[0].insert_text("local");
    assert_eq!(draft_target(&tabs, Some(path)), DraftTarget::Detached);
    assert_eq!(draft_target(&tabs, None), DraftTarget::New);
    assert_eq!(
        draft_target(&tabs, Some(Path::new("other.md"))),
        DraftTarget::New
    );
}

#[test]
fn unused_lazy_fonts_allow_idle_polling() {
    assert_eq!(poll_interval(false, false), POLL_IDLE_INTERVAL);
    assert_eq!(poll_interval(false, true), POLL_ACTIVE_INTERVAL);
    assert_eq!(poll_interval(true, false), POLL_ACTIVE_INTERVAL);
}
