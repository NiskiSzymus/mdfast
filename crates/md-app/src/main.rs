use std::path::PathBuf;
use std::time::Instant;

use md_core::{Document, MarkdownEngine};
use md_ipc::{ForwardResult, IpcServer, default_endpoint_name, try_forward};

const INITIAL_PARSE_BYTES: usize = 64 * 1024;

fn main() {
    let start = Instant::now();
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let endpoint = default_endpoint_name();

    // Pre-window fast path: forward CLI args to an existing instance and exit immediately.
    if matches!(try_forward(&endpoint, &files), ForwardResult::Forwarded) {
        return;
    }

    let _ipc_server = IpcServer::bind(&endpoint).ok();

    if let Some(first_file) = files.first() {
        match Document::open(first_file) {
            Ok(doc) => {
                let mut engine = MarkdownEngine::new();
                engine.parse_prefix(doc.rope(), INITIAL_PARSE_BYTES);
                println!(
                    "mdfast Phase 0 harness | {} | {} lines | {} bytes | {} | {} | BOM={} | cold={:.2}ms",
                    first_file.display(),
                    doc.line_count(),
                    doc.byte_len(),
                    doc.encoding().label(),
                    doc.line_ending().label(),
                    doc.has_bom(),
                    start.elapsed().as_secs_f64() * 1_000.0
                );
            }
            Err(err) => {
                eprintln!("Failed to open {}: {err}", first_file.display());
                std::process::exit(1);
            }
        }
    } else {
        let doc = Document::new_empty();
        println!(
            "mdfast Phase 0 harness | empty buffer | {} | {} | cold={:.2}ms",
            doc.encoding().label(),
            doc.line_ending().label(),
            start.elapsed().as_secs_f64() * 1_000.0
        );
    }
}
