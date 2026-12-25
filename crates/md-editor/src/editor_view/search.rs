use super::navigation::inside_crlf;
use super::{EditorBuffer, Selection, ViewMode};
use regex::RegexBuilder;
pub(super) const DISPLAY_MATCH_LIMIT: usize = 10_000;

fn collect_literal(
    text: crop::RopeSlice<'_>,
    mut base: usize,
    query: &str,
    case_sensitive: bool,
    limit: usize,
    matches: &mut Vec<std::ops::Range<usize>>,
) {
    let folded = (!case_sensitive).then(|| query.to_lowercase());
    let mut line = String::with_capacity(256);
    let mut lower = String::with_capacity(256);
    for raw in text.raw_lines() {
        let start = base;
        base += raw.byte_len();
        line.clear();
        for chunk in raw.chunks() {
            line.push_str(chunk);
        }
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        let (haystack, needle) = match folded.as_deref() {
            None => (line.as_str(), query),
            Some(needle) if line.is_ascii() => {
                line.make_ascii_lowercase();
                (line.as_str(), needle)
            }
            Some(needle) => {
                lower.clear();
                lower.extend(line.chars().flat_map(char::to_lowercase));
                // Preserve the existing fallback when case conversion changes byte length.
                if lower.len() == line.len() {
                    (lower.as_str(), needle)
                } else {
                    (line.as_str(), query)
                }
            }
        };
        for (pos, _) in haystack.match_indices(needle) {
            let end = pos + needle.len();
            if line.is_char_boundary(pos) && line.is_char_boundary(end) {
                matches.push(start + pos..start + end);
                if matches.len() == limit {
                    return;
                }
            }
        }
    }
}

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
            // A capped list may have undisplayed hits that need to move into view.
            if !self.find_regex
                && self.find_matches.len() < DISPLAY_MATCH_LIMIT
                && let Some(change) = self.doc.change_since(self.find_version)
            {
                self.update_literal_matches(change);
            } else {
                self.recompute_find_matches();
            }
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

        let rope = self.doc.rope();
        collect_literal(
            rope.byte_slice(..),
            0,
            &self.find_query,
            self.find_case_sensitive,
            limit,
            &mut self.find_matches,
        );
    }

    fn update_literal_matches(&mut self, change: md_core::DocumentChange) {
        // Literal searches never span lines. Re-scan whole affected rows so that
        // changes to non-overlapping matches within a row are handled correctly.
        let rope = self.doc.rope();
        let start = super::line_byte_start(rope, change.start_point.row);
        let end = super::line_byte_start(rope, change.new_end_point.row + 1);
        let old_end = end - change.new_end_byte + change.old_end_byte;
        let first = self.find_matches.partition_point(|m| m.start < start);
        let after = self.find_matches.partition_point(|m| m.start < old_end);
        let mut updated = Vec::new();
        collect_literal(
            rope.byte_slice(start..end),
            start,
            &self.find_query,
            self.find_case_sensitive,
            DISPLAY_MATCH_LIMIT - first,
            &mut updated,
        );
        if end != old_end {
            for m in &mut self.find_matches[after..] {
                m.start = m.start - old_end + end;
                m.end = m.end - old_end + end;
            }
        }
        self.find_matches.splice(first..after, updated);
        self.find_matches.truncate(DISPLAY_MATCH_LIMIT);
        self.find_version = self.doc.version();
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

#[cfg(test)]
mod tests {
    use super::*;
    use md_core::Document;

    #[test]
    fn literal_updates_match_full_scans_across_splits_joins_and_undo() {
        for sensitive in [false, true] {
            let mut b =
                EditorBuffer::new(1, Document::from_str_preserving("Żółć\r\nżÓŁĆ\nŻółć\r\n"));
            b.find_case_sensitive = sensitive;
            b.set_find_query("Żółć".into());
            assert_eq!(
                b.find_matches,
                if sensitive {
                    vec![0..8, 19..27]
                } else {
                    vec![0..8, 10..18, 19..27]
                }
            );
            for (start, end, text) in [
                (0, 0, "猫\n"),
                (0, 5, ""),
                (8, 10, ""),
                (0, 0, "Żółć\nŻółć\n"),
            ] {
                b.doc.replace_range(start, end, text).unwrap();
                b.refresh_find_if_active();
                let updated = b.find_matches.clone();
                b.recompute_find_matches();
                assert_eq!(updated, b.find_matches);
            }
            b.undo();
            let updated = b.find_matches.clone();
            b.recompute_find_matches();
            assert_eq!(updated, b.find_matches);
            b.move_doc_end(false);
            b.insert_text("Żółć");
            assert_eq!(b.find_matches.last().unwrap().end, b.doc.byte_len());
        }
    }

    #[test]
    fn capped_results_refill_after_deletion() {
        let mut b = EditorBuffer::new(
            1,
            Document::from_str_preserving(&"x\n".repeat(DISPLAY_MATCH_LIMIT + 1)),
        );
        b.set_find_query("x".into());
        b.insert_text("a");
        assert_eq!(b.find_matches.len(), DISPLAY_MATCH_LIMIT);
        assert_eq!(b.find_matches[0], 2..3);
        assert_eq!(
            b.find_matches.last().unwrap().start,
            2 * DISPLAY_MATCH_LIMIT
        );
    }
}
