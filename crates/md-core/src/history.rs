use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Caret and selection anchor expressed as UTF-8 byte offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    #[inline]
    pub fn collapsed(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    #[inline]
    pub fn range(self) -> (usize, usize) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    #[inline]
    pub fn is_collapsed(self) -> bool {
        self.anchor == self.head
    }
}

/// A single invertible byte-range replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub byte_start: usize,
    pub deleted: String,
    pub inserted: String,
}

/// Broad edit classification used to decide whether consecutive keystrokes coalesce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    Delete,
    Replace,
}

impl EditKind {
    pub fn classify(deleted: &str, inserted: &str) -> Self {
        match (deleted.is_empty(), inserted.is_empty()) {
            (true, false) => Self::Insert,
            (false, true) => Self::Delete,
            _ => Self::Replace,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Format {
    pub eol: crate::LineEnding,
    pub encoding: crate::TextEncoding,
}

/// Atomic undo/redo unit containing one or more edits plus cursor snapshots.
#[derive(Debug, Clone)]
pub struct Transaction {
    pub edits: Vec<TextEdit>,
    pub selection_before: Selection,
    pub selection_after: Selection,
    timestamp: Instant,
    kind: EditKind,
    before: u64,
    after: u64,
    pub(crate) format: Option<(Format, Format)>,
}

/// Bounded transactional undo/redo stack with time-based typing coalescing.
#[derive(Debug, Clone)]
pub struct History {
    undo_stack: VecDeque<Transaction>,
    redo_stack: Vec<Transaction>,
    max_entries: usize,
    coalesce_window: Duration,
    break_next: bool,
    current: u64,
    sequence: u64,
    saved: Option<u64>,
}

impl Default for History {
    fn default() -> Self {
        Self::new(1_000, Duration::from_millis(400))
    }
}

impl History {
    pub fn new(max_entries: usize, coalesce_window: Duration) -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            max_entries: max_entries.max(1),
            coalesce_window,
            break_next: false,
            current: 0,
            sequence: 0,
            saved: Some(0),
        }
    }

    pub(crate) fn restored(dirty: bool) -> Self {
        Self {
            saved: (!dirty).then_some(0),
            ..Self::default()
        }
    }

    pub(crate) fn mark_saved(&mut self) {
        self.saved = Some(self.current);
        self.break_coalescing();
    }

    pub(crate) fn dirty(&self) -> bool {
        self.saved != Some(self.current)
    }

    pub(crate) fn record_format(
        &mut self,
        before: Format,
        after: Format,
        selection: Selection,
        text_changed: bool,
    ) {
        if !text_changed {
            self.push_transaction(
                Vec::new(),
                selection,
                selection,
                Instant::now(),
                EditKind::Replace,
            );
        }
        self.undo_stack.back_mut().unwrap().format = Some((before, after));
        self.break_coalescing();
    }

    /// Forces the next recorded edit to begin a fresh transaction.
    pub fn break_coalescing(&mut self) {
        self.break_next = true;
    }

    #[inline]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    #[inline]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn record(
        &mut self,
        edit: TextEdit,
        selection_before: Selection,
        selection_after: Selection,
        now: Instant,
    ) {
        let kind = EditKind::classify(&edit.deleted, &edit.inserted);
        let should_coalesce = !self.break_next
            && kind != EditKind::Replace
            && self
                .undo_stack
                .back()
                .is_some_and(|prev| self.can_coalesce(prev, &edit, kind, now));

        self.break_next = false;

        if should_coalesce {
            self.advance();
            let prev = self.undo_stack.back_mut().expect("checked above");
            prev.after = self.current;
            prev.edits.push(edit);
            prev.selection_after = selection_after;
            prev.timestamp = now;
        } else {
            self.push_transaction(vec![edit], selection_before, selection_after, now, kind);
        }
    }

    fn advance(&mut self) {
        self.redo_stack.clear();
        self.sequence += 1;
        self.current = self.sequence;
    }

    fn push_transaction(
        &mut self,
        edits: Vec<TextEdit>,
        selection_before: Selection,
        selection_after: Selection,
        timestamp: Instant,
        kind: EditKind,
    ) {
        let before = self.current;
        self.advance();
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(Transaction {
            edits,
            selection_before,
            selection_after,
            timestamp,
            kind,
            before,
            after: self.current,
            format: None,
        });
    }

    pub fn pop_undo(&mut self) -> Option<Transaction> {
        self.break_next = true;
        let tx = self.undo_stack.pop_back()?;
        self.current = tx.before;
        self.redo_stack.push(tx.clone());
        Some(tx)
    }

    pub fn pop_redo(&mut self) -> Option<Transaction> {
        self.break_next = true;
        let tx = self.redo_stack.pop()?;
        self.current = tx.after;
        self.undo_stack.push_back(tx.clone());
        Some(tx)
    }

    fn can_coalesce(
        &self,
        prev: &Transaction,
        next: &TextEdit,
        kind: EditKind,
        now: Instant,
    ) -> bool {
        if prev.kind != kind {
            return false;
        }
        if now.saturating_duration_since(prev.timestamp) > self.coalesce_window {
            return false;
        }
        let Some(last_edit) = prev.edits.last() else {
            return false;
        };

        // Don't merge across newline boundaries so typing paragraphs stays easy to undo.
        if next.inserted.contains('\n') || next.deleted.contains('\n') {
            return false;
        }

        match kind {
            EditKind::Insert => {
                next.inserted.len() <= 4
                    && next.byte_start == last_edit.byte_start + last_edit.inserted.len()
            }
            EditKind::Delete => {
                next.deleted.len() <= 4
                    && (next.byte_start + next.deleted.len() == last_edit.byte_start
                        || next.byte_start == last_edit.byte_start)
            }
            EditKind::Replace => false,
        }
    }
}
