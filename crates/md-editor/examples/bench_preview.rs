//! Time synchronous preparation for the status bar and Live Preview.
#[path = "../../md-core/examples/common/mod.rs"]
mod common;
use std::hint::black_box;
use std::time::Instant;

use md_core::Document;
use md_editor::{EditorBuffer, EditorCanvas, EditorTheme};

fn main() {
    let source = common::build_fixture(50_000);
    for run in 1..=4 {
        let mut buffer = EditorBuffer::new(1, Document::from_str_preserving(&source));
        buffer.move_vertical(25_000, false);
        let mut times = Vec::new();
        for _ in 0..31 {
            buffer.insert_text("x");
            let start = Instant::now();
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
            "Series {run}, 31 edits. First {first:?}, p50 {:?}, p95 {:?}",
            times[15], times[29]
        );
    }
}
