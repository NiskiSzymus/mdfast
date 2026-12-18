//! GPUI editor canvas crate (Phase 1+ will house the custom viewport-culled `Element`).

use md_core::Document;

/// Placeholder viewport geometry tracked before GPUI integration in Phase 1.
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
