use std::collections::{HashMap, VecDeque};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use gpui_kit::RenderImage;
use image::{Frame, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

const MAX_CACHED_DIAGRAMS: usize = 64;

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
    entries: HashMap<u64, CachedSvg>,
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
            order: VecDeque::new(),
        }
    }

    pub fn get_or_render(&mut self, key: u64, svg_source: &str, scale: f32) -> Option<CachedSvg> {
        if let Some(cached) = self.entries.get(&key) {
            return Some(cached.clone());
        }

        // Load system fonts once on a background thread so the first diagram never blocks paint.
        let font_db = match FONT_DB.get() {
            Some(db) => Arc::clone(db),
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
                return None;
            }
        };

        if self.entries.len() >= MAX_CACHED_DIAGRAMS
            && let Some(oldest) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }

        let options = usvg::Options {
            fontdb: font_db,
            ..usvg::Options::default()
        };

        let tree = usvg::Tree::from_str(svg_source, &options).ok()?;
        let tree_size = tree.size();
        let px_w = (tree_size.width() * scale).ceil().clamp(16.0, 2048.0) as u32;
        let px_h = (tree_size.height() * scale).ceil().clamp(16.0, 2048.0) as u32;

        let mut pixmap = Pixmap::new(px_w, px_h)?;
        let sx = px_w as f32 / tree_size.width().max(1.0);
        let sy = px_h as f32 / tree_size.height().max(1.0);
        resvg::render(&tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());

        // GPUI's `RenderImage` expects BGRA pixels.
        let mut bgra = pixmap.take();
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }

        let rgba_buf = RgbaImage::from_raw(px_w, px_h, bgra)?;
        let render_img = Arc::new(RenderImage::new([Frame::new(rgba_buf)]));
        let cached = CachedSvg {
            image: render_img,
            width: tree_size.width().ceil().max(16.0) as u32,
            height: tree_size.height().ceil().max(16.0) as u32,
        };
        self.entries.insert(key, cached.clone());
        self.order.push_back(key);
        Some(cached)
    }

    pub fn is_font_db_ready() -> bool {
        FONT_DB.get().is_some()
    }
}

pub fn hash_diagram(kind: &str, source: &str, is_dark: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    kind.hash(&mut hasher);
    source.hash(&mut hasher);
    is_dark.hash(&mut hasher);
    hasher.finish()
}
