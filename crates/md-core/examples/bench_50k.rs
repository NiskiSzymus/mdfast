use std::time::Instant;
use std::{fs, hint::black_box};

use md_core::{Document, MarkdownEngine};

const INITIAL_VIEWPORT_BYTES: usize = 64 * 1024;

mod common;
use common::build_fixture;

fn main() {
    let mut measurements = common::Measurements::from_args(500);
    let fixture = build_fixture(measurements.lines);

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
    let _features = black_box(engine.extract_features(doc.rope()));
    let features_elapsed = t_features.elapsed();

    // Edit inside a paragraph body (representative of normal typing, not breaking a heading marker).
    let mut edit_line = doc.line_count() / 2;
    while !doc
        .rope()
        .line(edit_line)
        .to_string()
        .starts_with("Paragraph ")
    {
        edit_line += 1;
    }
    let edit_offset = doc.rope().byte_of_line(edit_line) + 12;
    let viewport_end = doc
        .rope()
        .byte_of_line((edit_line + 70).min(doc.line_count().saturating_sub(1)));
    let mut edit_timings = Vec::with_capacity(measurements.edits);
    let mut inline_timings = Vec::with_capacity(measurements.edits);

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
        start_position: tree_sitter::Point {
            row: pt.row,
            column: pt.column,
        },
        old_end_position: tree_sitter::Point {
            row: pt.row,
            column: pt.column,
        },
        new_end_position: tree_sitter::Point {
            row: pt.row,
            column: pt.column + 1,
        },
    });
    let _flat_tree2 = flat_parser
        .parse(flat_buf.as_bytes(), Some(&flat_tree))
        .unwrap();
    let flat_inc_elapsed = t_flat_edit.elapsed();

    // Check inline parse count & single-line inline cost.
    let single_line_end = doc.rope().byte_of_line(edit_line + 1);
    let t_single_inline = Instant::now();
    let _single = engine.parse_inline_in_range(doc.rope(), edit_offset..single_line_end);
    let single_inline_elapsed = t_single_inline.elapsed();

    let mut rope_edit_timings = Vec::with_capacity(measurements.edits);
    for i in 0..measurements.edits {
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

    for (name, time) in [
        ("load", load_elapsed),
        ("prefix_parse", prefix_elapsed),
        ("block_parse", full_elapsed),
        ("flat_parse", flat_full_elapsed),
        ("flat_update", flat_inc_elapsed),
        ("extract_features", features_elapsed),
        ("inline_line", single_inline_elapsed),
        ("undo_parse", undo_elapsed),
        ("snapshot", snap_elapsed),
    ] {
        measurements.record(name, time);
    }
    for (name, times) in [
        ("rope_edit", rope_edit_timings),
        ("block_update", edit_timings),
        ("inline_viewport", inline_timings),
    ] {
        for time in times {
            measurements.record(name, time);
        }
    }

    // Only operate on a newly created directory, even when a previous run failed.
    let dir = std::env::temp_dir().join(format!("mdfast-bench-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("fixture.md");
    fs::write(&path, &fixture).unwrap();
    let start = Instant::now();
    let mut opened = Document::open(&path).unwrap();
    measurements.record("disk_open", start.elapsed());
    let start = Instant::now();
    opened.save_to(&path).unwrap();
    measurements.record("disk_save", start.elapsed());
    assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
    measurements.finish(fixture.len());
}
