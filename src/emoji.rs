//! Colour emoji with runtime-switchable styles (module 47).
//!
//! Supports:
//! - [`EmojiStyle::System`]: the platform's own emoji font with bundled Noto fallback.
//! - [`EmojiStyle::Noto`]: always the bundled Noto Color Emoji font.
//! - [`EmojiStyle::Monochrome`]: crisp offline grayscale/ink transform of Noto.
//! - [`EmojiStyle::Twemoji`], [`EmojiStyle::OpenMoji`], [`EmojiStyle::Apple`],
//!   [`EmojiStyle::Facebook`]: disk-cached CDN PNG packs fetched in the background
//!   via [`crate::proxy::agent()`] with immediate bundled Noto fallback while loading
//!   or offline (on macOS, `Apple` uses the native Apple Color Emoji font directly).
//! - [`EmojiStyle::CustomDir`]: loads `{hex}.png` or `{hex}.svg` from a user directory
//!   with bundled Noto fallback.
//!
//! Layout replaces each emoji sequence with a transparent placeholder, and its
//! picture is painted over it. Switching styles bumps [`STYLE_GEN`] so both
//! [`paint_cluster`] and [`StyleEmojiPlugin`] invalidate cached textures on the
//! very next frame across bubbles, sidebar, and pickers.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::time::Duration;

use egui::epaint::{ClippedShape, Galley, Shape, TextShape};
use egui::text::LayoutJob;
use egui::{
    Color32, ColorImage, FullOutput, Pos2, Rect, Stroke, TextFormat, TextureHandle, TextureId,
    TextureOptions, Vec2,
};
use fastframe_emoji::{Emoji, EmojiSetup, Picture, Piece, pieces};
use serde::{Deserialize, Serialize};

pub use fastframe_emoji::{PLACEHOLDER, only_emoji};

/// Noto Color Emoji, behind the platform's font and fallback for all styles.
const BUNDLED: &[u8] = include_bytes!("../assets/fonts/NotoColorEmoji.ttf");

/// The newest emoji version the bundled font draws in full (Noto Color
/// Emoji 2.057 has Emoji 18.0). Raise it with the font: a test checks that
/// the font draws every emoji up to it.
const BUNDLED_VERSION: emojis::EmojiVersion = emojis::EmojiVersion::new(18, 0);

/// How tall each emoji's texture is, in pixels. Pictures are scaled to the
/// text on the GPU.
const TEXTURE_HEIGHT: u32 = 72;

/// The painted emoji's side, relative to the row height of the text beside it.
const EMOJI_SIDE: f32 = 1.08;

/// Maximum PNG/SVG asset size accepted for a single emoji (512 KiB).
const MAX_EMOJI_ASSET_BYTES: usize = 512 * 1024;

/// Timeout for background CDN emoji downloads.
const CDN_TIMEOUT: Duration = Duration::from_secs(8);

/// Visual style used to render emoji across the interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmojiStyle {
    /// OS system emoji font with bundled Noto fallback.
    #[default]
    System,
    /// Bundled Google Noto Color Emoji (offline).
    Noto,
    /// Crisp grayscale/ink monochrome transform of Noto (offline).
    Monochrome,
    /// Twitter / Twemoji 72x72 PNG set (disk-cached, Noto fallback).
    Twemoji,
    /// OpenMoji 72x72 colour PNG set (disk-cached, Noto fallback).
    OpenMoji,
    /// Apple emoji (native on macOS; cached 64x64 PNGs on Linux/Windows, Noto fallback).
    Apple,
    /// Facebook 64x64 PNG set (disk-cached, Noto fallback).
    Facebook,
    /// User-supplied directory containing `{hex}.png` or `{hex}.svg` files (Noto fallback).
    CustomDir,
}

impl EmojiStyle {
    pub const ALL: [Self; 8] = [
        Self::System,
        Self::Noto,
        Self::Monochrome,
        Self::Twemoji,
        Self::OpenMoji,
        Self::Apple,
        Self::Facebook,
        Self::CustomDir,
    ];

    /// All supported emoji styles in display order.
    pub fn all() -> &'static [Self] {
        &Self::ALL
    }

    /// Human-readable English label (pass through `i18n::gettext` in UI).
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Noto => "Noto Color",
            Self::Monochrome => "Monochrome",
            Self::Twemoji => "Twemoji",
            Self::OpenMoji => "OpenMoji",
            Self::Apple => "Apple",
            Self::Facebook => "Facebook",
            Self::CustomDir => "Custom folder",
        }
    }

    /// Cache subdirectory under `<cache_root>/emoji-styles/` for CDN-backed packs.
    pub fn cache_subdir(self) -> Option<&'static str> {
        match self {
            Self::Twemoji => Some("twemoji"),
            Self::OpenMoji => Some("openmoji"),
            Self::Apple => Some("apple"),
            Self::Facebook => Some("facebook"),
            Self::System | Self::Noto | Self::Monochrome | Self::CustomDir => None,
        }
    }

    fn uses_cdn(self) -> bool {
        match self {
            Self::Twemoji | Self::OpenMoji | Self::Facebook => true,
            Self::Apple => !cfg!(target_os = "macos"),
            Self::System | Self::Noto | Self::Monochrome | Self::CustomDir => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StyleConfig {
    style: EmojiStyle,
    custom_dir: Option<PathBuf>,
    cache_root: Option<PathBuf>,
}

static STYLE_GEN: AtomicU64 = AtomicU64::new(1);

fn style_config() -> &'static RwLock<StyleConfig> {
    static CONFIG: OnceLock<RwLock<StyleConfig>> = OnceLock::new();
    CONFIG.get_or_init(|| RwLock::new(StyleConfig::default()))
}

fn current_config() -> StyleConfig {
    style_config()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Switches the active emoji style at runtime and invalidates cached GPU textures
/// on the next frame when the configuration changes.
pub fn set_style(style: EmojiStyle, custom_dir: Option<PathBuf>, cache_root: Option<PathBuf>) {
    let next = StyleConfig {
        style,
        custom_dir,
        cache_root,
    };
    let mut guard = style_config().write().unwrap_or_else(|e| e.into_inner());
    if *guard != next {
        *guard = next;
        STYLE_GEN.fetch_add(1, Ordering::AcqRel);
    }
}

/// Returns the currently active emoji style.
pub fn current_style() -> EmojiStyle {
    style_config()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .style
}

/// Monotonic generation bumped whenever the active emoji style or cache changes.
pub fn style_generation() -> u64 {
    STYLE_GEN.load(Ordering::Acquire)
}

/// Removes downloaded emoji style PNGs under `<cache_root>/emoji-styles/` and
/// returns the number of deleted files.
pub fn clear_style_cache(cache_root: &Path) -> std::io::Result<usize> {
    let root = cache_root.join("emoji-styles");
    let removed = if root.exists() {
        remove_files_recursive(&root)?
    } else {
        0
    };
    cdn_misses()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    STYLE_GEN.fetch_add(1, Ordering::AcqRel);
    Ok(removed)
}

fn remove_files_recursive(dir: &Path) -> std::io::Result<usize> {
    let mut removed = 0usize;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            removed += remove_files_recursive(&path)?;
            let _ = std::fs::remove_dir(&path);
        } else if std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    let _ = std::fs::remove_dir(dir);
    Ok(removed)
}

/// Whether ZapFast offers this emoji in its pickers and completions. The
/// bundled font is asked last on every platform, so an emoji it draws has a
/// picture everywhere; one the `emojis` list knows before the font does
/// would show as an empty box, so it is left out.
pub fn offered(emoji: &emojis::Emoji) -> bool {
    emoji.emoji_version() <= BUNDLED_VERSION
}

/// Every emoji ZapFast offers, in the `emojis` list's order.
pub fn catalogue() -> impl Iterator<Item = &'static emojis::Emoji> + Clone {
    emojis::iter().filter(|emoji| offered(emoji))
}

/// The emoji `text` names, when ZapFast offers it: what a saved recent or
/// frequent emoji is checked against before a picker shows it.
pub fn lookup(text: &str) -> Option<&'static emojis::Emoji> {
    emojis::get(text).filter(|emoji| offered(emoji))
}

fn synchronous() -> bool {
    cfg!(any(test, feature = "demo"))
}

fn system_emoji() -> &'static Emoji {
    static SYSTEM: OnceLock<Emoji> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        EmojiSetup::default()
            .system(true)
            .bundled(BUNDLED)
            .synchronous(synchronous())
            .load()
    })
}

fn noto_emoji() -> &'static Emoji {
    static NOTO: OnceLock<Emoji> = OnceLock::new();
    NOTO.get_or_init(|| {
        EmojiSetup::default()
            .system(false)
            .bundled(BUNDLED)
            .synchronous(synchronous())
            .load()
    })
}

fn current_aspect() -> f32 {
    match current_style() {
        EmojiStyle::System => system_emoji().aspect(),
        EmojiStyle::Apple if cfg!(target_os = "macos") => system_emoji().aspect(),
        EmojiStyle::Noto | EmojiStyle::Monochrome => noto_emoji().aspect(),
        EmojiStyle::Twemoji
        | EmojiStyle::OpenMoji
        | EmojiStyle::Apple
        | EmojiStyle::Facebook
        | EmojiStyle::CustomDir => 1.0,
    }
}

/// Whether a colour emoji font is available.
pub fn available() -> bool {
    match current_style() {
        EmojiStyle::System => !system_emoji().is_empty(),
        _ => !noto_emoji().is_empty(),
    }
}

/// Finds and maps the emoji fonts before the first frame needs them.
pub fn warm_up() {
    let _ = noto_emoji();
    let _ = system_emoji();
}

/// The egui plugin that colours the emoji in every other text: labels,
/// buttons, menus, tooltips and text fields. It leaves the placeholders
/// `append` lays out and the glyphs `editor_job` hides to the paint calls
/// below, so message bodies keep their selectable, copyable placeholders.
pub fn plugin() -> StyleEmojiPlugin {
    StyleEmojiPlugin::default()
}

/// Encodes an emoji cluster into hyphen-separated lowercase Unicode codepoints.
/// When `strip_fe0f` is true, variation selector `U+FE0F` is omitted.
pub fn hex_sequence(cluster: &str, strip_fe0f: bool) -> String {
    format_hex(cluster, strip_fe0f, 1, false)
}

fn format_hex(cluster: &str, strip_fe0f: bool, min_digits: usize, uppercase: bool) -> String {
    let mut out = String::new();
    for ch in cluster.chars() {
        if strip_fe0f && ch == '\u{FE0F}' {
            continue;
        }
        if !out.is_empty() {
            out.push('-');
        }
        let code = u32::from(ch);
        use std::fmt::Write as _;
        if uppercase {
            if min_digits >= 4 {
                let _ = write!(&mut out, "{code:04X}");
            } else {
                let _ = write!(&mut out, "{code:X}");
            }
        } else if min_digits >= 4 {
            let _ = write!(&mut out, "{code:04x}");
        } else {
            let _ = write!(&mut out, "{code:x}");
        }
    }
    out
}

/// Deduplicated lowercase hex filename stems for `cluster` (with and without `fe0f`,
/// both 4-digit zero-padded and unpadded) suitable for matching local or CDN emoji files.
pub fn hex_candidates(cluster: &str) -> Vec<String> {
    let mut out = Vec::new();
    for candidate in [
        format_hex(cluster, false, 4, false),
        format_hex(cluster, true, 4, false),
        format_hex(cluster, false, 1, false),
        format_hex(cluster, true, 1, false),
    ] {
        if !candidate.is_empty() && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}

fn sanitize_hex_stem(stem: &str) -> Option<&str> {
    (!stem.is_empty() && stem.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).then_some(stem)
}

fn cdn_urls_for(style: EmojiStyle, cluster: &str) -> Vec<String> {
    let has_zwj = cluster.contains('\u{200D}');
    let mut stems = Vec::new();
    let mut push_stem = |s: String| {
        if sanitize_hex_stem(&s).is_some() && !stems.contains(&s) {
            stems.push(s);
        }
    };
    match style {
        EmojiStyle::Twemoji => {
            if has_zwj {
                push_stem(format_hex(cluster, false, 1, false));
                push_stem(format_hex(cluster, true, 1, false));
            } else {
                push_stem(format_hex(cluster, true, 1, false));
                push_stem(format_hex(cluster, false, 1, false));
            }
            stems
                .into_iter()
                .map(|hex| {
                    format!(
                        "https://cdn.jsdelivr.net/gh/jdecked/twemoji@latest/assets/72x72/{hex}.png"
                    )
                })
                .collect()
        }
        EmojiStyle::OpenMoji => {
            push_stem(format_hex(cluster, false, 4, true));
            push_stem(format_hex(cluster, true, 4, true));
            stems
                .into_iter()
                .map(|hex| {
                    format!("https://cdn.jsdelivr.net/gh/hfg-gmuend/openmoji@latest/color/72x72/{hex}.png")
                })
                .collect()
        }
        EmojiStyle::Apple => {
            push_stem(format_hex(cluster, false, 4, false));
            push_stem(format_hex(cluster, true, 4, false));
            stems
                .into_iter()
                .map(|hex| {
                    format!("https://cdn.jsdelivr.net/npm/emoji-datasource-apple@15/img/apple/64/{hex}.png")
                })
                .collect()
        }
        EmojiStyle::Facebook => {
            push_stem(format_hex(cluster, false, 4, false));
            push_stem(format_hex(cluster, true, 4, false));
            stems
                .into_iter()
                .map(|hex| {
                    format!("https://cdn.jsdelivr.net/npm/emoji-datasource-facebook@15/img/facebook/64/{hex}.png")
                })
                .collect()
        }
        EmojiStyle::System | EmojiStyle::Noto | EmojiStyle::Monochrome | EmojiStyle::CustomDir => {
            Vec::new()
        }
    }
}

fn cache_file_path(cache_root: &Path, style: EmojiStyle, cluster: &str) -> Option<PathBuf> {
    let subdir = style.cache_subdir()?;
    let stem = format_hex(cluster, false, 4, false);
    let stem = sanitize_hex_stem(&stem)?;
    Some(
        cache_root
            .join("emoji-styles")
            .join(subdir)
            .join(format!("{stem}.png")),
    )
}

/// Converts a premultiplied RGBA colour emoji [`Picture`] into crisp grayscale/ink monochrome,
/// preserving full alpha transparency and edge antialiasing.
pub fn to_monochrome(picture: &Picture) -> Picture {
    let mut rgba = Vec::with_capacity(picture.rgba.len());
    for pixel in picture.rgba.as_chunks::<4>().0 {
        let a = pixel[3];
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        let af = f32::from(a);
        let r = (f32::from(pixel[0]) * 255.0 / af).clamp(0.0, 255.0);
        let g = (f32::from(pixel[1]) * 255.0 / af).clamp(0.0, 255.0);
        let b = (f32::from(pixel[2]) * 255.0 / af).clamp(0.0, 255.0);
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        // Subtle contrast lift keeps outlines crisp instead of muddy mid-grey.
        let crisp = ((luma - 128.0) * 1.18 + 128.0).clamp(0.0, 255.0);
        let pre = ((crisp * af) / 255.0).round().clamp(0.0, af) as u8;
        rgba.extend_from_slice(&[pre, pre, pre, a]);
    }
    Picture {
        size: picture.size,
        rgba,
    }
}

fn decode_png_picture(bytes: &[u8], target_height: u32) -> Option<Picture> {
    if bytes.is_empty() || bytes.len() > MAX_EMOJI_ASSET_BYTES {
        return None;
    }
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (dyn_img.width(), dyn_img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let max_dim = target_height.max(72) * 2;
    let img = if w > max_dim || h > max_dim {
        dyn_img.resize(
            target_height.max(1),
            target_height.max(1),
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        dyn_img
    };
    let rgba8 = img.to_rgba8();
    let (out_w, out_h) = (rgba8.width() as usize, rgba8.height() as usize);
    let mut premul = Vec::with_capacity(out_w * out_h * 4);
    for px in rgba8.as_raw().as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        let r = ((u32::from(px[0]) * a + 127) / 255) as u8;
        let g = ((u32::from(px[1]) * a + 127) / 255) as u8;
        let b = ((u32::from(px[2]) * a + 127) / 255) as u8;
        premul.extend_from_slice(&[r, g, b, px[3]]);
    }
    Some(Picture {
        size: [out_w, out_h],
        rgba: premul,
    })
}

fn decode_svg_picture(bytes: &[u8], target_height: u32) -> Option<Picture> {
    if bytes.is_empty() || bytes.len() > MAX_EMOJI_ASSET_BYTES {
        return None;
    }
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default()).ok()?;
    let svg_size = tree.size();
    let src_w = svg_size.width().max(1.0);
    let src_h = svg_size.height().max(1.0);
    let h = target_height.max(1);
    let w = ((h as f32 * (src_w / src_h)).round() as u32).clamp(1, h * 2);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    let transform = resvg::tiny_skia::Transform::from_scale(w as f32 / src_w, h as f32 / src_h);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(Picture {
        size: [w as usize, h as usize],
        rgba: pixmap.data().to_vec(),
    })
}

fn load_custom_dir_picture(dir: &Path, cluster: &str, height: u32) -> Option<Picture> {
    if !dir.is_dir() {
        return None;
    }
    let mut stems = hex_candidates(cluster);
    for upper in [
        format_hex(cluster, false, 4, true),
        format_hex(cluster, true, 4, true),
        format_hex(cluster, false, 1, true),
        format_hex(cluster, true, 1, true),
    ] {
        if !upper.is_empty() && !stems.contains(&upper) {
            stems.push(upper);
        }
    }
    for stem in stems {
        let Some(safe) = sanitize_hex_stem(&stem) else {
            continue;
        };
        let png_path = dir.join(format!("{safe}.png"));
        if png_path.is_file()
            && let Ok(bytes) = read_file_bounded(&png_path, MAX_EMOJI_ASSET_BYTES)
            && let Some(pic) = decode_png_picture(&bytes, height)
        {
            return Some(pic);
        }
        let svg_path = dir.join(format!("{safe}.svg"));
        if svg_path.is_file()
            && let Ok(bytes) = read_file_bounded(&svg_path, MAX_EMOJI_ASSET_BYTES)
            && let Some(pic) = decode_svg_picture(&bytes, height)
        {
            return Some(pic);
        }
    }
    None
}

fn read_file_bounded(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(limit.saturating_add(1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "emoji asset exceeds size limit",
        ));
    }
    Ok(buf)
}

fn load_cached_cdn_picture(config: &StyleConfig, cluster: &str, height: u32) -> Option<Picture> {
    let cache_root = config.cache_root.as_deref()?;
    let path = cache_file_path(cache_root, config.style, cluster)?;
    if !path.is_file() {
        return None;
    }
    let bytes = read_file_bounded(&path, MAX_EMOJI_ASSET_BYTES).ok()?;
    decode_png_picture(&bytes, height)
}

/// Renders `cluster` locally according to `config` without making network calls.
/// Returns `(picture, needs_cdn_fetch)`.
fn render_local(config: &StyleConfig, cluster: &str, height: u32) -> (Option<Picture>, bool) {
    match config.style {
        EmojiStyle::System => (system_emoji().render(cluster, height), false),
        EmojiStyle::Apple if cfg!(target_os = "macos") => {
            (system_emoji().render(cluster, height), false)
        }
        EmojiStyle::Noto => (noto_emoji().render(cluster, height), false),
        EmojiStyle::Monochrome => (
            noto_emoji()
                .render(cluster, height)
                .map(|pic| to_monochrome(&pic)),
            false,
        ),
        EmojiStyle::CustomDir => {
            if let Some(dir) = config.custom_dir.as_deref()
                && let Some(pic) = load_custom_dir_picture(dir, cluster, height)
            {
                return (Some(pic), false);
            }
            (noto_emoji().render(cluster, height), false)
        }
        EmojiStyle::Twemoji | EmojiStyle::OpenMoji | EmojiStyle::Apple | EmojiStyle::Facebook => {
            if let Some(pic) = load_cached_cdn_picture(config, cluster, height) {
                return (Some(pic), false);
            }
            let fallback = noto_emoji().render(cluster, height);
            let want_cdn = !synchronous() && config.style.uses_cdn();
            (fallback, want_cdn)
        }
    }
}

fn cdn_misses() -> &'static Mutex<HashSet<(EmojiStyle, String)>> {
    static MISSES: OnceLock<Mutex<HashSet<(EmojiStyle, String)>>> = OnceLock::new();
    MISSES.get_or_init(|| Mutex::new(HashSet::new()))
}

fn fetch_cdn_picture(config: &StyleConfig, cluster: &str, height: u32) -> Option<Picture> {
    let key = (config.style, cluster.to_owned());
    if cdn_misses()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&key)
    {
        return None;
    }

    let urls = cdn_urls_for(config.style, cluster);
    if urls.is_empty() {
        return None;
    }

    let agent = crate::proxy::agent();
    let mut saw_404 = false;
    for url in urls {
        let call = agent
            .get(&url)
            .header("User-Agent", "Mozilla/5.0 (compatible; WhatZapDesktop/1.0)")
            .config()
            .timeout_global(Some(CDN_TIMEOUT))
            .build()
            .call();
        match call {
            Ok(mut response) => {
                let mut bytes = Vec::new();
                let read = response
                    .body_mut()
                    .as_reader()
                    .take(MAX_EMOJI_ASSET_BYTES.saturating_add(1) as u64)
                    .read_to_end(&mut bytes);
                if read.is_ok()
                    && bytes.len() <= MAX_EMOJI_ASSET_BYTES
                    && let Some(picture) = decode_png_picture(&bytes, height)
                {
                    if let Some(root) = config.cache_root.as_deref()
                        && let Some(path) = cache_file_path(root, config.style, cluster)
                    {
                        let _ = fastframe_file::write(&path, &bytes);
                    }
                    return Some(picture);
                }
            }
            Err(ureq::Error::StatusCode(404)) => {
                saw_404 = true;
            }
            Err(_) => {
                // Transient/offline error: keep Noto fallback without permanently blacklisting.
                return None;
            }
        }
    }

    if saw_404 {
        cdn_misses()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key);
    }
    None
}

/// Pictures uploaded to one egui context, and those on their way.
#[derive(Clone, Default)]
struct Cache(Arc<Mutex<Textures>>);

#[derive(Default)]
struct Textures {
    generation: u64,
    /// Incremented whenever `ready` is inserted or replaced (e.g. CDN upgrade).
    version: u64,
    /// A texture per cluster, or `None` when no font draws it.
    ready: HashMap<String, Option<TextureHandle>>,
    /// Clusters queued to the local worker.
    pending: HashSet<String>,
    /// Clusters queued to the CDN fetcher.
    cdn_pending: HashSet<String>,
    /// Pictures finished by background workers, tagged with the style generation.
    arrived: Vec<(u64, String, Option<Picture>)>,
}

impl Textures {
    fn sync_generation(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.version = self.version.wrapping_add(1);
            self.ready.clear();
            self.pending.clear();
            self.cdn_pending.clear();
            self.arrived.clear();
        }
    }
}

impl Cache {
    fn of(ctx: &egui::Context) -> Self {
        ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<Cache>(egui::Id::unique("zapfast-emoji-textures"))
                .clone()
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Textures> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

struct LocalJob {
    generation: u64,
    config: StyleConfig,
    cluster: String,
    ctx: egui::Context,
    cache: Cache,
}

struct CdnJob {
    generation: u64,
    config: StyleConfig,
    cluster: String,
    ctx: egui::Context,
    cache: Cache,
}

fn local_worker() -> Option<&'static Mutex<mpsc::Sender<LocalJob>>> {
    static WORKER: OnceLock<Option<Mutex<mpsc::Sender<LocalJob>>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<LocalJob>();
            std::thread::Builder::new()
                .name("emoji-pictures".into())
                .spawn(move || {
                    while let Ok(job) = receiver.recv() {
                        if job.generation != style_generation() {
                            continue;
                        }
                        let (picture, needs_cdn) =
                            render_local(&job.config, &job.cluster, TEXTURE_HEIGHT);
                        {
                            let mut guard = job.cache.lock();
                            if guard.generation == job.generation {
                                guard
                                    .arrived
                                    .push((job.generation, job.cluster.clone(), picture));
                            }
                        }
                        job.ctx.request_repaint();
                        if needs_cdn {
                            queue_cdn(job.generation, job.config, job.cluster, job.ctx, job.cache);
                        }
                    }
                })
                .inspect_err(|error| log::warn!("cannot start the emoji worker: {error}"))
                .ok()?;
            Some(Mutex::new(sender))
        })
        .as_ref()
}

fn cdn_worker() -> Option<&'static Mutex<mpsc::Sender<CdnJob>>> {
    static CDN_WORKER: OnceLock<Option<Mutex<mpsc::Sender<CdnJob>>>> = OnceLock::new();
    CDN_WORKER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<CdnJob>();
            std::thread::Builder::new()
                .name("emoji-cdn-fetch".into())
                .spawn(move || {
                    while let Ok(job) = receiver.recv() {
                        if job.generation != style_generation() {
                            continue;
                        }
                        if let Some(picture) =
                            fetch_cdn_picture(&job.config, &job.cluster, TEXTURE_HEIGHT)
                        {
                            let mut guard = job.cache.lock();
                            if guard.generation == job.generation {
                                guard.cdn_pending.remove(&job.cluster);
                                guard
                                    .arrived
                                    .push((job.generation, job.cluster, Some(picture)));
                                drop(guard);
                                job.ctx.request_repaint();
                            }
                        } else {
                            let mut guard = job.cache.lock();
                            guard.cdn_pending.remove(&job.cluster);
                        }
                    }
                })
                .inspect_err(|error| log::warn!("cannot start the emoji CDN worker: {error}"))
                .ok()?;
            Some(Mutex::new(sender))
        })
        .as_ref()
}

fn queue_cdn(
    generation: u64,
    config: StyleConfig,
    cluster: String,
    ctx: egui::Context,
    cache: Cache,
) {
    if synchronous() {
        return;
    }
    let key = (config.style, cluster.clone());
    if cdn_misses()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&key)
    {
        return;
    }
    {
        let mut guard = cache.lock();
        if guard.generation != generation || !guard.cdn_pending.insert(cluster.clone()) {
            return;
        }
    }
    if let Some(worker) = cdn_worker() {
        let _ = worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(CdnJob {
                generation,
                config,
                cluster,
                ctx,
                cache,
            });
    }
}

fn upload(
    ctx: &egui::Context,
    generation: u64,
    cluster: &str,
    picture: Option<Picture>,
) -> Option<TextureHandle> {
    let picture = picture?;
    let image = ColorImage::from_rgba_premultiplied(picture.size, &picture.rgba);
    Some(ctx.load_texture(
        format!("emoji-{generation}-{cluster}"),
        image,
        TextureOptions::LINEAR,
    ))
}

fn drain_arrived(ctx: &egui::Context, textures: &mut Textures, generation: u64) {
    textures.sync_generation(generation);
    let arrived = std::mem::take(&mut textures.arrived);
    for (entry_gen, cluster, picture) in arrived {
        if entry_gen != generation {
            continue;
        }
        textures.pending.remove(&cluster);
        let handle = upload(ctx, generation, &cluster, picture);
        textures.ready.insert(cluster, handle);
        textures.version = textures.version.wrapping_add(1);
    }
}

/// The cluster's texture: `Some(Some)` ready, `Some(None)` no font draws
/// it, `None` on its way.
fn texture(ctx: &egui::Context, cluster: &str) -> Option<Option<TextureHandle>> {
    let generation = style_generation();
    let cache = Cache::of(ctx);
    let mut textures = cache.lock();
    drain_arrived(ctx, &mut textures, generation);

    if let Some(known) = textures.ready.get(cluster) {
        return Some(known.clone());
    }
    let config = current_config();
    if synchronous() {
        let (picture, _) = render_local(&config, cluster, TEXTURE_HEIGHT);
        let handle = upload(ctx, generation, cluster, picture);
        textures.ready.insert(cluster.to_owned(), handle.clone());
        textures.version = textures.version.wrapping_add(1);
        return Some(handle);
    }
    queue_local(ctx, &cache, &mut textures, generation, &config, cluster);
    None
}

fn queue_local(
    ctx: &egui::Context,
    cache: &Cache,
    textures: &mut Textures,
    generation: u64,
    config: &StyleConfig,
    cluster: &str,
) {
    if textures.ready.contains_key(cluster) || textures.pending.contains(cluster) {
        return;
    }
    let Some(worker) = local_worker() else {
        textures.ready.insert(cluster.to_owned(), None);
        return;
    };
    let job = LocalJob {
        generation,
        config: config.clone(),
        cluster: cluster.to_owned(),
        ctx: ctx.clone(),
        cache: cache.clone(),
    };
    let sent = worker
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .send(job)
        .is_ok();
    if sent {
        textures.pending.insert(cluster.to_owned());
    } else {
        textures.ready.insert(cluster.to_owned(), None);
    }
}

/// Queues pictures to be drawn off the interface thread before a frame shows
/// them: the first page of a picker as it opens.
pub fn prewarm<'a>(ctx: &egui::Context, clusters: impl IntoIterator<Item = &'a str>) {
    if !available() || synchronous() {
        return;
    }
    let generation = style_generation();
    let config = current_config();
    let cache = Cache::of(ctx);
    let mut textures = cache.lock();
    textures.sync_generation(generation);
    for cluster in clusters {
        queue_local(ctx, &cache, &mut textures, generation, &config, cluster);
    }
}

fn placeholder(ui: &egui::Ui, format: &TextFormat) -> TextFormat {
    let (row_height, width) = ui.fonts_mut(|fonts| {
        let shaped = fonts.layout_no_wrap(
            PLACEHOLDER.to_string(),
            format.font_id.clone(),
            Color32::TRANSPARENT,
        );
        (fonts.row_height(&format.font_id), shaped.size().x)
    });
    let mut hidden = format.clone();
    hidden.color = Color32::TRANSPARENT;
    hidden.underline = Stroke::NONE;
    hidden.strikethrough = Stroke::NONE;
    if width > 0.0 {
        hidden.font_id.size *= row_height * EMOJI_SIDE * current_aspect().min(1.0) / width;
    }
    hidden.line_height = Some(format.line_height.unwrap_or(row_height));
    hidden
}

/// Appends text with placeholders and records their emoji sequences.
pub fn append(
    ui: &egui::Ui,
    job: &mut LayoutJob,
    placements: &mut Vec<String>,
    text: &str,
    format: &TextFormat,
) -> usize {
    let start = job.text.len();
    if !available() {
        job.append(text, 0.0, format.clone());
        return job.text[start..].chars().count();
    }
    let mut hidden = None;
    for piece in pieces(text) {
        match piece {
            Piece::Text(run) => job.append(run, 0.0, format.clone()),
            Piece::Emoji(cluster) => {
                let hidden = hidden.get_or_insert_with(|| placeholder(ui, format));
                job.append(&PLACEHOLDER.to_string(), 0.0, hidden.clone());
                placements.push(cluster.to_owned());
            }
        }
    }
    job.text[start..].chars().count()
}

/// Paints one emoji over `rect`, or its text when no font draws it.
pub fn paint_cluster(ui: &egui::Ui, cluster: &str, rect: Rect) {
    let painter = ui.painter();
    match texture(ui.ctx(), cluster) {
        Some(Some(texture)) => {
            let image_rect = fit(rect, texture.resolution_vec2());
            painter.image(
                texture.id(),
                image_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        Some(None) => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                cluster,
                egui::FontId::proportional(rect.height() * 0.8),
                ui.visuals().text_color(),
            );
        }
        None => {}
    }
}

fn fit(rect: Rect, size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return Rect::from_center_size(rect.center(), Vec2::ZERO);
    }
    let scale = (rect.width() / size.x).min(rect.height() * EMOJI_SIDE / size.y);
    Rect::from_center_size(
        rect.center() + egui::vec2(0.0, rect.height() * 0.02),
        size * scale,
    )
}

/// Builds an editor layout without changing character offsets. Emoji glyphs
/// are transparent and returned for painting over.
pub fn editor_job(
    text: &str,
    format: &egui::TextFormat,
) -> (egui::text::LayoutJob, Vec<(usize, usize, String)>) {
    let mut job = LayoutJob::default();
    let mut clusters = Vec::new();
    if !available() {
        job.append(text, 0.0, format.clone());
        return (job, clusters);
    }
    let mut at = 0usize;
    for piece in pieces(text) {
        match piece {
            Piece::Text(run) => {
                job.append(run, 0.0, format.clone());
                at += run.chars().count();
            }
            Piece::Emoji(cluster) => {
                let mut hidden = format.clone();
                hidden.color = Color32::TRANSPARENT;
                job.append(cluster, 0.0, hidden);
                let length = cluster.chars().count();
                clusters.push((at, length, cluster.to_owned()));
                at += length;
            }
        }
    }
    (job, clusters)
}

/// Paints the emoji over a galley's placeholders.
pub fn paint(ui: &egui::Ui, galley: &egui::Galley, origin: Pos2, placements: &[String]) {
    if placements.is_empty() {
        return;
    }
    for (rect, cluster) in fastframe_emoji::placeholder_rects(galley).zip(placements) {
        paint_cluster(ui, cluster, rect.translate(origin.to_vec2()));
    }
}

/// Runtime-switchable replacement for `fastframe_emoji::EmojiPlugin`.
///
/// Finds emoji clusters in egui text shapes, hides their monochrome font glyphs,
/// paints the active style's textures in their place, and invalidates cached
/// galleys automatically whenever [`STYLE_GEN`] or texture versions advance.
#[derive(Default)]
pub struct StyleEmojiPlugin {
    generation: u64,
    textures_version: u64,
    seen: HashMap<PluginKey, SeenGalley>,
}

type PluginKey = (usize, Option<Color32>);

struct SeenGalley {
    _galley: Arc<Galley>,
    coloured: Option<ColouredGalley>,
}

#[derive(Clone)]
struct ColouredGalley {
    galley: Arc<Galley>,
    pictures: Vec<(TextureId, Rect)>,
    baked: bool,
}

type TextureLookup<'a> = dyn FnMut(&str) -> Option<Option<(TextureId, Vec2)>> + 'a;

impl egui::Plugin for StyleEmojiPlugin {
    fn debug_name(&self) -> &'static str {
        "zapfast-style-emoji"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut FullOutput) {
        if !available() {
            return;
        }
        let generation = style_generation();
        let cache = Cache::of(ctx);
        let version = {
            let mut textures = cache.lock();
            drain_arrived(ctx, &mut textures, generation);
            textures.version
        };
        if self.generation != generation || self.textures_version != version {
            self.generation = generation;
            self.textures_version = version;
            self.seen.clear();
        }
        let mut lookup = |cluster: &str| {
            texture(ctx, cluster)
                .map(|ready| ready.map(|handle| (handle.id(), handle.resolution_vec2())))
        };
        self.colour(&mut output.shapes, &mut lookup);
        let after_version = cache.lock().version;
        self.textures_version = after_version;
        let uploaded = ctx.tex_manager().write().take_delta();
        output.textures_delta.append(uploaded);
    }
}

impl StyleEmojiPlugin {
    fn colour(&mut self, shapes: &mut Vec<ClippedShape>, lookup: &mut TextureLookup<'_>) {
        let mut previous = std::mem::take(&mut self.seen);
        let mut inserts: Vec<(usize, ClippedShape)> = Vec::new();
        for (index, clipped) in shapes.iter_mut().enumerate() {
            for picture in self.visit(&mut clipped.shape, &mut previous, lookup) {
                inserts.push((
                    index,
                    ClippedShape {
                        clip_rect: clipped.clip_rect,
                        shape: picture,
                        transform_after_tessellation: clipped.transform_after_tessellation,
                    },
                ));
            }
        }
        splice_after(shapes, inserts);
    }

    fn visit(
        &mut self,
        shape: &mut Shape,
        previous: &mut HashMap<PluginKey, SeenGalley>,
        lookup: &mut TextureLookup<'_>,
    ) -> Vec<Shape> {
        match shape {
            Shape::Text(text) => self.text(text, previous, lookup),
            Shape::Vec(shapes) => {
                let mut inserts = Vec::new();
                for (index, inner) in shapes.iter_mut().enumerate() {
                    for picture in self.visit(inner, previous, lookup) {
                        inserts.push((index, picture));
                    }
                }
                splice_after(shapes, inserts);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn text(
        &mut self,
        text: &mut TextShape,
        previous: &mut HashMap<PluginKey, SeenGalley>,
        lookup: &mut TextureLookup<'_>,
    ) -> Vec<Shape> {
        if text.angle != 0.0 || !may_hold_emoji(&text.galley.job.text) {
            return Vec::new();
        }
        let key = (Arc::as_ptr(&text.galley) as usize, text.override_text_color);
        let coloured = if let Some(seen) = previous.remove(&key) {
            let coloured = seen.coloured.clone();
            self.seen.insert(key, seen);
            coloured
        } else {
            let (coloured, settled) = colour_galley(&text.galley, text.override_text_color, lookup);
            if settled {
                self.seen.insert(
                    key,
                    SeenGalley {
                        _galley: text.galley.clone(),
                        coloured: coloured.clone(),
                    },
                );
            }
            coloured
        };
        let Some(coloured) = coloured else {
            return Vec::new();
        };
        text.galley = coloured.galley;
        if coloured.baked {
            text.override_text_color = None;
        }
        let tint = Color32::WHITE.gamma_multiply(text.opacity_factor);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        coloured
            .pictures
            .iter()
            .map(|(id, rect)| Shape::image(*id, rect.translate(text.pos.to_vec2()), uv, tint))
            .collect()
    }
}

fn splice_after<T>(shapes: &mut Vec<T>, inserts: Vec<(usize, T)>) {
    if inserts.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(shapes.len() + inserts.len());
    let mut inserts = inserts.into_iter().peekable();
    for (index, shape) in std::mem::take(shapes).into_iter().enumerate() {
        out.push(shape);
        while let Some((_, picture)) = inserts.next_if(|(at, _)| *at == index) {
            out.push(picture);
        }
    }
    *shapes = out;
}

fn may_hold_emoji(text: &str) -> bool {
    !text.is_ascii() && text.chars().any(|c| u32::from(c) >= 0xA9)
}

fn colour_galley(
    galley: &Arc<Galley>,
    override_color: Option<Color32>,
    lookup: &mut TextureLookup<'_>,
) -> (Option<ColouredGalley>, bool) {
    let text = &galley.job.text;
    let clusters: Vec<(Range<usize>, &str)> = {
        let mut at = 0;
        let mut found = Vec::new();
        for piece in pieces(text) {
            let (Piece::Text(run) | Piece::Emoji(run)) = piece;
            if matches!(piece, Piece::Emoji(_)) {
                found.push((at..at + run.len(), run));
            }
            at += run.len();
        }
        found
    };
    if clusters.is_empty() {
        return (None, true);
    }
    let Some(glyphs) = pair_glyphs(galley) else {
        return (None, true);
    };

    let mut settled = true;
    let mut pictures = Vec::new();
    let mut hide: Vec<(usize, usize)> = Vec::new();
    for (range, cluster) in clusters {
        let mine: Vec<&(usize, usize, usize)> = glyphs
            .iter()
            .filter(|(_, _, byte)| range.contains(byte))
            .collect();
        let Some(&&(row, first, _)) = mine.first() else {
            continue;
        };
        let first_glyph = &galley.rows[row].row.glyphs[first];
        if !cluster.starts_with(first_glyph.chr) {
            return (None, true);
        }
        let visible: Vec<(usize, usize)> = mine
            .iter()
            .map(|&&(row, glyph, _)| (row, glyph))
            .filter(|&(row, glyph)| !galley.rows[row].row.glyphs[glyph].uv_rect.is_nothing())
            .collect();
        if visible.is_empty()
            || visible
                .iter()
                .all(|&(row, glyph)| glyph_hidden(galley, row, glyph))
        {
            continue;
        }
        let Some(rect) = cluster_rect(galley, &mine) else {
            continue;
        };
        match lookup(cluster) {
            Some(Some((id, size))) => {
                pictures.push((id, fit(rect, size)));
                for &(row, glyph) in &visible {
                    let first_vertex = galley.rows[row].row.glyphs[glyph].first_vertex as usize;
                    hide.push((row, first_vertex));
                }
            }
            Some(None) => {}
            None => settled = false,
        }
    }
    if pictures.is_empty() {
        return (None, settled);
    }

    let mut copy = (**galley).clone();
    let baked = override_color.is_some();
    for (index, placed) in copy.rows.iter_mut().enumerate() {
        let hides_here = hide.iter().any(|&(row, _)| row == index);
        if !hides_here && !baked {
            continue;
        }
        let row = Arc::make_mut(&mut placed.row);
        if let Some(color) = override_color {
            let range = row.visuals.glyph_vertex_range.clone();
            for vertex in &mut row.visuals.mesh.vertices[range] {
                vertex.color = color;
            }
        }
        for &(_, first) in hide.iter().filter(|&&(row, _)| row == index) {
            for vertex in row.visuals.mesh.vertices.iter_mut().skip(first).take(4) {
                vertex.color = Color32::TRANSPARENT;
            }
        }
    }
    (
        Some(ColouredGalley {
            galley: Arc::new(copy),
            pictures,
            baked,
        }),
        settled,
    )
}

fn pair_glyphs(galley: &Galley) -> Option<Vec<(usize, usize, usize)>> {
    let mut order: Vec<(usize, usize)> = Vec::new();
    for (row, placed) in galley.rows.iter().enumerate() {
        let mut glyphs: Vec<usize> = (0..placed.row.glyphs.len()).collect();
        glyphs.sort_by_key(|&glyph| placed.row.glyphs[glyph].first_vertex);
        order.extend(glyphs.into_iter().map(|glyph| (row, glyph)));
    }
    if galley.elided {
        order.pop();
    }
    let characters: Vec<usize> = galley
        .job
        .text
        .char_indices()
        .filter(|&(_, c)| c != '\n')
        .map(|(byte, _)| byte)
        .collect();
    if order.len() > characters.len() {
        return None;
    }
    Some(
        order
            .into_iter()
            .zip(characters)
            .map(|((row, glyph), byte)| (row, glyph, byte))
            .collect(),
    )
}

fn glyph_hidden(galley: &Galley, row: usize, glyph: usize) -> bool {
    let row = &galley.rows[row].row;
    let first = row.glyphs[glyph].first_vertex as usize;
    row.visuals
        .mesh
        .vertices
        .iter()
        .skip(first)
        .take(4)
        .all(|vertex| vertex.color.a() == 0)
}

fn cluster_rect(galley: &Galley, glyphs: &[&(usize, usize, usize)]) -> Option<Rect> {
    let row = glyphs.first()?.0;
    let placed = &galley.rows[row];
    glyphs
        .iter()
        .filter(|(at, _, _)| *at == row)
        .map(|&&(_, glyph, _)| {
            let glyph = &placed.row.glyphs[glyph];
            Rect::from_min_max(
                Pos2::new(glyph.pos.x, 0.0),
                Pos2::new(glyph.pos.x + glyph.advance_width, placed.row.size.y),
            )
        })
        .reduce(|a, b| a.union(b))
        .map(|rect| rect.translate(placed.pos.to_vec2()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that mutate global `STYLE_CONFIG` and restores `System` on drop.
    struct StyleGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl StyleGuard {
        fn acquire() -> Self {
            static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
            let lock = LOCK
                .get_or_init(|| Mutex::new(()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            Self { _lock: lock }
        }
    }

    impl Drop for StyleGuard {
        fn drop(&mut self) {
            set_style(EmojiStyle::System, None, None);
        }
    }

    /// The bundled font alone, as a Mac or Windows machine falls back to it.
    fn bundled() -> fastframe_emoji::Emoji {
        fastframe_emoji::EmojiSetup::default()
            .system(false)
            .bundled(BUNDLED)
            .load()
    }

    #[test]
    fn the_bundled_font_renders_colour_emoji() {
        let picture = bundled().render("\u{1F600}", 72).expect("grinning face");
        assert_eq!(picture.size[1], 72);
        assert!(picture.has_colour());
    }

    #[test]
    fn the_bundled_font_joins_sequences() {
        let emoji = bundled();
        for sequence in ["🇩🇪", "👍🏽", "👨‍👩‍👧", "#️⃣", "🏳️‍🌈"]
        {
            let joined = emoji.render(sequence, 72).expect("a picture");
            let first: String = sequence.chars().take(1).collect();
            assert_ne!(
                Some(joined),
                emoji.render(&first, 72),
                "{sequence} fell back to its first part"
            );
        }
    }

    /// Every emoji a picker offers has the bundled font's own picture: not
    /// nothing, and not the first part of a sequence the font can't join.
    #[test]
    fn the_bundled_font_draws_every_offered_emoji() {
        let emoji = bundled();
        let mut missing = Vec::new();
        for offered in catalogue() {
            let text = offered.as_str();
            let picture = emoji.render(text, 16);
            let parts = text.chars().filter(|c| *c != '\u{FE0F}').count();
            let first: String = text.chars().take(1).collect();
            if picture.is_none() || (parts > 1 && picture == emoji.render(&first, 16)) {
                missing.push(format!("{text} {}", offered.name()));
            }
        }
        assert!(missing.is_empty(), "the bundled font lacks {missing:?}");
    }

    #[test]
    fn the_newest_emoji_are_offered() {
        let newest = lookup("\u{1FAEB}").expect("an Emoji 18.0 face is offered");
        assert_eq!(newest.emoji_version(), BUNDLED_VERSION);
        assert!(lookup("not an emoji").is_none());
    }

    #[test]
    fn placeholders_line_up_with_placements() {
        let mut job = LayoutJob::default();
        let mut placements = Vec::new();
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            append(
                ui,
                &mut job,
                &mut placements,
                "a 😀 b",
                &TextFormat::default(),
            );
        });
        output.textures_delta.clear();
        assert!(available(), "the bundled font is always there");
        assert_eq!(placements, vec!["😀".to_owned()]);
        assert_eq!(job.text.matches(PLACEHOLDER).count(), 1);
    }

    #[test]
    fn an_editor_job_keeps_the_text_and_places_the_emoji() {
        let format =
            egui::TextFormat::simple(egui::FontId::proportional(14.0), egui::Color32::WHITE);
        let text = "hi 😊 and 👍🏽!";
        let (job, clusters) = editor_job(text, &format);
        assert_eq!(job.text, text, "the galley must mirror the buffer");
        assert_eq!(clusters.len(), 2);
        for (start, length, cluster) in &clusters {
            assert_eq!(
                text.chars().skip(*start).take(*length).collect::<String>(),
                *cluster
            );
        }
    }

    #[test]
    fn emoji_only_messages_are_counted() {
        assert_eq!(only_emoji("😂"), Some(1));
        assert_eq!(only_emoji("😂 🙏"), Some(2));
        assert_eq!(only_emoji("ok 😂"), None);
    }

    #[test]
    fn emoji_style_metadata_and_serde_roundtrip() {
        assert_eq!(EmojiStyle::default(), EmojiStyle::System);
        assert_eq!(EmojiStyle::all().len(), 8);
        for &style in EmojiStyle::all() {
            assert!(!style.label().is_empty());
            let json = serde_json::to_string(&style).expect("serialize");
            let parsed: EmojiStyle = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(parsed, style);
        }
        assert_eq!(EmojiStyle::System.cache_subdir(), None);
        assert_eq!(EmojiStyle::Noto.cache_subdir(), None);
        assert_eq!(EmojiStyle::Monochrome.cache_subdir(), None);
        assert_eq!(EmojiStyle::CustomDir.cache_subdir(), None);
        assert_eq!(EmojiStyle::Twemoji.cache_subdir(), Some("twemoji"));
        assert_eq!(EmojiStyle::OpenMoji.cache_subdir(), Some("openmoji"));
        assert_eq!(EmojiStyle::Apple.cache_subdir(), Some("apple"));
        assert_eq!(EmojiStyle::Facebook.cache_subdir(), Some("facebook"));
    }

    #[test]
    fn hex_sequence_encoding_handles_fe0f_zwj_and_keycaps() {
        assert_eq!(hex_sequence("😀", false), "1f600");
        assert_eq!(hex_sequence("😀", true), "1f600");
        assert_eq!(hex_sequence("❤️", false), "2764-fe0f");
        assert_eq!(hex_sequence("❤️", true), "2764");
        assert_eq!(hex_sequence("🏳️‍🌈", false), "1f3f3-fe0f-200d-1f308");
        assert_eq!(hex_sequence("🏳️‍🌈", true), "1f3f3-200d-1f308");

        let keycap_candidates = hex_candidates("#️⃣");
        assert!(keycap_candidates.contains(&"0023-fe0f-20e3".to_owned()));
        assert!(keycap_candidates.contains(&"0023-20e3".to_owned()));
        assert!(keycap_candidates.contains(&"23-fe0f-20e3".to_owned()));
        assert!(keycap_candidates.contains(&"23-20e3".to_owned()));
    }

    #[test]
    fn monochrome_conversion_removes_colour_and_preserves_alpha() {
        let colour = bundled().render("😀", 72).expect("bundled grinning face");
        assert!(colour.has_colour());
        let mono = to_monochrome(&colour);
        assert_eq!(mono.size, colour.size);
        assert!(!mono.has_colour(), "monochrome pixels must be grayscale");
        assert!((mono.coverage() - colour.coverage()).abs() < 1e-6);
        for (src, dst) in colour
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(mono.rgba.as_chunks::<4>().0.iter())
        {
            assert_eq!(dst[3], src[3], "alpha must be preserved");
            assert_eq!(dst[0], dst[1]);
            assert_eq!(dst[1], dst[2]);
            assert!(dst[0] <= dst[3], "output must remain premultiplied");
        }
    }

    #[test]
    fn custom_dir_loads_png_and_svg_and_falls_back_to_noto() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Write a distinctive 16x16 bright magenta PNG for U+1F600 (😀).
        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 255, 255]));
        let png_path = dir.path().join("1f600.png");
        img.save(&png_path).expect("save png");

        // Write a distinctive SVG for U+2764 (❤️ stripped of fe0f -> 2764.svg).
        let svg_path = dir.path().join("2764.svg");
        std::fs::write(
            &svg_path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="#00ff88"/></svg>"##,
        )
        .expect("save svg");

        let cfg = StyleConfig {
            style: EmojiStyle::CustomDir,
            custom_dir: Some(dir.path().to_path_buf()),
            cache_root: None,
        };

        let (png_pic, needs_cdn) = render_local(&cfg, "😀", 72);
        assert!(!needs_cdn);
        let png_pic = png_pic.expect("custom png");
        assert_eq!(png_pic.size, [16, 16]);
        assert_eq!(&png_pic.rgba[..4], &[255, 0, 255, 255]);

        let (svg_pic, _) = render_local(&cfg, "❤️", 72);
        let svg_pic = svg_pic.expect("custom svg");
        assert_eq!(svg_pic.size, [72, 72]);
        assert_eq!(&svg_pic.rgba[..4], &[0, 255, 136, 255]);

        // Unmatched cluster falls back smoothly to bundled Noto.
        let (fallback, _) = render_local(&cfg, "🚀", 72);
        assert_eq!(fallback, noto_emoji().render("🚀", 72));
    }

    #[test]
    fn style_switch_invalidates_plugin_and_clear_style_cache_deletes_files() {
        let _guard = StyleGuard::acquire();
        let cache = tempfile::tempdir().expect("tempdir");

        // Seed a cached file under emoji-styles/twemoji/1f600.png.
        let twemoji_dir = cache.path().join("emoji-styles").join("twemoji");
        std::fs::create_dir_all(&twemoji_dir).unwrap();
        let cached_png = twemoji_dir.join("1f600.png");
        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([10, 200, 250, 255]));
        img.save(&cached_png).unwrap();

        let ctx = egui::Context::default();
        ctx.add_plugin(plugin());

        let gen1 = style_generation();
        set_style(EmojiStyle::Noto, None, Some(cache.path().to_path_buf()));
        assert_eq!(current_style(), EmojiStyle::Noto);
        assert!(style_generation() > gen1);

        let mut out1 = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("hello 😀");
        });
        let tex_count_1 = out1.textures_delta.set.len();
        out1.textures_delta.clear();
        assert!(tex_count_1 > 0);

        let gen2 = style_generation();
        set_style(
            EmojiStyle::Monochrome,
            None,
            Some(cache.path().to_path_buf()),
        );
        assert_eq!(current_style(), EmojiStyle::Monochrome);
        assert!(style_generation() > gen2);

        // Next frame must upload fresh textures after style switch.
        let mut out2 = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("hello 😀");
        });
        let uploaded_after_switch = out2
            .textures_delta
            .set
            .values()
            .flatten()
            .any(|delta| delta.image.height() == TEXTURE_HEIGHT as usize);
        out2.textures_delta.clear();
        assert!(
            uploaded_after_switch,
            "switching style must re-upload emoji texture on next frame"
        );

        // Verify Twemoji reads the seeded cached PNG synchronously in test mode.
        let twemoji_cfg = StyleConfig {
            style: EmojiStyle::Twemoji,
            custom_dir: None,
            cache_root: Some(cache.path().to_path_buf()),
        };
        let (cached_pic, want_cdn) = render_local(&twemoji_cfg, "😀", 72);
        assert!(!want_cdn);
        let cached_pic = cached_pic.expect("cached twemoji png");
        assert_eq!(&cached_pic.rgba[..4], &[10, 200, 250, 255]);

        let removed = clear_style_cache(cache.path()).expect("clear cache");
        assert_eq!(removed, 1);
        assert!(!cached_png.exists());

        // After clearing cache, Twemoji falls back cleanly to bundled Noto.
        let (after_clear, _) = render_local(&twemoji_cfg, "😀", 72);
        assert_eq!(after_clear, noto_emoji().render("😀", 72));
    }
}
