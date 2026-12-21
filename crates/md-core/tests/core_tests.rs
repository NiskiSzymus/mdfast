use std::fs;
use std::time::{Duration, Instant};

use encoding_rs::{ISO_8859_2, WINDOWS_1250};
use md_core::{
    CoreError, Document, LineEnding, MarkdownEngine, Selection, TextEncoding, encode_with,
};

#[test]
fn preserves_crlf_and_lf_verbatim() {
    let crlf = "# Title\r\n\r\nLine one\r\nLine two\r\n";
    let mut doc = Document::from_bytes(crlf.as_bytes(), None);
    assert_eq!(doc.line_ending(), LineEnding::CrLf);
    assert_eq!(doc.encoding(), TextEncoding::Utf8);
    assert!(!doc.has_bom());
    assert_eq!(doc.rope().to_string(), crlf);

    // Pasting bare LF into a CRLF document normalizes only the newly inserted text.
    doc.replace_range(doc.byte_len(), doc.byte_len(), "A\nB\n")
        .unwrap();
    assert_eq!(
        doc.rope().to_string(),
        "# Title\r\n\r\nLine one\r\nLine two\r\nA\r\nB\r\n"
    );

    let lf = "# Title\n\nLine one\nLine two\n";
    let doc_lf = Document::from_bytes(lf.as_bytes(), None);
    assert_eq!(doc_lf.line_ending(), LineEnding::Lf);
    assert_eq!(doc_lf.rope().to_string(), lf);
}

#[test]
fn preserves_utf8_bom() {
    let mut raw = vec![0xEF, 0xBB, 0xBF];
    raw.extend_from_slice("Cześć\r\n".as_bytes());

    let doc = Document::from_bytes(&raw, None);
    assert_eq!(doc.encoding(), TextEncoding::Utf8);
    assert!(doc.has_bom());
    assert_eq!(doc.line_ending(), LineEnding::CrLf);
    assert_eq!(doc.rope().to_string(), "Cześć\r\n");

    let encoded = encode_with(&doc.rope().to_string(), doc.encoding(), doc.has_bom()).unwrap();
    assert_eq!(encoded, raw);
}

#[test]
fn detects_and_roundtrips_polish_windows_1250() {
    let sample = "Zażółć gęślą jaźń — ŚŹĆŃŁÓĄĘŻ\r\n";
    let (bytes, _, had_errors) = WINDOWS_1250.encode(sample);
    assert!(!had_errors);

    let doc = Document::from_bytes(&bytes, None);
    assert_eq!(doc.encoding(), TextEncoding::Windows1250);
    assert_eq!(doc.line_ending(), LineEnding::CrLf);
    assert_eq!(doc.rope().to_string(), sample);

    let roundtrip = encode_with(&doc.rope().to_string(), doc.encoding(), doc.has_bom()).unwrap();
    assert_eq!(roundtrip, bytes.as_ref());
}

#[test]
fn detects_and_roundtrips_polish_iso_8859_2() {
    let sample = "Łódź, Kraków, Gdańsk - żółta gęś\n";
    let (bytes, _, had_errors) = ISO_8859_2.encode(sample);
    assert!(!had_errors);

    // Verify auto-detection recognizes ISO-8859-2 Polish bytes without CP1250-range markers.
    let auto_doc = Document::from_bytes(&bytes, None);
    assert_eq!(auto_doc.encoding(), TextEncoding::Iso88592);
    assert_eq!(auto_doc.rope().to_string(), sample);

    let doc = Document::from_bytes_with_encoding(&bytes, TextEncoding::Iso88592, None).unwrap();
    assert_eq!(doc.encoding(), TextEncoding::Iso88592);
    assert_eq!(doc.rope().to_string(), sample);

    let roundtrip = encode_with(&doc.rope().to_string(), doc.encoding(), doc.has_bom()).unwrap();
    assert_eq!(roundtrip, bytes.as_ref());
}

#[test]
fn refuses_silent_loss_on_unmappable_encoding() {
    let err = encode_with("Hello 🚀", TextEncoding::Windows1250, false).unwrap_err();
    assert!(matches!(
        err,
        CoreError::EncodingUnmappable {
            encoding: TextEncoding::Windows1250
        }
    ));
}

#[test]
fn undo_redo_coalesces_typing_bursts_and_splits_on_pause() {
    let mut doc = Document::from_str_preserving("");
    let t0 = Instant::now();

    doc.replace_range_at(0, 0, "a", t0).unwrap();
    doc.replace_range_at(1, 1, "b", t0 + Duration::from_millis(50))
        .unwrap();
    doc.replace_range_at(2, 2, "c", t0 + Duration::from_millis(120))
        .unwrap();
    assert_eq!(doc.rope().to_string(), "abc");

    // Pause longer than the 400ms coalesce window starts a new transaction.
    doc.replace_range_at(3, 3, "!", t0 + Duration::from_millis(900))
        .unwrap();
    assert_eq!(doc.rope().to_string(), "abc!");

    doc.undo();
    assert_eq!(doc.rope().to_string(), "abc");
    assert_eq!(doc.selection(), Selection::collapsed(3));

    doc.undo();
    assert_eq!(doc.rope().to_string(), "");
    assert_eq!(doc.selection(), Selection::collapsed(0));

    doc.redo();
    assert_eq!(doc.rope().to_string(), "abc");
    doc.redo();
    assert_eq!(doc.rope().to_string(), "abc!");
}

#[test]
fn snapshot_is_isolated_from_later_edits() {
    let mut doc = Document::from_str_preserving("hello world");
    let snap = doc.snapshot();
    doc.replace_range(6, 11, "mdfast").unwrap();

    assert_eq!(snap.to_string(), "hello world");
    assert_eq!(doc.rope().to_string(), "hello mdfast");
}

#[test]
fn rejects_invalid_utf8_char_boundary() {
    let mut doc = Document::from_str_preserving("zażółć");
    let err = doc.replace_range(3, 3, "x").unwrap_err();
    assert!(matches!(err, CoreError::InvalidCharBoundary { offset: 3 }));
}

#[test]
fn atomic_save_writes_and_cleans_up_temp_file() {
    let dir = std::env::temp_dir().join(format!("mdfast-save-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let target = dir.join("note.md");

    let mut doc = Document::from_str_preserving("first\r\nline\r\n");
    doc.save_to(&target).unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(fs::read_to_string(&target).unwrap(), "first\r\nline\r\n");

    doc.replace_range(0, 5, "second").unwrap();
    doc.save_to(&target).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "second\r\nline\r\n");

    let entries: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn incremental_parse_and_feature_extraction() {
    let source = "\
# Main Title

Some text with $E = mc^2$ inline math.

## Subheading

```rust
fn main() { let price = \"$100 and $200\"; }
```

```mermaid
flowchart LR
    A --> B
```

$$
\\int_0^1 x^2 \\, dx = \\frac{1}{3}
$$

Setext Heading
--------------
";
    let mut doc = Document::from_str_preserving(source);
    let mut engine = MarkdownEngine::new();
    engine.parse(doc.rope()).expect("initial parse");

    let features = engine.extract_features(doc.rope());
    assert_eq!(features.headings.len(), 3);
    assert_eq!(features.headings[0].level, 1);
    assert_eq!(features.headings[0].text, "Main Title");
    assert_eq!(features.headings[1].level, 2);
    assert_eq!(features.headings[1].text, "Subheading");
    assert_eq!(features.headings[2].level, 2);
    assert_eq!(features.headings[2].text, "Setext Heading");

    assert_eq!(features.code_blocks.len(), 2);
    assert_eq!(features.code_blocks[0].language.as_deref(), Some("rust"));
    assert!(!features.code_blocks[0].is_mermaid);
    assert_eq!(features.code_blocks[1].language.as_deref(), Some("mermaid"));
    assert!(features.code_blocks[1].is_mermaid);

    assert_eq!(features.math_blocks.len(), 1);
    assert!(features.has_inline_math);
    assert!(engine.has_rich_blocks(doc.rope()));

    // Incremental update must match a fresh parse.
    let change = doc.replace_range(2, 6, "Updated").unwrap();
    engine
        .update(doc.rope(), change)
        .expect("incremental reparse");
    let updated_features = engine.extract_features(doc.rope());
    assert_eq!(updated_features.headings[0].text, "Updated Title");

    let mut fresh = MarkdownEngine::new();
    fresh.parse(doc.rope()).expect("fresh parse");
    assert_eq!(
        engine.block_tree().unwrap().root_node().to_sexp(),
        fresh.block_tree().unwrap().root_node().to_sexp()
    );

    // Viewport-scoped inline parsing yields AST only for intersecting inline nodes.
    let inline_slices = engine.parse_inline_in_range(doc.rope(), 0..20);
    assert!(!inline_slices.is_empty());
    assert!(inline_slices.iter().all(|s| s.block_range.start < 20));
}

#[test]
fn ignores_dollar_signs_inside_code_blocks_and_spans() {
    let source = "Price in code `$a + b$`.\n\n```sh\necho \"$HOME $PATH\"\n```\n";
    let doc = Document::from_str_preserving(source);
    let mut engine = MarkdownEngine::new();
    engine.parse(doc.rope()).unwrap();

    let features = engine.extract_features(doc.rope());
    assert!(!features.has_inline_math);
    assert!(features.math_blocks.is_empty());
    assert!(!engine.has_rich_blocks(doc.rope()));
}

#[test]
fn converts_buffer_line_endings_on_set_line_ending_and_supports_undo() {
    let mut doc = Document::from_str_preserving("one\r\ntwo\r\nthree\r\n");
    assert_eq!(doc.line_ending(), LineEnding::CrLf);

    doc.set_line_ending(LineEnding::Lf);
    assert_eq!(doc.line_ending(), LineEnding::Lf);
    assert_eq!(doc.rope().to_string(), "one\ntwo\nthree\n");
    assert!(doc.is_dirty());

    doc.set_line_ending(LineEnding::CrLf);
    assert_eq!(doc.line_ending(), LineEnding::CrLf);
    assert_eq!(doc.rope().to_string(), "one\r\ntwo\r\nthree\r\n");

    doc.undo();
    assert_eq!(doc.rope().to_string(), "one\ntwo\nthree\n");
}

#[test]
fn restores_backup_metadata_without_fake_undo_step() {
    let doc = Document::from_backup_bytes(
        b"pierwsza\ndruga\n",
        Some(std::path::PathBuf::from("bom.md")),
        TextEncoding::Utf8,
        true,
        LineEnding::CrLf,
        true,
    );
    assert!(doc.is_dirty());
    assert!(doc.has_bom());
    assert_eq!(doc.encoding(), TextEncoding::Utf8);
    assert_eq!(doc.line_ending(), LineEnding::CrLf);
    assert_eq!(doc.rope().to_string(), "pierwsza\ndruga\n");
    assert!(!doc.can_undo());

    // Saving preserves the UTF-8 BOM.
    let dir = std::env::temp_dir().join(format!("mdfast-backup-test-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let target = dir.join("bom.md");
    let mut restored = doc;
    restored.save_to(&target).unwrap();
    let saved = fs::read(&target).unwrap();
    assert!(saved.starts_with(&[0xEF, 0xBB, 0xBF]));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn restored_mixed_separators_and_leading_text_survive_new_edits() {
    let source = "\u{feff}A\r\nB\nC";
    let mut doc = Document::from_backup_bytes(
        source.as_bytes(),
        None,
        TextEncoding::Utf8,
        false,
        LineEnding::CrLf,
        true,
    );
    assert_eq!(doc.rope().to_string(), source);
    doc.replace_range(doc.byte_len(), doc.byte_len(), "\n")
        .unwrap();
    assert_eq!(doc.rope().to_string(), format!("{source}\r\n"));
}

#[test]
fn undo_redo_restore_format_and_saved_revision_across_branches() {
    let mut doc = Document::from_str_preserving("A\nB");
    doc.set_line_ending(LineEnding::CrLf);
    doc.undo();
    assert_eq!(doc.line_ending(), LineEnding::Lf);
    assert!(!doc.is_dirty());
    doc.redo();
    assert_eq!(doc.line_ending(), LineEnding::CrLf);
    let path = std::env::temp_dir().join(format!("mdfast-revisions-{}.md", std::process::id()));
    doc.save_to(&path).unwrap();
    doc.undo();
    assert!(doc.is_dirty());
    doc.redo();
    assert!(!doc.is_dirty());
    doc.undo();
    doc.replace_range(3, 3, "\n").unwrap();
    assert!(doc.is_dirty());
    assert_eq!(doc.rope().to_string(), "A\nB\n");
    fs::remove_file(path).unwrap();
}

#[test]
fn metadata_only_edits_and_recovered_drafts_have_distinct_save_points() {
    let mut doc = Document::from_str_preserving("abc");
    doc.set_line_ending(LineEnding::CrLf);
    doc.set_encoding(TextEncoding::Windows1250);
    doc.undo();
    assert_eq!(doc.encoding(), TextEncoding::Utf8);
    doc.undo();
    assert_eq!(doc.line_ending(), LineEnding::Lf);
    assert!(!doc.is_dirty());
    doc.replace_range(0, 0, "z").unwrap();
    doc.undo();
    assert!(!doc.is_dirty());
    let mut draft = Document::from_backup_bytes(
        b"abc",
        None,
        TextEncoding::Utf8,
        false,
        LineEnding::Lf,
        true,
    );
    draft.replace_range(0, 0, "z").unwrap();
    draft.undo();
    assert!(draft.is_dirty());
}

#[test]
fn external_writes_immediately_after_save_and_during_recovery_are_detected() {
    let path = std::env::temp_dir().join(format!("mdfast-conflict-{}.md", std::process::id()));
    let mut doc = Document::from_str_preserving("one");
    doc.save_to(&path).unwrap();
    assert!(!doc.disk_changed());
    let mut draft = Document::from_backup_bytes(
        b"draft",
        Some(path.clone()),
        TextEncoding::Utf8,
        false,
        LineEnding::Lf,
        true,
    );
    draft.restore_disk_fingerprint(doc.disk_fingerprint());
    assert!(!draft.disk_changed());
    doc.replace_range(0, 3, "two").unwrap();
    fs::write(&path, "ext").unwrap();
    for buffer in [&mut doc, &mut draft] {
        assert!(buffer.disk_changed());
        assert!(matches!(
            buffer.save_to(&path),
            Err(CoreError::ExternalChange)
        ));
        assert!(buffer.is_dirty());
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "ext");
    fs::remove_file(&path).unwrap();
    assert!(doc.disk_changed());
}
