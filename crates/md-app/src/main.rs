use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, AppContext, ClipboardItem, Context, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, PathPromptOptions, Render, ScrollDelta,
    ScrollEvent, SharedString, Styled, TaskExt, Window, WindowBounds, WindowOptions, actions, div,
    prelude::FluentBuilder, px, size,
};
use md_core::Document;
use md_editor::{EditorBuffer, EditorCanvas, EditorTheme, HighlightWorker};
use md_ipc::{ForwardResult, IpcRequest, IpcServer, default_endpoint_name, try_forward};

const POLL_INTERVAL: Duration = Duration::from_millis(16);

actions!(
    mdfast,
    [
        NewTab,
        OpenFile,
        SaveFile,
        SaveFileAs,
        CloseTab,
        NextTab,
        PrevTab,
        ToggleFind,
        FindNext,
        FindPrev,
        ToggleMode,
        ToggleWrap,
        ToggleLineNumbers,
        Undo,
        Redo,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Quit,
    ]
);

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

struct WorkspaceView {
    tabs: Vec<EditorBuffer>,
    active_tab: usize,
    next_doc_id: u64,
    theme: EditorTheme,
    focus_handle: FocusHandle,
    highlighter: HighlightWorker,
    ipc_server: Option<Rc<IpcServer>>,
    find_open: bool,
    status_message: Option<String>,
    dragging_selection: bool,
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
        let theme = EditorTheme::from_appearance(window.appearance());
        let focus_handle = cx.focus_handle();
        let highlighter = HighlightWorker::spawn();

        let mut view = Self {
            tabs: Vec::new(),
            active_tab: 0,
            next_doc_id: 1,
            theme,
            focus_handle,
            highlighter,
            ipc_server: ipc_server.map(Rc::new),
            find_open: false,
            status_message: None,
            dragging_selection: false,
            startup_origin,
            startup_stats,
            exit_after_frame1,
            reported_frame1: false,
        };

        if initial_files.is_empty() {
            view.push_new_empty_tab();
        } else {
            for path in initial_files {
                view.open_path(&path);
            }
            if view.tabs.is_empty() {
                view.push_new_empty_tab();
            }
        }

        view.request_active_highlight();
        window.focus(&view.focus_handle, cx);

        // Observe OS light/dark theme changes dynamically.
        cx.observe_window_appearance(window, |this, window, cx| {
            this.theme = EditorTheme::from_appearance(window.appearance());
            cx.notify();
        })
        .detach();

        // Poll background syntax highlight results and single-instance IPC requests.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                let keep_going = cx.update(|cx| {
                    this.update(cx, |view, cx| {
                        let mut changed = false;

                        for res in view.highlighter.poll_latest() {
                            if let Some(tab) = view.tabs.iter_mut().find(|t| t.id == res.doc_id) {
                                tab.apply_highlight(res);
                                changed = true;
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
                                IpcRequest::Focus => {
                                    changed = true;
                                }
                                IpcRequest::OpenFiles(paths) => {
                                    for path in paths {
                                        view.open_path(&path);
                                    }
                                    view.request_active_highlight();
                                    changed = true;
                                }
                            }
                        }

                        if changed {
                            cx.notify();
                        }
                    })
                    .is_ok()
                });
                if !keep_going {
                    break;
                }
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

    fn push_new_empty_tab(&mut self) {
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        self.tabs.push(EditorBuffer::new(id, Document::new_empty()));
        self.active_tab = self.tabs.len() - 1;
    }

    fn open_path(&mut self, path: &Path) {
        if let Some(existing) = self
            .tabs
            .iter()
            .position(|t| t.doc.path().is_some_and(|p| p == path))
        {
            self.active_tab = existing;
            self.status_message = None;
            return;
        }

        match Document::open(path) {
            Ok(doc) => {
                // Replace a single untouched empty tab when opening the first real file.
                if self.tabs.len() == 1
                    && self.tabs[0].doc.path().is_none()
                    && !self.tabs[0].doc.is_dirty()
                    && self.tabs[0].doc.byte_len() == 0
                {
                    let id = self.next_doc_id;
                    self.next_doc_id += 1;
                    self.tabs[0] = EditorBuffer::new(id, doc);
                    self.active_tab = 0;
                } else {
                    let id = self.next_doc_id;
                    self.next_doc_id += 1;
                    self.tabs.push(EditorBuffer::new(id, doc));
                    self.active_tab = self.tabs.len() - 1;
                }
                self.status_message = None;
            }
            Err(err) => {
                self.status_message = Some(format!("Open failed: {err}"));
            }
        }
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

    fn close_tab_at(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.push_new_empty_tab();
        } else if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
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

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                cx.update(|cx| {
                    let _ = this.update(cx, |view, cx| {
                        if let Some(tab) = view.tabs.iter_mut().find(|t| t.id == tab_id) {
                            match tab.save_to(&path) {
                                Ok(()) => {
                                    view.status_message = Some(format!("Saved {}", path.display()));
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

    fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control;
        let alt = ks.modifiers.alt;
        let shift = ks.modifiers.shift;

        // Route typing into the inline Find bar when open.
        if self.find_open && !ctrl && !alt {
            match ks.key.as_str() {
                "escape" => {
                    self.find_open = false;
                    self.active_tab_mut().clear_find();
                    cx.notify();
                    return;
                }
                "enter" => {
                    if shift {
                        self.active_tab_mut().find_prev();
                    } else {
                        self.active_tab_mut().find_next();
                    }
                    cx.notify();
                    return;
                }
                "backspace" => {
                    let mut q = self.active_tab().find_query.clone();
                    q.pop();
                    self.active_tab_mut().set_find_query(q);
                    cx.notify();
                    return;
                }
                _ => {
                    if let Some(text) = &ks.key_char
                        && !text.is_empty()
                        && !text.chars().all(char::is_control)
                    {
                        let mut q = self.active_tab().find_query.clone();
                        q.push_str(text);
                        self.active_tab_mut().set_find_query(q);
                        cx.notify();
                        return;
                    }
                }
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
            "backspace" if !ctrl && !alt => {
                self.active_tab_mut().backspace();
                true
            }
            "delete" if !ctrl && !alt => {
                self.active_tab_mut().delete_forward();
                true
            }
            "enter" if !ctrl && !alt => {
                self.active_tab_mut().insert_text("\n");
                true
            }
            "tab" if !ctrl && !alt => {
                self.active_tab_mut().insert_text("    ");
                true
            }
            "escape" if self.find_open => {
                self.find_open = false;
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

    fn handle_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let lh = self.active_tab().line_height;
        let delta_y = match event.delta {
            ScrollDelta::Lines(p) => -(p.y * lh * 3.0) as f64,
            ScrollDelta::Pixels(p) => -f32::from(p.y) as f64,
        };
        self.active_tab_mut().scroll_by(delta_y);
        self.request_active_highlight();
        cx.notify();
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        }

        let theme = self.theme;
        let is_focused = true;
        let active_idx = self.active_tab;

        let tab_bar = div()
            .flex()
            .flex_row()
            .items_center()
            .h(px(30.0))
            .w_full()
            .bg(theme.chrome_bg)
            .border_b_1()
            .border_color(theme.border)
            .overflow_x_hidden()
            .children(self.tabs.iter().enumerate().map(|(idx, tab)| {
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
                    .child(if dirty { format!("• {title}") } else { title })
                    .child(
                        div()
                            .id(("tab-close", tab.id))
                            .px(px(3.0))
                            .text_color(theme.fg_muted)
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |view, _, _, cx| {
                                    view.close_tab_at(idx);
                                    cx.notify();
                                }),
                            )
                            .child("×"),
                    )
            }))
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

        let find_bar = self.find_open.then(|| {
            let query = self.active_tab().find_query.clone();
            let count = self.active_tab().find_matches.len();
            let match_info = if query.is_empty() {
                SharedString::from("Type to search")
            } else if count == 0 {
                SharedString::from("No matches")
            } else {
                let current = self.active_tab().active_match.map(|i| i + 1).unwrap_or(0);
                SharedString::from(format!("{current} / {count}"))
            };

            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .h(px(32.0))
                .px(px(12.0))
                .bg(theme.chrome_bg)
                .border_b_1()
                .border_color(theme.border)
                .text_size(px(12.5))
                .child(div().text_color(theme.fg_muted).child("Find:"))
                .child(
                    div()
                        .min_w(px(200.0))
                        .px(px(8.0))
                        .py(px(2.0))
                        .bg(theme.window_bg)
                        .border_1()
                        .border_color(theme.accent)
                        .text_color(theme.fg)
                        .child(if query.is_empty() {
                            SharedString::from(" ")
                        } else {
                            SharedString::from(query)
                        }),
                )
                .child(div().text_color(theme.fg_muted).child(match_info))
                .child(
                    div()
                        .text_color(theme.fg_muted)
                        .child("Enter / Shift+Enter · Esc"),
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
                    .child(
                        div()
                            .id("toggle-wrap")
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, _, _, cx| {
                                    let tab = view.active_tab_mut();
                                    tab.soft_wrap = !tab.soft_wrap;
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
                                    let tab = view.active_tab_mut();
                                    tab.show_line_numbers = !tab.show_line_numbers;
                                    cx.notify();
                                }),
                            )
                            .child(ln_label),
                    )
                    .child(enc_label)
                    .child(eol)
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
                    ),
            );

        let canvas = EditorCanvas::from_buffer(self.active_tab_mut(), theme, is_focused);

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
                view.find_open = !view.find_open;
                if !view.find_open {
                    view.active_tab_mut().clear_find();
                }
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
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleWrap, _, cx| {
                let tab = view.active_tab_mut();
                tab.soft_wrap = !tab.soft_wrap;
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &ToggleLineNumbers, _, cx| {
                let tab = view.active_tab_mut();
                tab.show_line_numbers = !tab.show_line_numbers;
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
                view.active_tab_mut().select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|view, _: &Copy, _, cx| {
                if let Some(text) = view.active_tab().selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            .on_action(cx.listener(|view, _: &Cut, _, cx| {
                if let Some(text) = view.active_tab().selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    view.active_tab_mut().backspace();
                    view.request_active_highlight();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|view, _: &Paste, _, cx| {
                if let Some(item) = cx.read_from_clipboard()
                    && let Some(text) = item.text()
                {
                    if view.find_open {
                        let mut q = view.active_tab().find_query.clone();
                        q.push_str(&text);
                        view.active_tab_mut().set_find_query(q);
                    } else {
                        view.active_tab_mut().insert_text(&text);
                        view.request_active_highlight();
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|_, _: &Quit, _, cx| {
                cx.quit();
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_drop(cx.listener(|view, paths: &ExternalPaths, _, cx| {
                for path in paths.paths() {
                    view.open_path(path);
                }
                view.request_active_highlight();
                cx.notify();
            }))
            .child(tab_bar)
            .when_some(find_bar, |el, bar| el.child(bar))
            .child(
                div()
                    .id("editor-surface")
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseDownEvent, window, cx| {
                            window.focus(&view.focus_handle, cx);
                            let toggled = view
                                .active_tab_mut()
                                .handle_click(event.position, event.modifiers.shift);
                            if toggled {
                                view.dragging_selection = false;
                                view.request_active_highlight();
                            } else {
                                view.dragging_selection = true;
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                        if view.dragging_selection {
                            view.active_tab_mut()
                                .set_caret_from_point(event.position, true);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _: &MouseUpEvent, _, _| {
                            view.dragging_selection = false;
                        }),
                    )
                    .on_scroll(cx.listener(|view, event: &ScrollEvent, _, cx| {
                        view.handle_scroll(event, cx);
                    }))
                    .child(canvas),
            )
            .child(status_bar)
    }
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-n", NewTab, Some("Editor")),
        KeyBinding::new("ctrl-o", OpenFile, Some("Editor")),
        KeyBinding::new("ctrl-s", SaveFile, Some("Editor")),
        KeyBinding::new("ctrl-shift-s", SaveFileAs, Some("Editor")),
        KeyBinding::new("ctrl-w", CloseTab, Some("Editor")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Editor")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("Editor")),
        KeyBinding::new("ctrl-f", ToggleFind, Some("Editor")),
        KeyBinding::new("f3", FindNext, Some("Editor")),
        KeyBinding::new("shift-f3", FindPrev, Some("Editor")),
        KeyBinding::new("ctrl-e", ToggleMode, Some("Editor")),
        KeyBinding::new("alt-z", ToggleWrap, Some("Editor")),
        KeyBinding::new("alt-l", ToggleLineNumbers, Some("Editor")),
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
    let endpoint = default_endpoint_name();

    // Pre-window fast path: forward CLI args to an existing instance before touching the GPU.
    if !args.exit_after_frame1
        && matches!(try_forward(&endpoint, &args.files), ForwardResult::Forwarded)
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
            println!("  t+app_run      : {:.2} ms", startup_origin.elapsed().as_secs_f64() * 1_000.0);
        }
        gpui_kit::init(cx);
        bind_keys(cx);
        if startup_stats {
            println!("  t+kit_init     : {:.2} ms", startup_origin.elapsed().as_secs_f64() * 1_000.0);
        }

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1100.0), px(720.0)), cx)),
            ..WindowOptions::default()
        };

        gpui_kit::open_window(options, cx, move |window, cx| {
            if startup_stats {
                println!("  t+window_cb    : {:.2} ms", startup_origin.elapsed().as_secs_f64() * 1_000.0);
            }
            window.set_window_title("mdfast");
            cx.new(|cx| {
                WorkspaceView::new(
                    files,
                    ipc_server,
                    startup_origin,
                    startup_stats,
                    exit_after_frame1,
                    window,
                    cx,
                )
            })
        })
        .detach_and_log_err(cx);
    });
}
