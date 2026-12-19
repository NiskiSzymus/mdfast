use std::ops::Range;

use crop::Rope;
use tree_sitter::{InputEdit, Language, Node, Parser, Point, Range as TsRange, Tree};

use crate::document::{BytePoint, DocumentChange};

/// Extracted heading entry for the collapsible outline sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingItem {
    pub level: u8,
    pub text: String,
    pub line: usize,
    pub byte_range: Range<usize>,
}

/// Fenced code block metadata used for lazy Tree-sitter grammar loading and Mermaid rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockItem {
    pub language: Option<String>,
    pub byte_range: Range<usize>,
    pub content_range: Range<usize>,
    pub is_mermaid: bool,
}

/// Parsed inline AST for a single `inline` or `pipe_table_cell` block node in the active viewport.
#[derive(Debug)]
pub struct InlineTreeSlice {
    pub block_range: Range<usize>,
    pub tree: Tree,
}

/// Summary of document structure extracted from the block AST for deferred background tasks.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DocumentFeatures {
    pub headings: Vec<HeadingItem>,
    pub code_blocks: Vec<CodeBlockItem>,
    pub math_blocks: Vec<Range<usize>>,
    pub has_inline_math: bool,
}

/// Incremental Markdown parser separating the full-document block AST from on-demand
/// viewport-scoped inline parsing.
///
/// Using `tree-sitter-md`'s wrapper `MarkdownParser` directly re-parses every `inline`
/// node across the whole document on each keystroke (O(paragraphs) per edit). Keeping
/// one incremental block `Tree` and parsing inline ASTs only for the active byte range
/// keeps keystroke latency sub-millisecond even on 50,000+ line files.
pub struct MarkdownEngine {
    block_parser: Parser,
    inline_parser: Parser,
    block_language: Language,
    inline_language: Language,
    block_tree: Option<Tree>,
}

impl Default for MarkdownEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MarkdownEngine {
    pub fn new() -> Self {
        let block_language: Language = tree_sitter_md::LANGUAGE.into();
        let inline_language: Language = tree_sitter_md::INLINE_LANGUAGE.into();

        let mut block_parser = Parser::new();
        block_parser
            .set_language(&block_language)
            .expect("load tree-sitter-md block grammar");

        let mut inline_parser = Parser::new();
        inline_parser
            .set_language(&inline_language)
            .expect("load tree-sitter-md inline grammar");

        Self {
            block_parser,
            inline_parser,
            block_language,
            inline_language,
            block_tree: None,
        }
    }

    /// Clears any cached syntax tree (call before parsing a different document or un-edited snapshot).
    #[inline]
    pub fn reset(&mut self) {
        self.block_tree = None;
    }

    #[inline]
    pub fn block_tree(&self) -> Option<&Tree> {
        self.block_tree.as_ref()
    }

    #[inline]
    pub fn block_language(&self) -> &Language {
        &self.block_language
    }

    #[inline]
    pub fn inline_language(&self) -> &Language {
        &self.inline_language
    }

    /// Incrementally parses the full document block AST against the previous block tree.
    pub fn parse(&mut self, rope: &Rope) -> Option<&Tree> {
        self.parse_range_limit(rope, rope.byte_len())
    }

    /// Parses only the leading `max_bytes` prefix (aligned to a char boundary) so Frame 1
    /// can paint styled Markdown immediately on large files before full indexing completes.
    pub fn parse_prefix(&mut self, rope: &Rope, max_bytes: usize) -> Option<&Tree> {
        let mut limit = max_bytes.min(rope.byte_len());
        while limit > 0 && !rope.is_char_boundary(limit) {
            limit -= 1;
        }
        self.parse_range_limit(rope, limit)
    }

    /// Applies a rope mutation to the existing block syntax tree without reparsing yet.
    pub fn apply_change(&mut self, change: DocumentChange) {
        if let Some(tree) = self.block_tree.as_mut() {
            tree.edit(&InputEdit {
                start_byte: change.start_byte,
                old_end_byte: change.old_end_byte,
                new_end_byte: change.new_end_byte,
                start_position: to_ts_point(change.start_point),
                old_end_position: to_ts_point(change.old_end_point),
                new_end_position: to_ts_point(change.new_end_point),
            });
        }
    }

    /// Applies `change` and immediately re-parses the block tree incrementally.
    pub fn update(&mut self, rope: &Rope, change: DocumentChange) -> Option<&Tree> {
        self.apply_change(change);
        self.parse(rope)
    }

    /// Parses inline Markdown ASTs (`**bold**`, `*italic*`, `` `code` ``, `[link](url)`)
    /// only for `inline` and `pipe_table_cell` nodes intersecting `byte_range`.
    pub fn parse_inline_in_range(
        &mut self,
        rope: &Rope,
        byte_range: Range<usize>,
    ) -> Vec<InlineTreeSlice> {
        let Some(block_tree) = self.block_tree.as_ref() else {
            return Vec::new();
        };

        let mut results = Vec::new();
        let mut cursor = block_tree.walk();
        let mut visited_children = false;

        loop {
            let node = cursor.node();
            let node_start = node.start_byte();
            let node_end = node.end_byte();

            if !visited_children {
                // Prune subtrees that do not intersect the requested byte range.
                let intersects = node_start < byte_range.end && node_end > byte_range.start;
                if intersects {
                    let kind = node.kind();
                    if kind == "inline" || kind == "pipe_table_cell" {
                        if let Some(inline_tree) =
                            parse_inline_node(&mut self.inline_parser, rope, node)
                        {
                            results.push(InlineTreeSlice {
                                block_range: node_start..node_end,
                                tree: inline_tree,
                            });
                        }
                        visited_children = true;
                        continue;
                    }
                    if cursor.goto_first_child() {
                        continue;
                    }
                }
                visited_children = true;
            }

            if cursor.goto_next_sibling() {
                visited_children = false;
            } else if !cursor.goto_parent() {
                break;
            }
        }

        results
    }

    /// Extracts outline headings, fenced code blocks (including Mermaid), and math markers
    /// from the block AST in strict `O(N)` traversal order.
    pub fn extract_features(&self, rope: &Rope) -> DocumentFeatures {
        let mut features = DocumentFeatures::default();
        let Some(block_tree) = self.block_tree.as_ref() else {
            return features;
        };

        let mut code_ranges: Vec<Range<usize>> = Vec::new();
        let mut cursor = block_tree.walk();
        let mut visited_children = false;

        loop {
            let node = cursor.node();
            if !visited_children {
                match node.kind() {
                    "atx_heading" => {
                        if let Some(heading) = extract_atx_heading(rope, node) {
                            features.headings.push(heading);
                        }
                        visited_children = true;
                        continue;
                    }
                    "setext_heading" => {
                        if let Some(heading) = extract_setext_heading(rope, node) {
                            features.headings.push(heading);
                        }
                        visited_children = true;
                        continue;
                    }
                    "fenced_code_block" => {
                        let item = extract_fenced_code_block(rope, node);
                        code_ranges.push(item.byte_range.clone());
                        features.code_blocks.push(item);
                        visited_children = true;
                        continue;
                    }
                    _ => {
                        if cursor.goto_first_child() {
                            continue;
                        }
                        visited_children = true;
                    }
                }
            }

            if cursor.goto_next_sibling() {
                visited_children = false;
            } else if !cursor.goto_parent() {
                break;
            }
        }

        detect_math(rope, &code_ranges, &mut features);
        features
    }

    /// Returns whether the document contains any Mermaid block or LaTeX math expression.
    pub fn has_rich_blocks(&self, rope: &Rope) -> bool {
        let features = self.extract_features(rope);
        features.has_inline_math
            || !features.math_blocks.is_empty()
            || features.code_blocks.iter().any(|c| c.is_mermaid)
    }

    fn parse_range_limit(&mut self, rope: &Rope, limit: usize) -> Option<&Tree> {
        let slice = rope.byte_slice(..limit);
        let old_tree = self.block_tree.as_ref();

        let mut cursor = RopeByteCursor::new(slice);
        let parsed = self.block_parser.parse_with_options(
            &mut |byte_idx, _point| cursor.chunk_at(byte_idx),
            old_tree,
            None,
        )?;
        self.block_tree = Some(parsed);
        self.block_tree.as_ref()
    }
}

fn parse_inline_node(parser: &mut Parser, rope: &Rope, node: Node<'_>) -> Option<Tree> {
    let mut range = node.range();
    let mut ranges = Vec::new();
    let mut cursor = node.walk();
    if cursor.goto_first_child() {
        loop {
            let child = cursor.node();
            if child.is_named() {
                let child_range = child.range();
                ranges.push(TsRange {
                    start_byte: range.start_byte,
                    start_point: range.start_point,
                    end_byte: child_range.start_byte,
                    end_point: child_range.start_point,
                });
                range.start_byte = child_range.end_byte;
                range.start_point = child_range.end_point;
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
    ranges.push(range);

    parser.set_included_ranges(&ranges).ok()?;
    let mut end = node.end_byte().min(rope.byte_len());
    while end > 0 && !rope.is_char_boundary(end) {
        end -= 1;
    }
    let slice = rope.byte_slice(..end);
    let mut byte_cursor = RopeByteCursor::new(slice);
    parser.parse_with_options(
        &mut |byte_idx, _point| byte_cursor.chunk_at(byte_idx),
        None,
        None,
    )
}

/// Zero-copy sequential cursor over `crop::RopeSlice` chunks for `tree-sitter::Parser::parse_with_options`.
struct RopeByteCursor<'a> {
    slice: crop::RopeSlice<'a>,
    cached_start: usize,
    cached_chunk: &'a str,
}

impl<'a> RopeByteCursor<'a> {
    fn new(slice: crop::RopeSlice<'a>) -> Self {
        Self {
            slice,
            cached_start: 0,
            cached_chunk: "",
        }
    }

    fn chunk_at(&mut self, byte_idx: usize) -> &'a [u8] {
        let total = self.slice.byte_len();
        if byte_idx >= total {
            return &[];
        }

        let cached_end = self.cached_start + self.cached_chunk.len();
        if byte_idx >= self.cached_start && byte_idx < cached_end {
            return &self.cached_chunk.as_bytes()[byte_idx - self.cached_start..];
        }

        let tail = self.slice.byte_slice(byte_idx..);
        if let Some(chunk) = tail.chunks().next() {
            self.cached_start = byte_idx;
            self.cached_chunk = chunk;
            chunk.as_bytes()
        } else {
            &[]
        }
    }
}

#[inline]
fn to_ts_point(p: BytePoint) -> Point {
    Point {
        row: p.row,
        column: p.column,
    }
}

fn extract_atx_heading(rope: &Rope, node: Node<'_>) -> Option<HeadingItem> {
    let mut level = 1u8;
    let mut text = String::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "atx_h1_marker" => level = 1,
            "atx_h2_marker" => level = 2,
            "atx_h3_marker" => level = 3,
            "atx_h4_marker" => level = 4,
            "atx_h5_marker" => level = 5,
            "atx_h6_marker" => level = 6,
            "inline" => {
                text = rope
                    .byte_slice(child.start_byte()..child.end_byte())
                    .to_string()
                    .trim()
                    .to_owned();
            }
            _ => {}
        }
    }

    Some(HeadingItem {
        level,
        text,
        line: node.start_position().row,
        byte_range: node.start_byte()..node.end_byte(),
    })
}

fn extract_setext_heading(rope: &Rope, node: Node<'_>) -> Option<HeadingItem> {
    let mut level = 1u8;
    let mut text = String::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "setext_h1_underline" => level = 1,
            "setext_h2_underline" => level = 2,
            "paragraph" => {
                text = rope
                    .byte_slice(child.start_byte()..child.end_byte())
                    .to_string()
                    .trim()
                    .to_owned();
            }
            _ => {}
        }
    }

    Some(HeadingItem {
        level,
        text,
        line: node.start_position().row,
        byte_range: node.start_byte()..node.end_byte(),
    })
}

fn extract_fenced_code_block(rope: &Rope, node: Node<'_>) -> CodeBlockItem {
    let mut language: Option<String> = None;
    let mut content_range = node.start_byte()..node.start_byte();
    let mut cursor = node.walk();

    for child in node.children(&mut cursor) {
        match child.kind() {
            "info_string" => {
                let raw = rope
                    .byte_slice(child.start_byte()..child.end_byte())
                    .to_string();
                let first_token = raw.split_whitespace().next().unwrap_or("");
                if !first_token.is_empty() {
                    language = Some(first_token.to_owned());
                }
            }
            "code_fence_content" => {
                content_range = child.start_byte()..child.end_byte();
            }
            _ => {}
        }
    }

    let is_mermaid = language
        .as_deref()
        .is_some_and(|lang| lang.eq_ignore_ascii_case("mermaid"));

    CodeBlockItem {
        language,
        byte_range: node.start_byte()..node.end_byte(),
        content_range,
        is_mermaid,
    }
}

/// Lightweight pass detecting `$$...$$` display math blocks and `$...$` inline math
/// outside fenced code blocks so lazy renderers know whether to activate.
fn detect_math(rope: &Rope, code_ranges: &[Range<usize>], features: &mut DocumentFeatures) {
    let mut offset = 0usize;
    let mut open_block_start: Option<usize> = None;
    let mut in_inline_code = false;
    let mut code_idx = 0usize;
    let mut line_buf = String::with_capacity(256);

    for line in rope.raw_lines() {
        line_buf.clear();
        for chunk in line.chunks() {
            line_buf.push_str(chunk);
        }
        let line_len = line_buf.len();
        let line_start = offset;
        let line_end = offset + line_len;
        offset = line_end;

        while code_idx < code_ranges.len() && code_ranges[code_idx].end <= line_start {
            code_idx += 1;
        }
        let inside_code_block = code_idx < code_ranges.len()
            && line_start >= code_ranges[code_idx].start
            && line_start < code_ranges[code_idx].end;
        if inside_code_block {
            continue;
        }

        let trimmed = line_buf.trim();
        if trimmed == "$$" {
            if let Some(start) = open_block_start.take() {
                features.math_blocks.push(start..line_end);
            } else {
                open_block_start = Some(line_start);
            }
            continue;
        }
        if open_block_start.is_none()
            && trimmed.starts_with("$$")
            && trimmed.ends_with("$$")
            && trimmed.len() >= 4
        {
            features.math_blocks.push(line_start..line_end);
            continue;
        }

        if open_block_start.is_none() && !features.has_inline_math && line_buf.contains('$') {
            let bytes = line_buf.as_bytes();
            let mut dollar_open: Option<usize> = None;
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'`' {
                    in_inline_code = !in_inline_code;
                } else if !in_inline_code && bytes[i] == b'$' {
                    let escaped = i > 0 && bytes[i - 1] == b'\\';
                    if !escaped {
                        if let Some(start) = dollar_open {
                            if i > start + 1 {
                                features.has_inline_math = true;
                                break;
                            }
                        } else {
                            dollar_open = Some(i);
                        }
                    }
                }
                i += 1;
            }
            in_inline_code = false;
        }
    }
}
