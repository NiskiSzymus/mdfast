use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    App, Bounds, Corners, Element, ElementId, Font, FontStyle, FontWeight, GlobalElementId,
    InspectorElementId, LayoutId, LineLayout, Pixels, Point, ShapedLine, SharedString,
    StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window, WrappedLineLayout, fill,
    font, point, px, size,
};
use md_core::{CoreError, Document, DocumentChange, Selection, TextEncoding};
mod line_cache;
mod navigation;
mod search;
use navigation::{
    next_char_boundary, next_word_boundary, prev_char_boundary, prev_word_boundary, word_range_at,
};

use crate::highlight::{HighlightResult, LineSpan, TokenKind};
use crate::image_cache::{
    ImageCache, ImageLookup, InlineSegment, RemoteImagePolicy, hash_image, parse_line_images,
    split_inline_segments,
};
use crate::latex::render_math_svg;
use crate::live_preview::{
    BlockGroup, BlockGroupKind, LineKind, LiveBlockIndex, LiveLineMap, LiveSpan, LiveStyleRole,
    ViewMode, classify_line, find_link_url_at_offset, project_inline_line,
};
use crate::mermaid::render_mermaid_svg;
use crate::read_rope_line_into;
use crate::svg_render::{DiagramCache, hash_diagram};
use crate::theme::EditorTheme;

const OVERSCAN_LINES: usize = 6;
const TEXT_PADDING_X: f32 = 16.0;
const TEXT_PADDING_Y: f32 = 12.0;
const GUTTER_PADDING_X: f32 = 12.0;
const DEFAULT_FONT_SIZE: f32 = 14.0;
const DEFAULT_LINE_HEIGHT: f32 = 22.0;

/// A pointer gesture keeps its original anchor even when the pointer reverses direction.
#[derive(Clone, Copy)]
pub struct SelectionDrag {
    doc_id: u64,
    version: u64,
    origin: Selection,
    by_word: bool,
}

enum RowText {
    Single(Arc<LineLayout>),
    Wrapped {
        line: Arc<WrappedLineLayout>,
        line_height: Pixels,
    },
}

/// Geometry for a painted row or a whole paragraph wrapped by GPUI.
struct PaintedRow {
    y: Pixels,
    height: Pixels,
    text_x: Pixels,
    doc_line_start: usize,
    seg_byte_start: usize,
    seg_byte_end: usize,
    /// When set, `seg_byte_start`/`seg_byte_end` are display-space offsets inside this map.
    live_map: Option<Rc<LiveLineMap>>,
    shaped: Option<RowText>,
    /// If clicking this painted block should jump directly to a raw document offset (e.g. SVG card).
    jump_to_offset: Option<usize>,
}

impl PaintedRow {
    /// Carets snap to the nearest character. Links require a hit on the text itself.
    fn offset_at(&self, pos: Point<Pixels>, clamp: bool) -> Option<usize> {
        let local = pos - point(self.text_x, self.y);
        let index = match self.shaped.as_ref()? {
            RowText::Single(line) => {
                if !clamp && (local.x < px(0.) || local.x > line.width) {
                    return None;
                }
                line.closest_index_for_x(local.x.max(px(0.)))
            }
            RowText::Wrapped { line, line_height } => {
                let last = *line_height * line.wrap_boundaries().len();
                let pos = point(local.x, local.y.clamp(px(0.), last));
                match line.closest_index_for_position(pos, *line_height) {
                    Ok(index) => index,
                    Err(edge) if clamp => edge,
                    Err(_) => return None,
                }
            }
        };
        let offset = (self.seg_byte_start + index).min(self.seg_byte_end);
        Some(match &self.live_map {
            Some(map) => self.doc_line_start + map.display_to_doc_offset(offset),
            None => offset,
        })
    }
}

struct CheckboxHit {
    bounds: Bounds<Pixels>,
    doc_line: usize,
    checkbox_range: Range<usize>,
    checked: bool,
}

struct ImageHit {
    bounds: Bounds<Pixels>,
    key: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct HeightCacheKey {
    line_count: usize,
    view_mode: u8,
    font_size_bits: u32,
    line_height_bits: u32,
}

#[derive(Debug, Clone, Copy)]
struct ScrollbarMetrics {
    track_x: f32,
    track_y: f32,
    track_w: f32,
    track_h: f32,
    thumb_y: f32,
    thumb_h: f32,
    max_scroll: f64,
}

#[derive(Default)]
struct LayoutCache {
    lines: line_cache::LineCache,
    rows: Vec<PaintedRow>,
    checkboxes: Vec<CheckboxHit>,
    image_hits: Vec<ImageHit>,
    scrollbar: Option<ScrollbarMetrics>,
    last_bounds: Bounds<Pixels>,
    visible_lines: Range<usize>,
    /// True when the last rendered frame still had lines or pixels extending past the bottom edge.
    overflows_bottom: bool,
    /// Minimum scroll limit derived from the actual rendered height of headings, wraps, tables, and SVGs.
    observed_max_scroll: f64,
    /// Sparse map of `doc_line -> measured height in px` for lines whose height differs from `line_height`.
    height_overrides: BTreeMap<usize, f32>,
    height_key: HeightCacheKey,
}

impl LayoutCache {
    fn line_height_for(&self, line: usize, default_lh: f32) -> f32 {
        self.height_overrides
            .get(&line)
            .copied()
            .unwrap_or(default_lh)
    }

    fn set_measured_height(&mut self, line: usize, measured_h: f32, default_lh: f32) {
        if (measured_h - default_lh).abs() < 0.25 {
            self.height_overrides.remove(&line);
        } else {
            self.height_overrides.insert(line, measured_h);
        }
    }

    fn total_doc_height(&self, total_lines: usize, default_lh: f32) -> f64 {
        let base = total_lines as f64 * default_lh as f64;
        let delta: f64 = self
            .height_overrides
            .values()
            .map(|&h| (h - default_lh) as f64)
            .sum();
        (base + delta).max(default_lh as f64)
    }

    fn y_of_line(&self, target_line: usize, default_lh: f32) -> f64 {
        let base = target_line as f64 * default_lh as f64;
        let delta: f64 = self
            .height_overrides
            .range(..target_line)
            .map(|(_, &h)| (h - default_lh) as f64)
            .sum();
        (base + delta).max(0.0)
    }

    fn line_at_scroll_y(&self, scroll_y: f64, total_lines: usize, default_lh: f32) -> (usize, f32) {
        let lh = default_lh.max(1.0) as f64;
        let target = scroll_y.max(0.0);
        if total_lines == 0 {
            return (0, 0.0);
        }
        if self.height_overrides.is_empty() {
            let line = ((target / lh).floor() as usize).min(total_lines.saturating_sub(1));
            let sub = (target - line as f64 * lh).max(0.0) as f32;
            return (line, sub);
        }

        let mut prev_line = 0usize;
        let mut y_acc = 0.0f64;
        for (&ov_line, &ov_h) in &self.height_overrides {
            if ov_line >= total_lines {
                break;
            }
            if ov_line > prev_line {
                let gap_lines = ov_line - prev_line;
                let gap_h = gap_lines as f64 * lh;
                if y_acc + gap_h > target {
                    let offset_lines = ((target - y_acc) / lh).floor() as usize;
                    let line = prev_line + offset_lines;
                    let sub = (target - (y_acc + offset_lines as f64 * lh)).max(0.0) as f32;
                    return (line, sub);
                }
                y_acc += gap_h;
            }
            let h = ov_h.max(0.0) as f64;
            if y_acc + h > target {
                return (ov_line, (target - y_acc).max(0.0) as f32);
            }
            y_acc += h;
            prev_line = ov_line + 1;
        }

        if prev_line < total_lines {
            let remaining = total_lines - prev_line;
            let offset_lines = ((target - y_acc) / lh).floor().max(0.0) as usize;
            let clamped = offset_lines.min(remaining.saturating_sub(1));
            let line = prev_line + clamped;
            let sub = if offset_lines >= remaining {
                0.0
            } else {
                (target - (y_acc + clamped as f64 * lh)).clamp(0.0, (lh - 1.0).max(0.0)) as f32
            };
            return (line, sub);
        }

        (total_lines.saturating_sub(1), 0.0)
    }
}

/// Heading entry displayed inside the collapsible Outline sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    pub level: u8,
    pub text: String,
    pub line: usize,
}

impl OutlineEntry {
    fn parse(line: usize, text: &str) -> Option<Self> {
        let trimmed = text.trim_start();
        let level = trimmed.bytes().take_while(|&b| b == b'#').count();
        let after = &trimmed[level..];
        ((1..=6).contains(&level) && after.starts_with([' ', '\t'])).then(|| Self {
            level: level as u8,
            text: after.trim().to_owned(),
            line,
        })
    }
}

/// Retained editor document state for a single open tab.
pub struct EditorBuffer {
    pub id: u64,
    pub doc: Document,
    pub view_mode: ViewMode,
    pub read_only: bool,
    pub title_override: Option<String>,
    pub live_line_unselected: bool,
    pub scroll_y: f64,
    pub soft_wrap: bool,
    pub show_line_numbers: bool,
    pub font_size: f32,
    pub line_height: f32,
    pub find_query: String,
    pub replace_query: String,
    pub find_case_sensitive: bool,
    pub find_regex: bool,
    pub find_error: Option<String>,
    pub find_matches: Vec<Range<usize>>,
    pub active_match: Option<usize>,
    find_version: u64,
    pub external_change_pending: bool,
    pub highlight: Option<HighlightResult>,
    paint_generation: u64,
    highlight_requested_version: Option<u64>,
    highlight_requested_range: Range<usize>,
    word_count_source: Option<(u64, crop::Rope)>,
    cached_word_count: usize,
    outline_source: Option<(u64, crop::Rope)>,
    cached_outline: Vec<OutlineEntry>,
    block_index: LiveBlockIndex,
    block_source: Option<crop::Rope>,
    diagrams: Rc<RefCell<DiagramCache>>,
    images: Rc<RefCell<ImageCache>>,
    pub remote_image_policy: RemoteImagePolicy,
    pub remote_image_policy_ready: bool,
    layout: Rc<RefCell<LayoutCache>>,
}

// Inspect both sides of a single edit, including the rows joined or split by Enter.
// Fall back to the full scanner for larger pastes and missed revisions.
fn plain_change(
    doc: &Document,
    version: u64,
    old: &crop::Rope,
    plain: impl Fn(&str) -> bool,
) -> Option<DocumentChange> {
    let change = doc.change_since(version)?;
    let start = change.start_point.row;
    let mut line = String::new();
    for (rope, end) in [
        (old, change.old_end_point.row),
        (doc.rope(), change.new_end_point.row),
    ] {
        if end > start + 1 {
            return None;
        }
        for row in start..=end {
            read_rope_line_into(rope, row, &mut line);
            if !plain(&line) {
                return None;
            }
        }
    }
    Some(change)
}

impl EditorBuffer {
    pub fn new(id: u64, doc: Document) -> Self {
        Self {
            id,
            doc,
            view_mode: ViewMode::Live,
            read_only: false,
            title_override: None,
            live_line_unselected: false,
            scroll_y: 0.0,
            soft_wrap: true,
            show_line_numbers: true,
            font_size: DEFAULT_FONT_SIZE,
            line_height: DEFAULT_LINE_HEIGHT,
            find_query: String::new(),
            replace_query: String::new(),
            find_case_sensitive: false,
            find_regex: false,
            find_error: None,
            find_matches: Vec::new(),
            active_match: None,
            find_version: 0,
            external_change_pending: false,
            highlight: None,
            paint_generation: 0,
            highlight_requested_version: None,
            highlight_requested_range: 0..0,
            word_count_source: None,
            cached_word_count: 0,
            outline_source: None,
            cached_outline: Vec::new(),
            block_index: LiveBlockIndex::default(),
            block_source: None,
            diagrams: Rc::new(RefCell::new(DiagramCache::new())),
            images: Rc::new(RefCell::new(ImageCache::new())),
            remote_image_policy: RemoteImagePolicy::Auto,
            remote_image_policy_ready: true,
            layout: Rc::new(RefCell::new(LayoutCache::default())),
        }
    }

    pub fn set_diagram_cache(&mut self, cache: Rc<RefCell<DiagramCache>>) {
        self.diagrams = cache;
    }

    pub fn set_image_cache(&mut self, cache: Rc<RefCell<ImageCache>>) {
        self.images = cache;
    }

    pub fn ensure_block_index(&mut self) -> &LiveBlockIndex {
        let version = self.doc.version();
        if self.block_source.is_some() && self.block_index.version == version {
            return &self.block_index;
        }
        let change = self.block_source.as_ref().and_then(|old| {
            let change = plain_change(&self.doc, self.block_index.version, old, |line| {
                !line.contains('|') && !line.trim_start().starts_with(['~', '`', '$'])
            })?;
            // Editing inside a group (including an unclosed fence at EOF)
            // can affect its structure even when the new text looks plain.
            let groups = &self.block_index.groups;
            let first = groups.partition_point(|g| g.end_line < change.start_point.row);
            let at_group_eof = change.start_point.row == old.line_len()
                && groups
                    .last()
                    .is_some_and(|g| g.end_line + 1 == old.line_len());
            if at_group_eof
                || groups
                    .get(first)
                    .is_some_and(|g| g.start_line <= change.old_end_point.row)
            {
                return None;
            }
            Some((first, change))
        });
        if let Some((first, change)) = change {
            let old = change.old_end_point.row;
            let new = change.new_end_point.row;
            if old != new {
                for group in &mut self.block_index.groups[first..] {
                    group.start_line = group.start_line - old + new;
                    group.end_line = group.end_line - old + new;
                }
            }
            self.block_index.version = version;
        } else {
            self.block_index = LiveBlockIndex::build(self.doc.rope(), version);
        }
        self.block_source = Some(self.doc.snapshot());
        &self.block_index
    }

    pub fn toggle_view_mode(&mut self) {
        self.view_mode = self.view_mode.toggle();
        self.reanchor_scroll_after_layout_change(true);
    }

    pub fn toggle_soft_wrap(&mut self) {
        self.soft_wrap = !self.soft_wrap;
        self.reanchor_scroll_after_layout_change(false);
    }

    pub fn toggle_line_numbers(&mut self) {
        self.show_line_numbers = !self.show_line_numbers;
        self.reanchor_scroll_after_layout_change(false);
    }

    pub fn set_font_size(&mut self, size_px: f32) {
        let clamped = size_px.clamp(10.0, 32.0);
        if (self.font_size - clamped).abs() < 0.01 {
            return;
        }
        self.font_size = clamped;
        self.line_height = (clamped * 1.57).round().max(16.0);
        self.reanchor_scroll_after_layout_change(true);
    }

    /// Anchors scroll to the previously top visible line so toggling Raw/Live, Wrap, or Line
    /// Numbers keeps the user near the same content instead of jumping to top or blank space.
    /// When staying in the same view mode (`Wrap` / `Lines`), keep `height_overrides` so
    /// off-screen images and SVGs don't temporarily collapse and clamp scroll back to 0.
    fn reanchor_scroll_after_layout_change(&mut self, clear_heights: bool) {
        let total_lines = self.doc.line_count().max(1);
        let (top_line, sub_y, viewport_h, total_h) = {
            let mut cache = self.layout.borrow_mut();
            let (top, sub) = cache.line_at_scroll_y(self.scroll_y, total_lines, self.line_height);
            let vh = f32::from(cache.last_bounds.size.height) as f64;
            if clear_heights {
                cache.height_overrides.clear();
            }
            cache.overflows_bottom = false;
            cache.observed_max_scroll = 0.0;
            let th = cache.total_doc_height(total_lines, self.line_height);
            (top, sub, vh, th)
        };
        let new_max = (total_h + TEXT_PADDING_Y as f64 * 2.0 - viewport_h).max(0.0);
        if clear_heights {
            self.scroll_y = (top_line as f64 * self.line_height as f64).clamp(0.0, new_max);
        } else {
            let top_y = self.layout.borrow().y_of_line(top_line, self.line_height);
            self.scroll_y = (top_y + sub_y as f64).clamp(0.0, new_max);
        }
    }

    /// Clears active-line edit mode in Live Preview so every line renders formatted.
    pub fn clear_active_line(&mut self) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let _ = self.doc.set_selection(Selection::collapsed(head));
        self.live_line_unselected = true;
    }

    pub fn display_title(&self) -> String {
        if let Some(title) = &self.title_override {
            return title.clone();
        }
        self.doc
            .path()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.md".to_owned())
    }

    pub fn save_to(&mut self, target: impl AsRef<Path>) -> Result<(), CoreError> {
        let res = self.doc.save_to(target);
        if res.is_ok() {
            self.external_change_pending = false;
        } else if matches!(res, Err(CoreError::ExternalChange)) {
            self.external_change_pending = true;
        }
        res
    }

    pub fn reload_from_disk(&mut self) -> Result<(), CoreError> {
        self.reload(None, false)
    }

    pub fn reload_with_encoding(&mut self, encoding: TextEncoding) -> Result<(), CoreError> {
        self.reload(Some(encoding), false)
    }

    pub fn discard_and_reload(&mut self, encoding: Option<TextEncoding>) -> Result<(), CoreError> {
        self.reload(encoding, true)
    }

    fn reload(&mut self, encoding: Option<TextEncoding>, discard: bool) -> Result<(), CoreError> {
        if self.read_only {
            return Ok(());
        }
        let Some(path) = self.doc.path() else {
            if let Some(enc) = encoding {
                self.doc.set_encoding(enc);
            }
            return Ok(());
        };
        if self.doc.is_dirty() && !discard {
            return Err(CoreError::UnsavedChanges);
        }
        let doc = match encoding {
            Some(enc) => Document::open_with_encoding(path, enc)?,
            None => Document::open(path)?,
        };
        self.doc = doc;
        self.external_change_pending = false;
        self.block_source = None;
        self.outline_source = None;
        self.word_count_source = None;
        self.highlight = None;
        self.paint_generation += 1;
        self.highlight_requested_version = None;
        self.layout.borrow_mut().height_overrides.clear();
        self.refresh_find_if_active();
        Ok(())
    }

    /// Returns a lazily cached heading outline skipping fenced code blocks.
    pub fn outline_headings(&mut self) -> &[OutlineEntry] {
        let ver = self.doc.version();
        if let Some((version, old)) = &self.outline_source {
            if *version == ver {
                return &self.cached_outline;
            }
            if let Some(change) = plain_change(&self.doc, *version, old, |line| {
                !line.trim_start().starts_with(['#', '`', '~'])
            }) {
                let old_end = change.old_end_point.row;
                let new_end = change.new_end_point.row;
                if old_end != new_end {
                    let first = self.cached_outline.partition_point(|h| h.line <= old_end);
                    for heading in &mut self.cached_outline[first..] {
                        heading.line = heading.line - old_end + new_end;
                    }
                }
                self.outline_source = Some((ver, self.doc.snapshot()));
                return &self.cached_outline;
            }
            // A known heading is outside code fences. Updating its title or
            // level in place does not require rediscovering the fence state.
            if let Some(change) = self.doc.change_since(*version)
                && change.start_point.row == change.old_end_point.row
                && change.start_point.row == change.new_end_point.row
                && let Ok(index) = self
                    .cached_outline
                    .binary_search_by_key(&change.start_point.row, |h| h.line)
                && let Some(entry) = OutlineEntry::parse(
                    change.start_point.row,
                    &read_line_string(self.doc.rope(), change.start_point.row),
                )
            {
                self.cached_outline[index] = entry;
                self.outline_source = Some((ver, self.doc.snapshot()));
                return &self.cached_outline;
            }
        }
        self.cached_outline.clear();
        let mut in_fence: Option<u8> = None;
        let mut buf = String::with_capacity(128);
        for (line_idx, line) in self.doc.rope().lines().enumerate() {
            buf.clear();
            for chunk in line.chunks() {
                buf.push_str(chunk);
            }
            let t = buf.trim_start();
            if let Some(fc) = in_fence {
                if t.bytes().take_while(|&b| b == fc).count() >= 3 {
                    in_fence = None;
                }
                continue;
            }
            if t.starts_with("```") {
                in_fence = Some(b'`');
                continue;
            }
            if t.starts_with("~~~") {
                in_fence = Some(b'~');
                continue;
            }
            if t.starts_with('#')
                && let Some(heading) = OutlineEntry::parse(line_idx, t)
            {
                self.cached_outline.push(heading);
            }
        }
        self.outline_source = Some((ver, self.doc.snapshot()));
        &self.cached_outline
    }

    pub fn jump_to_line(&mut self, line_idx: usize) {
        self.live_line_unselected = false;
        let total = self.doc.line_count().max(1);
        let target = line_idx.min(total - 1);
        let offset = self.doc.rope().byte_of_line(target);
        let _ = self.doc.set_selection(Selection::collapsed(offset));
        self.center_line_in_viewport(target);
    }

    /// Scrolls the viewport so `target_line` sits comfortably inside view (even in Live mode
    /// with variable-height headings, tables, code blocks, or SVG diagrams above it).
    pub fn center_line_in_viewport(&mut self, target_line: usize) {
        let viewport_h = f32::from(self.layout.borrow().last_bounds.size.height) as f64;
        let usable_h = if viewport_h > self.line_height as f64 {
            viewport_h - TEXT_PADDING_Y as f64 * 2.0
        } else {
            420.0
        };
        let target_y = target_line as f64 * self.line_height as f64;
        let desired = (target_y - usable_h * 0.28).max(0.0);
        let max_s = self.max_scroll_y();
        self.scroll_y = if max_s > 0.0 {
            desired.min(max_s)
        } else {
            desired
        };
    }

    /// Count whole rows on each side of an edit so joining/splitting words is exact.
    pub fn word_count(&mut self) -> usize {
        fn count(rope: &crop::Rope, start: usize, end: usize) -> usize {
            let from = line_byte_start(rope, start);
            let until = line_byte_start(rope, end);
            let mut in_word = false;
            let mut words = 0;
            for ch in rope.byte_slice(from..until).chars() {
                let word = !ch.is_whitespace();
                if word && !in_word {
                    words += 1;
                }
                in_word = word;
            }
            words
        }
        let ver = self.doc.version();
        let rope = self.doc.rope();
        let total = match &self.word_count_source {
            Some((v, _)) if *v == ver => return self.cached_word_count,
            Some((v, old)) if let Some(change) = self.doc.change_since(*v) => {
                let start = change.start_point.row;
                self.cached_word_count - count(old, start, change.old_end_point.row + 1)
                    + count(rope, start, change.new_end_point.row + 1)
            }
            _ => count(rope, 0, rope.line_len()),
        };
        self.word_count_source = Some((ver, self.doc.snapshot()));
        self.cached_word_count = total;
        total
    }

    /// 1-based `(line, column_in_chars)` for the status bar.
    pub fn cursor_line_col(&self) -> (usize, usize) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head);
        let line_start = self.doc.rope().byte_of_line(line);
        let col = self.doc.rope().byte_slice(line_start..head).chars().count();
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

    /// Changes to paint data that are independent of the document version.
    pub fn paint_generation(&self) -> u64 {
        self.paint_generation
    }

    pub fn apply_highlight(&mut self, res: HighlightResult) -> bool {
        let total = self.doc.rope().line_len();
        let requested = &self.highlight_requested_range;
        if res.doc_id == self.id
            && res.version == self.doc.version()
            && res.start_line == requested.start.min(total)
            && res.start_line + res.lines.len() == requested.end.min(total)
        {
            self.highlight = Some(res);
            self.paint_generation += 1;
            return true;
        }
        false
    }

    pub fn insert_text(&mut self, text: &str) {
        if self.read_only || text.is_empty() {
            return;
        }
        self.live_line_unselected = false;
        let _ = self.doc.insert_at_selection(text);
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    /// Inserts a newline preserving indentation and continuing lists/blockquotes.
    /// Pressing Enter on an empty list or quote marker clears that marker.
    pub fn insert_newline_smart(&mut self) {
        if self.read_only {
            return;
        }
        let sel = self.doc.selection();
        if !sel.is_collapsed() {
            self.insert_text("\n");
            return;
        }
        let caret = sel.head.min(self.doc.byte_len());
        let line_idx = self.doc.rope().line_of_byte(caret);
        let line_start = self.doc.rope().byte_of_line(line_idx);
        let mut line = String::new();
        read_rope_line_into(self.doc.rope(), line_idx, &mut line);
        let col = caret.saturating_sub(line_start).min(line.len());

        let (prefix_len, is_empty_marker, continuation) = compute_newline_continuation(&line);
        if prefix_len > 0 && col >= prefix_len {
            self.live_line_unselected = false;
            if is_empty_marker {
                let _ = self
                    .doc
                    .replace_range(line_start, line_start + line.len(), "");
            } else {
                let _ = self.doc.insert_at_selection(&format!("\n{continuation}"));
            }
            self.refresh_find_if_active();
            self.ensure_caret_visible();
        } else {
            self.insert_text("\n");
        }
    }

    /// Indents selected lines by 4 spaces, or inserts 4 spaces when no selection is active.
    pub fn indent_selection(&mut self) {
        if self.read_only {
            return;
        }
        let sel = self.doc.selection();
        if sel.is_collapsed() {
            self.insert_text("    ");
            return;
        }
        let (s, e) = sel.range();
        let start_line = self.doc.rope().line_of_byte(s);
        let end_probe = if e > s
            && self
                .doc
                .rope()
                .byte_of_line(self.doc.rope().line_of_byte(e))
                == e
        {
            e.saturating_sub(1)
        } else {
            e
        };
        let end_line = self.doc.rope().line_of_byte(end_probe);
        self.doc.break_undo_group();
        let mut added_total = 0usize;
        let mut added_first = 0usize;
        for line_idx in (start_line..=end_line).rev() {
            let ls = self.doc.rope().byte_of_line(line_idx);
            let _ = self.doc.replace_range(ls, ls, "    ");
            added_total += 4;
            if line_idx == start_line {
                added_first = 4;
            }
        }
        let new_s = s + added_first;
        let new_e = e + added_total;
        let (anchor, head) = if sel.head >= sel.anchor {
            (new_s, new_e)
        } else {
            (new_e, new_s)
        };
        let _ = self.doc.set_selection(Selection { anchor, head });
        self.live_line_unselected = false;
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    /// Removes up to 4 leading spaces (or one leading tab) from each line touched by the selection.
    pub fn unindent_selection(&mut self) {
        if self.read_only {
            return;
        }
        let sel = self.doc.selection();
        let (s, e) = sel.range();
        let start_line = self.doc.rope().line_of_byte(s);
        let end_probe = if e > s
            && self
                .doc
                .rope()
                .byte_of_line(self.doc.rope().line_of_byte(e))
                == e
        {
            e.saturating_sub(1)
        } else {
            e
        };
        let end_line = self.doc.rope().line_of_byte(end_probe);
        self.doc.break_undo_group();
        let mut removed_total = 0usize;
        let mut removed_first = 0usize;
        let mut line_buf = String::new();
        for line_idx in (start_line..=end_line).rev() {
            let ls = self.doc.rope().byte_of_line(line_idx);
            read_rope_line_into(self.doc.rope(), line_idx, &mut line_buf);
            let remove_len = if line_buf.starts_with('\t') {
                1
            } else {
                line_buf.bytes().take(4).take_while(|&b| b == b' ').count()
            };
            if remove_len > 0 {
                let _ = self.doc.replace_range(ls, ls + remove_len, "");
                removed_total += remove_len;
                if line_idx == start_line {
                    removed_first = remove_len;
                }
            }
        }
        if removed_total > 0 {
            let new_s = s
                .saturating_sub(removed_first)
                .max(self.doc.rope().byte_of_line(start_line));
            let new_e = e.saturating_sub(removed_total).max(new_s);
            let (anchor, head) = if sel.head >= sel.anchor {
                (new_s, new_e)
            } else {
                (new_e, new_s)
            };
            let _ = self.doc.set_selection(Selection { anchor, head });
            self.live_line_unselected = false;
            self.refresh_find_if_active();
            self.ensure_caret_visible();
        }
    }

    /// Toggles `prefix`/`suffix` around the current selection, or inserts an empty pair with the caret inside.
    pub fn toggle_wrap_selection(&mut self, prefix: &str, suffix: &str) {
        if self.read_only {
            return;
        }
        let sel = self.doc.selection();
        let (s, e) = sel.range();
        let len = self.doc.byte_len();
        if s >= prefix.len() && e + suffix.len() <= len {
            let before = self.doc.rope().byte_slice(s - prefix.len()..s).to_string();
            let after = self.doc.rope().byte_slice(e..e + suffix.len()).to_string();
            if before == prefix && after == suffix {
                self.doc.break_undo_group();
                let _ = self.doc.replace_range(e, e + suffix.len(), "");
                let _ = self.doc.replace_range(s - prefix.len(), s, "");
                let _ = self.doc.set_selection(Selection {
                    anchor: s - prefix.len(),
                    head: e - prefix.len(),
                });
                self.live_line_unselected = false;
                self.refresh_find_if_active();
                self.ensure_caret_visible();
                return;
            }
        }
        let inner = if s == e {
            String::new()
        } else {
            self.doc.rope().byte_slice(s..e).to_string()
        };
        let wrapped = format!("{prefix}{inner}{suffix}");
        let _ = self.doc.replace_range(s, e, &wrapped);
        let new_anchor = s + prefix.len();
        let new_head = new_anchor + inner.len();
        let _ = self.doc.set_selection(Selection {
            anchor: new_anchor,
            head: new_head,
        });
        self.live_line_unselected = false;
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    /// Wraps the selection as a Markdown link `[label](url)` and selects `url` for immediate replacement.
    pub fn insert_markdown_link(&mut self) {
        if self.read_only {
            return;
        }
        let sel = self.doc.selection();
        let (s, e) = sel.range();
        let label = if s == e {
            "text".to_owned()
        } else {
            self.doc.rope().byte_slice(s..e).to_string()
        };
        let inserted = format!("[{label}](url)");
        let _ = self.doc.replace_range(s, e, &inserted);
        let url_start = s + 1 + label.len() + 2;
        let _ = self.doc.set_selection(Selection {
            anchor: url_start,
            head: url_start + 3,
        });
        self.live_line_unselected = false;
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn backspace(&mut self) {
        if self.read_only {
            return;
        }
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
        if self.read_only {
            return;
        }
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

    pub fn delete_word_backward(&mut self) {
        if self.read_only {
            return;
        }
        let sel = self.doc.selection();
        if !sel.is_collapsed() {
            let (s, e) = sel.range();
            let _ = self.doc.replace_range(s, e, "");
        } else if sel.head > 0 {
            let prev = prev_word_boundary(self.doc.rope(), sel.head);
            let _ = self.doc.replace_range(prev, sel.head, "");
        }
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn delete_word_forward(&mut self) {
        if self.read_only {
            return;
        }
        let sel = self.doc.selection();
        if !sel.is_collapsed() {
            let (s, e) = sel.range();
            let _ = self.doc.replace_range(s, e, "");
        } else if sel.head < self.doc.byte_len() {
            let next = next_word_boundary(self.doc.rope(), sel.head);
            let _ = self.doc.replace_range(sel.head, next, "");
        }
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn undo(&mut self) {
        if self.read_only {
            return;
        }
        self.doc.undo();
        self.refresh_find_if_active();
        self.ensure_caret_visible();
    }

    pub fn redo(&mut self) {
        if self.read_only {
            return;
        }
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
        let cache = self.layout.borrow();
        let viewport_h = f32::from(cache.last_bounds.size.height) as f64;
        let line_estimate = (cache
            .total_doc_height(self.doc.line_count().max(1), self.line_height)
            + TEXT_PADDING_Y as f64 * 2.0
            - viewport_h)
            .max(0.0);
        // Never clamp below the actual rendered overflow (e.g. tall headings, wraps, tables, SVGs, images).
        let observed = if cache.overflows_bottom {
            cache.observed_max_scroll
        } else {
            self.scroll_y
        };
        line_estimate.max(observed)
    }

    pub fn ensure_caret_visible(&mut self) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head);
        let (line_top, line_h, viewport_h) = {
            let cache = self.layout.borrow();
            (
                cache.y_of_line(line, self.line_height),
                cache.line_height_for(line, self.line_height) as f64,
                f32::from(cache.last_bounds.size.height) as f64,
            )
        };
        let line_bottom = line_top + line_h.max(self.line_height as f64);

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

    /// Returns true when `pos` lies inside the vertical scrollbar track or thumb.
    pub fn is_over_scrollbar(&self, pos: Point<Pixels>) -> bool {
        let Some(sb) = self.layout.borrow().scrollbar else {
            return false;
        };
        let x = f32::from(pos.x);
        let y = f32::from(pos.y);
        x >= sb.track_x
            && x <= sb.track_x + sb.track_w
            && y >= sb.track_y
            && y <= sb.track_y + sb.track_h
    }

    /// Handles left mouse-down on the vertical scrollbar track or thumb.
    /// Returns `Some(grab_offset_y)` when the scrollbar captured the drag.
    pub fn scrollbar_press(&mut self, pos: Point<Pixels>) -> Option<f32> {
        let sb = self.layout.borrow().scrollbar?;
        if !self.is_over_scrollbar(pos) {
            return None;
        }
        let y = f32::from(pos.y);
        let grab_offset = if y >= sb.thumb_y && y <= sb.thumb_y + sb.thumb_h {
            y - sb.thumb_y
        } else {
            sb.thumb_h * 0.5
        };
        self.apply_scrollbar_drag(sb, y, grab_offset);
        Some(grab_offset)
    }

    pub fn scrollbar_drag(&mut self, pos: Point<Pixels>, grab_offset_y: f32) {
        let Some(sb) = self.layout.borrow().scrollbar else {
            return;
        };
        self.apply_scrollbar_drag(sb, f32::from(pos.y), grab_offset_y);
    }

    fn apply_scrollbar_drag(&mut self, sb: ScrollbarMetrics, pointer_y: f32, grab_offset_y: f32) {
        let travel = (sb.track_h - sb.thumb_h).max(1.0);
        let progress = ((pointer_y - grab_offset_y - sb.track_y) / travel).clamp(0.0, 1.0) as f64;
        self.scroll_y = progress * sb.max_scroll;
    }

    /// Handles a left mouse-down click inside the editor canvas.
    /// Returns `true` if the click triggered an image load.
    pub fn handle_click(&mut self, pos: Point<Pixels>, extend: bool) -> bool {
        if !extend {
            let img_hit = self
                .layout
                .borrow()
                .image_hits
                .iter()
                .find_map(|ih| ih.bounds.contains(&pos).then_some(ih.key));
            if let Some(key) = img_hit {
                self.images.borrow_mut().allow_and_retry(key);
                self.paint_generation += 1;
                return true;
            }
        }

        self.set_caret_from_point(pos, extend);
        false
    }

    /// Toggles a Live Preview task checkbox at `pos` on right-click without moving the caret.
    pub fn toggle_checkbox_at(&mut self, pos: Point<Pixels>) -> bool {
        if self.read_only || self.view_mode != ViewMode::Live {
            return false;
        }
        let cb_hit = self.layout.borrow().checkboxes.iter().find_map(|cb| {
            cb.bounds
                .contains(&pos)
                .then(|| (cb.doc_line, cb.checkbox_range.clone(), cb.checked))
        });
        let Some((doc_line, range, checked)) = cb_hit else {
            return false;
        };
        let prev_sel = self.doc.selection();
        let line_start = self.doc.rope().byte_of_line(doc_line);
        let replacement = if checked { "[ ]" } else { "[x]" };
        if self
            .doc
            .replace_range(
                line_start + range.start,
                line_start + range.end,
                replacement,
            )
            .is_err()
        {
            return false;
        }
        let max_len = self.doc.byte_len();
        let _ = self.doc.set_selection(Selection {
            anchor: prev_sel.anchor.min(max_len),
            head: prev_sel.head.min(max_len),
        });
        self.live_line_unselected = true;
        self.block_source = None;
        self.refresh_find_if_active();
        true
    }

    pub fn set_caret_from_point(&mut self, pos: Point<Pixels>, extend: bool) {
        if let Some(target_offset) = self.hit_test_offset(pos) {
            self.set_caret(target_offset.min(self.doc.byte_len()), extend);
        }
    }

    pub fn select_word_at_point(&mut self, pos: Point<Pixels>) {
        if let Some(offset) = self.hit_test_offset(pos) {
            self.select_word_at(offset);
        }
    }

    pub fn begin_selection_drag(
        &mut self,
        pos: Point<Pixels>,
        extend: bool,
        double_click: bool,
    ) -> Option<SelectionDrag> {
        let by_word = double_click && !extend;
        if by_word {
            self.select_word_at(self.hit_test_offset(pos)?);
        } else if self.handle_click(pos, extend) {
            return None;
        }
        Some(SelectionDrag {
            doc_id: self.id,
            version: self.doc.version(),
            origin: self.doc.selection(),
            by_word,
        })
    }

    /// Returns false if the tab or document changed under the gesture.
    pub fn extend_selection_drag(&mut self, drag: SelectionDrag, pos: Point<Pixels>) -> bool {
        if self.id != drag.doc_id || self.doc.version() != drag.version {
            return false;
        }
        let Some(offset) = self.hit_test_offset(pos) else {
            return true;
        };
        let selection = if drag.by_word {
            let target = word_range_at(self.doc.rope(), offset);
            if target.start < drag.origin.anchor {
                Selection {
                    anchor: drag.origin.head,
                    head: target.start,
                }
            } else {
                Selection {
                    anchor: drag.origin.anchor,
                    head: target.end.max(drag.origin.head),
                }
            }
        } else {
            Selection {
                anchor: drag.origin.anchor,
                head: offset.min(self.doc.byte_len()),
            }
        };
        if self.doc.set_selection(selection).is_err() {
            return false;
        }
        self.live_line_unselected = false;
        self.ensure_caret_visible();
        true
    }

    pub fn select_word_at(&mut self, offset: usize) {
        let range = word_range_at(self.doc.rope(), offset);
        self.live_line_unselected = false;
        let _ = self.doc.set_selection(Selection {
            anchor: range.start,
            head: range.end,
        });
        self.ensure_caret_visible();
    }

    /// Returns the URL of an inline `[label](url)` link directly under `pos`, if any.
    pub fn link_at_point(&self, pos: Point<Pixels>) -> Option<String> {
        let py = f32::from(pos.y);
        let cache = self.layout.borrow();
        let row = cache.rows.iter().find(|r| {
            let top = f32::from(r.y);
            py >= top && py <= top + f32::from(r.height)
        })?;
        let doc_offset = row.offset_at(pos, false)?;
        drop(cache);

        let line_idx = self
            .doc
            .rope()
            .line_of_byte(doc_offset.min(self.doc.byte_len()));
        let line_start = self.doc.rope().byte_of_line(line_idx);
        let mut line = String::new();
        read_rope_line_into(self.doc.rope(), line_idx, &mut line);
        find_link_url_at_offset(&line, doc_offset.saturating_sub(line_start))
    }

    fn hit_test_offset(&self, pos: Point<Pixels>) -> Option<usize> {
        let cache = self.layout.borrow();
        if cache.rows.is_empty() {
            return None;
        }

        let mut best_row = &cache.rows[0];
        let mut best_dist = f32::MAX;
        for row in &cache.rows {
            let top = f32::from(row.y);
            let bottom = top + f32::from(row.height);
            let py = f32::from(pos.y);
            let dist = if py >= top && py <= bottom {
                0.0
            } else {
                (py - top).abs().min((py - bottom).abs())
            };
            if dist < best_dist {
                best_dist = dist;
                best_row = row;
            }
        }

        best_row
            .jump_to_offset
            .or_else(|| best_row.offset_at(pos, true))
            .or(Some(best_row.doc_line_start))
    }
}

/// Low-level custom GPUI `Element` rendering Raw mode or Live Preview with strict viewport culling.
pub struct EditorCanvas {
    pub doc_id: u64,
    rope: crop::Rope,
    view_mode: ViewMode,
    live_line_unselected: bool,
    selection: Selection,
    scroll_y: f64,
    soft_wrap: bool,
    show_line_numbers: bool,
    font_size: f32,
    line_height: f32,
    focused: bool,
    theme: EditorTheme,
    highlight: Option<HighlightResult>,
    block_index: LiveBlockIndex,
    find_matches: Vec<Range<usize>>,
    active_match: Option<usize>,
    diagrams: Rc<RefCell<DiagramCache>>,
    images: Rc<RefCell<ImageCache>>,
    doc_base_dir: Option<PathBuf>,
    remote_image_policy: RemoteImagePolicy,
    remote_image_policy_ready: bool,
    layout: Rc<RefCell<LayoutCache>>,
}

impl EditorCanvas {
    pub fn from_buffer(buffer: &mut EditorBuffer, theme: EditorTheme, focused: bool) -> Self {
        let block_index = if buffer.view_mode == ViewMode::Live {
            buffer.ensure_block_index().clone()
        } else {
            LiveBlockIndex::default()
        };

        Self {
            doc_id: buffer.id,
            rope: buffer.doc.snapshot(),
            view_mode: buffer.view_mode,
            live_line_unselected: buffer.live_line_unselected,
            selection: buffer.doc.selection(),
            scroll_y: buffer.scroll_y,
            soft_wrap: buffer.soft_wrap,
            show_line_numbers: buffer.show_line_numbers,
            font_size: buffer.font_size,
            line_height: buffer.line_height,
            focused,
            theme,
            highlight: buffer.highlight.clone(),
            block_index,
            find_matches: buffer.find_matches.clone(),
            active_match: buffer.active_match,
            diagrams: Rc::clone(&buffer.diagrams),
            images: Rc::clone(&buffer.images),
            doc_base_dir: buffer
                .doc
                .path()
                .and_then(|p| p.parent().map(Path::to_path_buf)),
            remote_image_policy: buffer.remote_image_policy,
            remote_image_policy_ready: buffer.remote_image_policy_ready,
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
            size: size(
                gpui_kit::relative(1.0).into(),
                gpui_kit::relative(1.0).into(),
            ),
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
        let total_lines = md_core::document::editor_line_count(&self.rope);
        let base_lh = px(self.line_height);
        let base_fs = px(self.font_size);
        let mono_font = default_mono_font();
        let ui_font = default_ui_font();

        let sample = window.text_system().shape_line(
            SharedString::from("0"),
            base_fs,
            &[TextRun {
                len: 1,
                font: mono_font.clone(),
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
            px(digits.max(3) as f32 * char_advance + GUTTER_PADDING_X * 2.0)
        } else {
            px(0.0)
        };

        let text_origin_x = bounds.origin.x + gutter_width + px(TEXT_PADDING_X);
        let content_width =
            (bounds.size.width - gutter_width - px(TEXT_PADDING_X * 2.0)).max(px(64.0));
        let max_wrap_chars = if self.soft_wrap {
            ((f32::from(content_width) / char_advance).floor() as usize).max(16)
        } else {
            usize::MAX
        };

        // Background fill and gutter separator
        window.paint_quad(fill(bounds, self.theme.window_bg));
        if self.show_line_numbers {
            let divider_bounds = Bounds {
                origin: point(bounds.origin.x + gutter_width, bounds.origin.y),
                size: size(px(1.0), bounds.size.height),
            };
            window.paint_quad(fill(divider_bounds, self.theme.border));
        }

        let height_key = HeightCacheKey {
            line_count: total_lines,
            view_mode: if self.view_mode == ViewMode::Live {
                0
            } else {
                1
            },
            font_size_bits: self.font_size.to_bits(),
            line_height_bits: self.line_height.to_bits(),
        };
        let (sub_pixel_y, render_start, overscan_h) = {
            let mut cache = self.layout.borrow_mut();
            if cache.height_key != height_key {
                cache.height_overrides.clear();
                cache.height_key = height_key;
            }
            let (first, sub) = cache.line_at_scroll_y(self.scroll_y, total_lines, self.line_height);
            let mut start = first;
            let mut back_h = 0.0f32;
            let mut back = 0usize;
            while start > 0 && back < OVERSCAN_LINES {
                start -= 1;
                back_h += cache.line_height_for(start, self.line_height);
                back += 1;
            }
            (sub, start, back_h)
        };

        let visible_count =
            ((f32::from(bounds.size.height) / self.line_height).ceil() as usize).saturating_add(1);
        let base_y = bounds.origin.y + px(TEXT_PADDING_Y - sub_pixel_y);

        let (sel_start, sel_end) = self.selection.range();
        let caret = self.selection.head.min(self.rope.byte_len());
        let caret_line = self.rope.line_of_byte(caret);
        let sel_first_line = self.rope.line_of_byte(sel_start.min(self.rope.byte_len()));
        let sel_last_line = self.rope.line_of_byte(sel_end.min(self.rope.byte_len()));

        let mut painted_rows: Vec<PaintedRow> = Vec::with_capacity(visible_count + OVERSCAN_LINES);
        let mut checkboxes: Vec<CheckboxHit> = Vec::new();
        let mut image_hits: Vec<ImageHit> = Vec::new();
        let mut measured_heights: Vec<(usize, f32)> =
            Vec::with_capacity(visible_count + OVERSCAN_LINES);
        let mut cursor_y = base_y - px(overscan_h);
        let max_y = bounds.origin.y + bounds.size.height + base_lh * 2.0;
        let min_y = bounds.origin.y - base_lh * 6.0;

        let mut doc_line = render_start;
        while doc_line < total_lines {
            if cursor_y > max_y {
                break;
            }
            let line_y_before = cursor_y;

            let line_start = line_byte_start(&self.rope, doc_line);
            let line_text = read_line_string(&self.rope, doc_line);
            let suppress_active = self.view_mode == ViewMode::Live && self.live_line_unselected;
            let line_is_active = !suppress_active
                && (doc_line == caret_line
                    || (!self.selection.is_collapsed()
                        && doc_line >= sel_first_line
                        && doc_line <= sel_last_line));

            let line_kind = if self.view_mode == ViewMode::Live && !line_is_active {
                classify_line(doc_line, &line_text, &self.block_index)
            } else {
                LineKind::Normal
            };

            // Collapsed SVG block rendering for inactive Mermaid and display Math blocks.
            if let LineKind::MermaidLine {
                group_idx,
                is_first,
            }
            | LineKind::MathLine {
                group_idx,
                is_first,
            } = &line_kind
            {
                let group = &self.block_index.groups[*group_idx];
                let group_active = !suppress_active
                    && ((sel_first_line <= group.end_line && sel_last_line >= group.start_line)
                        || (caret_line >= group.start_line && caret_line <= group.end_line));

                if !group_active {
                    if *is_first {
                        let is_mermaid = matches!(line_kind, LineKind::MermaidLine { .. });
                        let body_text = collect_group_body(&self.rope, group, is_mermaid);
                        let key = hash_diagram(
                            if is_mermaid { "mermaid" } else { "math" },
                            &body_text,
                            self.theme.is_dark,
                        );
                        let dark = self.theme.is_dark;
                        let rendered = self.diagrams.borrow_mut().request(key, cx, move || {
                            if is_mermaid {
                                render_mermaid_svg(&body_text, dark)
                            } else {
                                Some(render_math_svg(&body_text, dark))
                            }
                        });
                        if let Some(cached) = rendered {
                            let max_w = f32::from(content_width).max(120.0);
                            let scale = (max_w / cached.width as f32).min(1.0);
                            let draw_w = px(cached.width as f32 * scale);
                            let draw_h = px(cached.height as f32 * scale);
                            let block_bounds = Bounds {
                                origin: point(text_origin_x, cursor_y + px(4.0)),
                                size: size(draw_w, draw_h),
                            };
                            if cursor_y + draw_h >= min_y {
                                paint_gutter_number(
                                    window,
                                    cx,
                                    self.show_line_numbers,
                                    doc_line,
                                    false,
                                    bounds.origin.x,
                                    gutter_width,
                                    cursor_y,
                                    base_lh,
                                    self.font_size,
                                    &mono_font,
                                    self.theme,
                                );
                                let _ = window.paint_image(
                                    block_bounds,
                                    block_bounds,
                                    Corners::all(px(6.0)),
                                    cached.image,
                                    0,
                                    false,
                                );
                                painted_rows.push(PaintedRow {
                                    y: cursor_y,
                                    height: draw_h + px(12.0),
                                    text_x: text_origin_x,
                                    doc_line_start: line_start,
                                    seg_byte_start: 0,
                                    seg_byte_end: 0,
                                    live_map: None,
                                    shaped: None,
                                    jump_to_offset: Some(line_start),
                                });
                            }
                            let block_h = draw_h + px(12.0);
                            cursor_y += block_h;
                            measured_heights.push((group.start_line, f32::from(block_h)));
                            for hidden_line in (group.start_line + 1)..=group.end_line {
                                measured_heights.push((hidden_line, 0.0));
                            }
                            doc_line = group.end_line + 1;
                            continue;
                        }
                        // Fallback for unsupported Mermaid diagram types: render highlighted code.
                        cursor_y = self.paint_code_line(
                            window,
                            cx,
                            &mut painted_rows,
                            bounds,
                            gutter_width,
                            text_origin_x,
                            content_width,
                            doc_line,
                            line_start,
                            &line_text,
                            Some("mermaid"),
                            cursor_y,
                            base_lh,
                            base_fs,
                            &mono_font,
                            min_y,
                        );
                        doc_line += 1;
                        continue;
                    }
                    // Subsequent lines of a rendered SVG block are already visually consumed.
                    doc_line += 1;
                    continue;
                }
            }

            // Standalone image or README badge row (`![alt](url)` / `[![alt](url)](link)`)
            if should_render_images(self.view_mode, line_is_active, &line_kind) {
                let imgs = parse_line_images(&line_text);
                if !imgs.is_empty() {
                    let max_w = f32::from(content_width).max(120.0);
                    let row_start_y = cursor_y;
                    let mut x = text_origin_x;
                    let mut y = cursor_y + px(4.0);
                    let mut row_h = px(0.0);
                    let gap = px(8.0);
                    let base_dir = self.doc_base_dir.as_deref();

                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                    }

                    for img in &imgs {
                        let key = hash_image(&img.url, base_dir);
                        let state = self.images.borrow_mut().request_or_get(
                            img,
                            base_dir,
                            self.remote_image_policy,
                            self.remote_image_policy_ready,
                            2.0,
                        );
                        match state {
                            ImageLookup::Loaded(cached) => {
                                let scale = (max_w / cached.width as f32).min(1.0);
                                let draw_w = px((cached.width as f32 * scale).max(1.0));
                                let draw_h = px((cached.height as f32 * scale).max(1.0));
                                if x > text_origin_x && x + draw_w > text_origin_x + content_width {
                                    x = text_origin_x;
                                    y += row_h + gap;
                                    row_h = px(0.0);
                                }
                                let img_bounds = Bounds {
                                    origin: point(x, y),
                                    size: size(draw_w, draw_h),
                                };
                                if y + draw_h >= min_y && y <= max_y {
                                    let _ = window.paint_image(
                                        img_bounds,
                                        img_bounds,
                                        Corners::all(px(4.0)),
                                        cached.image,
                                        0,
                                        false,
                                    );
                                }
                                x += draw_w + gap;
                                if draw_h > row_h {
                                    row_h = draw_h;
                                }
                            }
                            ImageLookup::Deferred
                            | ImageLookup::Loading
                            | ImageLookup::Failed(_) => {
                                let label = if img.alt.is_empty() {
                                    img.url.as_str()
                                } else {
                                    img.alt.as_str()
                                };
                                let short_label: String = label.chars().take(60).collect();
                                let (text, clickable, text_color) = match &state {
                                    ImageLookup::Deferred => (
                                        format!("Click to load image: {short_label}"),
                                        true,
                                        self.theme.syn_link,
                                    ),
                                    ImageLookup::Loading => (
                                        format!("Loading image: {short_label}..."),
                                        false,
                                        self.theme.fg_muted,
                                    ),
                                    ImageLookup::Failed(err) => (
                                        format!(
                                            "Image unavailable ({err}): {short_label} (click to retry)"
                                        ),
                                        true,
                                        self.theme.diff_remove,
                                    ),
                                    ImageLookup::Loaded(_) => unreachable!(),
                                };
                                let runs = vec![TextRun {
                                    len: text.len(),
                                    font: ui_font.clone(),
                                    color: text_color,
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                }];
                                let shaped = window.text_system().shape_line(
                                    SharedString::from(text),
                                    px((self.font_size - 1.5).max(10.0)),
                                    &runs,
                                    None,
                                );
                                let pad_x = px(10.0);
                                let pill_w = (shaped.width + pad_x * 2.0).min(content_width);
                                let pill_h = base_lh + px(8.0);
                                if x > text_origin_x && x + pill_w > text_origin_x + content_width {
                                    x = text_origin_x;
                                    y += row_h + gap;
                                    row_h = px(0.0);
                                }
                                let pill_bounds = Bounds {
                                    origin: point(x, y),
                                    size: size(pill_w, pill_h),
                                };
                                if y + pill_h >= min_y && y <= max_y {
                                    window.paint_quad(gpui_kit::quad(
                                        pill_bounds,
                                        Corners::all(px(6.0)),
                                        self.theme.code_bg,
                                        gpui_kit::Edges::all(px(1.0)),
                                        self.theme.border,
                                        gpui_kit::BorderStyle::Solid,
                                    ));
                                    let _ = shaped.paint(
                                        point(x + pad_x, y + px(4.0)),
                                        base_lh,
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                    if clickable {
                                        image_hits.push(ImageHit {
                                            bounds: pill_bounds,
                                            key,
                                        });
                                    }
                                }
                                x += pill_w + gap;
                                if pill_h > row_h {
                                    row_h = pill_h;
                                }
                            }
                        }
                    }

                    let total_h = (y - row_start_y) + row_h + px(6.0);
                    if row_start_y + total_h >= min_y {
                        painted_rows.push(PaintedRow {
                            y: row_start_y,
                            height: total_h,
                            text_x: text_origin_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: 0,
                            live_map: None,
                            shaped: None,
                            jump_to_offset: Some(line_start),
                        });
                    }
                    cursor_y = row_start_y + total_h;
                    measured_heights.push((doc_line, f32::from(total_h)));
                    doc_line += 1;
                    continue;
                }

                // Prose line containing one or more inline `![alt](url)` images.
                if let Some(segments) = split_inline_segments(&line_text) {
                    let row_start_y = cursor_y;
                    let mut x = text_origin_x;
                    let mut y = cursor_y;
                    let mut row_h = base_lh;
                    let base_dir = self.doc_base_dir.as_deref();
                    let max_inline_h = (self.line_height * 1.4).max(24.0);
                    let max_inline_w = (f32::from(content_width) * 0.5).max(80.0);
                    let chip_gap = px(4.0);

                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                    }

                    for seg in &segments {
                        match seg {
                            InlineSegment::Text(raw_piece) => {
                                let live_map = project_inline_line(raw_piece, 0);
                                if live_map.display_text.is_empty() {
                                    continue;
                                }
                                let runs = build_live_runs(
                                    &live_map.display_text,
                                    0,
                                    &live_map.spans,
                                    &ui_font,
                                    &mono_font,
                                    self.theme,
                                    self.theme.fg,
                                    false,
                                    false,
                                );
                                let shaped = window.text_system().shape_line(
                                    SharedString::from(live_map.display_text),
                                    base_fs,
                                    &runs,
                                    None,
                                );
                                if x > text_origin_x
                                    && x + shaped.width > text_origin_x + content_width
                                {
                                    x = text_origin_x;
                                    y += row_h + px(2.0);
                                    row_h = base_lh;
                                }
                                if y + base_lh >= min_y && y <= max_y {
                                    let text_y = y + (row_h - base_lh) * 0.5;
                                    paint_shaped_line(
                                        &shaped,
                                        point(x, text_y),
                                        base_lh,
                                        window,
                                        cx,
                                    );
                                }
                                x += shaped.width;
                            }
                            InlineSegment::Image(img) => {
                                let key = hash_image(&img.url, base_dir);
                                let state = self.images.borrow_mut().request_or_get(
                                    img,
                                    base_dir,
                                    self.remote_image_policy,
                                    self.remote_image_policy_ready,
                                    2.0,
                                );
                                match state {
                                    ImageLookup::Loaded(cached) => {
                                        let sx = max_inline_w / cached.width.max(1) as f32;
                                        let sy = max_inline_h / cached.height.max(1) as f32;
                                        let scale = sx.min(sy).min(1.0);
                                        let draw_w = px((cached.width as f32 * scale).max(1.0));
                                        let draw_h = px((cached.height as f32 * scale).max(1.0));
                                        if x > text_origin_x
                                            && x + draw_w > text_origin_x + content_width
                                        {
                                            x = text_origin_x;
                                            y += row_h + px(2.0);
                                            row_h = base_lh;
                                        }
                                        if draw_h > row_h {
                                            row_h = draw_h;
                                        }
                                        let img_y = y + (row_h - draw_h) * 0.5;
                                        let img_bounds = Bounds {
                                            origin: point(x, img_y),
                                            size: size(draw_w, draw_h),
                                        };
                                        if img_y + draw_h >= min_y && img_y <= max_y {
                                            let _ = window.paint_image(
                                                img_bounds,
                                                img_bounds,
                                                Corners::all(px(3.0)),
                                                cached.image,
                                                0,
                                                false,
                                            );
                                        }
                                        x += draw_w + chip_gap;
                                    }
                                    ImageLookup::Deferred
                                    | ImageLookup::Loading
                                    | ImageLookup::Failed(_) => {
                                        let label = if img.alt.is_empty() {
                                            "image"
                                        } else {
                                            img.alt.as_str()
                                        };
                                        let short: String = label.chars().take(32).collect();
                                        let (text, clickable, text_color) = match &state {
                                            ImageLookup::Deferred => (
                                                format!("Load: {short}"),
                                                true,
                                                self.theme.syn_link,
                                            ),
                                            ImageLookup::Loading => (
                                                format!("Loading: {short}..."),
                                                false,
                                                self.theme.fg_muted,
                                            ),
                                            ImageLookup::Failed(_) => (
                                                format!("Retry: {short}"),
                                                true,
                                                self.theme.diff_remove,
                                            ),
                                            ImageLookup::Loaded(_) => unreachable!(),
                                        };
                                        let runs = vec![TextRun {
                                            len: text.len(),
                                            font: ui_font.clone(),
                                            color: text_color,
                                            background_color: None,
                                            underline: None,
                                            strikethrough: None,
                                        }];
                                        let shaped = window.text_system().shape_line(
                                            SharedString::from(text),
                                            px((self.font_size - 2.0).max(10.0)),
                                            &runs,
                                            None,
                                        );
                                        let pad_x = px(6.0);
                                        let chip_w =
                                            (shaped.width + pad_x * 2.0).min(content_width);
                                        let chip_h = base_lh;
                                        if x > text_origin_x
                                            && x + chip_w > text_origin_x + content_width
                                        {
                                            x = text_origin_x;
                                            y += row_h + px(2.0);
                                            row_h = base_lh;
                                        }
                                        let chip_y = y + (row_h - chip_h) * 0.5;
                                        let chip_bounds = Bounds {
                                            origin: point(x, chip_y),
                                            size: size(chip_w, chip_h),
                                        };
                                        if chip_y + chip_h >= min_y && chip_y <= max_y {
                                            window.paint_quad(gpui_kit::quad(
                                                chip_bounds,
                                                Corners::all(px(4.0)),
                                                self.theme.code_bg,
                                                gpui_kit::Edges::all(px(1.0)),
                                                self.theme.border,
                                                gpui_kit::BorderStyle::Solid,
                                            ));
                                            let _ = shaped.paint(
                                                point(x + pad_x, chip_y + px(1.0)),
                                                chip_h,
                                                TextAlign::Left,
                                                None,
                                                window,
                                                cx,
                                            );
                                            if clickable {
                                                image_hits.push(ImageHit {
                                                    bounds: chip_bounds,
                                                    key,
                                                });
                                            }
                                        }
                                        x += chip_w + chip_gap;
                                    }
                                }
                            }
                        }
                    }

                    let total_h = (y - row_start_y) + row_h + px(4.0);
                    if row_start_y + total_h >= min_y {
                        painted_rows.push(PaintedRow {
                            y: row_start_y,
                            height: total_h,
                            text_x: text_origin_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: 0,
                            live_map: None,
                            shaped: None,
                            jump_to_offset: Some(line_start),
                        });
                    }
                    cursor_y = row_start_y + total_h;
                    measured_heights.push((doc_line, f32::from(total_h)));
                    doc_line += 1;
                    continue;
                }
            }

            match line_kind {
                LineKind::HorizontalRule => {
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let rule_bounds = Bounds {
                            origin: point(text_origin_x, cursor_y + base_lh * 0.5),
                            size: size(content_width, px(1.0)),
                        };
                        window.paint_quad(fill(rule_bounds, self.theme.rule_color));
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: base_lh,
                            text_x: text_origin_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: line_text.len(),
                            live_map: None,
                            shaped: None,
                            jump_to_offset: Some(line_start),
                        });
                    }
                    cursor_y += base_lh;
                }
                LineKind::Heading {
                    level,
                    content_start,
                } => {
                    let (scale, extra_after, rule) = heading_metrics(level);
                    let h_fs = px(self.font_size * scale);
                    let h_lh = px((self.line_height * scale * 0.92).max(self.line_height + 2.0));
                    let live_map =
                        self.layout
                            .borrow_mut()
                            .lines
                            .project(doc_line, &line_text, content_start);

                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            h_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let runs = build_live_runs(
                            &live_map.display_text,
                            0,
                            &live_map.spans,
                            &ui_font,
                            &mono_font,
                            self.theme,
                            self.theme.syn_heading,
                            true,
                            false,
                        );
                        let find_spans = self.live_find_spans(
                            line_start,
                            &live_map,
                            0..live_map.display_text.len(),
                        );
                        let runs = apply_find_to_runs(runs, &find_spans, self.theme);
                        let shaped = window.text_system().shape_line(
                            SharedString::from(live_map.display_text.clone()),
                            h_fs,
                            &runs,
                            None,
                        );
                        paint_inline_code_bgs(
                            window,
                            &shaped,
                            text_origin_x,
                            cursor_y,
                            h_lh,
                            0,
                            &live_map.spans,
                            self.theme.inline_code_bg,
                        );
                        paint_shaped_line(
                            &shaped,
                            point(text_origin_x, cursor_y),
                            h_lh,
                            window,
                            cx,
                        );
                        if rule {
                            let rb = Bounds {
                                origin: point(text_origin_x, cursor_y + h_lh + px(2.0)),
                                size: size(content_width, px(1.0)),
                            };
                            window.paint_quad(fill(rb, self.theme.rule_color));
                        }
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: h_lh + px(extra_after),
                            text_x: text_origin_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: live_map.display_text.len(),
                            live_map: Some(live_map),
                            shaped: Some(RowText::Single(Arc::clone(&shaped))),
                            jump_to_offset: None,
                        });
                    }
                    cursor_y += h_lh + px(extra_after);
                }
                LineKind::Blockquote {
                    depth,
                    content_start,
                } => {
                    let indent = depth as f32 * 14.0;
                    let live_map =
                        self.layout
                            .borrow_mut()
                            .lines
                            .project(doc_line, &line_text, content_start);
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        for d in 0..depth {
                            let bar = Bounds {
                                origin: point(
                                    text_origin_x + px(d as f32 * 14.0),
                                    cursor_y + px(2.0),
                                ),
                                size: size(px(3.0), base_lh - px(4.0)),
                            };
                            window.paint_quad(fill(bar, self.theme.quote_bar));
                        }
                        let q_x = text_origin_x + px(indent + 4.0);
                        let runs = build_live_runs(
                            &live_map.display_text,
                            0,
                            &live_map.spans,
                            &ui_font,
                            &mono_font,
                            self.theme,
                            self.theme.syn_quote,
                            false,
                            true,
                        );
                        let find_spans = self.live_find_spans(
                            line_start,
                            &live_map,
                            0..live_map.display_text.len(),
                        );
                        let runs = apply_find_to_runs(runs, &find_spans, self.theme);
                        let shaped = window.text_system().shape_line(
                            SharedString::from(live_map.display_text.clone()),
                            base_fs,
                            &runs,
                            None,
                        );
                        paint_shaped_line(&shaped, point(q_x, cursor_y), base_lh, window, cx);
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: base_lh,
                            text_x: q_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: live_map.display_text.len(),
                            live_map: Some(live_map),
                            shaped: Some(RowText::Single(Arc::clone(&shaped))),
                            jump_to_offset: None,
                        });
                    }
                    cursor_y += base_lh;
                }
                LineKind::BulletList {
                    indent_px,
                    content_start,
                } => {
                    let live_map =
                        self.layout
                            .borrow_mut()
                            .lines
                            .project(doc_line, &line_text, content_start);
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let dot_bounds = Bounds {
                            origin: point(
                                text_origin_x + px(indent_px + 4.0),
                                cursor_y + base_lh * 0.5 - px(2.5),
                            ),
                            size: size(px(5.0), px(5.0)),
                        };
                        window.paint_quad(fill(dot_bounds, self.theme.syn_marker));
                        let lx = text_origin_x + px(indent_px + 18.0);
                        let runs = build_live_runs(
                            &live_map.display_text,
                            0,
                            &live_map.spans,
                            &ui_font,
                            &mono_font,
                            self.theme,
                            self.theme.fg,
                            false,
                            false,
                        );
                        let find_spans = self.live_find_spans(
                            line_start,
                            &live_map,
                            0..live_map.display_text.len(),
                        );
                        let runs = apply_find_to_runs(runs, &find_spans, self.theme);
                        let shaped = window.text_system().shape_line(
                            SharedString::from(live_map.display_text.clone()),
                            base_fs,
                            &runs,
                            None,
                        );
                        paint_inline_code_bgs(
                            window,
                            &shaped,
                            lx,
                            cursor_y,
                            base_lh,
                            0,
                            &live_map.spans,
                            self.theme.inline_code_bg,
                        );
                        paint_shaped_line(&shaped, point(lx, cursor_y), base_lh, window, cx);
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: base_lh,
                            text_x: lx,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: live_map.display_text.len(),
                            live_map: Some(live_map),
                            shaped: Some(RowText::Single(Arc::clone(&shaped))),
                            jump_to_offset: None,
                        });
                    }
                    cursor_y += base_lh;
                }
                LineKind::OrderedList {
                    number,
                    indent_px,
                    content_start,
                } => {
                    let live_map =
                        self.layout
                            .borrow_mut()
                            .lines
                            .project(doc_line, &line_text, content_start);
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let marker_runs = vec![TextRun {
                            len: number.len(),
                            font: ui_font.clone(),
                            color: self.theme.syn_marker,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }];
                        let marker_shaped = window.text_system().shape_line(
                            SharedString::from(number.clone()),
                            base_fs,
                            &marker_runs,
                            None,
                        );
                        let marker_w = f32::from(marker_shaped.width).max(14.0);
                        paint_shaped_line(
                            &marker_shaped,
                            point(text_origin_x + px(indent_px), cursor_y),
                            base_lh,
                            window,
                            cx,
                        );
                        let lx = text_origin_x + px(indent_px + marker_w + 6.0);
                        let runs = build_live_runs(
                            &live_map.display_text,
                            0,
                            &live_map.spans,
                            &ui_font,
                            &mono_font,
                            self.theme,
                            self.theme.fg,
                            false,
                            false,
                        );
                        let find_spans = self.live_find_spans(
                            line_start,
                            &live_map,
                            0..live_map.display_text.len(),
                        );
                        let runs = apply_find_to_runs(runs, &find_spans, self.theme);
                        let shaped = window.text_system().shape_line(
                            SharedString::from(live_map.display_text.clone()),
                            base_fs,
                            &runs,
                            None,
                        );
                        paint_inline_code_bgs(
                            window,
                            &shaped,
                            lx,
                            cursor_y,
                            base_lh,
                            0,
                            &live_map.spans,
                            self.theme.inline_code_bg,
                        );
                        paint_shaped_line(&shaped, point(lx, cursor_y), base_lh, window, cx);
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: base_lh,
                            text_x: lx,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: live_map.display_text.len(),
                            live_map: Some(live_map),
                            shaped: Some(RowText::Single(Arc::clone(&shaped))),
                            jump_to_offset: None,
                        });
                    }
                    cursor_y += base_lh;
                }
                LineKind::TaskItem {
                    checked,
                    indent_px,
                    checkbox_range,
                    content_start,
                } => {
                    let live_map =
                        self.layout
                            .borrow_mut()
                            .lines
                            .project(doc_line, &line_text, content_start);
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let cb_size = px(14.0);
                        let cb_bounds = Bounds {
                            origin: point(
                                text_origin_x + px(indent_px),
                                cursor_y + (base_lh - cb_size) * 0.5,
                            ),
                            size: size(cb_size, cb_size),
                        };
                        let border_color = if checked {
                            self.theme.checkbox_fg
                        } else {
                            self.theme.syn_marker
                        };
                        window.paint_quad(fill(cb_bounds, border_color));
                        let inner = Bounds {
                            origin: point(
                                cb_bounds.origin.x + px(1.5),
                                cb_bounds.origin.y + px(1.5),
                            ),
                            size: size(cb_size - px(3.0), cb_size - px(3.0)),
                        };
                        window.paint_quad(fill(
                            inner,
                            if checked {
                                self.theme.checkbox_fg
                            } else {
                                self.theme.window_bg
                            },
                        ));
                        if checked {
                            let mark = window.text_system().shape_line(
                                SharedString::from("✓"),
                                px(11.0),
                                &[TextRun {
                                    len: "✓".len(),
                                    font: ui_font.clone(),
                                    color: self.theme.window_bg,
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                }],
                                None,
                            );
                            let _ = mark.paint(
                                point(cb_bounds.origin.x + px(2.5), cb_bounds.origin.y - px(2.0)),
                                cb_size,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                        checkboxes.push(CheckboxHit {
                            bounds: cb_bounds,
                            doc_line,
                            checkbox_range,
                            checked,
                        });
                    }
                    let inset = px(indent_px + 22.0);
                    let lx = text_origin_x + inset;
                    let runs = build_live_runs(
                        &live_map.display_text,
                        0,
                        &live_map.spans,
                        &ui_font,
                        &mono_font,
                        self.theme,
                        if checked {
                            self.theme.fg_muted
                        } else {
                            self.theme.fg
                        },
                        false,
                        false,
                    );
                    let find_spans =
                        self.live_find_spans(line_start, &live_map, 0..live_map.display_text.len());
                    let runs = apply_find_to_runs(runs, &find_spans, self.theme);
                    let available = (content_width - inset).max(px(1.));
                    let text = SharedString::from(live_map.display_text.clone());
                    let wrapped = if self.soft_wrap {
                        window
                            .text_system()
                            .shape_text(text.clone(), base_fs, &runs, Some(available), None)
                            .ok()
                            .and_then(|mut lines| lines.pop())
                    } else {
                        None
                    };
                    let origin = point(lx, cursor_y);
                    let height = wrapped
                        .as_ref()
                        .map_or(base_lh, |line| line.size(base_lh).height);
                    if cursor_y + height >= min_y {
                        let shaped = if let Some(line) = wrapped {
                            let _ = line.paint_background(
                                origin,
                                base_lh,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                            let _ = line.paint(origin, base_lh, TextAlign::Left, None, window, cx);
                            RowText::Wrapped {
                                line: Arc::clone(&line),
                                line_height: base_lh,
                            }
                        } else {
                            let line = window.text_system().shape_line(text, base_fs, &runs, None);
                            paint_shaped_line(&line, origin, base_lh, window, cx);
                            RowText::Single(Arc::clone(&line))
                        };
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height,
                            text_x: lx,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: live_map.display_text.len(),
                            live_map: Some(live_map),
                            shaped: Some(shaped),
                            jump_to_offset: None,
                        });
                    }
                    cursor_y += height;
                }
                LineKind::CodeOpen { language } => {
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let card_bounds = Bounds {
                            origin: point(text_origin_x - px(4.0), cursor_y + px(2.0)),
                            size: size(content_width + px(8.0), base_lh),
                        };
                        window.paint_quad(fill(card_bounds, self.theme.code_bg));
                        let label = language.unwrap_or_else(|| "code".to_owned());
                        let shaped = window.text_system().shape_line(
                            SharedString::from(label.clone()),
                            px(11.5),
                            &[TextRun {
                                len: label.len(),
                                font: mono_font.clone(),
                                color: self.theme.fg_muted,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                        );
                        let _ = shaped.paint(
                            point(text_origin_x + px(8.0), cursor_y + px(2.0)),
                            base_lh,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: base_lh,
                            text_x: text_origin_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: line_text.len(),
                            live_map: None,
                            shaped: None,
                            jump_to_offset: Some(line_start),
                        });
                    }
                    cursor_y += base_lh;
                }
                LineKind::CodeClose => {
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh * 0.5,
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let card_bounds = Bounds {
                            origin: point(text_origin_x - px(4.0), cursor_y),
                            size: size(content_width + px(8.0), base_lh * 0.45),
                        };
                        window.paint_quad(fill(card_bounds, self.theme.code_bg));
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: base_lh * 0.5,
                            text_x: text_origin_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: line_text.len(),
                            live_map: None,
                            shaped: None,
                            jump_to_offset: Some(line_start),
                        });
                    }
                    cursor_y += base_lh * 0.5;
                }
                LineKind::CodeBody { language } => {
                    cursor_y = self.paint_code_line(
                        window,
                        cx,
                        &mut painted_rows,
                        bounds,
                        gutter_width,
                        text_origin_x,
                        content_width,
                        doc_line,
                        line_start,
                        &line_text,
                        language.as_deref(),
                        cursor_y,
                        base_lh,
                        base_fs,
                        &mono_font,
                        min_y,
                    );
                }
                LineKind::TableRow {
                    group_idx,
                    cells,
                    is_header,
                    is_separator,
                } => {
                    if is_separator {
                        doc_line += 1;
                        continue;
                    }
                    let col_widths = match &self.block_index.groups[group_idx].kind {
                        BlockGroupKind::Table { col_widths } => col_widths.as_slice(),
                        _ => &[],
                    };
                    if cursor_y >= min_y {
                        paint_gutter_number(
                            window,
                            cx,
                            self.show_line_numbers,
                            doc_line,
                            false,
                            bounds.origin.x,
                            gutter_width,
                            cursor_y,
                            base_lh + px(4.0),
                            self.font_size,
                            &mono_font,
                            self.theme,
                        );
                        let row_h = base_lh + px(4.0);
                        let total_chars: usize =
                            col_widths.iter().sum::<usize>() + col_widths.len() * 3;
                        let table_w = px((total_chars as f32 * char_advance + 16.0)
                            .min(f32::from(content_width)));
                        let row_bounds = Bounds {
                            origin: point(text_origin_x, cursor_y),
                            size: size(table_w, row_h),
                        };
                        if is_header {
                            window.paint_quad(fill(row_bounds, self.theme.table_header_bg));
                        }
                        let bottom_border = Bounds {
                            origin: point(text_origin_x, cursor_y + row_h - px(1.0)),
                            size: size(table_w, px(1.0)),
                        };
                        window.paint_quad(fill(bottom_border, self.theme.border));

                        let mut cx_off = text_origin_x + px(8.0);
                        for (ci, cw) in col_widths.iter().enumerate() {
                            if cx_off >= bounds.origin.x + bounds.size.width {
                                break;
                            }
                            let cell_w = px((*cw as f32 * char_advance + 16.0).min(360.0));
                            let raw_cell = cells.get(ci).map(String::as_str).unwrap_or("");
                            let cell_map = project_inline_line(raw_cell, 0);
                            let runs = build_live_runs(
                                &cell_map.display_text,
                                0,
                                &cell_map.spans,
                                &ui_font,
                                &mono_font,
                                self.theme,
                                self.theme.fg,
                                is_header,
                                false,
                            );
                            let cell_find = self.live_find_spans(
                                line_start,
                                &cell_map,
                                0..cell_map.display_text.len(),
                            );
                            let runs = apply_find_to_runs(runs, &cell_find, self.theme);
                            let shaped = window.text_system().shape_line(
                                SharedString::from(cell_map.display_text),
                                px(self.font_size - 0.5),
                                &runs,
                                None,
                            );
                            paint_shaped_line(
                                &shaped,
                                point(cx_off, cursor_y + px(2.0)),
                                base_lh,
                                window,
                                cx,
                            );
                            cx_off += cell_w;
                            if ci + 1 < col_widths.len() {
                                let vline = Bounds {
                                    origin: point(cx_off - px(8.0), cursor_y),
                                    size: size(px(1.0), row_h),
                                };
                                window.paint_quad(fill(vline, self.theme.border));
                            }
                        }
                        painted_rows.push(PaintedRow {
                            y: cursor_y,
                            height: row_h,
                            text_x: text_origin_x,
                            doc_line_start: line_start,
                            seg_byte_start: 0,
                            seg_byte_end: line_text.len(),
                            live_map: None,
                            shaped: None,
                            jump_to_offset: Some(line_start),
                        });
                    }
                    cursor_y += base_lh + px(4.0);
                }
                LineKind::Normal | LineKind::MermaidLine { .. } | LineKind::MathLine { .. } => {
                    // Active line (or Raw mode): lossless raw Markdown with syntax highlighting.
                    // Inactive normal paragraph line in Live mode: hide inline markers cleanly.
                    let use_live_inline = self.view_mode == ViewMode::Live && !line_is_active;
                    if use_live_inline {
                        let live_map = self
                            .layout
                            .borrow_mut()
                            .lines
                            .project(doc_line, &line_text, 0);
                        let wrapped = self.layout.borrow_mut().lines.wrap(
                            doc_line,
                            &live_map.display_text,
                            max_wrap_chars,
                        );
                        for (row_idx, seg) in wrapped.iter().cloned().enumerate() {
                            if cursor_y > max_y {
                                break;
                            }
                            if cursor_y >= min_y {
                                if row_idx == 0 {
                                    paint_gutter_number(
                                        window,
                                        cx,
                                        self.show_line_numbers,
                                        doc_line,
                                        false,
                                        bounds.origin.x,
                                        gutter_width,
                                        cursor_y,
                                        base_lh,
                                        self.font_size,
                                        &mono_font,
                                        self.theme,
                                    );
                                }
                                let seg_text = &live_map.display_text[seg.clone()];
                                let runs = build_live_runs(
                                    seg_text,
                                    seg.start,
                                    &live_map.spans,
                                    &ui_font,
                                    &mono_font,
                                    self.theme,
                                    self.theme.fg,
                                    false,
                                    false,
                                );
                                let find_spans =
                                    self.live_find_spans(line_start, &live_map, seg.clone());
                                let runs = apply_find_to_runs(runs, &find_spans, self.theme);
                                let shaped = window.text_system().shape_line(
                                    SharedString::from(seg_text.to_owned()),
                                    base_fs,
                                    &runs,
                                    None,
                                );
                                paint_inline_code_bgs(
                                    window,
                                    &shaped,
                                    text_origin_x,
                                    cursor_y,
                                    base_lh,
                                    seg.start,
                                    &live_map.spans,
                                    self.theme.inline_code_bg,
                                );
                                paint_shaped_line(
                                    &shaped,
                                    point(text_origin_x, cursor_y),
                                    base_lh,
                                    window,
                                    cx,
                                );
                                painted_rows.push(PaintedRow {
                                    y: cursor_y,
                                    height: base_lh,
                                    text_x: text_origin_x,
                                    doc_line_start: line_start,
                                    seg_byte_start: seg.start,
                                    seg_byte_end: seg.end,
                                    live_map: Some(Rc::clone(&live_map)),
                                    shaped: Some(RowText::Single(Arc::clone(&shaped))),
                                    jump_to_offset: None,
                                });
                            }
                            cursor_y += base_lh;
                        }
                    } else {
                        let line_spans = self
                            .highlight
                            .as_ref()
                            .and_then(|h| {
                                if doc_line >= h.start_line
                                    && doc_line < h.start_line + h.lines.len()
                                {
                                    Some(h.lines[doc_line - h.start_line].as_slice())
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(&[]);

                        let wrapped = self.layout.borrow_mut().lines.wrap(
                            doc_line,
                            &line_text,
                            max_wrap_chars,
                        );
                        for (row_idx, seg) in wrapped.iter().cloned().enumerate() {
                            if cursor_y > max_y {
                                break;
                            }
                            let seg_text = &line_text[seg.clone()];
                            let seg_byte_start = line_start + seg.start;
                            let seg_byte_end = line_start + seg.end;

                            if cursor_y >= min_y {
                                if doc_line == caret_line {
                                    let bg_bounds = Bounds {
                                        origin: point(
                                            bounds.origin.x + gutter_width + px(1.0),
                                            cursor_y,
                                        ),
                                        size: size(
                                            bounds.size.width - gutter_width - px(1.0),
                                            base_lh,
                                        ),
                                    };
                                    window.paint_quad(fill(bg_bounds, self.theme.active_line_bg));
                                }

                                if row_idx == 0 {
                                    paint_gutter_number(
                                        window,
                                        cx,
                                        self.show_line_numbers,
                                        doc_line,
                                        doc_line == caret_line,
                                        bounds.origin.x,
                                        gutter_width,
                                        cursor_y,
                                        base_lh,
                                        self.font_size,
                                        &mono_font,
                                        self.theme,
                                    );
                                }

                                let runs = build_raw_text_runs(
                                    seg_text, seg.start, line_spans, &mono_font, self.theme,
                                );
                                let raw_find = self.raw_find_spans(seg_byte_start..seg_byte_end);
                                let runs = apply_find_to_runs(runs, &raw_find, self.theme);
                                let shaped = window.text_system().shape_line(
                                    SharedString::from(seg_text.to_owned()),
                                    base_fs,
                                    &runs,
                                    None,
                                );

                                // Selection highlight
                                if sel_start < sel_end
                                    && sel_end >= seg_byte_start
                                    && sel_start <= seg_byte_end
                                {
                                    let s = sel_start
                                        .max(seg_byte_start)
                                        .saturating_sub(seg_byte_start);
                                    let e =
                                        sel_end.min(seg_byte_end).saturating_sub(seg_byte_start);
                                    let x0 = text_origin_x + shaped.x_for_index(s);
                                    let mut x1 = text_origin_x + shaped.x_for_index(e);
                                    if sel_end > seg_byte_end && e == seg_text.len() {
                                        x1 += px(char_advance * 0.5);
                                    }
                                    if x1 > x0 {
                                        window.paint_quad(fill(
                                            Bounds {
                                                origin: point(x0, cursor_y),
                                                size: size(x1 - x0, base_lh),
                                            },
                                            self.theme.selection_bg,
                                        ));
                                    }
                                }

                                paint_shaped_line(
                                    &shaped,
                                    point(text_origin_x, cursor_y),
                                    base_lh,
                                    window,
                                    cx,
                                );

                                // Caret
                                let caret_in_row = caret >= seg_byte_start
                                    && (caret < seg_byte_end
                                        || (caret == seg_byte_end && seg.end == line_text.len()));
                                if self.focused && caret_in_row {
                                    let rel =
                                        caret.saturating_sub(seg_byte_start).min(seg_text.len());
                                    let cx_pos = text_origin_x + shaped.x_for_index(rel);
                                    window.paint_quad(fill(
                                        Bounds {
                                            origin: point(cx_pos, cursor_y + px(2.0)),
                                            size: size(px(2.0), base_lh - px(4.0)),
                                        },
                                        self.theme.caret,
                                    ));
                                }

                                painted_rows.push(PaintedRow {
                                    y: cursor_y,
                                    height: base_lh,
                                    text_x: text_origin_x,
                                    doc_line_start: line_start,
                                    seg_byte_start,
                                    seg_byte_end,
                                    live_map: None,
                                    shaped: Some(RowText::Single(Arc::clone(&shaped))),
                                    jump_to_offset: None,
                                });
                            }

                            cursor_y += base_lh;
                        }
                    }
                }
            }

            measured_heights.push((doc_line, f32::from(cursor_y - line_y_before)));
            doc_line += 1;
        }

        let render_end = doc_line;

        // Update sparse measured line heights so variable-height Live blocks (headings, wraps,
        // tables, SVGs, images) scroll smoothly without jumping when leaving the overscan window.
        let total_doc_h = {
            let mut cache = self.layout.borrow_mut();
            for (line, h) in measured_heights {
                cache.set_measured_height(line, h, self.line_height);
            }
            cache.total_doc_height(total_lines, self.line_height)
        };

        // Compute actual rendered overflow so scrolling always reaches the final line cleanly.
        let viewport_bottom = bounds.origin.y + bounds.size.height;
        let remaining_lines = total_lines.saturating_sub(doc_line);
        let pixel_overflow = f32::from(cursor_y - (viewport_bottom - px(TEXT_PADDING_Y)));
        let overflows_bottom = remaining_lines > 0 || pixel_overflow > 0.5;
        let observed_max_scroll = if overflows_bottom {
            let tail_estimate =
                (remaining_lines as f64 * self.line_height as f64) + pixel_overflow.max(0.0) as f64;
            self.scroll_y + tail_estimate.max(self.line_height as f64)
        } else {
            self.scroll_y
        };

        // Vertical scrollbar thumb
        let base_estimate = total_doc_h as f32 + TEXT_PADDING_Y * 2.0;
        let viewport_h = f32::from(bounds.size.height);
        let effective_max_scroll = (base_estimate - viewport_h)
            .max(observed_max_scroll as f32)
            .max(0.0);
        let total_content_h = viewport_h + effective_max_scroll;
        let scrollbar_metrics = if effective_max_scroll > 1.0 && viewport_h > 0.0 {
            let ratio = (viewport_h / total_content_h).clamp(0.04, 1.0);
            let thumb_h = (viewport_h * ratio).max(24.0);
            let progress = (self.scroll_y as f32 / effective_max_scroll).clamp(0.0, 1.0);
            let thumb_y = f32::from(bounds.origin.y) + progress * (viewport_h - thumb_h);
            window.paint_quad(fill(
                Bounds {
                    origin: point(bounds.origin.x + bounds.size.width - px(9.0), px(thumb_y)),
                    size: size(px(6.0), px(thumb_h)),
                },
                self.theme.gutter_fg,
            ));
            Some(ScrollbarMetrics {
                track_x: f32::from(bounds.origin.x + bounds.size.width) - 12.0,
                track_y: f32::from(bounds.origin.y),
                track_w: 12.0,
                track_h: viewport_h,
                thumb_y,
                thumb_h,
                max_scroll: effective_max_scroll as f64,
            })
        } else {
            None
        };

        let mut cache = self.layout.borrow_mut();
        cache.rows = painted_rows;
        cache.checkboxes = checkboxes;
        cache.image_hits = image_hits;
        cache.scrollbar = scrollbar_metrics;
        cache.last_bounds = bounds;
        cache.visible_lines = render_start..render_end;
        cache.overflows_bottom = overflows_bottom;
        cache.observed_max_scroll = observed_max_scroll;
    }
}

impl EditorCanvas {
    // Both literal and regex matches are ordered and non-overlapping.
    // Retain original indices so the active result stays highlighted.
    fn matches_in(&self, range: Range<usize>) -> impl Iterator<Item = (usize, &Range<usize>)> {
        let first = self.find_matches.partition_point(|m| m.end <= range.start);
        self.find_matches
            .iter()
            .enumerate()
            .skip(first)
            .take_while(move |(_, m)| m.start < range.end)
    }

    fn raw_find_spans(&self, seg_doc_range: Range<usize>) -> Vec<(Range<usize>, bool)> {
        if self.find_matches.is_empty() || seg_doc_range.start >= seg_doc_range.end {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (mi, mr) in self.matches_in(seg_doc_range.clone()) {
            let s = mr.start.max(seg_doc_range.start) - seg_doc_range.start;
            let e = mr.end.min(seg_doc_range.end) - seg_doc_range.start;
            if s < e {
                out.push((s..e, self.active_match == Some(mi)));
            }
        }
        out
    }

    fn live_find_spans(
        &self,
        doc_line_start: usize,
        live_map: &LiveLineMap,
        seg_display_range: Range<usize>,
    ) -> Vec<(Range<usize>, bool)> {
        if self.find_matches.is_empty() || seg_display_range.start >= seg_display_range.end {
            return Vec::new();
        }
        let line_doc_end =
            doc_line_start + live_map.display_to_doc_offset(live_map.display_text.len());
        let mut out = Vec::new();
        for (mi, mr) in self.matches_in(doc_line_start..line_doc_end) {
            let ds = live_map.doc_to_display_offset(mr.start.saturating_sub(doc_line_start));
            let de = live_map.doc_to_display_offset(mr.end.saturating_sub(doc_line_start));
            let s = ds
                .max(seg_display_range.start)
                .saturating_sub(seg_display_range.start);
            let e = de
                .min(seg_display_range.end)
                .saturating_sub(seg_display_range.start);
            if s < e {
                out.push((s..e, self.active_match == Some(mi)));
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_code_line(
        &self,
        window: &mut Window,
        cx: &mut App,
        painted_rows: &mut Vec<PaintedRow>,
        bounds: Bounds<Pixels>,
        gutter_width: Pixels,
        text_origin_x: Pixels,
        content_width: Pixels,
        doc_line: usize,
        line_start: usize,
        line_text: &str,
        language: Option<&str>,
        cursor_y: Pixels,
        base_lh: Pixels,
        base_fs: Pixels,
        mono_font: &Font,
        min_y: Pixels,
    ) -> Pixels {
        if cursor_y >= min_y {
            paint_gutter_number(
                window,
                cx,
                self.show_line_numbers,
                doc_line,
                false,
                bounds.origin.x,
                gutter_width,
                cursor_y,
                base_lh,
                self.font_size,
                mono_font,
                self.theme,
            );
            let card_bounds = Bounds {
                origin: point(text_origin_x - px(4.0), cursor_y),
                size: size(content_width + px(8.0), base_lh),
            };
            window.paint_quad(fill(card_bounds, self.theme.code_bg));

            let spans = self
                .layout
                .borrow_mut()
                .lines
                .highlight(doc_line, line_text, language);
            let runs = build_code_runs(line_text, &spans, mono_font, self.theme);
            let code_find = self.raw_find_spans(line_start..line_start + line_text.len());
            let runs = apply_find_to_runs(runs, &code_find, self.theme);
            let shaped = window.text_system().shape_line(
                SharedString::from(line_text.to_owned()),
                px(f32::from(base_fs) - 0.5),
                &runs,
                None,
            );
            let code_x = text_origin_x + px(8.0);
            paint_shaped_line(&shaped, point(code_x, cursor_y), base_lh, window, cx);
            painted_rows.push(PaintedRow {
                y: cursor_y,
                height: base_lh,
                text_x: code_x,
                doc_line_start: line_start,
                seg_byte_start: line_start,
                seg_byte_end: line_start + line_text.len(),
                live_map: None,
                shaped: Some(RowText::Single(Arc::clone(&shaped))),
                jump_to_offset: None,
            });
        }
        cursor_y + base_lh
    }
}

#[inline]
fn paint_shaped_line(
    shaped: &ShapedLine,
    origin: Point<Pixels>,
    lh: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = shaped.paint_background(origin, lh, TextAlign::Left, None, window, cx);
    let _ = shaped.paint(origin, lh, TextAlign::Left, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn paint_gutter_number(
    window: &mut Window,
    cx: &mut App,
    show: bool,
    doc_line: usize,
    is_active: bool,
    origin_x: Pixels,
    gutter_width: Pixels,
    y: Pixels,
    lh: Pixels,
    font_size: f32,
    mono_font: &Font,
    theme: EditorTheme,
) {
    if !show {
        return;
    }
    let label = format!("{}", doc_line + 1);
    let color = if is_active {
        theme.gutter_active_fg
    } else {
        theme.gutter_fg
    };
    let num_shaped = window.text_system().shape_line(
        SharedString::from(label.clone()),
        px(font_size - 1.0),
        &[TextRun {
            len: label.len(),
            font: mono_font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let num_x = origin_x + gutter_width - num_shaped.width - px(GUTTER_PADDING_X);
    let _ = num_shaped.paint(point(num_x, y), lh, TextAlign::Left, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn paint_inline_code_bgs(
    window: &mut Window,
    shaped: &ShapedLine,
    origin_x: Pixels,
    y: Pixels,
    lh: Pixels,
    seg_start: usize,
    spans: &[LiveSpan],
    bg: gpui_kit::Hsla,
) {
    let seg_end = seg_start + shaped.len();
    for span in visible_spans(spans, seg_start..seg_end) {
        if span.role != LiveStyleRole::Code {
            continue;
        }
        let s = span.range.start.max(seg_start) - seg_start;
        let e = span.range.end.min(seg_end) - seg_start;
        let x0 = origin_x + shaped.x_for_index(s) - px(2.0);
        let x1 = origin_x + shaped.x_for_index(e) + px(2.0);
        window.paint_quad(fill(
            Bounds {
                origin: point(x0, y + px(2.0)),
                size: size((x1 - x0).max(px(4.0)), lh - px(4.0)),
            },
            bg,
        ));
    }
}

fn heading_metrics(level: u8) -> (f32, f32, bool) {
    match level {
        1 => (1.75, 10.0, true),
        2 => (1.42, 8.0, true),
        3 => (1.22, 4.0, false),
        4 => (1.08, 2.0, false),
        _ => (1.0, 2.0, false),
    }
}

fn collect_group_body(rope: &crop::Rope, group: &BlockGroup, is_mermaid: bool) -> String {
    let mut out = String::new();
    let start = if group.start_line == group.end_line {
        group.start_line
    } else {
        group.start_line + 1
    };
    let end = if group.start_line == group.end_line {
        group.end_line
    } else {
        group.end_line.saturating_sub(1)
    };
    for line_idx in start..=end.min(rope.line_len().saturating_sub(1)) {
        let line = read_line_string(rope, line_idx);
        let cleaned = if !is_mermaid && group.start_line == group.end_line {
            line.trim().trim_matches('$').trim().to_owned()
        } else {
            line
        };
        out.push_str(&cleaned);
        out.push('\n');
    }
    out
}

fn line_byte_start(rope: &crop::Rope, line: usize) -> usize {
    if line < rope.line_len() {
        rope.byte_of_line(line)
    } else {
        rope.byte_len()
    }
}

/// Returns `(marker_prefix_len, line_has_only_marker, next_line_prefix)`.
fn compute_newline_continuation(line: &str) -> (usize, bool, String) {
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let indent = &line[..indent_len];

    // Blockquote (`> `, `>> `)
    if trimmed.starts_with('>') {
        let mut pos = indent_len;
        let bytes = line.as_bytes();
        while pos < bytes.len() && bytes[pos] == b'>' {
            pos += 1;
            if pos < bytes.len() && bytes[pos] == b' ' {
                pos += 1;
            }
        }
        let prefix = line[indent_len..pos].to_owned();
        let rest_empty = line[pos..].trim().is_empty();
        let next = if prefix.ends_with(' ') {
            format!("{indent}{prefix}")
        } else {
            format!("{indent}{prefix} ")
        };
        return (pos, rest_empty, next);
    }

    // Bullet or task list (`- `, `* `, `+ `, `- [ ] `, `- [x] `)
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(bullet) {
            let b = bullet.as_bytes()[0] as char;
            for task in ["[ ] ", "[x] ", "[X] "] {
                if let Some(task_rest) = rest.strip_prefix(task) {
                    let prefix_len = indent_len + 2 + 4;
                    return (
                        prefix_len,
                        task_rest.trim().is_empty(),
                        format!("{indent}{b} [ ] "),
                    );
                }
            }
            let prefix_len = indent_len + 2;
            return (prefix_len, rest.trim().is_empty(), format!("{indent}{b} "));
        }
    }

    // Ordered list (`1. `, `12) `)
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 9 {
        let rest = &trimmed[digits..];
        if let Some((delim, body)) = rest
            .strip_prefix(". ")
            .map(|b| ('.', b))
            .or_else(|| rest.strip_prefix(") ").map(|b| (')', b)))
            && let Ok(num) = trimmed[..digits].parse::<u64>()
        {
            let prefix_len = indent_len + digits + 2;
            return (
                prefix_len,
                body.trim().is_empty(),
                format!("{indent}{}{delim} ", num + 1),
            );
        }
    }

    // Plain indentation continuation
    if indent_len > 0 {
        return (indent_len, false, indent.to_owned());
    }
    (0, false, String::new())
}

fn should_render_images(view_mode: ViewMode, line_is_active: bool, line_kind: &LineKind) -> bool {
    view_mode == ViewMode::Live && !line_is_active && matches!(line_kind, LineKind::Normal)
}

fn read_line_string(rope: &crop::Rope, line: usize) -> String {
    let mut buf = String::new();
    crate::read_rope_line_into(rope, line, &mut buf);
    buf
}

fn default_mono_font() -> Font {
    if cfg!(windows) {
        font("Consolas")
    } else if cfg!(target_os = "macos") {
        font("Menlo")
    } else {
        font("monospace")
    }
}

fn default_ui_font() -> Font {
    if cfg!(windows) {
        font("Segoe UI")
    } else if cfg!(target_os = "macos") {
        font(".SystemUIFont")
    } else {
        font("sans-serif")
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

// The inline parser and code lexer emit ordered, disjoint byte ranges.
fn visible_spans(spans: &[LiveSpan], segment: Range<usize>) -> &[LiveSpan] {
    let first = spans.partition_point(|s| s.range.end <= segment.start);
    let rest = &spans[first..];
    &rest[..rest.partition_point(|s| s.range.start < segment.end)]
}

fn styled_runs<'a, T: 'a>(
    segment: Range<usize>,
    spans: impl Iterator<Item = (&'a Range<usize>, &'a T)>,
    make: impl Fn(usize, Option<&T>) -> TextRun,
) -> Vec<TextRun> {
    let mut runs = Vec::with_capacity(spans.size_hint().0 + 1);
    let mut cursor = segment.start;
    for (range, style) in spans {
        let start = range.start.max(cursor);
        let end = range.end.min(segment.end);
        if start >= end {
            continue;
        }
        if cursor < start {
            runs.push(make(start - cursor, None));
        }
        runs.push(make(end - start, Some(style)));
        cursor = end;
    }
    if cursor < segment.end {
        runs.push(make(segment.end - cursor, None));
    }
    runs
}

#[allow(clippy::too_many_arguments)]
fn build_live_runs(
    seg_text: &str,
    seg_start: usize,
    spans: &[LiveSpan],
    base_font: &Font,
    mono_font: &Font,
    theme: EditorTheme,
    base_color: gpui_kit::Hsla,
    base_bold: bool,
    base_italic: bool,
) -> Vec<TextRun> {
    if seg_text.is_empty() {
        return Vec::new();
    }
    let seg_end = seg_start + seg_text.len();

    let spans = visible_spans(spans, seg_start..seg_end);
    styled_runs(
        seg_start..seg_end,
        spans.iter().map(|s| (&s.range, s)),
        |len, span| {
            let role = span.map_or(LiveStyleRole::Normal, |s| s.role);
            let color = match role {
                LiveStyleRole::Code => theme.syn_code,
                LiveStyleRole::Link => theme.syn_link,
                LiveStyleRole::Math => theme.syn_math,
                LiveStyleRole::Marker => theme.syn_marker,
                LiveStyleRole::Normal => base_color,
            };
            let mut f = if role == LiveStyleRole::Code {
                mono_font.clone()
            } else {
                base_font.clone()
            };
            if base_bold || span.is_some_and(|s| s.bold) {
                f.weight = FontWeight::BOLD;
            }
            if base_italic || span.is_some_and(|s| s.italic) {
                f.style = FontStyle::Italic;
            }
            TextRun {
                len,
                font: f,
                color,
                background_color: None,
                underline: (role == LiveStyleRole::Link).then_some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(theme.syn_link),
                    wavy: false,
                }),
                strikethrough: span
                    .is_some_and(|s| s.strike)
                    .then_some(StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(theme.fg_muted),
                    }),
            }
        },
    )
}

/// Overlays vivid red background + crisp white foreground onto text runs intersecting Find matches.
fn apply_find_to_runs(
    base_runs: Vec<TextRun>,
    matches: &[(Range<usize>, bool)],
    theme: EditorTheme,
) -> Vec<TextRun> {
    if matches.is_empty() || base_runs.is_empty() {
        return base_runs;
    }

    let mut out = Vec::with_capacity(base_runs.len() + matches.len() * 2);
    let mut cursor = 0usize;
    let mut matches = matches.iter().peekable();
    for run in base_runs {
        let end = cursor + run.len;
        while cursor < end {
            let mut piece = run.clone();
            if let Some((range, active)) = matches.peek() {
                if range.end <= cursor {
                    matches.next();
                    continue;
                }
                if range.start <= cursor {
                    piece.len = range.end.min(end) - cursor;
                    piece.color = theme.match_fg;
                    piece.background_color = Some(if *active {
                        theme.match_active_bg
                    } else {
                        theme.match_bg
                    });
                } else {
                    piece.len = range.start.min(end) - cursor;
                }
            } else {
                piece.len = end - cursor;
            }
            cursor += piece.len;
            out.push(piece);
        }
    }

    out
}

fn build_code_runs(
    line: &str,
    spans: &[crate::code_highlight::CodeSpan],
    mono_font: &Font,
    theme: EditorTheme,
) -> Vec<TextRun> {
    if line.is_empty() {
        return Vec::new();
    }
    styled_runs(
        0..line.len(),
        spans.iter().map(|s| (&s.range, s)),
        |len, span| TextRun {
            len,
            font: mono_font.clone(),
            color: span.map_or(theme.fg, |s| theme.code_token_color(s.kind)),
            background_color: None,
            underline: None,
            strikethrough: None,
        },
    )
}

fn build_raw_text_runs(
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
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_rows_include_empty_and_final_lines() {
        for (src, rows) in [
            ("", 1),
            ("\n", 2),
            ("\r\n", 2),
            ("x\n", 2),
            ("x\r\n", 2),
            ("x", 1),
        ] {
            let mut b = EditorBuffer::new(1, Document::from_str_preserving(src));
            assert_eq!(b.doc.line_count(), rows);
            b.move_vertical(1, false);
            b.move_line_end(false);
            assert_eq!(b.doc.selection().head, src.len());
            b.move_doc_end(false);
            b.move_vertical(100, false);
            b.move_line_end(false);
            assert_eq!(b.doc.selection().head, src.len());
            assert_eq!(b.cursor_line_col().0, rows);
            b.move_vertical(-100, true);
            assert_eq!(b.cursor_line_col().0, 1);
            b.outline_headings();
        }
    }

    #[test]
    fn joining_crlf_lines_preserves_exact_saved_bytes_across_undo_redo() {
        let file = std::env::temp_dir().join(format!("mdfast-crlf-{}.md", std::process::id()));
        for backward in [false, true] {
            let original = b"\xef\xbb\xbfA\r\nB\r\n";
            std::fs::write(&file, original).unwrap();
            let mut b = EditorBuffer::new(1, Document::open(&file).unwrap());
            b.move_line_end(false);
            if backward {
                b.move_right(false);
                b.backspace();
            } else {
                b.delete_forward();
            }
            b.save_to(&file).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"\xef\xbb\xbfAB\r\n");
            b.undo();
            assert!(b.doc.is_dirty());
            b.save_to(&file).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), original);
            b.redo();
            b.save_to(&file).unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"\xef\xbb\xbfAB\r\n");
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn crlf_is_one_cursor_and_deletion_step() {
        for sep in ["\r\n", "\n"] {
            let src = format!("ą{sep}B");
            let mut b = EditorBuffer::new(1, Document::from_str_preserving(&src));
            b.move_line_end(false);
            b.move_right(true);
            assert_eq!(b.selected_text().as_deref(), Some(sep));
            b.move_left(false);
            b.delete_forward();
            assert_eq!(b.doc.rope().to_string(), "ąB");
            b.undo();
            assert_eq!(b.doc.rope().to_string(), src);
            b.move_right(false);
            b.backspace();
            assert_eq!(b.doc.rope().to_string(), "ąB");
            b.undo();
            b.move_left(true);
            assert_eq!(b.selected_text().as_deref(), Some(sep));
            b.redo();
            assert_eq!(b.doc.rope().to_string(), "ąB");
        }
    }

    #[test]
    fn deletes_words_backward_and_forward_with_polish_utf8() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("zażółć gęślą jaźń"));
        buf.move_doc_end(false);
        buf.delete_word_backward();
        assert_eq!(buf.doc.rope().to_string(), "zażółć gęślą ");

        buf.delete_word_backward();
        assert_eq!(buf.doc.rope().to_string(), "zażółć ");

        buf.move_doc_start(false);
        buf.delete_word_forward();
        assert_eq!(buf.doc.rope().to_string(), " ");
    }

    #[test]
    fn right_click_and_find_keep_live_preview_unselected() {
        let text = "# Title\n\n".repeat(40) + "Target **word** here\n";
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving(&text));
        buf.clear_active_line();
        assert!(buf.live_line_unselected);

        buf.set_find_query("word".to_owned());
        assert_eq!(buf.find_matches.len(), 1);
        assert!(buf.live_line_unselected);
        assert!(buf.scroll_y > 0.0);
    }

    #[test]
    fn visible_matches_preserve_active_index_and_clip_multiline_hits() {
        let mut b = EditorBuffer::new(1, Document::from_str_preserving("foo\nbar\nbaz\nend"));
        b.find_matches = vec![0..3, 4..6, 6..10, 12..15];
        b.active_match = Some(2);
        let canvas = EditorCanvas::from_buffer(&mut b, EditorTheme::dark(), true);
        assert_eq!(canvas.raw_find_spans(6..8), vec![(0..2, true)]);
        assert_eq!(
            canvas.live_find_spans(8, &project_inline_line("baz", 0), 0..3),
            vec![(0..2, true)]
        );
        assert!(canvas.raw_find_spans(10..12).is_empty());
    }

    #[test]
    fn styles_and_matches_clip_across_utf8_wraps() {
        let theme = EditorTheme::dark();
        let map = project_inline_line("abc **ałó** zz", 0);
        let font = default_mono_font();
        let runs = build_live_runs(
            &map.display_text[5..10],
            5,
            &map.spans,
            &font,
            &font,
            theme,
            theme.fg,
            false,
            true,
        );
        assert_eq!(runs[0].len, 4);
        assert_eq!(runs[0].font.weight, FontWeight::BOLD);
        assert_eq!(runs[1].font.style, FontStyle::Italic);
        let found = apply_find_to_runs(runs, &[(0..2, false), (2..5, true)], theme);
        assert_eq!(
            found.iter().map(|r| r.len).collect::<Vec<_>>(),
            vec![2, 2, 1]
        );
        assert_eq!(found[2].background_color, Some(theme.match_active_bg));
    }

    #[test]
    fn apply_find_to_runs_highlights_red_bg_white_fg() {
        let theme = EditorTheme::dark();
        let runs = vec![TextRun {
            len: 10,
            font: default_mono_font(),
            color: theme.fg,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
        let out = apply_find_to_runs(runs, &[(2..6, true)], theme);
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].len, 4);
        assert_eq!(out[1].color, theme.match_fg);
        assert_eq!(out[1].background_color, Some(theme.match_active_bg));
    }

    #[test]
    fn max_scroll_y_respects_rendered_overflow_for_tall_live_blocks() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("# H1\n# H2\nlast\n"));
        {
            let mut cache = buf.layout.borrow_mut();
            // Viewport looks taller than line_count * line_height (3 * 22 = 66 < 400),
            // yet paint reported actual Live Preview overflow.
            cache.last_bounds.size.height = px(400.0);
            cache.overflows_bottom = true;
            cache.observed_max_scroll = 140.0;
        }
        assert!(buf.max_scroll_y() >= 140.0);
        buf.scroll_by(100.0);
        assert_eq!(buf.scroll_y, 100.0);
    }

    #[test]
    fn both_reload_paths_require_explicit_discard_and_preserve_edits_on_io_error() {
        let path = std::env::temp_dir().join(format!("mdfast-reload-{}.md", std::process::id()));
        std::fs::write(&path, "old").unwrap();
        let mut b = EditorBuffer::new(1, Document::open(&path).unwrap());
        b.insert_text("local ");
        assert!(matches!(
            b.reload_from_disk(),
            Err(CoreError::UnsavedChanges)
        ));
        assert!(matches!(
            b.reload_with_encoding(TextEncoding::Windows1250),
            Err(CoreError::UnsavedChanges)
        ));
        assert!(b.doc.can_undo());
        std::fs::remove_file(&path).unwrap();
        assert!(b.discard_and_reload(None).is_err());
        assert_eq!(b.doc.rope().to_string(), "local old");
        std::fs::write(&path, "new").unwrap();
        b.discard_and_reload(Some(TextEncoding::Windows1250))
            .unwrap();
        assert_eq!(b.doc.rope().to_string(), "new");
        assert!(!b.doc.is_dirty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cached_index_matches_rebuild_for_prose_and_structural_edits() {
        let mut b = EditorBuffer::new(
            1,
            Document::from_str_preserving("hello\n~~~rust\nbody\n~~~\n|a|b|\n|-|-|\n"),
        );
        let original = b.ensure_block_index().groups.as_ptr();
        b.insert_text("plain ");
        assert_eq!(b.ensure_block_index().groups.as_ptr(), original);
        for (row, text) in [
            (0, "$$"),
            (2, "$$"),
            (1, "~~~"),
            (4, "text"),
            (4, "|wide|cell|"),
            (6, "~~~"),
            (7, "more\ntext"),
        ] {
            let from = line_byte_start(b.doc.rope(), row);
            let len = read_line_string(b.doc.rope(), row).len();
            b.doc.replace_range(from, from + len, text).unwrap();
            let fresh = LiveBlockIndex::build(b.doc.rope(), b.doc.version());
            assert_eq!(b.ensure_block_index().groups, fresh.groups);
        }
    }

    #[test]
    fn outline_and_blocks_match_full_scans_after_splits_joins_and_marker_edits() {
        fn check(b: &mut EditorBuffer) {
            let mut fresh =
                EditorBuffer::new(2, Document::from_str_preserving(&b.doc.rope().to_string()));
            assert_eq!(b.outline_headings(), fresh.outline_headings());
            assert_eq!(
                b.ensure_block_index().groups,
                fresh.ensure_block_index().groups
            );
        }
        let mut b = EditorBuffer::new(
            1,
            Document::from_str_preserving(
                "prose\r\n# Title\r\n~~~rust\r\n# hidden\r\n~~~\r\n|a|b|\r\n|-|-|\r\n$$x$$\r\n# End",
            ),
        );
        check(&mut b);
        let groups = b.ensure_block_index().groups.as_ptr();
        b.doc.replace_range(2, 2, "\n").unwrap();
        check(&mut b);
        assert_eq!(groups, b.ensure_block_index().groups.as_ptr());
        b.doc.replace_range(2, 4, "").unwrap();
        check(&mut b);
        for (row, value) in [
            (1, "### Nowy tytuł"),
            (3, "# Still hidden"),
            (1, "plain"),
            (2, "text"),
            (2, "~~~"),
            (5, "new"),
            (7, "$$"),
            (0, "# Heading"),
            (0, "a\nb\nc"),
        ] {
            let start = line_byte_start(b.doc.rope(), row);
            let end = start + b.doc.rope().line(row).byte_len();
            b.doc.replace_range(start, end, value).unwrap();
            check(&mut b);
        }
        b.undo();
        check(&mut b);
        b.redo();
        check(&mut b);
    }

    #[test]
    fn edits_at_eof_preserve_unclosed_fences_and_trailing_blank_lines() {
        for text in ["~~~rust\nbody\n", "~~~\ncode\n~~~\n\n", "text\n", ""] {
            let mut b = EditorBuffer::new(1, Document::from_str_preserving(text));
            b.move_doc_end(false);
            b.ensure_block_index();
            for edit in ["\n", "more", "\n", "~~~"] {
                b.insert_text(edit);
                let expected = LiveBlockIndex::build(b.doc.rope(), b.doc.version());
                assert_eq!(b.ensure_block_index().groups, expected.groups);
            }
        }
    }

    #[test]
    fn word_count_matches_full_scan_after_split_join_undo_and_skipped_edits() {
        let mut b = EditorBuffer::new(1, Document::from_str_preserving("hello świat\r\nnext\r\n"));
        assert_eq!(b.word_count(), 3);
        for (start, end, text) in [(5, 6, ""), (2, 2, "\nnew "), (0, 3, ""), (0, 0, "猫 ")] {
            b.doc.replace_range(start, end, text).unwrap();
            assert_eq!(
                b.word_count(),
                b.doc.rope().to_string().split_whitespace().count()
            );
        }
        b.undo();
        b.undo();
        assert_eq!(
            b.word_count(),
            b.doc.rope().to_string().split_whitespace().count()
        );
        b.select_all();
        b.backspace();
        assert_eq!(b.word_count(), 0);
    }

    #[test]
    fn replacement_refreshes_offsets_after_separator_conversion() {
        for via_editor in [false, true] {
            let mut b = EditorBuffer::new(1, Document::from_str_preserving("A\nBC"));
            b.set_find_query("B".into());
            b.replace_query = "X".into();
            if via_editor {
                b.set_line_ending(md_core::LineEnding::CrLf);
            } else {
                b.doc.set_line_ending(md_core::LineEnding::CrLf);
            }
            assert!(b.replace_current());
            assert_eq!(b.doc.rope().to_string(), "A\r\nXC");
            b.toggle_regex();
            b.set_find_query(r"\n".into());
            assert_eq!(b.replace_all(), 0);
        }
    }

    #[test]
    fn replace_all_exceeds_display_cap_in_one_undo_step() {
        let src = format!("{}\r\na\na", "a".repeat(9999));
        for regex in [false, true] {
            let mut b = EditorBuffer::new(1, Document::from_str_preserving(&src));
            if regex {
                b.toggle_regex();
            }
            b.set_find_query("a".into());
            b.replace_query = "xx".into();
            assert_eq!(b.find_matches.len(), search::DISPLAY_MATCH_LIMIT);
            let sel = b.doc.selection();
            assert_eq!(b.replace_all(), 10001);
            assert_eq!(b.doc.rope().to_string(), src.replace('a', "xx"));
            b.undo();
            assert_eq!(b.doc.rope().to_string(), src);
            assert_eq!(b.doc.selection(), sel);
            assert!(!b.doc.is_dirty());
            b.redo();
            assert_eq!(b.doc.rope().to_string(), src.replace('a', "xx"));
        }
    }

    #[test]
    fn replaces_literal_and_regex_matches() {
        let mut buf = EditorBuffer::new(
            1,
            Document::from_str_preserving("Foo bar foo\nbaz item-12 item-34\n"),
        );
        buf.set_find_query("foo".to_owned());
        assert_eq!(buf.find_matches.len(), 2);
        buf.replace_query = "qux".to_owned();
        assert!(buf.replace_current());
        assert_eq!(
            buf.doc.rope().to_string(),
            "qux bar foo\nbaz item-12 item-34\n"
        );

        buf.clear_find();
        buf.toggle_regex();
        buf.set_find_query(r"item-\d+".to_owned());
        assert_eq!(buf.find_matches.len(), 2);
        buf.replace_query = "ITEM".to_owned();
        assert_eq!(buf.replace_all(), 2);
        assert_eq!(buf.doc.rope().to_string(), "qux bar foo\nbaz ITEM ITEM\n");
    }

    #[test]
    fn variable_height_scroll_does_not_skip_lines_past_tall_image() {
        let mut cache = LayoutCache::default();
        let lh = 22.0f32;
        let total = 30usize;
        // Line 10 is a 560px image.
        cache.set_measured_height(10, 560.0, lh);

        assert!((cache.total_doc_height(total, lh) - (29.0 * 22.0 + 560.0)).abs() < 0.01);
        assert!((cache.y_of_line(11, lh) - (10.0 * 22.0 + 560.0)).abs() < 0.01);

        // Inside the tall image: must stay on line 10 with smooth sub-pixel offset.
        let (l_mid, sub_mid) = cache.line_at_scroll_y(10.0 * 22.0 + 300.0, total, lh);
        assert_eq!(l_mid, 10);
        assert!((sub_mid - 300.0).abs() < 0.01);

        // Right after the image: must land smoothly on line 11 (not jump past sections).
        let (l_after, sub_after) = cache.line_at_scroll_y(10.0 * 22.0 + 570.0, total, lh);
        assert_eq!(l_after, 11);
        assert!((sub_after - 10.0).abs() < 0.01);

        // Even if scroll_y far exceeds document height (e.g. after deleting lines or toggling mode),
        // never return a giant sub-pixel offset that paints the whole file off the top edge.
        let (l_end, sub_end) = cache.line_at_scroll_y(99_999.0, total, lh);
        assert_eq!(l_end, total - 1);
        assert_eq!(sub_end, 0.0);
    }

    #[test]
    fn toggling_view_mode_clamps_scroll_instead_of_showing_blank_space() {
        let text = (0..30)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving(&text));
        {
            let mut cache = buf.layout.borrow_mut();
            cache.last_bounds.size.height = px(500.0);
            cache.set_measured_height(10, 800.0, buf.line_height);
            cache.overflows_bottom = true;
            cache.observed_max_scroll = 1100.0;
        }
        buf.scroll_y = 1000.0;

        buf.toggle_view_mode();
        assert_eq!(buf.view_mode, ViewMode::Raw);
        assert!(buf.scroll_y <= buf.max_scroll_y());
        assert!(buf.scroll_y < 400.0);
        assert!(buf.layout.borrow().height_overrides.is_empty());
    }

    #[test]
    fn toggling_wrap_or_lines_in_live_preserves_scroll_position_with_tall_image() {
        let text = (0..30)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving(&text));
        {
            let mut cache = buf.layout.borrow_mut();
            cache.last_bounds.size.height = px(500.0);
            cache.set_measured_height(10, 800.0, buf.line_height);
        }
        buf.scroll_y = 700.0;

        buf.toggle_soft_wrap();
        assert!((buf.scroll_y - 700.0).abs() < 1.0);
        buf.toggle_line_numbers();
        assert!((buf.scroll_y - 700.0).abs() < 1.0);
    }

    #[test]
    fn double_click_drag_keeps_the_original_word_when_reversing_and_crossing_lines() {
        let text = "zażółć foo_bar, baz!\r\n\r\nostatnie słowo";
        for mode in [ViewMode::Raw, ViewMode::Live] {
            let mut buf = EditorBuffer::new(1, Document::from_str_preserving(text));
            buf.view_mode = mode;
            buf.read_only = true;
            let pos = point(px(4.), px(4.));
            let start = text.find('_').unwrap();
            set_test_hit(&buf, start);
            let drag = buf.begin_selection_drag(pos, false, true).unwrap();
            assert_eq!(buf.selected_text().as_deref(), Some("foo_bar"));
            for (offset, expected) in [
                (text.find("baz").unwrap() + 1, "foo_bar, baz"),
                (text.len(), "foo_bar, baz!\r\n\r\nostatnie słowo"),
                (text.find("\r\n").unwrap() + 2, "foo_bar, baz!\r\n"),
                (text.find('ó').unwrap(), "zażółć foo_bar"),
                (start, "foo_bar"),
                (text.find(',').unwrap(), "foo_bar,"),
            ] {
                set_test_hit(&buf, offset);
                assert!(buf.extend_selection_drag(drag, pos));
                assert_eq!(buf.selected_text().as_deref(), Some(expected));
                assert_eq!(
                    buf.doc.selection().head < buf.doc.selection().anchor,
                    offset < start
                );
            }
            assert!(!buf.doc.is_dirty());
        }
    }

    // Use fixed document offsets from the canvas hit-test path without requiring a GPU.
    fn set_test_hit(buf: &EditorBuffer, offset: usize) {
        buf.layout.borrow_mut().rows = vec![PaintedRow {
            y: px(0.),
            height: px(20.),
            text_x: px(0.),
            doc_line_start: 0,
            seg_byte_start: 0,
            seg_byte_end: 0,
            live_map: None,
            shaped: None,
            jump_to_offset: Some(offset),
        }];
    }

    #[test]
    fn double_click_drag_snaps_every_letter_to_the_same_whole_word() {
        let text = "first żółty center right final";
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving(text));
        let pos = point(px(4.), px(4.));
        set_test_hit(&buf, text.find("center").unwrap() + 2);
        let drag = buf.begin_selection_drag(pos, false, true).unwrap();
        let words = [
            ("first", "first żółty center"),
            ("żółty", "żółty center"),
            ("center", "center"),
            ("right", "center right"),
            ("final", "center right final"),
        ];
        for (word, expected) in words.into_iter().chain(words.into_iter().rev()) {
            let start = text.find(word).unwrap();
            for (offset, _) in word.char_indices() {
                set_test_hit(&buf, start + offset);
                assert!(buf.extend_selection_drag(drag, pos));
                assert_eq!(buf.selected_text().as_deref(), Some(expected));
            }
        }
    }

    #[test]
    fn ordinary_drag_and_shift_extension_keep_character_precision() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("hello world"));
        let pos = point(px(4.), px(4.));
        set_test_hit(&buf, 1);
        let drag = buf.begin_selection_drag(pos, false, false).unwrap();
        set_test_hit(&buf, 3);
        assert!(buf.extend_selection_drag(drag, pos));
        assert_eq!(buf.selected_text().as_deref(), Some("el"));
        let shift = buf.begin_selection_drag(pos, true, true).unwrap();
        set_test_hit(&buf, 8);
        assert!(buf.extend_selection_drag(shift, pos));
        assert_eq!(buf.selected_text().as_deref(), Some("ello wo"));
    }

    #[test]
    fn stale_word_drag_cannot_change_another_tab_or_edited_text() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("hello world"));
        let mut other = EditorBuffer::new(2, Document::from_str_preserving("other tab"));
        let pos = point(px(4.), px(4.));
        set_test_hit(&buf, 1);
        let drag = buf.begin_selection_drag(pos, false, true).unwrap();
        set_test_hit(&other, 8);
        assert!(!other.extend_selection_drag(drag, pos));
        assert!(other.doc.selection().is_collapsed());
        buf.insert_text("new");
        let caret = buf.doc.selection();
        assert!(!buf.extend_selection_drag(drag, pos));
        assert_eq!(buf.doc.selection(), caret);
    }

    #[test]
    fn double_click_selects_full_word_including_utf8_and_line_end() {
        let text = "zażółć foo_bar, baz!\n\nend";
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving(text));

        // Middle of Polish UTF-8 word
        let pos_pl = text.find('ó').unwrap();
        buf.select_word_at(pos_pl);
        let sel = buf.doc.selection();
        assert_eq!(&text[sel.anchor..sel.head], "zażółć");

        // Right edge of word before space snaps to preceding word
        let after_pl = text.find(' ').unwrap();
        buf.select_word_at(after_pl);
        let sel = buf.doc.selection();
        assert_eq!(&text[sel.anchor..sel.head], "zażółć");

        // Underscore stays inside the same word
        let pos_ident = text.find('_').unwrap();
        buf.select_word_at(pos_ident);
        let sel = buf.doc.selection();
        assert_eq!(&text[sel.anchor..sel.head], "foo_bar");

        // Punctuation selects punctuation run
        let pos_comma = text.find(',').unwrap();
        buf.select_word_at(pos_comma);
        let sel = buf.doc.selection();
        assert_eq!(&text[sel.anchor..sel.head], ",");

        // Empty line returns empty selection on that line
        let empty_line = text.find("\n\n").unwrap() + 1;
        buf.select_word_at(empty_line);
        let sel = buf.doc.selection();
        assert_eq!(sel.anchor..sel.head, empty_line..empty_line);

        // End of last line selects preceding word
        buf.select_word_at(text.len());
        let sel = buf.doc.selection();
        assert_eq!(&text[sel.anchor..sel.head], "end");
    }

    #[test]
    fn read_only_buffer_blocks_mutations_and_uses_title_override() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("hello world"));
        buf.read_only = true;
        buf.title_override = Some("Help.md".to_owned());
        assert_eq!(buf.display_title(), "Help.md");

        buf.select_all();
        assert_eq!(buf.selected_text().as_deref(), Some("hello world"));

        buf.insert_text("mutated");
        buf.backspace();
        buf.delete_forward();
        buf.delete_word_backward();
        buf.delete_word_forward();
        buf.undo();
        buf.redo();
        buf.set_find_query("hello".to_owned());
        buf.replace_query = "bye".to_owned();
        assert!(!buf.replace_current());
        assert_eq!(buf.replace_all(), 0);

        assert_eq!(buf.doc.rope().to_string(), "hello world");
        assert!(!buf.doc.is_dirty());
        assert!(buf.reload_with_encoding(TextEncoding::Windows1250).is_ok());
        assert_eq!(buf.doc.encoding(), TextEncoding::Utf8);
    }

    #[test]
    fn scrollbar_press_and_drag_maps_to_scroll_bounds() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("a\nb\nc"));
        buf.layout.borrow_mut().scrollbar = Some(ScrollbarMetrics {
            track_x: 988.0,
            track_y: 0.0,
            track_w: 12.0,
            track_h: 500.0,
            thumb_y: 0.0,
            thumb_h: 100.0,
            max_scroll: 1000.0,
        });

        assert!(buf.scrollbar_press(point(px(500.0), px(50.0))).is_none());
        assert!(!buf.is_over_scrollbar(point(px(500.0), px(50.0))));
        assert!(buf.is_over_scrollbar(point(px(994.0), px(25.0))));

        let grab = buf.scrollbar_press(point(px(994.0), px(25.0))).unwrap();
        assert!((grab - 25.0).abs() < 0.01);
        assert!(buf.scroll_y.abs() < 0.5);

        buf.scrollbar_drag(point(px(994.0), px(225.0)), grab);
        assert!((buf.scroll_y - 500.0).abs() < 0.5);

        let jump_grab = buf.scrollbar_press(point(px(994.0), px(500.0))).unwrap();
        assert!((jump_grab - 50.0).abs() < 0.01);
        assert!((buf.scroll_y - 1000.0).abs() < 0.5);
    }

    #[test]
    fn smart_newline_continues_and_clears_lists_and_quotes() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("- [x] Done"));
        buf.move_line_end(false);
        buf.insert_newline_smart();
        assert_eq!(buf.doc.rope().to_string(), "- [x] Done\n- [ ] ");

        buf.insert_newline_smart();
        assert_eq!(buf.doc.rope().to_string(), "- [x] Done\n");

        let mut ord = EditorBuffer::new(2, Document::from_str_preserving("  2. Second"));
        ord.move_line_end(false);
        ord.insert_newline_smart();
        assert_eq!(ord.doc.rope().to_string(), "  2. Second\n  3. ");

        let mut q = EditorBuffer::new(3, Document::from_str_preserving("> Quote"));
        q.move_line_end(false);
        q.insert_newline_smart();
        assert_eq!(q.doc.rope().to_string(), "> Quote\n> ");
    }

    #[test]
    fn indent_unindent_and_wrap_selection() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("one\ntwo"));
        buf.select_all();
        buf.indent_selection();
        assert_eq!(buf.doc.rope().to_string(), "    one\n    two");
        buf.unindent_selection();
        assert_eq!(buf.doc.rope().to_string(), "one\ntwo");

        let mut w = EditorBuffer::new(2, Document::from_str_preserving("hello"));
        w.select_all();
        w.toggle_wrap_selection("**", "**");
        assert_eq!(w.doc.rope().to_string(), "**hello**");
        w.toggle_wrap_selection("**", "**");
        assert_eq!(w.doc.rope().to_string(), "hello");

        w.select_all();
        w.insert_markdown_link();
        assert_eq!(w.doc.rope().to_string(), "[hello](url)");
        assert_eq!(w.selected_text().as_deref(), Some("url"));
    }

    #[test]
    fn images_only_render_in_inactive_live_preview_lines() {
        assert!(should_render_images(
            ViewMode::Live,
            false,
            &LineKind::Normal
        ));
        assert!(!should_render_images(
            ViewMode::Live,
            true,
            &LineKind::Normal
        ));
        assert!(!should_render_images(
            ViewMode::Raw,
            false,
            &LineKind::Normal
        ));
        assert!(!should_render_images(
            ViewMode::Raw,
            true,
            &LineKind::Normal
        ));
        assert!(!should_render_images(
            ViewMode::Live,
            false,
            &LineKind::HorizontalRule
        ));
    }

    #[test]
    fn toggle_checkbox_at_preserves_selection_and_respects_read_only() {
        let mut buf = EditorBuffer::new(1, Document::from_str_preserving("- [ ] Task\nOther line"));
        buf.set_find_query("[ ]".into());
        assert_eq!(buf.find_matches.len(), 1);
        buf.move_doc_end(false);
        let sel_before = buf.doc.selection();
        let initial_key = HeightCacheKey {
            line_count: buf.doc.line_count(),
            view_mode: 0,
            font_size_bits: buf.font_size.to_bits(),
            line_height_bits: buf.line_height.to_bits(),
        };
        {
            let mut cache = buf.layout.borrow_mut();
            cache.height_key = initial_key;
            cache.set_measured_height(0, 48.0, buf.line_height);
            cache.checkboxes.push(CheckboxHit {
                bounds: Bounds {
                    origin: point(px(16.0), px(12.0)),
                    size: size(px(14.0), px(14.0)),
                },
                doc_line: 0,
                checkbox_range: 2..5,
                checked: false,
            });
        }

        assert!(buf.toggle_checkbox_at(point(px(20.0), px(18.0))));
        assert!(buf.find_matches.is_empty());
        assert_eq!(buf.doc.rope().to_string(), "- [x] Task\nOther line");
        assert_eq!(buf.doc.selection(), sel_before);
        assert!(buf.live_line_unselected);
        assert_eq!(
            buf.layout.borrow().height_key.line_count,
            buf.doc.line_count()
        );
        assert_eq!(buf.layout.borrow().height_overrides.get(&0), Some(&48.0));

        buf.read_only = true;
        assert!(!buf.toggle_checkbox_at(point(px(20.0), px(18.0))));
        assert_eq!(buf.doc.rope().to_string(), "- [x] Task\nOther line");
    }
}
