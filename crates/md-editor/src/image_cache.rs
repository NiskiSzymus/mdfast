use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use gpui_kit::RenderImage;
use image::imageops::FilterType;
use image::{Frame, RgbaImage};
use resvg::usvg;

use crate::live_preview::{is_safe_local_path, is_unc_or_network_path};
use crate::svg_render::{get_or_load_font_db, rasterize_svg_bytes};

const MAX_CACHED_IMAGES: usize = 48;
const MAX_FAILED_IMAGES: usize = 64;
const MAX_DOWNLOAD_BYTES: u64 = 10 * 1024 * 1024;
const MAX_IMAGE_DIM: u32 = 2048;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// Default loading behavior for remote `http(s)://` images in Live Preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RemoteImagePolicy {
    Auto,
    #[default]
    ClickToLoad,
}

impl RemoteImagePolicy {
    pub fn toggle(self) -> Self {
        match self {
            Self::Auto => Self::ClickToLoad,
            Self::ClickToLoad => Self::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Img: Auto",
            Self::ClickToLoad => "Img: Click",
        }
    }

    pub fn from_bool(auto: bool) -> Self {
        if auto { Self::Auto } else { Self::ClickToLoad }
    }

    pub fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }
}

/// A parsed Markdown image (`![alt](url)` or linked `[![alt](url)](link)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImage {
    pub alt: String,
    pub url: String,
    pub link: Option<String>,
    pub is_remote: bool,
}

/// Decoded image cached for direct GPU painting inside GPUI.
#[derive(Clone)]
pub struct CachedImage {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}

/// Current state of an image requested by Live Preview.
pub enum ImageLookup {
    Loaded(CachedImage),
    Loading,
    Deferred,
    Failed(String),
}

enum CacheEntry {
    Loading,
    Loaded(CachedImage),
    Failed(String),
}

struct ImageRequest {
    key: u64,
    url: String,
    is_remote: bool,
    base_dir: Option<PathBuf>,
    scale: f32,
    font_db: Option<Arc<usvg::fontdb::Database>>,
}

struct DecodedImage {
    key: u64,
    result: Result<DecodedPixels, DecodeError>,
}

struct DecodedPixels {
    px_w: u32,
    px_h: u32,
    logical_w: u32,
    logical_h: u32,
    bgra: Vec<u8>,
}

enum DecodeError {
    NeedFontDb,
    Message(String),
}

/// Lazy, bounded background image loader & GPU texture cache.
///
/// Spawns zero threads and allocates zero HTTP/TLS state until an image actually
/// enters the viewport and is permitted to load.
pub struct ImageCache {
    entries: HashMap<u64, CacheEntry>,
    loaded_order: VecDeque<u64>,
    failed_order: VecDeque<u64>,
    allowed_remote: HashSet<u64>,
    pending_svg_keys: HashSet<u64>,
    tx: Option<mpsc::Sender<ImageRequest>>,
    rx: Option<mpsc::Receiver<DecodedImage>>,
}

impl Default for ImageCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            loaded_order: VecDeque::new(),
            failed_order: VecDeque::new(),
            allowed_remote: HashSet::new(),
            pending_svg_keys: HashSet::new(),
            tx: None,
            rx: None,
        }
    }

    /// Returns `true` when any image download, decode, or deferred SVG retry is in flight.
    pub fn has_pending(&self) -> bool {
        !self.pending_svg_keys.is_empty()
            || self
                .entries
                .values()
                .any(|e| matches!(e, CacheEntry::Loading))
    }

    /// Drains completed background image loads into the GPU texture cache.
    /// Returns `true` if any image state changed and the UI should repaint.
    pub fn poll_ready(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let drained: Vec<DecodedImage> = rx.try_iter().collect();
        if drained.is_empty() {
            return false;
        }
        for msg in drained {
            match msg.result {
                Ok(pixels) => {
                    if let Some(rgba) = RgbaImage::from_raw(pixels.px_w, pixels.px_h, pixels.bgra) {
                        let render_img = Arc::new(RenderImage::new([Frame::new(rgba)]));
                        self.insert_loaded(
                            msg.key,
                            CachedImage {
                                image: render_img,
                                width: pixels.logical_w,
                                height: pixels.logical_h,
                            },
                        );
                        self.pending_svg_keys.remove(&msg.key);
                    } else {
                        self.insert_failed(msg.key, "Invalid decoded buffer".to_owned());
                    }
                }
                Err(DecodeError::NeedFontDb) => {
                    // Kick off font DB loading lazily and retry on the next poll/paint.
                    let _ = get_or_load_font_db();
                    self.entries.remove(&msg.key);
                    self.pending_svg_keys.insert(msg.key);
                }
                Err(DecodeError::Message(err)) => {
                    self.pending_svg_keys.remove(&msg.key);
                    self.insert_failed(msg.key, err);
                }
            }
        }
        true
    }

    /// Permits loading a deferred remote image and clears any previous failure for retry.
    pub fn allow_and_retry(&mut self, key: u64) {
        self.allowed_remote.insert(key);
        if matches!(self.entries.get(&key), Some(CacheEntry::Failed(_))) {
            self.entries.remove(&key);
        }
    }

    /// Clears per-image remote approvals (e.g. when explicitly switching Auto -> Click-to-Load)
    /// while keeping decoded textures cached for instant reload.
    pub fn clear_allowed_remote(&mut self) {
        self.allowed_remote.clear();
    }

    pub fn request_or_get(
        &mut self,
        img: &ParsedImage,
        base_dir: Option<&Path>,
        policy: RemoteImagePolicy,
        policy_ready: bool,
        scale: f32,
    ) -> ImageLookup {
        let key = hash_image(&img.url, base_dir);

        // Wait until session.json has restored the user's remote image policy before
        // checking cache or issuing any network request (prevents Frame-1 Auto leak).
        if img.is_remote && !policy_ready {
            return ImageLookup::Loading;
        }

        // Enforce ClickToLoad BEFORE returning a cached `Loaded` entry so toggling
        // Auto -> Click immediately hides remote images without evicting their textures.
        if img.is_remote
            && policy == RemoteImagePolicy::ClickToLoad
            && !self.allowed_remote.contains(&key)
        {
            return ImageLookup::Deferred;
        }

        match self.entries.get(&key) {
            Some(CacheEntry::Loaded(cached)) => return ImageLookup::Loaded(cached.clone()),
            Some(CacheEntry::Loading) => return ImageLookup::Loading,
            Some(CacheEntry::Failed(msg)) => return ImageLookup::Failed(msg.clone()),
            None => {}
        }

        // Reject unsupported URL schemes early without spawning the worker thread.
        if !img.is_remote && !is_safe_local_path(&img.url) {
            let msg = "Unsupported image path".to_owned();
            self.insert_failed(key, msg.clone());
            return ImageLookup::Failed(msg);
        }

        let font_db = if self.pending_svg_keys.contains(&key) || looks_like_svg_url(&img.url) {
            get_or_load_font_db()
        } else {
            None
        };
        if self.pending_svg_keys.contains(&key) && font_db.is_none() {
            return ImageLookup::Loading;
        }

        self.ensure_worker();
        if let Some(tx) = &self.tx {
            let req = ImageRequest {
                key,
                url: img.url.clone(),
                is_remote: img.is_remote,
                base_dir: base_dir.map(Path::to_path_buf),
                scale: scale.clamp(1.0, 3.0),
                font_db,
            };
            if tx.send(req).is_ok() {
                self.entries.insert(key, CacheEntry::Loading);
                return ImageLookup::Loading;
            }
        }

        ImageLookup::Failed("Image worker unavailable".to_owned())
    }

    fn insert_loaded(&mut self, key: u64, img: CachedImage) {
        if self.loaded_order.len() >= MAX_CACHED_IMAGES
            && !self.loaded_order.contains(&key)
            && let Some(oldest) = self.loaded_order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, CacheEntry::Loaded(img));
        self.loaded_order.retain(|&k| k != key);
        self.loaded_order.push_back(key);
        self.failed_order.retain(|&k| k != key);
    }

    fn insert_failed(&mut self, key: u64, err: String) {
        if self.failed_order.len() >= MAX_FAILED_IMAGES
            && !self.failed_order.contains(&key)
            && let Some(oldest) = self.failed_order.pop_front()
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(key, CacheEntry::Failed(err));
        self.failed_order.retain(|&k| k != key);
        self.failed_order.push_back(key);
    }

    fn ensure_worker(&mut self) {
        if self.tx.is_some() {
            return;
        }
        let (req_tx, req_rx) = mpsc::channel::<ImageRequest>();
        let (res_tx, res_rx) = mpsc::channel::<DecodedImage>();
        let spawn = thread::Builder::new()
            .name("mdfast-images".to_owned())
            .spawn(move || {
                let mut agent: Option<ureq::Agent> = None;
                while let Ok(req) = req_rx.recv() {
                    let result = load_and_decode(&req, &mut agent);
                    if res_tx.send(DecodedImage { key: req.key, result }).is_err() {
                        break;
                    }
                }
            });
        if spawn.is_ok() {
            self.tx = Some(req_tx);
            self.rx = Some(res_rx);
        }
    }
}

fn load_and_decode(
    req: &ImageRequest,
    agent: &mut Option<ureq::Agent>,
) -> Result<DecodedPixels, DecodeError> {
    let (bytes, content_type) = if req.is_remote {
        fetch_remote_image(&req.url, agent).map_err(DecodeError::Message)?
    } else {
        let path = resolve_local_image_path(&req.url, req.base_dir.as_deref())
            .ok_or_else(|| DecodeError::Message("Invalid image path".to_owned()))?;
        let meta = fs::metadata(&path).map_err(|_| DecodeError::Message("File not found".to_owned()))?;
        if meta.len() > MAX_DOWNLOAD_BYTES {
            return Err(DecodeError::Message("Image exceeds 10 MB limit".to_owned()));
        }
        let data = fs::read(&path).map_err(|e| DecodeError::Message(e.to_string()))?;
        (data, None)
    };

    let is_svg = content_type
        .as_deref()
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("image/svg+xml"))
        || looks_like_svg_url(&req.url)
        || looks_like_svg_bytes(&bytes);

    if is_svg {
        let font_db = req.font_db.clone().ok_or(DecodeError::NeedFontDb)?;
        let (px_w, px_h, logical_w, logical_h, bgra) =
            rasterize_svg_bytes(&bytes, font_db, req.scale, MAX_IMAGE_DIM)
                .ok_or_else(|| DecodeError::Message("Invalid SVG".to_owned()))?;
        return Ok(DecodedPixels {
            px_w,
            px_h,
            logical_w,
            logical_h,
            bgra,
        });
    }

    let decoded = image::load_from_memory(&bytes)
        .map_err(|e| DecodeError::Message(format!("Decode error: {e}")))?;
    let logical_w = decoded.width().max(1);
    let logical_h = decoded.height().max(1);

    let resized = if logical_w > MAX_IMAGE_DIM || logical_h > MAX_IMAGE_DIM {
        decoded.resize(MAX_IMAGE_DIM, MAX_IMAGE_DIM, FilterType::Triangle)
    } else {
        decoded
    };
    let rgba = resized.to_rgba8();
    let px_w = rgba.width();
    let px_h = rgba.height();
    let mut bgra = rgba.into_raw();
    // GPUI's `RenderImage` expects BGRA pixels.
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    Ok(DecodedPixels {
        px_w,
        px_h,
        logical_w,
        logical_h,
        bgra,
    })
}

fn fetch_remote_image(
    url: &str,
    agent_slot: &mut Option<ureq::Agent>,
) -> Result<(Vec<u8>, Option<String>), String> {
    if !is_remote_url(url) {
        return Err("Unsupported URL scheme".to_owned());
    }

    if agent_slot.is_none() {
        // Use ring instead of aws-lc-rs to avoid CMake/NASM build requirements and keep the binary lean.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(HTTP_TIMEOUT))
            .max_redirects(5)
            .user_agent(concat!("mdfast/", env!("CARGO_PKG_VERSION")))
            .build();
        *agent_slot = Some(ureq::Agent::new_with_config(config));
    }

    let agent = agent_slot.as_ref().unwrap();
    let response = agent
        .get(url)
        .call()
        .map_err(|e| format!("HTTP error: {e}"))?;

    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let mut body = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_DOWNLOAD_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|e| format!("Read error: {e}"))?;
    if body.len() as u64 > MAX_DOWNLOAD_BYTES {
        return Err("Image exceeds 10 MB limit".to_owned());
    }
    Ok((body, content_type))
}

/// A piece of a prose line that mixes normal Markdown text with inline images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineSegment {
    Text(String),
    Image(ParsedImage),
}

/// Splits a prose line into alternating text and inline image segments.
/// Returns `None` when the line contains no images (fast zero-allocation path).
pub fn split_inline_segments(raw: &str) -> Option<Vec<InlineSegment>> {
    if !raw.contains("![") {
        return None;
    }

    let bytes = raw.as_bytes();
    let mut segments = Vec::new();
    let mut text_start = 0usize;
    let mut i = 0usize;
    let mut found_image = false;

    while i < bytes.len() {
        // Ignore `![...](...)` inside backtick code spans.
        if bytes[i] == b'`' {
            let tick_count = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let search_from = i + tick_count;
            let delim = &raw[i..i + tick_count];
            if let Some(rel_end) = raw[search_from..].find(delim) {
                i = search_from + rel_end + tick_count;
                continue;
            }
            i = search_from;
            continue;
        }

        let candidate = if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'!') {
            parse_linked_image(&raw[i..])
        } else if bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[') {
            parse_single_image(&raw[i..])
        } else {
            None
        };

        if let Some((img, consumed)) = candidate {
            if i > text_start {
                segments.push(InlineSegment::Text(raw[text_start..i].to_owned()));
            }
            segments.push(InlineSegment::Image(img));
            found_image = true;
            i += consumed;
            text_start = i;
            continue;
        }

        let ch = raw[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    if !found_image {
        return None;
    }
    if text_start < raw.len() {
        segments.push(InlineSegment::Text(raw[text_start..].to_owned()));
    }
    Some(segments)
}

/// Parses a line that consists solely of Markdown images (`![alt](url)`) and/or
/// linked images (`[![alt](url)](link)`) separated by whitespace (e.g. README badges).
pub fn parse_line_images(raw: &str) -> Vec<ParsedImage> {
    let s = raw.trim();
    if !s.starts_with("![") && !s.starts_with("[![") {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some((img, consumed)) = parse_linked_image(rest) {
            out.push(img);
            rest = &rest[consumed..];
        } else if let Some((img, consumed)) = parse_single_image(rest) {
            out.push(img);
            rest = &rest[consumed..];
        } else {
            return Vec::new();
        }
    }
    out
}

fn parse_linked_image(s: &str) -> Option<(ParsedImage, usize)> {
    let after_outer = s.strip_prefix('[')?;
    let (mut img, img_len) = parse_single_image(after_outer)?;
    let after_img = after_outer.get(img_len..)?;
    let after_close = after_img.strip_prefix("](")?;
    let (link, link_consumed) = parse_dest(after_close)?;
    img.link = Some(link);
    let total = 1 + img_len + 2 + link_consumed;
    Some((img, total))
}

fn parse_single_image(s: &str) -> Option<(ParsedImage, usize)> {
    let after_bang = s.strip_prefix("![")?;
    let close_bracket = after_bang.find(']')?;
    let alt = after_bang[..close_bracket].to_owned();
    let after_bracket = after_bang.get(close_bracket + 1..)?;
    let after_paren = after_bracket.strip_prefix('(')?;
    let (url, dest_consumed) = parse_dest(after_paren)?;
    if url.is_empty() {
        return None;
    }
    let is_remote = is_remote_url(&url);
    let total = 2 + close_bracket + 2 + dest_consumed;
    Some((
        ParsedImage {
            alt,
            url,
            link: None,
            is_remote,
        },
        total,
    ))
}

/// Parses a Markdown link/image destination up to the matching `)`, stripping optional
/// angle brackets `<...>` and trailing `"title"`.
fn parse_dest(s: &str) -> Option<(String, usize)> {
    let mut depth = 0usize;
    let mut end_idx = None;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    end_idx = Some(i);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let end = end_idx?;
    let raw_inner = s[..end].trim();
    let url = if let Some(after_lt) = raw_inner.strip_prefix('<') {
        after_lt.split_once('>').map(|(u, _)| u).unwrap_or(after_lt)
    } else {
        raw_inner
            .split_whitespace()
            .next()
            .unwrap_or("")
    };
    Some((url.to_owned(), end + 1))
}

pub fn is_remote_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

pub fn resolve_local_image_path(url: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = url.trim();
    if !is_safe_local_path(trimmed) {
        return None;
    }
    let stripped = trimmed
        .split('#')
        .next()
        .unwrap_or(trimmed)
        .split('?')
        .next()
        .unwrap_or(trimmed);
    let without_scheme = if let Some(rest) = stripped
        .strip_prefix("file:///")
        .or_else(|| stripped.strip_prefix("FILE:///"))
    {
        #[cfg(windows)]
        {
            rest
        }
        #[cfg(not(windows))]
        {
            let decoded = percent_decode(rest);
            if is_unc_or_network_path(&decoded) {
                return None;
            }
            return Some(PathBuf::from(format!("/{decoded}")));
        }
    } else if let Some(rest) = stripped
        .strip_prefix("file://localhost/")
        .or_else(|| stripped.strip_prefix("FILE://LOCALHOST/"))
    {
        #[cfg(windows)]
        {
            rest
        }
        #[cfg(not(windows))]
        {
            let decoded = percent_decode(rest);
            if is_unc_or_network_path(&decoded) {
                return None;
            }
            return Some(PathBuf::from(format!("/{decoded}")));
        }
    } else {
        stripped
    };

    let decoded = percent_decode(without_scheme);
    if is_unc_or_network_path(&decoded) {
        return None;
    }
    let p = PathBuf::from(decoded);
    if p.is_absolute() {
        Some(p)
    } else {
        base_dir.map(|dir| dir.join(&p)).or(Some(p))
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn looks_like_svg_url(url: &str) -> bool {
    let clean = url
        .split('#')
        .next()
        .unwrap_or(url)
        .split('?')
        .next()
        .unwrap_or(url);
    clean.to_ascii_lowercase().ends_with(".svg")
}

fn looks_like_svg_bytes(bytes: &[u8]) -> bool {
    let head_len = bytes.len().min(512);
    let head = std::str::from_utf8(&bytes[..head_len])
        .unwrap_or("")
        .trim_start();
    head.starts_with("<svg") || (head.starts_with("<?xml") && head.contains("<svg"))
}

pub fn hash_image(url: &str, base_dir: Option<&Path>) -> u64 {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    if !is_remote_url(url) {
        base_dir.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standalone_linked_and_badge_rows() {
        let single = parse_line_images("![Logo](assets/my%20logo.png \"Title\")");
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].alt, "Logo");
        assert_eq!(single[0].url, "assets/my%20logo.png");
        assert!(!single[0].is_remote);
        assert_eq!(single[0].link, None);

        let linked = parse_line_images(
            "[![CI](https://img.shields.io/badge/ci-ok-green)](https://github.com/a/b) [![Docs](https://example.com/a_(1).svg)](https://example.com)",
        );
        assert_eq!(linked.len(), 2);
        assert_eq!(linked[0].alt, "CI");
        assert!(linked[0].is_remote);
        assert_eq!(linked[0].link.as_deref(), Some("https://github.com/a/b"));
        assert_eq!(linked[1].url, "https://example.com/a_(1).svg");

        // Regular prose lines with an image are not standalone image rows.
        assert!(parse_line_images("Text ![icon](a.png) more").is_empty());
    }

    #[test]
    fn resolves_local_paths_and_rejects_unsafe_schemes() {
        let base = Path::new("/docs/project");
        assert_eq!(
            resolve_local_image_path("img/my%20pic.png?raw=true#gh-dark-mode-only", Some(base)),
            Some(PathBuf::from("/docs/project").join("img/my pic.png"))
        );
        assert_eq!(resolve_local_image_path("javascript:alert(1)", Some(base)), None);
        assert_eq!(resolve_local_image_path("data:image/png;base64,abc", Some(base)), None);
        assert_eq!(resolve_local_image_path("file://attacker/share/img.png", Some(base)), None);
        assert_eq!(resolve_local_image_path(r"\\attacker\share\img.png", Some(base)), None);
        assert_eq!(resolve_local_image_path("%5c%5cattacker%5cshare%5cimg.png", Some(base)), None);
        assert_eq!(resolve_local_image_path("//attacker/share/img.png", Some(base)), None);
    }

    #[test]
    fn failed_image_cache_is_bounded() {
        let mut cache = ImageCache::new();
        for i in 0..(MAX_FAILED_IMAGES as u64 + 10) {
            cache.insert_failed(i, "missing".to_owned());
        }
        assert!(cache.failed_order.len() <= MAX_FAILED_IMAGES);
        assert!(!cache.entries.contains_key(&0));
    }

    #[test]
    fn detects_svg_bytes() {
        assert!(looks_like_svg_bytes(b"  <svg xmlns='http://www.w3.org/2000/svg'></svg>"));
        assert!(looks_like_svg_bytes(b"<?xml version='1.0'?><svg></svg>"));
        assert!(!looks_like_svg_bytes(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn splits_prose_lines_with_inline_images_and_skips_code_spans() {
        assert!(split_inline_segments("plain text only").is_none());
        assert!(split_inline_segments("literal `![alt](a.png)` inside code").is_none());

        let segs = split_inline_segments("Tutaj jest ![ikona](local-badge.svg) w zdaniu.").unwrap();
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0], InlineSegment::Text("Tutaj jest ".to_owned()));
        assert!(matches!(&segs[1], InlineSegment::Image(img) if img.alt == "ikona" && img.url == "local-badge.svg"));
        assert_eq!(segs[2], InlineSegment::Text(" w zdaniu.".to_owned()));
    }

    #[test]
    fn click_to_load_policy_gates_cached_remote_images_and_unready_state() {
        let mut cache = ImageCache::new();
        let img = ParsedImage {
            alt: "Logo".to_owned(),
            url: "https://example.com/logo.png".to_owned(),
            link: None,
            is_remote: true,
        };
        let key = hash_image(&img.url, None);
        let dummy_rgba = RgbaImage::from_raw(1, 1, vec![0, 0, 0, 255]).unwrap();
        cache.insert_loaded(
            key,
            CachedImage {
                image: Arc::new(RenderImage::new([Frame::new(dummy_rgba)])),
                width: 1,
                height: 1,
            },
        );

        // Before session policy is ready, remote image must stay in Loading.
        assert!(matches!(
            cache.request_or_get(&img, None, RemoteImagePolicy::Auto, false, 1.0),
            ImageLookup::Loading
        ));

        // Even when already cached, ClickToLoad hides it without evicting it.
        assert!(matches!(
            cache.request_or_get(&img, None, RemoteImagePolicy::ClickToLoad, true, 1.0),
            ImageLookup::Deferred
        ));

        // Explicit click (or switching back to Auto) serves the cached texture immediately.
        cache.allow_and_retry(key);
        assert!(matches!(
            cache.request_or_get(&img, None, RemoteImagePolicy::ClickToLoad, true, 1.0),
            ImageLookup::Loaded(_)
        ));
    }
}
