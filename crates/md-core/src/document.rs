use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crop::Rope;

use crate::encoding::{
    LineEnding, TextEncoding, decode_auto, decode_with, encode_with, normalize_line_endings,
};
use crate::error::CoreError;
use crate::history::{Format, History, Selection, TextEdit};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Row/column coordinates in UTF-8 bytes matching Tree-sitter's `Point`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BytePoint {
    pub row: usize,
    pub column: usize,
}

/// Describes a byte mutation applied to the rope so incremental parsers can update in lockstep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentChange {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    pub start_point: BytePoint,
    pub old_end_point: BytePoint,
    pub new_end_point: BytePoint,
}

#[inline]
pub fn byte_to_point(rope: &Rope, byte_offset: usize) -> BytePoint {
    let clamped = byte_offset.min(rope.byte_len());
    let row = rope.line_of_byte(clamped);
    let line_start = rope.byte_of_line(row);
    BytePoint {
        row,
        column: clamped.saturating_sub(line_start),
    }
}

/// Cursor rows include the empty row after a final separator and in an empty buffer.
pub fn editor_line_count(rope: &Rope) -> usize {
    rope.line_of_byte(rope.byte_len()) + 1
}

fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(bytes);
    hasher.finish()
}

/// Headless document model owning the rope buffer, encoding/EOL metadata, selection, and history.
pub struct Document {
    rope: Rope,
    line_ending: LineEnding,
    encoding: TextEncoding,
    has_bom: bool,
    selection: Selection,
    history: History,
    path: Option<PathBuf>,
    disk_fingerprint: Option<u64>,
    version: u64,
    last_change: Option<DocumentChange>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new_empty()
    }
}

impl Document {
    /// Creates an empty scratch buffer using the platform default line ending and UTF-8.
    pub fn new_empty() -> Self {
        Self {
            rope: Rope::new(),
            line_ending: LineEnding::os_default(),
            encoding: TextEncoding::Utf8,
            has_bom: false,
            selection: Selection::default(),
            history: History::default(),
            path: None,
            disk_fingerprint: None,
            version: 0,
            last_change: None,
        }
    }

    /// Builds a document from an in-memory UTF-8 string, preserving its line endings verbatim.
    pub fn from_str_preserving(text: &str) -> Self {
        Self {
            rope: Rope::from(text),
            line_ending: LineEnding::detect(text),
            encoding: TextEncoding::Utf8,
            has_bom: false,
            selection: Selection::default(),
            history: History::default(),
            path: None,
            disk_fingerprint: None,
            version: 0,
            last_change: None,
        }
    }

    /// Loads a document from raw bytes with automatic encoding, BOM, and line-ending detection.
    pub fn from_bytes(bytes: &[u8], path: Option<PathBuf>) -> Self {
        let decoded = decode_auto(bytes);
        Self {
            rope: Rope::from(decoded.text.as_str()),
            line_ending: decoded.line_ending,
            encoding: decoded.encoding,
            has_bom: decoded.has_bom,
            selection: Selection::default(),
            history: History::default(),
            disk_fingerprint: path.as_ref().map(|_| fingerprint(bytes)),
            path,
            version: 0,
            last_change: None,
        }
    }

    /// Restores a UTF-8 crash-recovery backup with its saved metadata and an empty undo stack.
    pub fn from_backup_bytes(
        bytes: &[u8],
        path: Option<PathBuf>,
        encoding: TextEncoding,
        has_bom: bool,
        line_ending: LineEnding,
        dirty: bool,
    ) -> Self {
        // Drafts contain the exact UTF-8 rope, without an encoding marker.
        // A leading U+FEFF is therefore part of the text.
        let text = String::from_utf8_lossy(bytes);
        Self {
            rope: Rope::from(text.as_ref()),
            line_ending,
            encoding,
            has_bom: has_bom && encoding == TextEncoding::Utf8,
            selection: Selection::default(),
            history: History::restored(dirty),
            disk_fingerprint: None,
            path,
            version: 0,
            last_change: None,
        }
    }

    /// Loads a document from raw bytes using an explicitly chosen encoding.
    pub fn from_bytes_with_encoding(
        bytes: &[u8],
        encoding: TextEncoding,
        path: Option<PathBuf>,
    ) -> Result<Self, CoreError> {
        let decoded = decode_with(bytes, encoding)?;
        Ok(Self {
            rope: Rope::from(decoded.text.as_str()),
            line_ending: decoded.line_ending,
            encoding: decoded.encoding,
            has_bom: decoded.has_bom,
            selection: Selection::default(),
            history: History::default(),
            disk_fingerprint: path.as_ref().map(|_| fingerprint(bytes)),
            path,
            version: 0,
            last_change: None,
        })
    }

    /// Reads and decodes a file from disk.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, CoreError> {
        let path = path.into();
        let bytes = fs::read(&path)?;
        Ok(Self::from_bytes(&bytes, Some(path)))
    }

    /// Reads and decodes a file from disk with an explicit encoding.
    pub fn open_with_encoding(
        path: impl Into<PathBuf>,
        encoding: TextEncoding,
    ) -> Result<Self, CoreError> {
        let path = path.into();
        let bytes = fs::read(&path)?;
        Self::from_bytes_with_encoding(&bytes, encoding, Some(path))
    }

    pub fn disk_fingerprint(&self) -> Option<u64> {
        self.disk_fingerprint
    }

    pub fn restore_disk_fingerprint(&mut self, baseline: Option<u64>) {
        self.disk_fingerprint = baseline;
    }

    /// Missing files and old drafts without a baseline need an explicit Save As.
    pub fn disk_changed(&self) -> bool {
        self.path().is_some_and(|path| {
            let Some(expected) = self.disk_fingerprint else {
                return true;
            };
            !fs::read(path).is_ok_and(|bytes| fingerprint(&bytes) == expected)
        })
    }

    /// Atomically writes the document to `target` using a sibling temp file, `sync_all`, and rename.
    pub fn save_to(&mut self, target: impl AsRef<Path>) -> Result<(), CoreError> {
        let target = target.as_ref();
        let encoded = encode_with(&self.rope.to_string(), self.encoding, self.has_bom)?;
        let same_target = self.path().is_some_and(|p| {
            p == target
                || fs::canonicalize(p)
                    .is_ok_and(|src| fs::canonicalize(target).is_ok_and(|dst| src == dst))
        });
        write_checked(target, &encoded, || same_target && self.disk_changed())?;
        self.disk_fingerprint = Some(fingerprint(&encoded));
        self.path = Some(target.to_path_buf());
        self.history.mark_saved();
        Ok(())
    }

    /// Returns an `O(1)` structurally shared rope snapshot for background worker threads.
    #[inline]
    pub fn snapshot(&self) -> Rope {
        self.rope.clone()
    }

    #[inline]
    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        self.rope.byte_len()
    }

    #[inline]
    pub fn line_count(&self) -> usize {
        editor_line_count(&self.rope)
    }

    #[inline]
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    fn format(&self) -> Format {
        Format {
            eol: self.line_ending,
            encoding: self.encoding,
        }
    }

    fn restore_format(&mut self, format: Format) {
        self.line_ending = format.eol;
        self.encoding = format.encoding;
    }

    /// Converts all line breaks in the buffer to `line_ending` and locks it for future edits.
    /// Records an undoable replacement transaction when existing text changes.
    pub fn set_line_ending(&mut self, line_ending: LineEnding) {
        if self.line_ending == line_ending {
            return;
        }
        let current = self.rope.to_string();
        let converted = normalize_line_endings(&current, line_ending);
        let len = self.rope.byte_len();
        let before = self.format();
        self.line_ending = line_ending;
        let text_changed = converted.as_ref() != current;
        self.history.break_coalescing();
        if text_changed {
            let _ = self.replace_range(0, len, converted.as_ref());
        } else {
            self.version += 1;
            self.last_change = None;
        }
        self.history
            .record_format(before, self.format(), self.selection, text_changed);
    }

    #[inline]
    pub fn encoding(&self) -> TextEncoding {
        self.encoding
    }

    #[inline]
    pub fn set_encoding(&mut self, encoding: TextEncoding) {
        if self.encoding != encoding {
            let before = self.format();
            self.encoding = encoding;
            self.history
                .record_format(before, self.format(), self.selection, false);
            self.version += 1;
            self.last_change = None;
        }
    }

    #[inline]
    pub fn has_bom(&self) -> bool {
        self.has_bom
    }

    #[inline]
    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn set_selection(&mut self, selection: Selection) -> Result<(), CoreError> {
        self.validate_boundary(selection.anchor)?;
        self.validate_boundary(selection.head)?;
        if self.selection != selection {
            self.selection = selection;
            self.history.break_coalescing();
        }
        Ok(())
    }

    #[inline]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.history.dirty()
    }

    #[inline]
    pub fn version(&self) -> u64 {
        self.version
    }

    #[inline]
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    #[inline]
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// A single text delta is valid only for a cache of the preceding revision.
    pub fn change_since(&self, version: u64) -> Option<DocumentChange> {
        if version.checked_add(1) == Some(self.version) {
            self.last_change
        } else {
            None
        }
    }

    pub fn break_undo_group(&mut self) {
        self.history.break_coalescing();
    }

    /// Replaces `start_byte..end_byte` with `text`, normalizing inserted line breaks to match
    /// the document's locked `LineEnding` and recording an invertible history transaction.
    pub fn replace_range(
        &mut self,
        start_byte: usize,
        end_byte: usize,
        text: &str,
    ) -> Result<DocumentChange, CoreError> {
        self.replace_range_at(start_byte, end_byte, text, Instant::now())
    }

    /// Same as [`Self::replace_range`] with an explicit timestamp (useful for deterministic tests).
    pub fn replace_range_at(
        &mut self,
        start_byte: usize,
        end_byte: usize,
        text: &str,
        now: Instant,
    ) -> Result<DocumentChange, CoreError> {
        self.validate_range(start_byte, end_byte)?;

        let normalized = normalize_line_endings(text, self.line_ending);
        self.apply_text(start_byte, end_byte, normalized, now)
    }

    /// Replace ordered, disjoint matches in one undo step. Only the replacement
    /// is normalized, so mixed separators between matches survive untouched.
    pub fn replace_matches(
        &mut self,
        matches: &[std::ops::Range<usize>],
        text: &str,
    ) -> Result<(), CoreError> {
        let Some(first) = matches.first() else {
            return Ok(());
        };
        let replacement = normalize_line_endings(text, self.line_ending);
        let mut cursor = first.start;
        let mut result = String::new();
        for range in matches {
            self.validate_range(cursor, range.start)?;
            self.validate_range(range.start, range.end)?;
            for chunk in self.rope.byte_slice(cursor..range.start).chunks() {
                result.push_str(chunk);
            }
            result.push_str(&replacement);
            cursor = range.end;
        }
        self.history.break_coalescing();
        self.apply_text(first.start, cursor, result.into(), Instant::now())?;
        self.history.break_coalescing();
        Ok(())
    }

    fn apply_text(
        &mut self,
        start_byte: usize,
        end_byte: usize,
        normalized: std::borrow::Cow<'_, str>,
        now: Instant,
    ) -> Result<DocumentChange, CoreError> {
        let deleted = self.rope.byte_slice(start_byte..end_byte).to_string();
        if deleted == normalized.as_ref() {
            let start_point = byte_to_point(&self.rope, start_byte);
            let old_end_point = byte_to_point(&self.rope, end_byte);
            return Ok(DocumentChange {
                start_byte,
                old_end_byte: end_byte,
                new_end_byte: end_byte,
                start_point,
                old_end_point,
                new_end_point: old_end_point,
            });
        }

        let start_point = byte_to_point(&self.rope, start_byte);
        let old_end_point = byte_to_point(&self.rope, end_byte);
        let selection_before = self.selection;
        let new_end_byte = start_byte + normalized.len();
        self.rope.replace(start_byte..end_byte, normalized.as_ref());
        let new_end_point = byte_to_point(&self.rope, new_end_byte);

        let selection_after = Selection::collapsed(new_end_byte);
        self.selection = selection_after;
        self.version += 1;

        self.history.record(
            TextEdit {
                byte_start: start_byte,
                deleted,
                inserted: normalized.into_owned(),
            },
            selection_before,
            selection_after,
            now,
        );

        let change = DocumentChange {
            start_byte,
            old_end_byte: end_byte,
            new_end_byte,
            start_point,
            old_end_point,
            new_end_point,
        };
        self.last_change = Some(change);
        Ok(change)
    }

    /// Inserts `text` at the current selection (replacing any selected range).
    pub fn insert_at_selection(&mut self, text: &str) -> Result<DocumentChange, CoreError> {
        let (start, end) = self.selection.range();
        self.replace_range(start, end, text)
    }

    /// Undoes the latest transaction and returns the applied byte changes in order.
    pub fn undo(&mut self) -> Vec<DocumentChange> {
        let Some(tx) = self.history.pop_undo() else {
            return Vec::new();
        };

        let mut changes = Vec::with_capacity(tx.edits.len());
        for edit in tx.edits.iter().rev() {
            let old_end = edit.byte_start + edit.inserted.len();
            let new_end = edit.byte_start + edit.deleted.len();
            let start_point = byte_to_point(&self.rope, edit.byte_start);
            let old_end_point = byte_to_point(&self.rope, old_end);
            self.rope.replace(edit.byte_start..old_end, &edit.deleted);
            let new_end_point = byte_to_point(&self.rope, new_end);
            changes.push(DocumentChange {
                start_byte: edit.byte_start,
                old_end_byte: old_end,
                new_end_byte: new_end,
                start_point,
                old_end_point,
                new_end_point,
            });
        }
        self.selection = tx.selection_before;
        if let Some((before, _)) = tx.format {
            self.restore_format(before);
        }
        self.version += 1;
        self.last_change = if changes.len() == 1 {
            Some(changes[0])
        } else {
            None
        };
        changes
    }

    /// Redoes the latest undone transaction and returns the applied byte changes in order.
    pub fn redo(&mut self) -> Vec<DocumentChange> {
        let Some(tx) = self.history.pop_redo() else {
            return Vec::new();
        };

        let mut changes = Vec::with_capacity(tx.edits.len());
        for edit in &tx.edits {
            let old_end = edit.byte_start + edit.deleted.len();
            let new_end = edit.byte_start + edit.inserted.len();
            let start_point = byte_to_point(&self.rope, edit.byte_start);
            let old_end_point = byte_to_point(&self.rope, old_end);
            self.rope.replace(edit.byte_start..old_end, &edit.inserted);
            let new_end_point = byte_to_point(&self.rope, new_end);
            changes.push(DocumentChange {
                start_byte: edit.byte_start,
                old_end_byte: old_end,
                new_end_byte: new_end,
                start_point,
                old_end_point,
                new_end_point,
            });
        }
        self.selection = tx.selection_after;
        if let Some((_, after)) = tx.format {
            self.restore_format(after);
        }
        self.version += 1;
        self.last_change = if changes.len() == 1 {
            Some(changes[0])
        } else {
            None
        };
        changes
    }

    fn validate_boundary(&self, offset: usize) -> Result<(), CoreError> {
        let len = self.rope.byte_len();
        if offset > len {
            return Err(CoreError::InvalidRange {
                start: offset,
                end: offset,
                len,
            });
        }
        if !self.rope.is_char_boundary(offset) {
            return Err(CoreError::InvalidCharBoundary { offset });
        }
        Ok(())
    }

    fn validate_range(&self, start: usize, end: usize) -> Result<(), CoreError> {
        let len = self.rope.byte_len();
        if start > end || end > len {
            return Err(CoreError::InvalidRange { start, end, len });
        }
        if !self.rope.is_char_boundary(start) {
            return Err(CoreError::InvalidCharBoundary { offset: start });
        }
        if !self.rope.is_char_boundary(end) {
            return Err(CoreError::InvalidCharBoundary { offset: end });
        }
        Ok(())
    }
}

/// Writes bytes to a uniquely named sibling temp file, flushes to disk, and renames atomically.
pub fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    write_checked(target, bytes, || false)
}

fn write_checked(
    target: &Path,
    bytes: &[u8],
    conflict: impl FnOnce() -> bool,
) -> Result<(), CoreError> {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!(".mdfast-{}-{nanos}-{seq}.tmp", std::process::id());
    let temp_path = parent.join(temp_name);

    let write_result = (|| -> Result<(), CoreError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if conflict() {
            return Err(CoreError::ExternalChange);
        }
        fs::rename(&temp_path, target)?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }

    Ok(())
}
