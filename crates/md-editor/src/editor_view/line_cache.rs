use super::{LiveLineMap, Range, Rc, project_inline_line, wrap_byte_ranges};
use crate::code_highlight::{CodeSpan, highlight_code_line};
use std::collections::BTreeMap;

// Each buffer retains only a small window of derived data, including on very long lines.
const SLOTS: usize = 128;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct LineCache {
    projections: Cache<usize, LiveLineMap>,
    wraps: Cache<usize, Vec<Range<usize>>>,
    code: Cache<Option<String>, Vec<CodeSpan>>,
}

struct Entry<K, V> {
    text: Box<str>,
    key: K,
    value: Rc<V>,
    bytes: usize,
}

struct Cache<K, V> {
    slots: BTreeMap<usize, Entry<K, V>>,
    bytes: usize,
}

impl<K, V> Default for Cache<K, V> {
    fn default() -> Self {
        Self {
            slots: BTreeMap::new(),
            bytes: 0,
        }
    }
}

impl<K, V> Cache<K, V> {
    fn get(
        &mut self,
        line: usize,
        text: &str,
        matches: impl FnOnce(&K) -> bool,
        build: impl FnOnce() -> (K, V, usize),
    ) -> Rc<V> {
        let slot = line % SLOTS;
        if let Some(entry) = self.slots.get(&slot)
            && entry.text.as_ref() == text
            && matches(&entry.key)
        {
            return entry.value.clone();
        }
        let (key, value, heap) = build();
        let value = Rc::new(value);
        let bytes = text.len() + heap;
        if bytes <= MAX_BYTES {
            if let Some(old) = self.slots.remove(&slot) {
                self.bytes -= old.bytes;
            }
            while self.bytes + bytes > MAX_BYTES {
                self.bytes -= self.slots.pop_first().unwrap().1.bytes;
            }
            self.slots.insert(
                slot,
                Entry {
                    text: text.into(),
                    key,
                    value: value.clone(),
                    bytes,
                },
            );
            self.bytes += bytes;
        }
        value
    }
}

fn vec_bytes<T>(values: &Vec<T>) -> usize {
    values.capacity() * size_of::<T>()
}

impl LineCache {
    pub(super) fn project(&mut self, line: usize, text: &str, start: usize) -> Rc<LiveLineMap> {
        self.projections.get(
            line,
            text,
            |k| *k == start,
            || {
                let map = project_inline_line(text, start);
                let bytes = map.display_text.capacity()
                    + vec_bytes(&map.spans)
                    + vec_bytes(&map.display_to_doc);
                (start, map, bytes)
            },
        )
    }

    pub(super) fn wrap(&mut self, line: usize, text: &str, width: usize) -> Rc<Vec<Range<usize>>> {
        self.wraps.get(
            line,
            text,
            |k| *k == width,
            || {
                let ranges = wrap_byte_ranges(text, width);
                let bytes = vec_bytes(&ranges);
                (width, ranges, bytes)
            },
        )
    }

    pub(super) fn highlight(
        &mut self,
        line: usize,
        text: &str,
        lang: Option<&str>,
    ) -> Rc<Vec<CodeSpan>> {
        self.code.get(
            line,
            text,
            |k| k.as_deref() == lang,
            || {
                let spans = highlight_code_line(lang, text);
                let bytes = vec_bytes(&spans) + lang.map_or(0, str::len);
                (lang.map(str::to_owned), spans, bytes)
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_only_equivalent_line_results() {
        let mut cache = LineCache::default();
        let text = "# **łódź** lorem";
        let map = cache.project(0, text, 2);
        assert!(Rc::ptr_eq(&map, &cache.project(0, text, 2)));
        assert_ne!(map, cache.project(0, text, 0));
        assert_ne!(map, cache.project(0, "# **Łódź** lorem", 2));
        let ranges = cache.wrap(0, text, 5);
        assert!(Rc::ptr_eq(&ranges, &cache.wrap(0, text, 5)));
        assert_ne!(ranges, cache.wrap(0, text, 50));
        assert_ne!(ranges, cache.wrap(0, "x", 5));
        let rust = cache.highlight(0, "let x", Some("rust"));
        assert!(Rc::ptr_eq(
            &rust,
            &cache.highlight(0, "let x", Some("rust"))
        ));
        assert_ne!(rust, cache.highlight(0, "let x", Some("diff")));
    }

    #[test]
    fn bounds_retained_data_and_skips_oversized_entries() {
        let mut cache = LineCache::default();
        for line in 0..SLOTS * 2 {
            cache.wrap(line, "hi", 4);
        }
        assert_eq!(cache.wraps.slots.len(), SLOTS);
        let big = "a".repeat(MAX_BYTES / 2);
        for line in 0..4 {
            cache.wrap(line, &big, usize::MAX);
        }
        assert!(cache.wraps.bytes <= MAX_BYTES);
        let huge = "b".repeat(MAX_BYTES);
        assert_eq!(cache.wrap(1, &huge, usize::MAX)[0], 0..huge.len());
        assert!(cache.wraps.bytes <= MAX_BYTES);
    }
}
