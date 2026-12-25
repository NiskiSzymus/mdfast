use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

const MAX_CACHED_DIAGRAMS: usize = 64;
const MAX_IN_FLIGHT: usize = 2;

static FONT_DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
static FONT_DB_LOADING: AtomicBool = AtomicBool::new(false);

/// Rasterized SVG cached for direct GPU painting inside GPUI.
#[derive(Clone)]
pub struct CachedSvg {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}

/// Lazy SVG-to-BGRA `RenderImage` cache backed by `resvg` + `tiny-skia`.
///
/// Allocates zero resources until a document containing Mermaid or display LaTeX
/// actually enters the active viewport, loads system fonts off the UI thread, and
/// evicts one oldest entry at a time when full.
pub struct DiagramCache {
    entries: HashMap<u64, Option<CachedSvg>>,
    pending: HashMap<u64, mpsc::Receiver<Option<CachedSvg>>>,
    order: VecDeque<u64>,
}

impl Default for DiagramCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagramCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            pending: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn get_or_render(&mut self, key: u64, svg_source: &str, scale: f32) -> Option<CachedSvg> {
        if let Some(cached) = self.entries.get(&key) {
            return cached.clone();
        }
        let cached = rasterize_diagram(svg_source, get_or_load_font_db()?, scale)?;
        self.store(key, Some(cached.clone()));
        Some(cached)
    }

    /// Keep SVG generation and rasterization off the paint path. When both slots
    /// are busy the next completion triggers another pass over visible blocks.
    pub(crate) fn request(
        &mut self,
        key: u64,
        cx: &gpui_kit::App,
        source: impl FnOnce() -> Option<String> + Send + 'static,
    ) -> Option<CachedSvg> {
        if let Some(cached) = self.entries.get(&key) {
            return cached.clone();
        }
        if self.pending.contains_key(&key) || self.pending.len() >= MAX_IN_FLIGHT {
            return None;
        }
        let font_db = get_or_load_font_db()?;
        let (tx, rx) = mpsc::channel();
        self.pending.insert(key, rx);
        cx.background_executor()
            .spawn(async move {
                let result = source().and_then(|svg| rasterize_diagram(&svg, font_db, 2.0));
                let _ = tx.send(result);
            })
            .detach();
        None
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn poll_ready(&mut self) -> bool {
        let mut changed = false;
        while let Some((key, result)) =
            self.pending
                .iter()
                .find_map(|(&key, rx)| match rx.try_recv() {
                    Ok(value) => Some((key, value)),
                    Err(mpsc::TryRecvError::Disconnected) => Some((key, None)),
                    Err(mpsc::TryRecvError::Empty) => None,
                })
        {
            self.pending.remove(&key);
            self.store(key, result);
            changed = true;
        }
        changed
    }

    fn store(&mut self, key: u64, result: Option<CachedSvg>) {
        // Remember unsupported syntax too, until the source or theme changes.
        if self.entries.contains_key(&key) {
            return;
        }
        if self.entries.len() >= MAX_CACHED_DIAGRAMS
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, result);
        self.order.push_back(key);
    }

    pub fn is_font_db_loading() -> bool {
        FONT_DB_LOADING.load(Ordering::Acquire) && !Self::is_font_db_ready()
    }

    pub fn is_font_db_ready() -> bool {
        FONT_DB.get().is_some()
    }
}

/// Lazily loads the system font database on a background thread so UI paint never blocks.
pub(crate) fn get_or_load_font_db() -> Option<Arc<usvg::fontdb::Database>> {
    match FONT_DB.get() {
        Some(db) => Some(Arc::clone(db)),
        None => {
            if !FONT_DB_LOADING.swap(true, Ordering::AcqRel) {
                let _ = thread::Builder::new()
                    .name("mdfast-fontdb".to_owned())
                    .spawn(|| {
                        let mut db = usvg::fontdb::Database::new();
                        db.load_system_fonts();
                        let _ = FONT_DB.set(Arc::new(db));
                    });
            }
            None
        }
    }
}

fn rasterize_diagram(
    source: &str,
    font_db: Arc<usvg::fontdb::Database>,
    scale: f32,
) -> Option<CachedSvg> {
    let (w, h, width, height, pixels) =
        rasterize_svg_bytes(source.as_bytes(), font_db, scale, 2048)?;
    let frame = Frame::new(RgbaImage::from_raw(w, h, pixels)?);
    Some(CachedSvg {
        image: Arc::new(RenderImage::new([frame])),
        width,
        height,
    })
}

/// Rasterizes raw SVG bytes into `(px_w, px_h, logical_w, logical_h, bgra_pixels)`.
pub(crate) fn rasterize_svg_bytes(
    svg_bytes: &[u8],
    font_db: Arc<usvg::fontdb::Database>,
    scale: f32,
    max_dim: u32,
) -> Option<(u32, u32, u32, u32, Vec<u8>)> {
    let options = usvg::Options {
        fontdb: font_db,
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_data(svg_bytes, &options).ok()?;
    let tree_size = tree.size();
    let max_f = max_dim as f32;
    let px_w = (tree_size.width() * scale).ceil().clamp(1.0, max_f) as u32;
    let px_h = (tree_size.height() * scale).ceil().clamp(1.0, max_f) as u32;

    let mut pixmap = Pixmap::new(px_w, px_h)?;
    let sx = px_w as f32 / tree_size.width().max(1.0);
    let sy = px_h as f32 / tree_size.height().max(1.0);
    resvg::render(&tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());

    // GPUI's `RenderImage` expects BGRA pixels.
    let mut bgra = pixmap.take();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    let logical_w = tree_size.width().ceil().max(1.0) as u32;
    let logical_h = tree_size.height().ceil().max(1.0) as u32;
    Some((px_w, px_h, logical_w, logical_h, bgra))
}

pub fn hash_diagram(kind: &str, source: &str, is_dark: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    kind.hash(&mut hasher);
    source.hash(&mut hasher);
    is_dark.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_drains_once_and_bounds_failed_entries() {
        let mut cache = DiagramCache::new();
        for key in 0..=MAX_CACHED_DIAGRAMS as u64 {
            let (tx, rx) = mpsc::channel();
            cache.pending.insert(key, rx);
            assert!(!cache.poll_ready());
            tx.send(None).unwrap();
            assert!(cache.poll_ready());
            assert!(!cache.has_pending());
        }
        assert!(!cache.entries.contains_key(&0));
        assert_eq!(cache.entries.len(), MAX_CACHED_DIAGRAMS);
        assert!(!cache.poll_ready());
    }

    #[test]
    fn rasterizes_pixels_and_preserves_logical_size() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="4"><rect width="12" height="4"/></svg>"#;
        let result = rasterize_diagram(svg, Arc::new(usvg::fontdb::Database::new()), 2.0).unwrap();
        assert_eq!((result.width, result.height), (12, 4));
    }
}
