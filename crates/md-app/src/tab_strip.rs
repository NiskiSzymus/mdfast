#[derive(Default)]
pub(super) struct TabStrip {
    pub first: usize,
    last_layout: Option<(u64, usize, usize)>,
}

impl TabStrip {
    pub fn layout(&mut self, width: f32, count: usize, active: usize, id: u64) -> (usize, f32) {
        // Leave room for both scroll buttons and the new-tab button.
        let available = (width - 74.0).max(1.0);
        let capacity = ((available / 136.0) as usize).max(1);
        let layout = (id, active, capacity);
        // Keep manual scrolling independent of the selection until the active
        // tab changes or the number of visible tabs changes.
        if self.last_layout != Some(layout) {
            self.first = self
                .first
                .min(active)
                .max((active + 1).saturating_sub(capacity));
            self.last_layout = Some(layout);
        }
        self.first = self.first.min(count.saturating_sub(capacity));
        (capacity, (available / capacity as f32).min(200.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_keyboard_selection_visible_without_undoing_manual_scroll() {
        let mut strip = TabStrip::default();
        let (capacity, _) = strip.layout(1140.0, 100, 99, 123);
        assert_eq!(strip.first + capacity, 100);
        strip.first = 0;
        strip.layout(1140.0, 100, 99, 123);
        assert_eq!(strip.first, 0);
        strip.layout(1140.0, 100, 98, 122);
        assert_eq!(strip.first + capacity, 99);
        assert_eq!(strip.layout(150.0, 100, 98, 122).0, 1);
        assert_eq!(strip.first, 98);
        strip.layout(1140.0, 1, 0, 122);
        assert_eq!(strip.first, 0);
    }
}
