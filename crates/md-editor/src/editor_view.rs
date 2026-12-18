use std::cell::RefCell;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::{
    App, Bounds, Element, ElementId, Font, FontStyle, FontWeight, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Point, ShapedLine, SharedString,
    Style, TextAlign, TextRun, Window, fill, font, point, px, size,
};
use md_core::{CoreError, Document, Selection};

use crate::highlight::{HighlightResult, LineSpan, TokenKind};
use crate::theme::EditorTheme;

const OVERSCAN_LINES: usize = 6;
const TEXT_PADDING_X: f32 = 16.0;
const TEXT_PADDING_Y: f32 = 12.0;
const GUTTER_PADDING_X: f32 = 12.0;
const DEFAULT_FONT_SIZE: f32 = 14.0;
const DEFAULT_LINE_HEIGHT: f32 = 22.0;

/// Cached geometry of a single painted visual row for accurate mouse hit-testing.
struct PaintedRow {
    y: Pixels,
    height: Pixels,
    text_x: Pixels,
    byte_start: usize,
    byte_end: usize,
    shaped: ShapedLine,
}

#[derive(Default)]
struct LayoutCache {
    rows: Vec<PaintedRow>,
    last_bounds: Bounds<Pixels>,
    visible_lines: Range<usize>,
    last_content_width: Pixels,
    char_advance: Pixels,
}

/// Retained editor document state for a single open tab.
pub struct EditorBuffer {
    pub id: u64,
    pub doc: Document,
    pub scroll_y: f64,
    pub soft_wrap: bool,
    pub show_line_numbers: bool,
    pub font_size: f32,
    pub line_height: f32,
    pub find_query: String,
    pub find_matches: Vec<Range<usize>>,
    pub active_match: Option<usize>,
    pub highlight: Option<HighlightResult>,
    highlight_requested_version: Option<u64>,
    highlight_requested_range: Range<usize>,
    word_count_version: Option<u64>,
    cached_word_count: usize,
    layout: Rc<RefCell<LayoutCache>>,
}

impl EditorBuffer {
    pub fn new(id: u64, doc: Document) -> Self {
        Self {
            id,
            doc,
            scroll_y: 0.0,
            soft_wrap: true,
            show_line_numbers: true,
            font_size: DEFAULT_FONT_SIZE,
            line_height: DEFAULT_LINE_HEIGHT,
            find_query: String::new(),
            find_matches: Vec::new(),
            active_match: None,
            highlight: None,
            highlight_requested_version: None,
            highlight_requested_range: 0..0,
            word_count_version: None,
            cached_word_count: 0,
            layout: Rc::new(RefCell::new(LayoutCache::default())),
        }
    }

    pub fn display_title(&self) -> String {
        self.doc
            .path()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.md".to_owned())
    }

    pub fn save_to(&mut self, target: impl AsRef<Path>) -> Result<(), CoreError> {
        self.doc.save_to(target)
    }

    /// Returns a lazily cached word count computed only when document version changes.
    pub fn word_count(&mut self) -> usize {
        let ver = self.doc.version();
        if self.word_count_version == Some(ver) {
            return self.cached_word_count;
        }
        let mut count = 0usize;
        let mut in_word = false;
        for chunk in self.doc.rope().chunks() {
            for ch in chunk.chars() {
                if ch.is_whitespace() {
                    in_word = false;
                } else if !in_word {
                    in_word = true;
                    count += 1;
                }
            }
        }
        self.word_count_version = Some(ver);
        self.cached_word_count = count;
        count
    }

    /// 1-based `(line, column_in_chars)` for the status bar.
    pub fn cursor_line_col(&self) -> (usize, usize) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head);
        let line_start = self.doc.rope().byte_of_line(line);
        let col = self
            .doc
            .rope()
            .byte_slice(line_start..head)
            .chars()
            .count();
        (line + 1, col + 1)
    }

    pub fn visible_line_range(&self) -> Range<usize> {
        let cache = self.layout.borrow();
        if cache.visible_lines.start < cache.visible_lines.end {
            cache.visible_lines.clone()
        } else {
            let total = self.doc.line_count();
            0..total.min(80)
        }
    }

    pub fn needs_highlight(&self) -> bool {
        let desired = self.visible_line_range();
        let ver = self.doc.version();
        self.highlight_requested_version != Some(ver) || self.highlight_requested_range != desired
    }

    pub fn mark_highlight_requested(&mut self, range: Range<usize>) {
        self.highlight_requested_version = Some(self.doc.version());
        self.highlight_requested_range = range;
    }

    pub fn apply_highlight(&mut self, res: HighlightResult) {
        if res.doc_id == self.id && res.version <= self.doc.version() {
            self.highlight = Some(res);
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let _ = self.doc.insert_at_selection(text);
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn backspace(&mut self) {
        let sel = self.doc.selection();
        if !sel.is_collapsed() {
            let (s, e) = sel.range();
            let _ = self.doc.replace_range(s, e, "");
        } else if sel.head > 0 {
            let prev = prev_char_boundary(self.doc.rope(), sel.head);
            let _ = self.doc.replace_range(prev, sel.head, "");
        }
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn delete_forward(&mut self) {
        let sel = self.doc.selection();
        if !sel.is_collapsed() {
            let (s, e) = sel.range();
            let _ = self.doc.replace_range(s, e, "");
        } else if sel.head < self.doc.byte_len() {
            let next = next_char_boundary(self.doc.rope(), sel.head);
            let _ = self.doc.replace_range(sel.head, next, "");
        }
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn undo(&mut self) {
        self.doc.undo();
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn redo(&mut self) {
        self.doc.redo();
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn select_all(&mut self) {
        let _ = self.doc.set_selection(Selection {
            anchor: 0,
            head: self.doc.byte_len(),
        });
    }

    pub fn selected_text(&self) -> Option<String> {
        let sel = self.doc.selection();
        if sel.is_collapsed() {
            return None;
        }
        let (s, e) = sel.range();
        Some(self.doc.rope().byte_slice(s..e).to_string())
    }

    pub fn move_left(&mut self, extend: bool) {
        let sel = self.doc.selection();
        let new_head = if !extend && !sel.is_collapsed() {
            sel.range().0
        } else {
            prev_char_boundary(self.doc.rope(), sel.head)
        };
        self.set_caret(new_head, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        let sel = self.doc.selection();
        let new_head = if !extend && !sel.is_collapsed() {
            sel.range().1
        } else {
            next_char_boundary(self.doc.rope(), sel.head)
        };
        self.set_caret(new_head, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let head = self.doc.selection().head;
        let target = prev_word_boundary(self.doc.rope(), head);
        self.set_caret(target, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let head = self.doc.selection().head;
        let target = next_word_boundary(self.doc.rope(), head);
        self.set_caret(target, extend);
    }

    pub fn move_vertical(&mut self, delta_lines: isize, extend: bool) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let cur_line = self.doc.rope().line_of_byte(head);
        let line_start = self.doc.rope().byte_of_line(cur_line);
        let col_chars = self
            .doc
            .rope()
            .byte_slice(line_start..head)
            .chars()
            .count();

        let total = self.doc.line_count().max(1);
        let target_line = (cur_line as isize + delta_lines).clamp(0, (total - 1) as isize) as usize;
        let target_start = self.doc.rope().byte_of_line(target_line);
        let target_slice = self.doc.rope().line(target_line);
        let mut offset = target_start;
        for (idx, ch) in target_slice.chars().enumerate() {
            if idx >= col_chars {
                break;
            }
            offset += ch.len_utf8();
        }
        self.set_caret(offset, extend);
    }

    pub fn move_line_start(&mut self, extend: bool) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head);
        let start = self.doc.rope().byte_of_line(line);
        self.set_caret(start, extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head);
        let start = self.doc.rope().byte_of_line(line);
        let len = self.doc.rope().line(line).byte_len();
        self.set_caret(start + len, extend);
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.set_caret(0, extend);
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.set_caret(self.doc.byte_len(), extend);
    }

    pub fn page_lines(&self) -> isize {
        let h = f32::from(self.layout.borrow().last_bounds.size.height);
        let rows = ((h - TEXT_PADDING_Y * 2.0) / self.line_height).floor() as isize;
        rows.max(10)
    }

    pub fn scroll_by(&mut self, delta_y: f64) {
        let max_scroll = self.max_scroll_y();
        self.scroll_y = (self.scroll_y + delta_y).clamp(0.0, max_scroll);
    }

    pub fn max_scroll_y(&self) -> f64 {
        let viewport_h = f32::from(self.layout.borrow().last_bounds.size.height) as f64;
        let content_h = self.doc.line_count().max(1) as f64 * self.line_height as f64
            + TEXT_PADDING_Y as f64 * 2.0;
        (content_h - viewport_h).max(0.0)
    }

    pub fn ensure_caret_visible(&mut self) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head) as f64;
        let line_top = line * self.line_height as f64;
        let line_bottom = line_top + self.line_height as f64;

        let viewport_h = f32::from(self.layout.borrow().last_bounds.size.height) as f64;
        if viewport_h <= self.line_height as f64 {
            return;
        }
        let usable_h = (viewport_h - TEXT_PADDING_Y as f64 * 2.0).max(self.line_height as f64);

        if line_top < self.scroll_y {
            self.scroll_y = line_top;
        } else if line_bottom > self.scroll_y + usable_h {
            self.scroll_y = (line_bottom - usable_h).max(0.0);
        }
        let max_s = self.max_scroll_y();
        if self.scroll_y > max_s {
            self.scroll_y = max_s;
        }
    }

    pub fn set_caret_from_point(&mut self, pos: Point<Pixels>, extend: bool) {
        let cache = self.layout.borrow();
        if cache.rows.is_empty() {
            return;
        }

        let mut best_row = &cache.rows[0];
        let mut best_dist = f32::MAX;
        for row in &cache.rows {
            let row_center = row.y + row.height * 0.5;
            let dist = (f32::from(pos.y) - f32::from(row_center)).abs();
            if dist < best_dist {
                best_dist = dist;
                best_row = row;
            }
        }

        let local_x = (pos.x - best_row.text_x).max(px(0.0));
        let rel_byte = best_row.shaped.closest_index_for_x(local_x);
        let max_rel = best_row.byte_end.saturating_sub(best_row.byte_start);
        let byte_offset = (best_row.byte_start + rel_byte.min(max_rel)).min(self.doc.byte_len());
        drop(cache);
        self.set_caret(byte_offset, extend);
    }

    pub fn set_find_query(&mut self, query: String) {
        self.find_query = query;
        self.recompute_find_matches();
        if !self.find_matches.is_empty() {
            let head = self.doc.selection().head;
            let idx = self
                .find_matches
                .iter()
                .position(|r| r.start >= head)
                .unwrap_or(0);
            self.active_match = Some(idx);
            self.jump_to_match(idx);
        } else {
            self.active_match = None;
        }
    }

    pub fn find_next(&mut self) {
        if self.find_matches.is_empty() {
            return;
        }
        let next = self
            .active_match
            .map(|i| (i + 1) % self.find_matches.len())
            .unwrap_or(0);
        self.active_match = Some(next);
        self.jump_to_match(next);
    }

    pub fn find_prev(&mut self) {
        if self.find_matches.is_empty() {
            return;
        }
        let prev = self
            .active_match
            .map(|i| (i + self.find_matches.len() - 1) % self.find_matches.len())
            .unwrap_or(0);
        self.active_match = Some(prev);
        self.jump_to_match(prev);
    }

    pub fn clear_find(&mut self) {
        self.find_query.clear();
        self.find_matches.clear();
        self.active_match = None;
    }

    fn refresh_find_if_active(&mut self) {
        if !self.find_query.is_empty() {
            self.recompute_find_matches();
            if self.find_matches.is_empty() {
                self.active_match = None;
            } else if let Some(idx) = self.active_match {
                self.active_match = Some(idx.min(self.find_matches.len() - 1));
            }
        }
    }

    fn recompute_find_matches(&mut self) {
        self.find_matches.clear();
        if self.find_query.is_empty() {
            return;
        }
        let needle = self.find_query.to_lowercase();
        let needle_bytes = needle.len();
        if needle_bytes == 0 {
            return;
        }

        // Case-insensitive search across the rope (capped at 10,000 matches for responsiveness).
        let text = self.doc.rope().to_string();
        let lower = text.to_lowercase();
        if lower.len() == text.len() {
            let mut offset = 0usize;
            while let Some(pos) = lower[offset..].find(&needle) {
                let start = offset + pos;
                let end = start + needle_bytes;
                if text.is_char_boundary(start) && text.is_char_boundary(end) {
                    self.find_matches.push(start..end);
                    if self.find_matches.len() >= 10_000 {
                        break;
                    }
                }
                offset = start + needle_bytes.max(1);
            }
        } else {
            // Fallback for Unicode case-folding that changes UTF-8 byte length.
            let mut offset = 0usize;
            while let Some(pos) = text[offset..].find(&self.find_query) {
                let start = offset + pos;
                let end = start + self.find_query.len();
                self.find_matches.push(start..end);
                if self.find_matches.len() >= 10_000 {
                    break;
                }
                offset = start + self.find_query.len().max(1);
            }
        }
    }

    fn jump_to_match(&mut self, idx: usize) {
        if let Some(range) = self.find_matches.get(idx).cloned() {
            let _ = self.doc.set_selection(Selection {
                anchor: range.start,
                head: range.end,
            });
            self.ensure_caret_visible();
        }
    }

    fn set_caret(&mut self, head: usize, extend: bool) {
        let clamped = head.min(self.doc.byte_len());
        let anchor = if extend {
            self.doc.selection().anchor
        } else {
            clamped
        };
        let _ = self.doc.set_selection(Selection {
            anchor,
            head: clamped,
        });
        self.ensure_caret_visible();
    }
}

/// Low-level custom GPUI `Element` rendering only the visible viewport lines with overscan.
pub struct EditorCanvas {
    pub doc_id: u64,
    rope: crop::Rope,
    selection: Selection,
    scroll_y: f64,
    soft_wrap: bool,
    show_line_numbers: bool,
    font_size: f32,
    line_height: f32,
    focused: bool,
    theme: EditorTheme,
    highlight: Option<HighlightResult>,
    find_matches: Vec<Range<usize>>,
    active_match: Option<usize>,
    layout: Rc<RefCell<LayoutCache>>,
}

impl EditorCanvas {
    pub fn from_buffer(buffer: &EditorBuffer, theme: EditorTheme, focused: bool) -> Self {
        Self {
            doc_id: buffer.id,
            rope: buffer.doc.snapshot(),
            selection: buffer.doc.selection(),
            scroll_y: buffer.scroll_y,
            soft_wrap: buffer.soft_wrap,
            show_line_numbers: buffer.show_line_numbers,
            font_size: buffer.font_size,
            line_height: buffer.line_height,
            focused,
            theme,
            highlight: buffer.highlight.clone(),
            find_matches: buffer.find_matches.clone(),
            active_match: buffer.active_match,
            layout: Rc::clone(&buffer.layout),
        }
    }
}

impl Element for EditorCanvas {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name("editor-canvas".into()))
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = Style {
            size: size(gpui_kit::relative(1.0).into(), gpui_kit::relative(1.0).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let total_lines = self.rope.line_len().max(1);
        let lh = px(self.line_height);
        let fs = px(self.font_size);
        let editor_font = default_editor_font();

        // Measure a single ASCII glyph advance for fast gutter sizing & soft-wrap estimates.
        let sample = window.text_system().shape_line(
            SharedString::from("0"),
            fs,
            &[TextRun {
                len: 1,
                font: editor_font.clone(),
                color: self.theme.fg,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let char_advance = f32::from(sample.width).max(7.0);

        let gutter_width = if self.show_line_numbers {
            let digits = total_lines.ilog10() as usize + 1;
            let chars = digits.max(3) as f32;
            px(chars * char_advance + GUTTER_PADDING_X * 2.0)
        } else {
            px(0.0)
        };

        let text_origin_x = bounds.origin.x + gutter_width + px(TEXT_PADDING_X);
        let content_width = (bounds.size.width - gutter_width - px(TEXT_PADDING_X * 2.0)).max(px(64.0));
        let max_wrap_chars = if self.soft_wrap {
            ((f32::from(content_width) / char_advance).floor() as usize).max(16)
        } else {
            usize::MAX
        };

        // Background fill
        window.paint_quad(fill(bounds, self.theme.window_bg));

        // Gutter divider
        if self.show_line_numbers {
            let divider_bounds = Bounds {
                origin: point(bounds.origin.x + gutter_width, bounds.origin.y),
                size: size(px(1.0), bounds.size.height),
            };
            window.paint_quad(fill(divider_bounds, self.theme.border));
        }

        // Strict viewport culling
        let visible_count =
            ((f32::from(bounds.size.height) / self.line_height).ceil() as usize).saturating_add(1);
        let first_doc_line = (self.scroll_y / self.line_height as f64)
            .floor()
            .max(0.0) as usize;
        let render_start = first_doc_line.saturating_sub(OVERSCAN_LINES).min(total_lines);
        let render_end = first_doc_line
            .saturating_add(visible_count)
            .saturating_add(OVERSCAN_LINES)
            .min(total_lines);

        let sub_pixel_y = (self.scroll_y - first_doc_line as f64 * self.line_height as f64) as f32;
        let base_y = bounds.origin.y + px(TEXT_PADDING_Y - sub_pixel_y);

        let (sel_start, sel_end) = self.selection.range();
        let caret_line = self
            .rope
            .line_of_byte(self.selection.head.min(self.rope.byte_len()));

        let mut painted_rows: Vec<PaintedRow> = Vec::with_capacity(visible_count + OVERSCAN_LINES);
        let mut cursor_y = base_y - px((first_doc_line - render_start) as f32 * self.line_height);

        let max_y = bounds.origin.y + bounds.size.height + lh;
        let min_y = bounds.origin.y - lh;

        for doc_line in render_start..render_end {
            if doc_line >= self.rope.line_len() && doc_line > 0 {
                break;
            }
            let line_start = if doc_line < self.rope.line_len() {
                self.rope.byte_of_line(doc_line)
            } else {
                self.rope.byte_len()
            };
            let mut line_text = String::new();
            if doc_line < self.rope.line_len() {
                for chunk in self.rope.line(doc_line).chunks() {
                    line_text.push_str(chunk);
                }
            }
            let line_spans = self
                .highlight
                .as_ref()
                .and_then(|h| {
                    if doc_line >= h.start_line && doc_line < h.start_line + h.lines.len() {
                        Some(h.lines[doc_line - h.start_line].as_slice())
                    } else {
                        None
                    }
                })
                .unwrap_or(&[]);

            let wrapped = wrap_byte_ranges(&line_text, max_wrap_chars);
            let is_active_line = doc_line == caret_line;

            for (row_idx, seg) in wrapped.into_iter().enumerate() {
                if cursor_y > max_y {
                    break;
                }
                let seg_text = &line_text[seg.clone()];
                let seg_byte_start = line_start + seg.start;
                let seg_byte_end = line_start + seg.end;

                if cursor_y >= min_y {
                    // Active line background
                    if is_active_line {
                        let bg_bounds = Bounds {
                            origin: point(bounds.origin.x + gutter_width + px(1.0), cursor_y),
                            size: size(bounds.size.width - gutter_width - px(1.0), lh),
                        };
                        window.paint_quad(fill(bg_bounds, self.theme.active_line_bg));
                    }

                    // Line number (only on first wrapped visual row of the logical line)
                    if self.show_line_numbers && row_idx == 0 {
                        let label = format!("{}", doc_line + 1);
                        let color = if is_active_line {
                            self.theme.gutter_active_fg
                        } else {
                            self.theme.gutter_fg
                        };
                        let num_shaped = window.text_system().shape_line(
                            SharedString::from(label.clone()),
                            px(self.font_size - 1.0),
                            &[TextRun {
                                len: label.len(),
                                font: editor_font.clone(),
                                color,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        let num_x = bounds.origin.x + gutter_width - num_shaped.width - px(GUTTER_PADDING_X);
                        let _ = num_shaped.paint(
                            point(num_x, cursor_y),
                            lh,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }

                    // Shape line text with syntax runs
                    let runs = build_text_runs(
                        seg_text,
                        seg.start,
                        line_spans,
                        &editor_font,
                        self.theme,
                    );
                    let shaped = window.text_system().shape_line(
                        SharedString::from(seg_text.to_owned()),
                        fs,
                        &runs,
                        None,
                    );

                    // Find match highlights
                    for (mi, mr) in self.find_matches.iter().enumerate() {
                        if mr.end <= seg_byte_start || mr.start >= seg_byte_end {
                            continue;
                        }
                        let s = mr.start.max(seg_byte_start) - seg_byte_start;
                        let e = mr.end.min(seg_byte_end) - seg_byte_start;
                        let x0 = text_origin_x + shaped.x_for_index(s);
                        let x1 = text_origin_x + shaped.x_for_index(e);
                        let color = if self.active_match == Some(mi) {
                            self.theme.match_active_bg
                        } else {
                            self.theme.match_bg
                        };
                        let m_bounds = Bounds {
                            origin: point(x0, cursor_y),
                            size: size((x1 - x0).max(px(2.0)), lh),
                        };
                        window.paint_quad(fill(m_bounds, color));
                    }

                    // Selection highlight
                    if sel_start < sel_end && sel_end >= seg_byte_start && sel_start <= seg_byte_end {
                        let s = sel_start.max(seg_byte_start).saturating_sub(seg_byte_start);
                        let e = sel_end.min(seg_byte_end).saturating_sub(seg_byte_start);
                        let x0 = text_origin_x + shaped.x_for_index(s);
                        let mut x1 = text_origin_x + shaped.x_for_index(e);
                        // Give selected empty/newline ends a subtle visible sliver.
                        if sel_end > seg_byte_end && e == seg_text.len() {
                            x1 += px(char_advance * 0.5);
                        }
                        if x1 > x0 {
                            let s_bounds = Bounds {
                                origin: point(x0, cursor_y),
                                size: size(x1 - x0, lh),
                            };
                            window.paint_quad(fill(s_bounds, self.theme.selection_bg));
                        }
                    }

                    // Paint text
                    let _ = shaped.paint(
                        point(text_origin_x, cursor_y),
                        lh,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );

                    // Paint caret
                    let caret = self.selection.head.min(self.rope.byte_len());
                    let caret_in_row = caret >= seg_byte_start
                        && (caret < seg_byte_end || (caret == seg_byte_end && seg.end == line_text.len()));
                    if self.focused && caret_in_row {
                        let rel = caret.saturating_sub(seg_byte_start).min(seg_text.len());
                        let cx_pos = text_origin_x + shaped.x_for_index(rel);
                        let caret_bounds = Bounds {
                            origin: point(cx_pos, cursor_y + px(2.0)),
                            size: size(px(2.0), lh - px(4.0)),
                        };
                        window.paint_quad(fill(caret_bounds, self.theme.caret));
                    }

                    painted_rows.push(PaintedRow {
                        y: cursor_y,
                        height: lh,
                        text_x: text_origin_x,
                        byte_start: seg_byte_start,
                        byte_end: seg_byte_end,
                        shaped,
                    });
                }

                cursor_y += lh;
            }

            if cursor_y > max_y {
                break;
            }
        }

        // Subtle vertical scrollbar thumb
        let total_content_h =
            total_lines as f32 * self.line_height + TEXT_PADDING_Y * 2.0;
        let viewport_h = f32::from(bounds.size.height);
        if total_content_h > viewport_h + 1.0 {
            let ratio = (viewport_h / total_content_h).clamp(0.04, 1.0);
            let thumb_h = (viewport_h * ratio).max(24.0);
            let max_scroll = (total_content_h - viewport_h).max(1.0);
            let progress = (self.scroll_y as f32 / max_scroll).clamp(0.0, 1.0);
            let thumb_y = bounds.origin.y + px(progress * (viewport_h - thumb_h));
            let thumb_bounds = Bounds {
                origin: point(bounds.origin.x + bounds.size.width - px(8.0), thumb_y),
                size: size(px(5.0), px(thumb_h)),
            };
            window.paint_quad(fill(thumb_bounds, self.theme.border));
        }

        let mut cache = self.layout.borrow_mut();
        cache.rows = painted_rows;
        cache.last_bounds = bounds;
        cache.visible_lines = render_start..render_end;
        cache.last_content_width = content_width;
        cache.char_advance = px(char_advance);
    }
}

fn default_editor_font() -> Font {
    if cfg!(windows) {
        font("Consolas")
    } else if cfg!(target_os = "macos") {
        font("Menlo")
    } else {
        font("monospace")
    }
}

fn wrap_byte_ranges(line: &str, max_chars: usize) -> Vec<Range<usize>> {
    if line.is_empty() || max_chars == usize::MAX {
        return std::iter::once(0..line.len()).collect();
    }

    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut chars_in_row = 0usize;
    let mut last_space_end: Option<usize> = None;

    for (idx, ch) in line.char_indices() {
        let next = idx + ch.len_utf8();
        if ch.is_whitespace() {
            last_space_end = Some(next);
        }
        chars_in_row += 1;

        if chars_in_row > max_chars {
            let split = match last_space_end {
                Some(sp) if sp > start => sp,
                _ => idx.max(start + ch.len_utf8()),
            };
            let split = split.min(line.len());
            ranges.push(start..split);
            start = split;
            chars_in_row = line[start..next].chars().count();
            last_space_end = None;
        }
    }

    if start < line.len() || ranges.is_empty() {
        ranges.push(start..line.len());
    }
    ranges
}

fn build_text_runs(
    seg_text: &str,
    seg_start_in_line: usize,
    line_spans: &[LineSpan],
    base_font: &Font,
    theme: EditorTheme,
) -> Vec<TextRun> {
    if seg_text.is_empty() {
        return vec![];
    }
    let seg_end = seg_start_in_line + seg_text.len();

    // Collect split points clamped to this visual segment.
    let mut points = vec![0usize, seg_text.len()];
    for span in line_spans {
        if span.range.end <= seg_start_in_line || span.range.start >= seg_end {
            continue;
        }
        let s = span.range.start.max(seg_start_in_line) - seg_start_in_line;
        let e = span.range.end.min(seg_end) - seg_start_in_line;
        if seg_text.is_char_boundary(s) {
            points.push(s);
        }
        if seg_text.is_char_boundary(e) {
            points.push(e);
        }
    }
    points.sort_unstable();
    points.dedup();

    let mut runs = Vec::with_capacity(points.len().saturating_sub(1));
    for win in points.windows(2) {
        let s = win[0];
        let e = win[1];
        if s >= e {
            continue;
        }
        let abs_mid = seg_start_in_line + s;

        let mut color = theme.fg;
        let mut bold = false;
        let mut italic = false;
        // Later / more specific spans (markers, inline styles) override broader block spans.
        for span in line_spans {
            if abs_mid >= span.range.start && abs_mid < span.range.end {
                color = theme.token_color(span.kind);
                bold |= span.bold;
                italic |= span.italic;
                if span.kind == TokenKind::Marker {
                    bold = false;
                }
            }
        }

        let mut f = base_font.clone();
        if bold {
            f.weight = FontWeight::BOLD;
        }
        if italic {
            f.style = FontStyle::Italic;
        }

        runs.push(TextRun {
            len: e - s,
            font: f,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }

    if runs.is_empty() {
        runs.push(TextRun {
            len: seg_text.len(),
            font: base_font.clone(),
            color: theme.fg,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }

    runs
}

fn prev_char_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let mut i = offset.min(rope.byte_len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !rope.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let len = rope.byte_len();
    let mut i = offset.min(len);
    if i >= len {
        return len;
    }
    i += 1;
    while i < len && !rope.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn prev_word_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let end = offset.min(rope.byte_len());
    if end == 0 {
        return 0;
    }
    let mut win_start = end.saturating_sub(256);
    while win_start > 0 && !rope.is_char_boundary(win_start) {
        win_start -= 1;
    }
    let text = rope.byte_slice(win_start..end).to_string();
    let mut pos = end;
    let mut iter = text.char_indices().rev();
    while let Some((idx, ch)) = iter.next() {
        if !ch.is_whitespace() {
            pos = win_start + idx;
            let is_word = ch.is_alphanumeric() || ch == '_';
            for (i2, c2) in iter {
                let w2 = c2.is_alphanumeric() || c2 == '_';
                if c2.is_whitespace() || w2 != is_word {
                    break;
                }
                pos = win_start + i2;
            }
            break;
        }
        pos = win_start + idx;
    }
    pos
}

fn next_word_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let len = rope.byte_len();
    let start = offset.min(len);
    if start >= len {
        return len;
    }
    let mut win_end = (start + 256).min(len);
    while win_end < len && !rope.is_char_boundary(win_end) {
        win_end += 1;
    }
    let text = rope.byte_slice(start..win_end).to_string();
    let mut iter = text.char_indices().peekable();
    while let Some(&(idx, ch)) = iter.peek() {
        if ch.is_whitespace() {
            iter.next();
            if iter.peek().is_some_and(|&(_, next_c)| !next_c.is_whitespace()) {
                return start + idx + ch.len_utf8();
            }
        } else {
            let is_word = ch.is_alphanumeric() || ch == '_';
            for (i2, c2) in iter {
                let w2 = c2.is_alphanumeric() || c2 == '_';
                if c2.is_whitespace() || w2 != is_word {
                    return start + i2;
                }
            }
            return win_end;
        }
    }
    win_end
}
