pub mod code_highlight;
pub mod editor_view;
pub mod export_html;
pub mod highlight;
pub mod image_cache;
pub mod latex;
pub mod live_preview;
pub mod mermaid;
pub mod svg_render;
pub mod theme;

pub use code_highlight::{CodeSpan, CodeTokenKind, highlight_code_line};
pub use editor_view::{EditorBuffer, EditorCanvas, OutlineEntry, SelectionDrag};
pub use export_html::export_markdown_to_html;
pub use highlight::{HighlightResult, HighlightWorker, LineSpan, TokenKind};
pub use image_cache::{
    CachedImage, ImageCache, ImageLookup, InlineSegment, ParsedImage, RemoteImagePolicy,
    hash_image, parse_line_images, split_inline_segments,
};
pub use latex::{latex_to_unicode, render_math_svg};
pub use live_preview::{
    BlockGroup, BlockGroupKind, LineKind, LiveBlockIndex, LiveLineMap, LiveSpan, LiveStyleRole,
    ViewMode, classify_line, project_inline_line,
};
pub use mermaid::render_mermaid_svg;
pub use svg_render::{CachedSvg, DiagramCache, hash_diagram};
pub use theme::EditorTheme;

/// Escapes XML/HTML special characters.
pub fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Copies line `line_idx` from `rope` into a reusable `String` buffer (without trailing EOL).
pub fn read_rope_line_into(rope: &crop::Rope, line_idx: usize, buf: &mut String) {
    buf.clear();
    if line_idx < rope.line_len() {
        for chunk in rope.line(line_idx).chunks() {
            buf.push_str(chunk);
        }
    }
}
