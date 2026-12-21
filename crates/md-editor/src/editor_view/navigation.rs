use super::{EditorBuffer, Selection, read_rope_line_into};
use std::ops::Range;

impl EditorBuffer {
    pub fn move_left(&mut self, extend: bool) {
        let sel = self.doc.selection();
        let new_head = if !extend && !sel.is_collapsed() {
            sel.range().0
        } else {
            prev_char_boundary(self.doc.rope(), sel.head)
        };
        self.set_caret(new_head, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        let sel = self.doc.selection();
        let new_head = if !extend && !sel.is_collapsed() {
            sel.range().1
        } else {
            next_char_boundary(self.doc.rope(), sel.head)
        };
        self.set_caret(new_head, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let head = self.doc.selection().head;
        let target = prev_word_boundary(self.doc.rope(), head);
        self.set_caret(target, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let head = self.doc.selection().head;
        let target = next_word_boundary(self.doc.rope(), head);
        self.set_caret(target, extend);
    }

    pub fn move_vertical(&mut self, delta_lines: isize, extend: bool) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let cur_line = self.doc.rope().line_of_byte(head);
        let line_start = self.doc.rope().byte_of_line(cur_line);
        let col_chars = self.doc.rope().byte_slice(line_start..head).chars().count();

        let total = self.doc.line_count().max(1);
        let target_line = (cur_line as isize + delta_lines).clamp(0, (total - 1) as isize) as usize;
        let target_start = self.doc.rope().byte_of_line(target_line);
        if target_line == self.doc.rope().line_len() {
            self.set_caret(target_start, extend);
            return;
        }
        let target_slice = self.doc.rope().line(target_line);
        let mut offset = target_start;
        for (idx, ch) in target_slice.chars().enumerate() {
            if idx >= col_chars {
                break;
            }
            offset += ch.len_utf8();
        }
        self.set_caret(offset, extend);
    }

    pub fn move_line_start(&mut self, extend: bool) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head);
        let start = self.doc.rope().byte_of_line(line);
        self.set_caret(start, extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let head = self.doc.selection().head.min(self.doc.byte_len());
        let line = self.doc.rope().line_of_byte(head);
        let start = self.doc.rope().byte_of_line(line);
        let len = if line < self.doc.rope().line_len() {
            self.doc.rope().line(line).byte_len()
        } else {
            0
        };
        self.set_caret(start + len, extend);
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.set_caret(0, extend);
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.set_caret(self.doc.byte_len(), extend);
    }

    pub(super) fn set_caret(&mut self, head: usize, extend: bool) {
        self.live_line_unselected = false;
        let clamped = head.min(self.doc.byte_len());
        let anchor = if extend {
            self.doc.selection().anchor
        } else {
            clamped
        };
        let _ = self.doc.set_selection(Selection {
            anchor,
            head: clamped,
        });
        self.ensure_caret_visible();
    }
}

pub(super) fn inside_crlf(rope: &crop::Rope, i: usize) -> bool {
    i > 0 && i < rope.byte_len() && rope.byte(i - 1) == b'\r' && rope.byte(i) == b'\n'
}

pub(super) fn prev_char_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let mut i = offset.min(rope.byte_len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && (!rope.is_char_boundary(i) || inside_crlf(rope, i)) {
        i -= 1;
    }
    i
}

pub(super) fn next_char_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let len = rope.byte_len();
    let mut i = offset.min(len);
    if i >= len {
        return len;
    }
    i += 1;
    while i < len && (!rope.is_char_boundary(i) || inside_crlf(rope, i)) {
        i += 1;
    }
    i
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

pub(super) fn word_range_at(rope: &crop::Rope, offset: usize) -> Range<usize> {
    let clamped = offset.min(rope.byte_len());
    let line_idx = rope.line_of_byte(clamped);
    let line_start = rope.byte_of_line(line_idx);
    let mut line = String::new();
    read_rope_line_into(rope, line_idx, &mut line);
    if line.is_empty() {
        return line_start..line_start;
    }

    let mut rel = clamped.saturating_sub(line_start).min(line.len());
    while rel > 0 && !line.is_char_boundary(rel) {
        rel -= 1;
    }

    let after = line[rel..].chars().next();
    let before = line[..rel].chars().next_back();
    let (anchor, class_ch) = match (after, before) {
        (Some(ch), _) if is_word_char(ch) => (rel, ch),
        (None | Some(' ' | '\t'), Some(prev)) if is_word_char(prev) => {
            (rel - prev.len_utf8(), prev)
        }
        (Some(ch), _) => (rel, ch),
        (None, Some(prev)) => (rel - prev.len_utf8(), prev),
        (None, None) => return line_start..line_start,
    };

    let same_class = |c: char| {
        if is_word_char(class_ch) {
            is_word_char(c)
        } else if class_ch.is_whitespace() {
            c.is_whitespace()
        } else {
            !is_word_char(c) && !c.is_whitespace()
        }
    };

    let mut start = anchor;
    for (idx, ch) in line[..anchor].char_indices().rev() {
        if !same_class(ch) {
            break;
        }
        start = idx;
    }

    let mut end = anchor;
    for (idx, ch) in line[anchor..].char_indices() {
        if !same_class(ch) {
            break;
        }
        end = anchor + idx + ch.len_utf8();
    }

    (line_start + start)..(line_start + end)
}

pub(super) fn prev_word_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let end = offset.min(rope.byte_len());
    if end == 0 {
        return 0;
    }
    let mut win_start = end.saturating_sub(256);
    while win_start > 0 && (!rope.is_char_boundary(win_start) || inside_crlf(rope, win_start)) {
        win_start -= 1;
    }
    let text = rope.byte_slice(win_start..end).to_string();
    let mut pos = end;
    let mut iter = text.char_indices().rev();
    while let Some((idx, ch)) = iter.next() {
        if !ch.is_whitespace() {
            pos = win_start + idx;
            let is_word = is_word_char(ch);
            for (i2, c2) in iter {
                let w2 = is_word_char(c2);
                if c2.is_whitespace() || w2 != is_word {
                    break;
                }
                pos = win_start + i2;
            }
            break;
        }
        pos = win_start + idx;
    }
    pos
}

pub(super) fn next_word_boundary(rope: &crop::Rope, offset: usize) -> usize {
    let len = rope.byte_len();
    let start = offset.min(len);
    if start >= len {
        return len;
    }
    let mut win_end = (start + 256).min(len);
    while win_end < len && (!rope.is_char_boundary(win_end) || inside_crlf(rope, win_end)) {
        win_end += 1;
    }
    let text = rope.byte_slice(start..win_end).to_string();
    let mut iter = text.char_indices().peekable();
    while let Some(&(idx, ch)) = iter.peek() {
        if ch.is_whitespace() {
            iter.next();
            if iter
                .peek()
                .is_some_and(|&(_, next_c)| !next_c.is_whitespace())
            {
                return start + idx + ch.len_utf8();
            }
        } else {
            let is_word = is_word_char(ch);
            for (i2, c2) in iter {
                let w2 = is_word_char(c2);
                if c2.is_whitespace() || w2 != is_word {
                    return start + i2;
                }
            }
            return win_end;
        }
    }
    win_end
}
