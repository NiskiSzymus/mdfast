//! Time synchronous edit and view preparation, excluding GPUI layout and paint.
#[path = "../../md-core/examples/common/mod.rs"]
mod common;
use std::hint::black_box;
use std::time::Instant;

use md_core::Document;
use md_editor::{EditorBuffer, EditorCanvas, EditorTheme, export_markdown_to_html};

fn main() {
    let mut measurements = common::Measurements::from_args(31);
    let source = common::build_fixture(measurements.lines);
    for (name, newline, outline, find) in [
        ("typing", false, false, false),
        ("enter", true, false, false),
        ("typing_outline", false, true, false),
        ("typing_find", false, false, true),
        ("typing_outline_find", false, true, true),
    ] {
        let mut buffer = EditorBuffer::new(1, Document::from_str_preserving(&source));
        buffer.move_vertical((measurements.lines / 2) as isize, false);
        buffer.move_line_end(false);
        if find {
            buffer.set_find_query("zzzzzz".into());
        }
        for _ in 0..measurements.edits {
            let start = Instant::now();
            if newline {
                buffer.insert_newline_smart();
            } else {
                buffer.insert_text("x");
            }
            if outline {
                black_box(
                    buffer
                        .outline_headings()
                        .iter()
                        .take(64)
                        .cloned()
                        .collect::<Vec<_>>(),
                );
            }
            black_box(buffer.word_count());
            black_box(EditorCanvas::from_buffer(
                &mut buffer,
                EditorTheme::dark(),
                true,
            ));
            measurements.record(name, start.elapsed());
        }
    }
    for (name, query, regex) in [
        ("literal_search", "Section 55:", false),
        ("regex_search", r"Section 5\d:", true),
    ] {
        let mut buffer = EditorBuffer::new(1, Document::from_str_preserving(&source));
        if regex {
            buffer.toggle_regex();
        }
        let start = Instant::now();
        buffer.set_find_query(query.into());
        measurements.record(name, start.elapsed());
        assert!(!buffer.find_matches.is_empty());
    }
    let doc = Document::from_str_preserving(&source);
    let start = Instant::now();
    let html = black_box(export_markdown_to_html("Benchmark", doc.rope(), true));
    measurements.record("html_export", start.elapsed());
    assert!(html.contains("Performance Benchmark"));
    measurements.finish(source.len());
}
