//! Time synchronous edit and view preparation, excluding GPUI layout and paint.
#[path = "../../md-core/examples/common/mod.rs"]
mod common;
use std::hint::black_box;
use std::time::Instant;

use md_core::Document;
use md_editor::{EditorBuffer, EditorCanvas, EditorTheme};

fn main() {
    let source = common::build_fixture(50_000);
    for (name, newline, outline, find) in [
        ("Typing", false, false, false),
        ("Enter", true, false, false),
        ("Typing with outline", false, true, false),
        ("Typing with find", false, false, true),
        ("Typing with outline and find", false, true, true),
    ] {
        let mut buffer = EditorBuffer::new(1, Document::from_str_preserving(&source));
        buffer.move_vertical(25_000, false);
        buffer.move_line_end(false);
        if find {
            buffer.set_find_query("zzzzzz".into());
        }
        let mut times = Vec::new();
        for _ in 0..31 {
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
            times.push(start.elapsed());
        }
        let first = times[0];
        times.sort();
        println!(
            "{name}, 31 edits. First {first:?}, p50 {:?}, p95 {:?}",
            times[15], times[29]
        );
    }
}
