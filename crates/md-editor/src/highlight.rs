use std::ops::Range;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use crop::Rope;
use md_core::MarkdownEngine;

const PREFIX_HIGHLIGHT_LIMIT: usize = 64 * 1024;
const MAX_FULL_PARSE_BYTES: usize = 512 * 1024;

/// Semantic Markdown syntax category for raw-mode highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Heading,
    Marker,
    Emphasis,
    Strong,
    Code,
    Link,
    Quote,
    Fence,
    Math,
}

/// Byte span (relative to the start of a line) with semantic token kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
    pub bold: bool,
    pub italic: bool,
}

/// Highlight result computed off the UI thread for a specific document version.
#[derive(Debug, Clone)]
pub struct HighlightResult {
    pub doc_id: u64,
    pub version: u64,
    /// One entry per document line covered by `start_line..start_line + lines.len()`.
    pub start_line: usize,
    pub lines: Vec<Vec<LineSpan>>,
}

struct HighlightJob {
    doc_id: u64,
    version: u64,
    rope: Rope,
    visible_lines: Range<usize>,
}

/// Single dedicated background worker running `tree-sitter-md` off the UI thread.
///
/// The UI thread hands over an `O(1)` `crop::Rope` snapshot (0.5 us) and never blocks
/// on block/inline parsing even for 50,000+ line documents.
pub struct HighlightWorker {
    tx: Sender<HighlightJob>,
    rx: Receiver<HighlightResult>,
}

impl Default for HighlightWorker {
    fn default() -> Self {
        Self::spawn()
    }
}

impl HighlightWorker {
    pub fn spawn() -> Self {
        let (job_tx, job_rx) = mpsc::channel::<HighlightJob>();
        let (res_tx, res_rx) = mpsc::channel::<HighlightResult>();

        let _ = thread::Builder::new()
            .name("mdfast-highlight".to_owned())
            .spawn(move || {
                let mut engine = HighlightParser::default();
                while let Ok(mut job) = job_rx.recv() {
                    // Coalesce burst typing jobs: always parse only the latest snapshot queued.
                    while let Ok(newer) = job_rx.try_recv() {
                        job = newer;
                    }
                    let result = compute_highlights(&mut engine, job);
                    if res_tx.send(result).is_err() {
                        break;
                    }
                }
            });

        Self {
            tx: job_tx,
            rx: res_rx,
        }
    }

    /// Enqueues a non-blocking highlight job for `rope` (O(1) snapshot clone).
    pub fn request(&self, doc_id: u64, version: u64, rope: Rope, visible_lines: Range<usize>) {
        let _ = self.tx.send(HighlightJob {
            doc_id,
            version,
            rope,
            visible_lines,
        });
    }

    /// Drains any completed highlight results without blocking.
    pub fn poll_latest(&self) -> Vec<HighlightResult> {
        let mut out = Vec::new();
        while let Ok(res) = self.rx.try_recv() {
            out.push(res);
        }
        out
    }
}

#[derive(Default)]
struct HighlightParser {
    engine: MarkdownEngine,
    parsed: Option<(u64, u64, Rope)>,
}

impl HighlightParser {
    fn prepare(&mut self, job: &HighlightJob) -> &mut MarkdownEngine {
        let len = job.rope.byte_len();
        let end = if len <= MAX_FULL_PARSE_BYTES {
            len
        } else {
            floor_char_boundary(&job.rope, PREFIX_HIGHLIGHT_LIMIT)
        };
        let source = job.rope.byte_slice(..end);
        // A reload can reuse the same tab ID and revision. Compare the exact
        // parser input as well, bounded by the full and prefix parsing limits.
        if !self.parsed.as_ref().is_some_and(|(id, version, previous)| {
            *id == job.doc_id && *version == job.version && *previous == source
        }) {
            // Coalescing can skip edits, so a changed snapshot needs a fresh tree.
            self.engine.reset();
            let snapshot = Rope::from(source);
            self.parsed = self
                .engine
                .parse(&snapshot)
                .map(|_| (job.doc_id, job.version, snapshot));
        }
        &mut self.engine
    }
}

fn compute_highlights(parser: &mut HighlightParser, job: HighlightJob) -> HighlightResult {
    let total_lines = job.rope.line_len();
    let start_line = job.visible_lines.start.min(total_lines);
    let end_line = job.visible_lines.end.min(total_lines);

    if start_line >= end_line || job.rope.byte_len() == 0 {
        return HighlightResult {
            doc_id: job.doc_id,
            version: job.version,
            start_line,
            lines: Vec::new(),
        };
    }

    let range_start_byte = job.rope.byte_of_line(start_line);
    let range_end_byte = if end_line < total_lines {
        job.rope.byte_of_line(end_line)
    } else {
        job.rope.byte_len()
    };

    // Keep Frame 1 fast on huge files: parse full doc only under 512 KiB; otherwise parse
    // prefix when near the top or run fast line-local Markdown styling for deep scrolls.
    let use_ts =
        job.rope.byte_len() <= MAX_FULL_PARSE_BYTES || range_end_byte <= PREFIX_HIGHLIGHT_LIMIT;

    let mut lines = vec![Vec::<LineSpan>::new(); end_line - start_line];

    if use_ts {
        let engine = parser.prepare(&job);

        if let Some(block_tree) = engine.block_tree() {
            let mut cursor = block_tree.walk();
            let mut visited = false;
            loop {
                let node = cursor.node();
                let ns = node.start_byte();
                let ne = node.end_byte();

                if !visited {
                    if ns < range_end_byte && ne > range_start_byte {
                        let span_info = match node.kind() {
                            "atx_heading" | "setext_heading" => {
                                Some((TokenKind::Heading, true, false))
                            }
                            "atx_h1_marker"
                            | "atx_h2_marker"
                            | "atx_h3_marker"
                            | "atx_h4_marker"
                            | "atx_h5_marker"
                            | "atx_h6_marker"
                            | "list_marker_minus"
                            | "list_marker_plus"
                            | "list_marker_star"
                            | "list_marker_dot"
                            | "list_marker_parenthesis"
                            | "block_quote_marker"
                            | "thematic_break" => Some((TokenKind::Marker, false, false)),
                            "fenced_code_block" | "indented_code_block" => {
                                Some((TokenKind::Fence, false, false))
                            }
                            "block_quote" => Some((TokenKind::Quote, false, false)),
                            _ => None,
                        };

                        if let Some((kind, bold, italic)) = span_info {
                            push_byte_range(
                                &job.rope,
                                start_line,
                                end_line,
                                ns..ne,
                                kind,
                                bold,
                                italic,
                                &mut lines,
                            );
                        }

                        if node.kind() != "fenced_code_block" && cursor.goto_first_child() {
                            continue;
                        }
                    }
                    visited = true;
                }

                if cursor.goto_next_sibling() {
                    visited = false;
                } else if !cursor.goto_parent() {
                    break;
                }
            }
        }

        // Viewport-scoped inline styling (`**strong**`, `*em*`, `` `code` ``, `[text](url)`).
        let inline_slices =
            engine.parse_inline_in_range(&job.rope, range_start_byte..range_end_byte);
        for slice in inline_slices {
            let mut cursor = slice.tree.walk();
            let mut visited = false;
            loop {
                let node = cursor.node();
                let ns = node.start_byte();
                let ne = node.end_byte();
                if !visited {
                    if ns < range_end_byte && ne > range_start_byte {
                        let span_info = match node.kind() {
                            "strong_emphasis" => Some((TokenKind::Strong, true, false)),
                            "emphasis" => Some((TokenKind::Emphasis, false, true)),
                            "code_span" => Some((TokenKind::Code, false, false)),
                            "inline_link"
                            | "shortcut_link"
                            | "full_reference_link"
                            | "uri_autolink"
                            | "email_autolink" => Some((TokenKind::Link, false, false)),
                            "emphasis_delimiter" | "code_span_delimiter" => {
                                Some((TokenKind::Marker, false, false))
                            }
                            _ => None,
                        };
                        if let Some((kind, bold, italic)) = span_info {
                            push_byte_range(
                                &job.rope,
                                start_line,
                                end_line,
                                ns..ne,
                                kind,
                                bold,
                                italic,
                                &mut lines,
                            );
                        }
                        if cursor.goto_first_child() {
                            continue;
                        }
                    }
                    visited = true;
                }

                if cursor.goto_next_sibling() {
                    visited = false;
                } else if !cursor.goto_parent() {
                    break;
                }
            }
        }
    } else {
        // Ultra-fast line-local fallback when viewing deep into a multi-megabyte file.
        for (i, line_idx) in (start_line..end_line).enumerate() {
            let line = job.rope.line(line_idx);
            let mut buf = String::new();
            for chunk in line.chunks() {
                buf.push_str(chunk);
            }
            highlight_line_fast(&buf, &mut lines[i]);
        }
    }

    HighlightResult {
        doc_id: job.doc_id,
        version: job.version,
        start_line,
        lines,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_byte_range(
    rope: &Rope,
    start_line: usize,
    end_line: usize,
    range: Range<usize>,
    kind: TokenKind,
    bold: bool,
    italic: bool,
    lines: &mut [Vec<LineSpan>],
) {
    if range.start >= range.end {
        return;
    }
    let total = rope.byte_len();
    let rs = floor_char_boundary(rope, range.start.min(total));
    let re = floor_char_boundary(rope, range.end.min(total));
    if rs >= re {
        return;
    }

    let first = rope.line_of_byte(rs).max(start_line);
    let last_probe = floor_char_boundary(rope, re.saturating_sub(1));
    let last = rope
        .line_of_byte(last_probe)
        .min(end_line.saturating_sub(1));

    for line_idx in first..=last {
        let line_start = rope.byte_of_line(line_idx);
        let line_content_len = rope.line(line_idx).byte_len();
        let line_end = line_start + line_content_len;
        let s = rs.max(line_start).saturating_sub(line_start);
        let e = re.min(line_end).saturating_sub(line_start);
        if s < e {
            lines[line_idx - start_line].push(LineSpan {
                range: s..e,
                kind,
                bold,
                italic,
            });
        }
    }
}

#[inline]
fn floor_char_boundary(rope: &Rope, mut offset: usize) -> usize {
    offset = offset.min(rope.byte_len());
    while offset > 0 && !rope.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn highlight_line_fast(line: &str, out: &mut Vec<LineSpan>) {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if trimmed.starts_with('#') {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if hashes <= 6 {
            out.push(LineSpan {
                range: indent..line.len(),
                kind: TokenKind::Heading,
                bold: true,
                italic: false,
            });
            out.push(LineSpan {
                range: indent..indent + hashes,
                kind: TokenKind::Marker,
                bold: false,
                italic: false,
            });
        }
    } else if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        out.push(LineSpan {
            range: indent..line.len(),
            kind: TokenKind::Fence,
            bold: false,
            italic: false,
        });
    } else if trimmed.starts_with('>') {
        out.push(LineSpan {
            range: indent..line.len(),
            kind: TokenKind::Quote,
            bold: false,
            italic: false,
        });
    } else if trimmed.starts_with("$$") {
        out.push(LineSpan {
            range: indent..line.len(),
            kind: TokenKind::Math,
            bold: false,
            italic: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_multibyte_utf8_emdash_and_polish_spans() {
        let text = "## Workspace — zażółć gęślą jaźń\n- `crates/md-core` — Pure Rust.\n";
        let rope = Rope::from(text);
        let mut engine = HighlightParser::default();
        let result = compute_highlights(
            &mut engine,
            HighlightJob {
                doc_id: 1,
                version: 1,
                rope: rope.clone(),
                visible_lines: 0..rope.line_len(),
            },
        );
        assert!(!result.lines.is_empty());

        // Mid-character raw range (inside '—') must snap cleanly instead of panicking.
        let emdash = text.find('—').unwrap();
        let mut lines = vec![Vec::new(); rope.line_len()];
        push_byte_range(
            &rope,
            0,
            rope.line_len(),
            emdash + 1..emdash + 2,
            TokenKind::Heading,
            true,
            false,
            &mut lines,
        );
    }

    #[test]
    fn scrolling_reuses_the_tree_but_same_revision_reload_reparses() {
        let mut parser = HighlightParser::default();
        let mut job = HighlightJob {
            doc_id: 1,
            version: 0,
            rope: Rope::from("# title\nplain\n"),
            visible_lines: 0..1,
        };
        let original = parser.prepare(&job).block_tree().unwrap().root_node().id();
        job.visible_lines = 1..2;
        assert_eq!(
            parser.prepare(&job).block_tree().unwrap().root_node().id(),
            original
        );
        job.rope = Rope::from("a title\n# two\n");
        let result = compute_highlights(&mut parser, job);
        assert!(
            result.lines[0]
                .iter()
                .any(|span| span.kind == TokenKind::Heading)
        );
    }

    #[test]
    fn prefix_cache_ends_on_a_utf8_boundary() {
        let text = format!(
            "{}💡{}",
            "a".repeat(PREFIX_HIGHLIGHT_LIMIT - 1),
            "x".repeat(MAX_FULL_PARSE_BYTES)
        );
        let mut parser = HighlightParser::default();
        let job = HighlightJob {
            doc_id: 1,
            version: 1,
            rope: Rope::from(text),
            visible_lines: 0..1,
        };
        parser.prepare(&job);
        assert_eq!(
            parser.parsed.unwrap().2.byte_len(),
            PREFIX_HIGHLIGHT_LIMIT - 1
        );
    }

    #[test]
    fn switching_and_shrinking_documents_never_uses_stale_tree() {
        let mut engine = HighlightParser::default();
        let longer =
            Rope::from("# Longer Heading\n\nParagraph with **bold** text and extra bytes.\n");
        let r1 = compute_highlights(
            &mut engine,
            HighlightJob {
                doc_id: 1,
                version: 1,
                rope: longer.clone(),
                visible_lines: 0..longer.line_len(),
            },
        );
        assert!(!r1.lines.is_empty());

        // Immediately parse a shorter document / edited snapshot on the same engine.
        let shorter = Rope::from("# Short\n\nHi\n");
        let r2 = compute_highlights(
            &mut engine,
            HighlightJob {
                doc_id: 2,
                version: 1,
                rope: shorter.clone(),
                visible_lines: 0..shorter.line_len(),
            },
        );
        assert_eq!(r2.doc_id, 2);
        assert!(!r2.lines.is_empty());
    }
}
