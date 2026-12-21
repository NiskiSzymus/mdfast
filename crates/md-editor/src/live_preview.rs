use std::ops::Range;

use crate::latex::latex_to_unicode;
use crate::read_rope_line_into as read_line_into;

/// Editor rendering mode toggled via `Ctrl+E` or the status bar badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewMode {
    #[default]
    Live,
    Raw,
}

impl ViewMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::Live => Self::Raw,
            Self::Raw => Self::Live,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Live => "Live",
            Self::Raw => "Raw",
        }
    }
}

/// Inline visual style category applied on inactive Live Preview lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveStyleRole {
    Normal,
    Code,
    Link,
    Math,
    Marker,
}

/// Styling span addressed in `display_text` UTF-8 byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSpan {
    pub range: Range<usize>,
    pub role: LiveStyleRole,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
}

/// Result of projecting a raw Markdown line into Live Preview display text with
/// bidirectional byte-offset mapping (`display_byte <-> doc_line_byte`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveLineMap {
    pub display_text: String,
    pub spans: Vec<LiveSpan>,
    /// Length = `display_text.len() + 1`; maps each display byte index to raw line byte offset.
    pub display_to_doc: Vec<usize>,
}

impl LiveLineMap {
    pub fn display_to_doc_offset(&self, display_byte: usize) -> usize {
        let clamped = display_byte.min(self.display_text.len());
        self.display_to_doc.get(clamped).copied().unwrap_or(clamped)
    }

    pub fn doc_to_display_offset(&self, doc_byte: usize) -> usize {
        self.display_to_doc
            .iter()
            .position(|&d| d >= doc_byte)
            .unwrap_or(self.display_text.len())
    }
}

/// Metadata for multi-line block constructs discovered by scanning the document buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockGroupKind {
    CodeFence { language: Option<String> },
    Mermaid,
    MathBlock,
    Table { col_widths: Vec<usize> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockGroup {
    pub start_line: usize,
    pub end_line: usize, // inclusive
    pub kind: BlockGroupKind,
}

/// Per-line semantic classification used by the Live Preview renderer.
#[derive(Debug, Clone, PartialEq)]
pub enum LineKind {
    Normal,
    Heading {
        level: u8,
        content_start: usize,
    },
    Blockquote {
        depth: usize,
        content_start: usize,
    },
    BulletList {
        indent_px: f32,
        content_start: usize,
    },
    OrderedList {
        number: String,
        indent_px: f32,
        content_start: usize,
    },
    TaskItem {
        checked: bool,
        indent_px: f32,
        /// Byte range of `[ ]` or `[x]` relative to line start, for click-to-toggle.
        checkbox_range: Range<usize>,
        content_start: usize,
    },
    HorizontalRule,
    CodeOpen {
        language: Option<String>,
    },
    CodeClose,
    CodeBody {
        language: Option<String>,
    },
    MermaidLine {
        group_idx: usize,
        is_first: bool,
    },
    MathLine {
        group_idx: usize,
        is_first: bool,
    },
    TableRow {
        group_idx: usize,
        cells: Vec<String>,
        is_header: bool,
        is_separator: bool,
    },
}

/// Lightweight document-level block index for code fences, Mermaid diagrams, display math,
/// and GFM tables. Built lazily in milliseconds without blocking keystroke edits.
#[derive(Debug, Clone, Default)]
pub struct LiveBlockIndex {
    pub version: u64,
    pub groups: Vec<BlockGroup>,
}

impl LiveBlockIndex {
    pub fn build(rope: &crop::Rope, version: u64) -> Self {
        let mut groups = Vec::new();
        let total = rope.line_len();
        let mut line_idx = 0usize;
        let mut buf = String::with_capacity(256);

        while line_idx < total {
            read_line_into(rope, line_idx, &mut buf);
            let trimmed = buf.trim_start();

            // Fenced code block or Mermaid block
            if let Some(fence_char) = fence_marker(trimmed) {
                let fence_len = trimmed.bytes().take_while(|&b| b == fence_char).count();
                let info = trimmed[fence_len..].trim();
                let lang = info
                    .split_whitespace()
                    .next()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let is_mermaid = lang
                    .as_deref()
                    .is_some_and(|l| l.eq_ignore_ascii_case("mermaid"));

                let start_line = line_idx;
                let mut end_line = total.saturating_sub(1);
                let mut scan = line_idx + 1;
                while scan < total {
                    read_line_into(rope, scan, &mut buf);
                    let st = buf.trim_start();
                    let close_len = st.bytes().take_while(|&b| b == fence_char).count();
                    if close_len >= fence_len && st[close_len..].trim().is_empty() {
                        end_line = scan;
                        break;
                    }
                    scan += 1;
                }

                groups.push(BlockGroup {
                    start_line,
                    end_line,
                    kind: if is_mermaid {
                        BlockGroupKind::Mermaid
                    } else {
                        BlockGroupKind::CodeFence { language: lang }
                    },
                });
                line_idx = end_line + 1;
                continue;
            }

            // Display math block `$$ ... $$`
            let math_trimmed = trimmed.trim();
            let is_single_line_math = math_trimmed.starts_with("$$")
                && math_trimmed.ends_with("$$")
                && math_trimmed.len() > 4;
            if math_trimmed == "$$" {
                let start_line = line_idx;
                let mut end_line = line_idx;
                let mut scan = line_idx + 1;
                while scan < total {
                    read_line_into(rope, scan, &mut buf);
                    if buf.trim() == "$$" {
                        end_line = scan;
                        break;
                    }
                    scan += 1;
                }
                if end_line > start_line {
                    groups.push(BlockGroup {
                        start_line,
                        end_line,
                        kind: BlockGroupKind::MathBlock,
                    });
                    line_idx = end_line + 1;
                    continue;
                }
                // Restore original line if unmatched `$$`
                read_line_into(rope, line_idx, &mut buf);
            } else if is_single_line_math {
                groups.push(BlockGroup {
                    start_line: line_idx,
                    end_line: line_idx,
                    kind: BlockGroupKind::MathBlock,
                });
                line_idx += 1;
                continue;
            }

            // GFM pipe table (header row + separator row + 0+ body rows)
            if buf.trim_start().contains('|') && line_idx + 1 < total {
                let header_cells = split_table_cells(&buf);
                let mut next_buf = String::new();
                read_line_into(rope, line_idx + 1, &mut next_buf);
                if header_cells.len() >= 2 && is_table_separator(&next_buf) {
                    let start_line = line_idx;
                    let mut col_widths: Vec<usize> = header_cells
                        .iter()
                        .map(|c| c.chars().count().max(3))
                        .collect();
                    let mut scan = line_idx + 2;
                    while scan < total {
                        read_line_into(rope, scan, &mut buf);
                        if !buf.contains('|') || buf.trim().is_empty() {
                            break;
                        }
                        for (ci, cell) in split_table_cells(&buf).into_iter().enumerate() {
                            let w = cell.chars().count();
                            if ci < col_widths.len() {
                                col_widths[ci] = col_widths[ci].max(w);
                            } else {
                                col_widths.push(w.max(3));
                            }
                        }
                        scan += 1;
                    }
                    groups.push(BlockGroup {
                        start_line,
                        end_line: scan.saturating_sub(1),
                        kind: BlockGroupKind::Table { col_widths },
                    });
                    line_idx = scan;
                    continue;
                }
            }

            line_idx += 1;
        }

        Self { version, groups }
    }

    pub fn group_for_line(&self, line: usize) -> Option<(usize, &BlockGroup)> {
        let idx = self
            .groups
            .binary_search_by(|g| {
                if g.end_line < line {
                    std::cmp::Ordering::Less
                } else if g.start_line > line {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .ok()?;
        Some((idx, &self.groups[idx]))
    }
}

/// Classifies a single document line using the pre-scanned block index.
pub fn classify_line(line_idx: usize, raw: &str, index: &LiveBlockIndex) -> LineKind {
    if let Some((group_idx, group)) = index.group_for_line(line_idx) {
        return match &group.kind {
            BlockGroupKind::CodeFence { language } => {
                if line_idx == group.start_line {
                    LineKind::CodeOpen {
                        language: language.clone(),
                    }
                } else if line_idx == group.end_line && is_closing_fence(raw) {
                    LineKind::CodeClose
                } else {
                    LineKind::CodeBody {
                        language: language.clone(),
                    }
                }
            }
            BlockGroupKind::Mermaid => LineKind::MermaidLine {
                group_idx,
                is_first: line_idx == group.start_line,
            },
            BlockGroupKind::MathBlock => LineKind::MathLine {
                group_idx,
                is_first: line_idx == group.start_line,
            },
            BlockGroupKind::Table { .. } => {
                let is_header = line_idx == group.start_line;
                let is_separator = line_idx == group.start_line + 1;
                LineKind::TableRow {
                    group_idx,
                    cells: split_table_cells(raw),
                    is_header,
                    is_separator,
                }
            }
        };
    }

    let trimmed = raw.trim_start();
    let indent = raw.len() - trimmed.len();

    // Horizontal rule
    if is_horizontal_rule(trimmed) {
        return LineKind::HorizontalRule;
    }

    // ATX heading (`#` .. `######` followed by space or EOL)
    if trimmed.starts_with('#') {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after = &trimmed[hashes..];
            if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
                let ws = after.len() - after.trim_start().len();
                return LineKind::Heading {
                    level: hashes as u8,
                    content_start: indent + hashes + ws,
                };
            }
        }
    }

    // Blockquote (`> `)
    if trimmed.starts_with('>') {
        let mut depth = 0usize;
        let mut pos = indent;
        let bytes = raw.as_bytes();
        while pos < bytes.len() {
            if bytes[pos] == b'>' {
                depth += 1;
                pos += 1;
                if pos < bytes.len() && bytes[pos] == b' ' {
                    pos += 1;
                }
            } else {
                break;
            }
        }
        return LineKind::Blockquote {
            depth,
            content_start: pos,
        };
    }

    // Unordered list or GFM task list item (`- [ ]`, `- [x]`, `* [ ]`)
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        let indent_px = (indent as f32 / 2.0) * 14.0;
        let after_bullet = indent + 2;
        if let Some(checked) = rest
            .strip_prefix("[ ] ")
            .map(|_| false)
            .or_else(|| rest.strip_prefix("[x] ").map(|_| true))
            .or_else(|| rest.strip_prefix("[X] ").map(|_| true))
        {
            return LineKind::TaskItem {
                checked,
                indent_px,
                checkbox_range: after_bullet..after_bullet + 3,
                content_start: after_bullet + 4,
            };
        }
        return LineKind::BulletList {
            indent_px,
            content_start: after_bullet,
        };
    }

    // Ordered list item (`1. text`, `12) text`)
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 9 {
        let rest = &trimmed[digits..];
        if let Some(after_delim) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            let indent_px = (indent as f32 / 2.0) * 14.0;
            let delim = if rest.starts_with(") ") { ")" } else { "." };
            let _ = after_delim;
            return LineKind::OrderedList {
                number: format!("{}{delim}", &trimmed[..digits]),
                indent_px,
                content_start: indent + digits + 2,
            };
        }
    }

    LineKind::Normal
}

/// Transforms inline Markdown syntax inside `raw[content_start..]` into display text
/// with hidden delimiters, styled spans, and exact bidirectional byte mappings.
pub fn project_inline_line(raw: &str, content_start: usize) -> LiveLineMap {
    let start = content_start.min(raw.len());
    let slice = &raw[start..];
    let bytes = slice.as_bytes();
    let len = bytes.len();

    let mut display_text = String::with_capacity(len);
    let mut display_to_doc = Vec::with_capacity(len + 1);
    let mut spans = Vec::new();
    let mut i = 0usize;

    let push_char = |out: &mut String, map: &mut Vec<usize>, ch: char, raw_pos: usize| {
        for _ in 0..ch.len_utf8() {
            map.push(raw_pos);
        }
        out.push(ch);
    };

    while i < len {
        // Inline code: `` `code` ``
        if bytes[i] == b'`' {
            let tick_count = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let search_from = i + tick_count;
            let delim = &slice[i..i + tick_count];
            if let Some(rel_end) = slice[search_from..].find(delim) {
                let code_end = search_from + rel_end;
                let ds = display_text.len();
                for (off, ch) in slice[search_from..code_end].char_indices() {
                    push_char(
                        &mut display_text,
                        &mut display_to_doc,
                        ch,
                        start + search_from + off,
                    );
                }
                let de = display_text.len();
                if ds < de {
                    spans.push(LiveSpan {
                        range: ds..de,
                        role: LiveStyleRole::Code,
                        bold: false,
                        italic: false,
                        strike: false,
                    });
                }
                i = code_end + tick_count;
                continue;
            }
        }

        // Inline image: `![alt](url)` (rendered cleanly as placeholder text when mixed in prose)
        if bytes[i] == b'!'
            && bytes.get(i + 1) == Some(&b'[')
            && let Some(close_bracket) = slice[i + 2..].find(']')
        {
            let alt_start = i + 2;
            let alt_end = alt_start + close_bracket;
            if slice.as_bytes().get(alt_end + 1) == Some(&b'(')
                && let Some(close_paren) = slice[alt_end + 2..].find(')')
            {
                let ds = display_text.len();
                let alt_slice = &slice[alt_start..alt_end];
                if alt_slice.is_empty() {
                    for ch in "image".chars() {
                        push_char(&mut display_text, &mut display_to_doc, ch, start + i);
                    }
                } else {
                    for (off, ch) in alt_slice.char_indices() {
                        push_char(
                            &mut display_text,
                            &mut display_to_doc,
                            ch,
                            start + alt_start + off,
                        );
                    }
                }
                let de = display_text.len();
                if ds < de {
                    spans.push(LiveSpan {
                        range: ds..de,
                        role: LiveStyleRole::Marker,
                        bold: false,
                        italic: false,
                        strike: false,
                    });
                }
                i = alt_end + 2 + close_paren + 1;
                continue;
            }
        }

        // Inline link: `[label](url)`
        if bytes[i] == b'['
            && let Some(close_bracket) = slice[i + 1..].find(']')
        {
            let label_start = i + 1;
            let label_end = label_start + close_bracket;
            if slice.as_bytes().get(label_end + 1) == Some(&b'(')
                && let Some(close_paren) = slice[label_end + 2..].find(')')
            {
                let ds = display_text.len();
                for (off, ch) in slice[label_start..label_end].char_indices() {
                    push_char(
                        &mut display_text,
                        &mut display_to_doc,
                        ch,
                        start + label_start + off,
                    );
                }
                let de = display_text.len();
                if ds < de {
                    spans.push(LiveSpan {
                        range: ds..de,
                        role: LiveStyleRole::Link,
                        bold: false,
                        italic: false,
                        strike: false,
                    });
                }
                i = label_end + 2 + close_paren + 1;
                continue;
            }
        }

        // Inline LaTeX math: `$expr$`
        if bytes[i] == b'$'
            && (i == 0 || bytes[i - 1] != b'\\')
            && bytes.get(i + 1) != Some(&b'$')
            && let Some(rel_end) = find_closing_dollar(slice, i + 1)
        {
            let inner = &slice[i + 1..i + 1 + rel_end];
            let rendered = latex_to_unicode(inner);
            let ds = display_text.len();
            let raw_anchor = start + i + 1;
            for ch in rendered.chars() {
                push_char(&mut display_text, &mut display_to_doc, ch, raw_anchor);
            }
            let de = display_text.len();
            if ds < de {
                spans.push(LiveSpan {
                    range: ds..de,
                    role: LiveStyleRole::Math,
                    bold: false,
                    italic: true,
                    strike: false,
                });
            }
            i = i + 1 + rel_end + 1;
            continue;
        }

        // Bold (`**...**` or `__...__`)
        if (slice[i..].starts_with("**") || slice[i..].starts_with("__"))
            && let Some(delim) = slice.get(i..i + 2)
            && let Some(rel_end) = slice[i + 2..].find(delim)
            && rel_end > 0
        {
            let inner_start = i + 2;
            let inner_end = inner_start + rel_end;
            let ds = display_text.len();
            for (off, ch) in slice[inner_start..inner_end].char_indices() {
                push_char(
                    &mut display_text,
                    &mut display_to_doc,
                    ch,
                    start + inner_start + off,
                );
            }
            let de = display_text.len();
            if ds < de {
                spans.push(LiveSpan {
                    range: ds..de,
                    role: LiveStyleRole::Normal,
                    bold: true,
                    italic: false,
                    strike: false,
                });
            }
            i = inner_end + 2;
            continue;
        }

        // Strikethrough (`~~...~~`)
        if slice[i..].starts_with("~~")
            && let Some(rel_end) = slice[i + 2..].find("~~")
            && rel_end > 0
        {
            let inner_start = i + 2;
            let inner_end = inner_start + rel_end;
            let ds = display_text.len();
            for (off, ch) in slice[inner_start..inner_end].char_indices() {
                push_char(
                    &mut display_text,
                    &mut display_to_doc,
                    ch,
                    start + inner_start + off,
                );
            }
            let de = display_text.len();
            if ds < de {
                spans.push(LiveSpan {
                    range: ds..de,
                    role: LiveStyleRole::Normal,
                    bold: false,
                    italic: false,
                    strike: true,
                });
            }
            i = inner_end + 2;
            continue;
        }

        // Italic (`*...*` or `_..._`)
        if (bytes[i] == b'*' || bytes[i] == b'_')
            && let marker = bytes[i] as char
            && let Some(next_ch) = slice[i + 1..].chars().next()
            && !next_ch.is_whitespace()
            && let Some(rel_end) = slice[i + 1..].find(marker)
            && rel_end > 0
        {
            let inner_start = i + 1;
            let inner_end = inner_start + rel_end;
            let ds = display_text.len();
            for (off, ch) in slice[inner_start..inner_end].char_indices() {
                push_char(
                    &mut display_text,
                    &mut display_to_doc,
                    ch,
                    start + inner_start + off,
                );
            }
            let de = display_text.len();
            if ds < de {
                spans.push(LiveSpan {
                    range: ds..de,
                    role: LiveStyleRole::Normal,
                    bold: false,
                    italic: true,
                    strike: false,
                });
            }
            i = inner_end + 1;
            continue;
        }

        // Plain character
        let ch = slice[i..].chars().next().unwrap();
        push_char(&mut display_text, &mut display_to_doc, ch, start + i);
        i += ch.len_utf8();
    }

    display_to_doc.push(raw.len());
    LiveLineMap {
        display_text,
        spans,
        display_to_doc,
    }
}

pub fn split_table_cells(row: &str) -> Vec<String> {
    let mut trimmed = row.trim();
    if let Some(rest) = trimmed.strip_prefix('|') {
        trimmed = rest;
    }
    if let Some(rest) = trimmed.strip_suffix('|') {
        trimmed = rest;
    }
    trimmed.split('|').map(|c| c.trim().to_owned()).collect()
}

pub fn is_table_separator(row: &str) -> bool {
    let cells = split_table_cells(row);
    cells.len() >= 2
        && cells.iter().all(|c| {
            let s = c.trim();
            !s.is_empty()
                && s.bytes().all(|b| b == b'-' || b == b':' || b == b' ')
                && s.contains('-')
        })
}

fn find_closing_dollar(slice: &str, from: usize) -> Option<usize> {
    let bytes = slice.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'$' && bytes[i - 1] != b'\\' {
            let len = i - from;
            if len > 0 {
                return Some(len);
            }
        }
        i += 1;
    }
    None
}

fn fence_marker(trimmed: &str) -> Option<u8> {
    if trimmed.starts_with("```") {
        Some(b'`')
    } else if trimmed.starts_with("~~~") {
        Some(b'~')
    } else {
        None
    }
}

fn is_closing_fence(raw: &str) -> bool {
    let t = raw.trim_start();
    (t.starts_with("```") && t.trim_matches('`').trim().is_empty())
        || (t.starts_with("~~~") && t.trim_matches('~').trim().is_empty())
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let t = trimmed.trim_end();
    if t.len() < 3 {
        return false;
    }
    let first = t.as_bytes()[0];
    if !matches!(first, b'-' | b'*' | b'_') {
        return false;
    }
    let count = t.bytes().filter(|&b| b == first).count();
    count >= 3 && t.bytes().all(|b| b == first || b == b' ')
}

/// Returns true for UNC or network-share paths (`\\host\share`, `//host/share`, `file://host/...`).
pub fn is_unc_or_network_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
        || trimmed.starts_with(r"\/")
        || trimmed.starts_with(r"/\")
    {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("file://") {
        // Only local `file:///` and `file://localhost/` are non-network file URIs.
        if !rest.starts_with('/') && !rest.starts_with("localhost/") {
            return true;
        }
    }
    false
}

/// Returns true only for safe external URIs (`http://`, `https://`, `mailto:`).
/// Rejects arbitrary OS protocol handlers (`ms-office:`, `ms-msdt:`, `file://`, `javascript:`, etc.).
pub fn is_safe_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) || trimmed.contains('\\') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
    {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        return !host.is_empty();
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        return !rest.is_empty();
    }
    false
}

/// Returns true for safe local file paths (relative paths, local drive letters, or local `file:///` URIs).
/// Rejects control chars, UNC/SMB network paths, and non-drive URI schemes.
pub fn is_safe_local_path(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || is_unc_or_network_path(trimmed)
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("file:///") || lower.starts_with("file://localhost/") {
        return true;
    }
    if let Some((scheme, _)) = lower.split_once(':') {
        if scheme.len() == 1 && scheme.as_bytes()[0].is_ascii_alphabetic() {
            return true;
        }
        if scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return false;
        }
    }
    true
}

/// Returns true for local file extensions allowed to open as text tabs via Markdown links.
pub fn is_allowed_markdown_link_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mdx" | "txt"
            )
        })
}

/// Returns true for safe navigation/resource URLs and relative paths (rejects `javascript:`,
/// `data:`, `file:`, `ms-office:`, `ms-msdt:`, UNC paths, and control characters).
pub fn is_safe_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    if is_safe_external_url(trimmed) {
        return true;
    }
    if trimmed.starts_with('#') {
        return true;
    }
    if trimmed.to_ascii_lowercase().starts_with("file:") {
        return false;
    }
    !trimmed.contains('\\') && is_safe_local_path(trimmed)
}

/// Parses a Markdown link/image destination up to the matching `)`, supporting balanced
/// nested parentheses and stripping optional angle brackets `<...>` and trailing `"title"`.
pub fn parse_dest(s: &str) -> Option<(String, usize)> {
    let mut depth = 0usize;
    let mut end_idx = None;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    end_idx = Some(i);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let end = end_idx?;
    let raw_inner = s[..end].trim();
    let url = if let Some(after_lt) = raw_inner.strip_prefix('<') {
        after_lt.split_once('>').map(|(u, _)| u).unwrap_or(after_lt)
    } else {
        raw_inner.split_whitespace().next().unwrap_or("")
    };
    Some((url.to_owned(), end + 1))
}

/// Extracts the URL destination from `[label](url)` starting at `label_start`.
pub fn extract_link_url(raw: &str, label_start: usize) -> Option<String> {
    let tail = raw.get(label_start..)?;
    let close_bracket = tail.find("](")?;
    let (url, _) = parse_dest(&tail[close_bracket + 2..])?;
    (!url.is_empty()).then_some(url)
}

/// Finds the destination URL of an inline `[label](url)` link overlapping `col_byte` on `raw`.
/// Skips inline code spans and image syntax `![alt](url)`.
pub fn find_link_url_at_offset(raw: &str, col_byte: usize) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut in_code = false;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if !in_code && bytes[i] == b'[' {
            let is_image = i > 0 && bytes[i - 1] == b'!';
            if let Some(close_bracket_rel) = raw[i + 1..].find("](") {
                let close_bracket = i + 1 + close_bracket_rel;
                let url_start = close_bracket + 2;
                if let Some((url, consumed)) = parse_dest(&raw[url_start..]) {
                    let close_paren = url_start + consumed - 1;
                    if !is_image && col_byte >= i && col_byte <= close_paren && !url.is_empty() {
                        return Some(url);
                    }
                    i = close_paren + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_inline_markdown_with_exact_byte_mapping() {
        let raw = "Cześć **zażółć** i [link](https://example.com) oraz `kod` oraz $E=mc^2$.";
        let map = project_inline_line(raw, 0);
        assert_eq!(map.display_text, "Cześć zażółć i link oraz kod oraz E=mc².");
        assert!(
            map.spans
                .iter()
                .any(|s| s.bold && &map.display_text[s.range.clone()] == "zażółć")
        );
        assert!(
            map.spans
                .iter()
                .any(|s| s.role == LiveStyleRole::Link
                    && &map.display_text[s.range.clone()] == "link")
        );
        assert!(
            map.spans
                .iter()
                .any(|s| s.role == LiveStyleRole::Code
                    && &map.display_text[s.range.clone()] == "kod")
        );
        assert!(map.spans.iter().any(
            |s| s.role == LiveStyleRole::Math && &map.display_text[s.range.clone()] == "E=mc²"
        ));

        // Verify clicking start of `zażółć` maps back past `**`.
        let bold_display_start = map.display_text.find("zażółć").unwrap();
        let raw_bold_start = raw.find("zażółć").unwrap();
        assert_eq!(
            map.display_to_doc_offset(bold_display_start),
            raw_bold_start
        );
    }

    #[test]
    fn classifies_headings_tasks_and_rules() {
        let idx = LiveBlockIndex::default();
        assert_eq!(
            classify_line(0, "## Nagłówek", &idx),
            LineKind::Heading {
                level: 2,
                content_start: 3
            }
        );
        assert!(matches!(
            classify_line(1, "- [x] Done", &idx),
            LineKind::TaskItem { checked: true, .. }
        ));
        assert_eq!(classify_line(2, "---", &idx), LineKind::HorizontalRule);
    }

    #[test]
    fn builds_table_math_and_mermaid_groups() {
        let sample = "\
| A | B |
| --- | --- |
| 1 | 2222 |

```mermaid
flowchart LR
  X --> Y
```

$$
x^2 + 1
$$
";
        let rope = crop::Rope::from(sample);
        let idx = LiveBlockIndex::build(&rope, 1);
        assert_eq!(idx.groups.len(), 3);
        assert!(
            matches!(&idx.groups[0].kind, BlockGroupKind::Table { col_widths } if col_widths == &[3, 4])
        );
        assert_eq!(idx.groups[1].kind, BlockGroupKind::Mermaid);
        assert_eq!(idx.groups[2].kind, BlockGroupKind::MathBlock);
    }

    #[test]
    fn classifies_ordered_lists_and_finds_link_urls() {
        let idx = LiveBlockIndex::default();
        assert_eq!(
            classify_line(0, "  12. Item twelve", &idx),
            LineKind::OrderedList {
                number: "12.".to_owned(),
                indent_px: 14.0,
                content_start: 6,
            }
        );
        assert_eq!(
            classify_line(0, "3) Third", &idx),
            LineKind::OrderedList {
                number: "3)".to_owned(),
                indent_px: 0.0,
                content_start: 3,
            }
        );

        let line = "See [docs](https://example.com) and `[code](https://no)` or ![img](a.png).";
        assert_eq!(
            find_link_url_at_offset(line, line.find("docs").unwrap()).as_deref(),
            Some("https://example.com")
        );
        let wiki = "See [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)).";
        assert_eq!(
            find_link_url_at_offset(wiki, wiki.find("Rust").unwrap()).as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(programming_language)")
        );
        assert_eq!(
            extract_link_url(wiki, wiki.find("Rust").unwrap()).as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(programming_language)")
        );
        assert_eq!(
            find_link_url_at_offset(line, line.find("code").unwrap()),
            None
        );
        assert_eq!(
            find_link_url_at_offset(line, line.find("img").unwrap()),
            None
        );
        assert!(!is_safe_url("javascript:alert(1)"));
        assert!(!is_safe_url("ms-office:cmd"));
        assert!(!is_safe_url("ms-msdt:/id"));
        assert!(!is_safe_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_safe_url("file://evil/share/a.md"));
        assert!(!is_safe_url(r"\\evil\share\a.md"));
        assert!(!is_safe_url("//evil/share/a.md"));
        assert!(!is_safe_url("https://example.com\r\ninjected"));
        assert!(is_safe_url("https://example.com"));
        assert!(is_safe_url("./notes/todo.md"));
        assert!(is_safe_local_path("img/pic.png"));
        assert!(!is_safe_local_path("file://evil/share/pic.png"));
        assert!(!is_safe_local_path(r"\\evil\share\pic.png"));
        assert!(!is_safe_local_path("data:image/png;base64,abc"));
        assert!(is_allowed_markdown_link_path(std::path::Path::new(
            "notes.md"
        )));
        assert!(!is_allowed_markdown_link_path(std::path::Path::new(
            "calc.exe"
        )));
        assert!(!is_allowed_markdown_link_path(std::path::Path::new(
            "run.bat"
        )));
    }
}
