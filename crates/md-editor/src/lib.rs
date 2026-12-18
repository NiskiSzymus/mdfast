pub mod code_highlight;
pub mod editor_view;
pub mod export_html;
pub mod highlight;
pub mod latex;
pub mod live_preview;
pub mod mermaid;
pub mod svg_render;
pub mod theme;

pub use code_highlight::{CodeSpan, CodeTokenKind, highlight_code_line};
pub use editor_view::{EditorBuffer, EditorCanvas, OutlineEntry};
pub use export_html::export_markdown_to_html;
pub use highlight::{HighlightResult, HighlightWorker, LineSpan, TokenKind};
pub use latex::{latex_to_unicode, render_math_svg};
pub use live_preview::{
    BlockGroup, BlockGroupKind, LineKind, LiveBlockIndex, LiveLineMap, LiveSpan, LiveStyleRole,
    ViewMode, classify_line, project_inline_line,
};
pub use mermaid::render_mermaid_svg;
pub use svg_render::{CachedSvg, DiagramCache, hash_diagram};
pub use theme::EditorTheme;

use md_core::Document;

/// Viewport geometry helper retained from Phase 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportLines {
    pub first_line: usize,
    pub visible_count: usize,
    pub overscan: usize,
}

impl ViewportLines {
    /// Returns the clamped line range covering the active viewport plus overscan.
    pub fn line_range(self, doc: &Document) -> std::ops::Range<usize> {
        let total = doc.line_count();
        let start = self.first_line.saturating_sub(self.overscan).min(total);
        let end = self
            .first_line
            .saturating_add(self.visible_count)
            .saturating_add(self.overscan)
            .min(total);
        start..end
    }
}
