use std::time::{Duration, Instant};

use md_core::{Document, MarkdownEngine};

const TARGET_LINES: usize = 50_000;
const EDIT_ITERATIONS: usize = 500;
const INITIAL_VIEWPORT_BYTES: usize = 64 * 1024;

fn build_fixture(lines: usize) -> String {
    let mut out = String::with_capacity(lines * 56);
    let mut written = 0usize;
    let mut section = 0usize;

    while written < lines {
        section += 1;
        out.push_str(&format!("# Section {section}: Performance Benchmark\r\n"));
        written += 1;
        if written >= lines {
            break;
        }

        out.push_str("\r\n");
        written += 1;

        for p in 1..=8 {
            if written >= lines {
                break;
            }
            out.push_str(&format!(
                "Paragraph {p} with **bold**, *italic*, `code`, and [link](https://example.com/{section}).\r\n"
            ));
            written += 1;
        }

        if written + 5 <= lines && section.is_multiple_of(10) {
            out.push_str("```rust\r\nfn compute(x: usize) -> usize { x * 2 }\r\n```\r\n\r\n");
            written += 4;
        }
    }

    out
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn main() {
    let fixture = build_fixture(TARGET_LINES);
    let byte_size = fixture.len();

    let t_load = Instant::now();
    let mut doc = Document::from_bytes(fixture.as_bytes(), None);
    let load_elapsed = t_load.elapsed();

    let mut prefix_engine = MarkdownEngine::new();
    let t_prefix = Instant::now();
    prefix_engine.parse_prefix(doc.rope(), INITIAL_VIEWPORT_BYTES);
    let prefix_elapsed = t_prefix.elapsed();

    let mut engine = MarkdownEngine::new();
    let t_full = Instant::now();
    engine.parse(doc.rope());
    let full_elapsed = t_full.elapsed();

    let t_features = Instant::now();
    let features = engine.extract_features(doc.rope());
    let features_elapsed = t_features.elapsed();

    // Edit inside a paragraph body (representative of normal typing, not breaking a heading marker).
    let mut edit_line = doc.line_count() / 2;
    while !doc.rope().line(edit_line).to_string().starts_with("Paragraph ") {
        edit_line += 1;
    }
    let edit_offset = doc.rope().byte_of_line(edit_line) + 12;
    let viewport_end = doc
        .rope()
        .byte_of_line((edit_line + 70).min(doc.line_count().saturating_sub(1)));
    let mut edit_timings = Vec::with_capacity(EDIT_ITERATIONS);
    let mut inline_timings = Vec::with_capacity(EDIT_ITERATIONS);

    // Compare flat &[u8] block parse vs RopeByteCursor to isolate callback overhead.
    let mut flat_parser = tree_sitter::Parser::new();
    flat_parser
        .set_language(&tree_sitter_md::LANGUAGE.into())
        .unwrap();
    let t_flat = Instant::now();
    let mut flat_tree = flat_parser.parse(fixture.as_bytes(), None).unwrap();
    let flat_full_elapsed = t_flat.elapsed();

    let t_flat_edit = Instant::now();
    let mut flat_buf = fixture.clone();
    flat_buf.insert(edit_offset, 'x');
    let pt = md_core::byte_to_point(doc.rope(), edit_offset);
    flat_tree.edit(&tree_sitter::InputEdit {
        start_byte: edit_offset,
        old_end_byte: edit_offset,
        new_end_byte: edit_offset + 1,
        start_position: tree_sitter::Point { row: pt.row, column: pt.column },
        old_end_position: tree_sitter::Point { row: pt.row, column: pt.column },
        new_end_position: tree_sitter::Point { row: pt.row, column: pt.column + 1 },
    });
    let _flat_tree2 = flat_parser.parse(flat_buf.as_bytes(), Some(&flat_tree)).unwrap();
    let flat_inc_elapsed = t_flat_edit.elapsed();

    // Check inline parse count & single-line inline cost.
    let single_line_end = doc.rope().byte_of_line(edit_line + 1);
    let t_single_inline = Instant::now();
    let _single = engine.parse_inline_in_range(doc.rope(), edit_offset..single_line_end);
    let single_inline_elapsed = t_single_inline.elapsed();

    let mut rope_edit_timings = Vec::with_capacity(EDIT_ITERATIONS);
    for i in 0..EDIT_ITERATIONS {
        let ch = if i % 2 == 0 { "a" } else { "b" };
        let t_r = Instant::now();
        let change = doc
            .replace_range(edit_offset, edit_offset, ch)
            .expect("edit middle of document");
        rope_edit_timings.push(t_r.elapsed());

        let t_edit = Instant::now();
        engine.update(doc.rope(), change);
        edit_timings.push(t_edit.elapsed());

        let t_inline = Instant::now();
        let _inline = engine.parse_inline_in_range(doc.rope(), edit_offset..viewport_end);
        inline_timings.push(t_inline.elapsed());
    }
    rope_edit_timings.sort();
    edit_timings.sort();
    inline_timings.sort();

    let t_undo = Instant::now();
    let undo_changes = doc.undo();
    for change in undo_changes {
        engine.apply_change(change);
    }
    engine.parse(doc.rope());
    let undo_elapsed = t_undo.elapsed();

    let t_snap = Instant::now();
    let _snap = doc.snapshot();
    let snap_elapsed = t_snap.elapsed();

    println!("=== mdfast Phase 0 Benchmark ({TARGET_LINES} lines, {byte_size} bytes) ===");
    println!("Lines in rope      : {}", doc.line_count());
    println!("Line ending / enc  : {} / {}", doc.line_ending().label(), doc.encoding().label());
    println!("Headings / fences  : {} / {}", features.headings.len(), features.code_blocks.len());
    println!("Load into rope     : {:.3} ms", load_elapsed.as_secs_f64() * 1_000.0);
    println!("Prefix parse (64KB): {:.3} ms", prefix_elapsed.as_secs_f64() * 1_000.0);
    println!("Full block (rope)  : {:.3} ms", full_elapsed.as_secs_f64() * 1_000.0);
    println!("Full block (flat)  : {:.3} ms", flat_full_elapsed.as_secs_f64() * 1_000.0);
    println!("Inc block (flat)   : {:.3} ms", flat_inc_elapsed.as_secs_f64() * 1_000.0);
    println!("Extract features   : {:.3} ms", features_elapsed.as_secs_f64() * 1_000.0);
    println!(
        "Rope edit only p50 : {:.3} us (p95={:.3} us)",
        percentile(&rope_edit_timings, 0.50).as_secs_f64() * 1_000_000.0,
        percentile(&rope_edit_timings, 0.95).as_secs_f64() * 1_000_000.0,
    );
    println!(
        "Tree inc block p50 : {:.3} ms (p95={:.3} ms, p99={:.3} ms)",
        percentile(&edit_timings, 0.50).as_secs_f64() * 1_000.0,
        percentile(&edit_timings, 0.95).as_secs_f64() * 1_000.0,
        percentile(&edit_timings, 0.99).as_secs_f64() * 1_000.0,
    );
    println!(
        "Inline 1-line      : {:.3} ms | 70-line p50: {:.3} ms",
        single_inline_elapsed.as_secs_f64() * 1_000.0,
        percentile(&inline_timings, 0.50).as_secs_f64() * 1_000.0,
    );
    println!("Undo + block parse : {:.3} ms", undo_elapsed.as_secs_f64() * 1_000.0);
    println!("O(1) snapshot clone: {:.3} us", snap_elapsed.as_secs_f64() * 1_000_000.0);
}
