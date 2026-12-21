use super::navigation::inside_crlf;
use super::{EditorBuffer, Selection, ViewMode};
use regex::RegexBuilder;
pub(super) const DISPLAY_MATCH_LIMIT: usize = 10_000;

impl EditorBuffer {
    pub fn set_line_ending(&mut self, ending: md_core::LineEnding) {
        if self.read_only {
            return;
        }
        self.doc.set_line_ending(ending);
        self.refresh_find_if_stale();
    }

    fn refresh_find_if_stale(&mut self) {
        if self.find_version != self.doc.version() {
            self.refresh_find_if_active();
        }
    }

    pub fn set_find_query(&mut self, query: String) {
        self.find_query = query;
        self.recompute_find_matches();
        if !self.find_matches.is_empty() {
            let head = self.doc.selection().head;
            let idx = self
                .find_matches
                .iter()
                .position(|r| r.start >= head)
                .unwrap_or(0);
            self.active_match = Some(idx);
            self.jump_to_match(idx);
        } else {
            self.active_match = None;
        }
    }

    pub fn find_next(&mut self) {
        self.refresh_find_if_stale();
        if self.find_matches.is_empty() {
            return;
        }
        let next = self
            .active_match
            .map(|i| (i + 1) % self.find_matches.len())
            .unwrap_or(0);
        self.active_match = Some(next);
        self.jump_to_match(next);
    }

    pub fn find_prev(&mut self) {
        self.refresh_find_if_stale();
        if self.find_matches.is_empty() {
            return;
        }
        let prev = self
            .active_match
            .map(|i| (i + self.find_matches.len() - 1) % self.find_matches.len())
            .unwrap_or(0);
        self.active_match = Some(prev);
        self.jump_to_match(prev);
    }

    pub fn toggle_case_sensitive(&mut self) {
        self.find_case_sensitive = !self.find_case_sensitive;
        self.recompute_find_matches();
        self.active_match = (!self.find_matches.is_empty()).then_some(0);
    }

    pub fn toggle_regex(&mut self) {
        self.find_regex = !self.find_regex;
        self.recompute_find_matches();
        self.active_match = (!self.find_matches.is_empty()).then_some(0);
    }

    pub fn replace_current(&mut self) -> bool {
        self.refresh_find_if_stale();
        if self.read_only {
            return false;
        }
        let Some(idx) = self.active_match else {
            return false;
        };
        let Some(range) = self.find_matches.get(idx).cloned() else {
            return false;
        };
        let replacement = self.replace_query.clone();
        if self
            .doc
            .replace_range(range.start, range.end, &replacement)
            .is_ok()
        {
            self.recompute_find_matches();
            if self.find_matches.is_empty() {
                self.active_match = None;
            } else {
                let next = idx.min(self.find_matches.len() - 1);
                self.active_match = Some(next);
                self.jump_to_match(next);
            }
            true
        } else {
            false
        }
    }

    pub fn replace_all(&mut self) -> usize {
        self.refresh_find_if_stale();
        if self.read_only || self.find_matches.is_empty() {
            return 0;
        }
        if self.find_matches.len() == DISPLAY_MATCH_LIMIT {
            self.collect_matches(usize::MAX);
        }
        let count = self.find_matches.len();
        if self
            .doc
            .replace_matches(&self.find_matches, &self.replace_query)
            .is_err()
        {
            self.recompute_find_matches();
            return 0;
        }
        self.recompute_find_matches();
        self.active_match = None;
        count
    }

    pub fn clear_find(&mut self) {
        self.find_query.clear();
        self.replace_query.clear();
        self.find_error = None;
        self.find_matches.clear();
        self.active_match = None;
    }

    pub(super) fn refresh_find_if_active(&mut self) {
        if !self.find_query.is_empty() {
            self.recompute_find_matches();
            if self.find_matches.is_empty() {
                self.active_match = None;
            } else if let Some(idx) = self.active_match {
                self.active_match = Some(idx.min(self.find_matches.len() - 1));
            }
        }
    }

    fn recompute_find_matches(&mut self) {
        self.collect_matches(DISPLAY_MATCH_LIMIT);
    }

    fn collect_matches(&mut self, limit: usize) {
        self.find_version = self.doc.version();
        self.find_matches.clear();
        self.find_error = None;
        if self.find_query.is_empty() {
            return;
        }

        if self.find_regex {
            let text = self.doc.rope().to_string();
            match RegexBuilder::new(&self.find_query)
                .case_insensitive(!self.find_case_sensitive)
                .build()
            {
                Ok(re) => {
                    for m in re.find_iter(&text) {
                        if m.start() < m.end()
                            && !inside_crlf(self.doc.rope(), m.start())
                            && !inside_crlf(self.doc.rope(), m.end())
                        {
                            self.find_matches.push(m.start()..m.end());
                            if self.find_matches.len() >= limit {
                                break;
                            }
                        }
                    }
                }
                Err(err) => {
                    self.find_error = Some(err.to_string());
                }
            }
            return;
        }

        // Stream line-by-line so literal Find never allocates a full-document String per keystroke.
        let rope = self.doc.rope();
        let total = rope.line_len();
        let mut line_buf = String::with_capacity(256);

        if self.find_case_sensitive {
            let needle = &self.find_query;
            let step = needle.len().max(1);
            for line_idx in 0..total {
                crate::read_rope_line_into(rope, line_idx, &mut line_buf);
                let line_start = rope.byte_of_line(line_idx);
                let mut offset = 0usize;
                while let Some(pos) = line_buf[offset..].find(needle) {
                    let s = offset + pos;
                    let e = s + needle.len();
                    self.find_matches.push((line_start + s)..(line_start + e));
                    if self.find_matches.len() >= limit {
                        return;
                    }
                    offset = s + step;
                }
            }
            return;
        }

        let needle = self.find_query.to_lowercase();
        let needle_bytes = needle.len();
        if needle_bytes == 0 {
            return;
        }
        let mut lower_buf = String::with_capacity(256);
        for line_idx in 0..total {
            crate::read_rope_line_into(rope, line_idx, &mut line_buf);
            let line_start = rope.byte_of_line(line_idx);
            lower_buf.clear();
            for ch in line_buf.chars() {
                for lc in ch.to_lowercase() {
                    lower_buf.push(lc);
                }
            }
            if lower_buf.len() == line_buf.len() {
                let mut offset = 0usize;
                while let Some(pos) = lower_buf[offset..].find(&needle) {
                    let s = offset + pos;
                    let e = s + needle_bytes;
                    if line_buf.is_char_boundary(s) && line_buf.is_char_boundary(e) {
                        self.find_matches.push((line_start + s)..(line_start + e));
                        if self.find_matches.len() >= limit {
                            return;
                        }
                    }
                    offset = s + needle_bytes.max(1);
                }
            } else {
                let mut offset = 0usize;
                while let Some(pos) = line_buf[offset..].find(&self.find_query) {
                    let s = offset + pos;
                    let e = s + self.find_query.len();
                    self.find_matches.push((line_start + s)..(line_start + e));
                    if self.find_matches.len() >= limit {
                        return;
                    }
                    offset = s + self.find_query.len().max(1);
                }
            }
        }
    }

    fn jump_to_match(&mut self, idx: usize) {
        if let Some(range) = self.find_matches.get(idx).cloned() {
            let _ = self.doc.set_selection(Selection {
                anchor: range.start,
                head: range.end,
            });
            // Keep the matched line rendered in Live Preview instead of flipping it to raw edit mode.
            if self.view_mode == ViewMode::Live {
                self.live_line_unselected = true;
            }
            let target_line = self
                .doc
                .rope()
                .line_of_byte(range.start.min(self.doc.byte_len()));
            self.center_line_in_viewport(target_line);
        }
    }
}
