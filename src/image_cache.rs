//! Releases egui's per-URI image caches for images that leave the screen.
//!
//! egui caches the bytes, the decoded pixels, and the GPU texture of every URI
//! it has loaded. It only ever evicts the textures of `.svg` files, so left
//! alone a session that scrolls through photos holds every one of them for
//! good. Each draw site registers its URI here, and [`sweep`] forgets the ones
//! drawn longest ago once the images off screen hold more than a byte budget.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::task::Poll;

/// Maximum pixel side for any static raster texture uploaded to OpenGL.
/// Caps VRAM/RAM usage for multi-megapixel photos while staying well under
/// every desktop GPU's `GL_MAX_TEXTURE_SIZE`.
const MAX_TEXTURE_SIDE: usize = 2048;

/// Decodes static raster image bytes and downscales when either side exceeds
/// `max_side`, preventing OpenGL `max_texture_side` panics and multi-hundred-MB
/// uncompressed texture uploads for large photos.
pub(crate) fn decode_bounded_image_bytes(
    bytes: &[u8],
    max_side: u32,
) -> Result<egui::ColorImage, String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    let mut limits = image::Limits::no_limits();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| error.to_string())?;
    let bound = max_side.max(1);
    let bounded = if decoded.width() > bound || decoded.height() > bound {
        decoded.thumbnail(bound, bound)
    } else {
        decoded
    };
    let rgba = bounded.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

fn uri_extension_is(uri: &str, ext: &str) -> bool {
    let without_query = uri.split('?').next().unwrap_or(uri);
    std::path::Path::new(without_query)
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(ext))
}

type DecodedEntry = Poll<Result<Arc<egui::ColorImage>, String>>;

/// Static raster [`egui::load::ImageLoader`] that bounds decoded dimensions to
/// the GPU's `max_texture_side` (and at most [`MAX_TEXTURE_SIDE`]). Installed
/// after `egui_extras::install_image_loaders` so it runs before
/// `ImageCrateLoader` while deferring SVGs, GIFs, and animated WebPs to their
/// dedicated loaders.
#[derive(Default)]
struct BoundedImageLoader {
    cache: Arc<Mutex<HashMap<String, DecodedEntry>>>,
}

impl BoundedImageLoader {
    const ID: &'static str = "zapfast::image_cache::BoundedImageLoader";
}

impl egui::load::ImageLoader for BoundedImageLoader {
    fn id(&self) -> &str {
        Self::ID
    }

    fn load(
        &self,
        ctx: &egui::Context,
        uri: &str,
        _size_hint: egui::load::SizeHint,
    ) -> egui::load::ImageLoadResult {
        use egui::load::{BytesPoll, ImagePoll, LoadError};

        if uri.contains('#') || uri_extension_is(uri, "svg") || uri_extension_is(uri, "gif") {
            return Err(LoadError::NotSupported);
        }

        if let Some(entry) = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(uri)
            .cloned()
        {
            return match entry {
                Poll::Ready(Ok(image)) => Ok(ImagePoll::Ready { image }),
                Poll::Ready(Err(err)) => Err(LoadError::Loading(err)),
                Poll::Pending => Ok(ImagePoll::Pending { size: None }),
            };
        }

        match ctx.try_load_bytes(uri) {
            Ok(BytesPoll::Pending { size }) => Ok(ImagePoll::Pending { size }),
            Ok(BytesPoll::Ready { bytes, mime, .. }) => {
                if mime
                    .as_deref()
                    .is_some_and(|value| value.contains("svg") || value.contains("gif"))
                {
                    return Err(LoadError::NotSupported);
                }
                if (mime.as_deref().is_some_and(|value| value.contains("webp"))
                    || uri_extension_is(uri, "webp"))
                    && crate::animation::webp_moves(&bytes)
                {
                    return Err(LoadError::NotSupported);
                }

                let max_side = ctx
                    .input(|input| input.max_texture_side)
                    .clamp(256, MAX_TEXTURE_SIDE) as u32;
                let uri_owned = uri.to_owned();
                {
                    let mut cache = self
                        .cache
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Some(existing) = cache.get(uri).cloned() {
                        return match existing {
                            Poll::Ready(Ok(image)) => Ok(ImagePoll::Ready { image }),
                            Poll::Ready(Err(err)) => Err(LoadError::Loading(err)),
                            Poll::Pending => Ok(ImagePoll::Pending { size: None }),
                        };
                    }
                    cache.insert(uri_owned.clone(), Poll::Pending);
                }

                let ctx_clone = ctx.clone();
                let cache = Arc::clone(&self.cache);
                let _ = std::thread::Builder::new()
                    .name("zapfast-image-decode".into())
                    .spawn(move || {
                        let result = decode_bounded_image_bytes(&bytes, max_side).map(Arc::new);
                        let repaint = {
                            let mut guard = cache
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if let std::collections::hash_map::Entry::Occupied(mut entry) =
                                guard.entry(uri_owned)
                            {
                                *entry.get_mut() = Poll::Ready(result);
                                true
                            } else {
                                false
                            }
                        };
                        if repaint {
                            ctx_clone.request_repaint();
                        }
                    });
                Ok(ImagePoll::Pending { size: None })
            }
            Err(err) => Err(err),
        }
    }

    fn forget(&self, uri: &str) {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(uri);
    }

    fn forget_all(&self) {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    fn byte_size(&self) -> usize {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .map(|entry| match entry {
                Poll::Ready(Ok(image)) => std::mem::size_of_val(image.pixels()),
                Poll::Ready(Err(err)) => err.len(),
                Poll::Pending => 0,
            })
            .sum()
    }

    fn has_pending(&self) -> bool {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .any(Poll::is_pending)
    }
}

/// Installs [`BoundedImageLoader`] so static raster images are always bounded
/// to `max_texture_side` before GPU upload.
pub fn install_bounded_image_loader(ctx: &egui::Context) {
    if !ctx.is_loader_installed(BoundedImageLoader::ID) {
        ctx.add_image_loader(Arc::new(BoundedImageLoader::default()));
    }
}

/// Decoded pixels kept resident, in bytes. Anything the current frame drew is
/// always kept, so this only bounds what has scrolled away. A count would
/// hold a hundred small thumbnails and a hundred full photos alike.
const BUDGET: usize = 48 * 1024 * 1024;

/// What an image counts against [`BUDGET`] until its decoder reports its size
/// ([`sized`]): one still loading, or one decoded by egui_extras' own loaders
/// (GIF, WebP, SVG). 96 such images fill the budget.
const UNSIZED: usize = BUDGET / 96;

struct Entry {
    /// Frame the image was last drawn on.
    frame: u64,
    /// Whether its bytes are registered with egui's byte loader. egui drops
    /// them once the texture is uploaded, so this is what says a later draw
    /// has to register them again.
    registered: bool,
    /// Bytes of decoded pixels, once known.
    bytes: Option<usize>,
}

impl Entry {
    fn new(frame: u64, registered: bool) -> Self {
        Self {
            frame,
            registered,
            bytes: None,
        }
    }

    fn cost(&self) -> usize {
        self.bytes.unwrap_or(UNSIZED)
    }
}

#[derive(Clone, Default)]
struct Registry(Arc<Mutex<HashMap<String, Entry>>>);

fn registry(ctx: &egui::Context) -> Registry {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Registry>(egui::Id::unique("image-cache"))
            .clone()
    })
}

/// Registers `bytes` under `uri`, and marks the image as drawn this frame.
///
/// Re-registers them after [`sweep`] has forgotten the image, or after egui
/// has dropped them once the texture was uploaded.
pub fn include(ctx: &egui::Context, uri: &str, bytes: &[u8]) {
    let frame = ctx.cumulative_frame_nr();
    let registry = registry(ctx);
    let mut entries = registry.0.lock().unwrap_or_else(|p| p.into_inner());
    let fresh = match entries.get_mut(uri) {
        Some(entry) => {
            entry.frame = frame;
            !std::mem::replace(&mut entry.registered, true)
        }
        None => {
            entries.insert(uri.to_owned(), Entry::new(frame, true));
            true
        }
    };
    drop(entries);
    if fresh {
        ctx.include_bytes(uri.to_owned(), bytes.to_vec());
    }
}

/// Marks an image URI as drawn this frame.
pub fn touch(ctx: &egui::Context, uri: &str) {
    let frame = ctx.cumulative_frame_nr();
    let registry = registry(ctx);
    let mut entries = registry.0.lock().unwrap_or_else(|p| p.into_inner());
    match entries.get_mut(uri) {
        Some(entry) => entry.frame = frame,
        None => {
            entries.insert(uri.to_owned(), Entry::new(frame, false));
        }
    }
}

/// Records how many bytes of pixels the image under `uri` decoded to, so
/// [`sweep`] can weigh it. The decoder calls this off the UI thread; an image
/// forgotten while it decoded stays forgotten.
pub fn sized(ctx: &egui::Context, uri: &str, bytes: usize) {
    let registry = registry(ctx);
    let mut entries = registry.0.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) = entries.get_mut(uri) {
        entry.bytes = Some(bytes);
    }
}

/// Forgets one image now rather than once it falls out of the resident
/// window: the info panel frees its thumbnails when it closes. A later draw
/// registers the bytes again. Forgetting a file forgets the copies of it
/// decoded at a smaller size too ([`crate::bounded_image::scaled_uri`]), so a
/// file replaced under the same name is read afresh everywhere.
pub fn forget(ctx: &egui::Context, uri: &str) {
    let scaled: Vec<String> = {
        let registry = registry(ctx);
        let mut entries = registry.0.lock().unwrap_or_else(|p| p.into_inner());
        entries.remove(uri);
        let scaled: Vec<String> = entries
            .keys()
            .filter(|key| crate::bounded_image::file_of(key) == uri && key.as_str() != uri)
            .cloned()
            .collect();
        for key in &scaled {
            entries.remove(key);
        }
        scaled
    };
    ctx.forget_image(uri);
    for key in scaled {
        ctx.forget_image(&key);
    }
}

/// Forgets the images that have not been drawn for the longest, until the
/// rest fit in the budget (48 MiB of decoded pixels).
///
/// Images the current frame drew are never forgotten, so a frame that shows
/// more than the budget holds does not reload them on the next one.
pub fn sweep(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    let stale: Vec<String> = {
        let registry = registry(ctx);
        let mut entries = registry.0.lock().unwrap_or_else(|p| p.into_inner());
        let mut held: usize = entries.values().map(Entry::cost).sum();
        if held <= BUDGET {
            return;
        }
        let mut idle: Vec<(u64, String, usize)> = entries
            .iter()
            .filter(|(_, entry)| entry.frame < frame)
            .map(|(uri, entry)| (entry.frame, uri.clone(), entry.cost()))
            .collect();
        idle.sort_unstable();
        let mut stale = Vec::new();
        for (_, uri, cost) in idle {
            if held <= BUDGET {
                break;
            }
            held -= cost;
            entries.remove(&uri);
            stale.push(uri);
        }
        stale
    };
    for uri in stale {
        ctx.forget_image(&uri);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        ctx
    }

    /// Advances the frame counter the way a repaint would.
    fn frame(ctx: &egui::Context) {
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
    }

    fn registered(ctx: &egui::Context, uri: &str) -> bool {
        ctx.try_load_bytes(uri).is_ok()
    }

    fn uri(index: usize) -> String {
        format!("bytes://test-{index:04}")
    }

    /// How many images of unknown size the budget holds.
    const UNSIZED_RESIDENT: usize = BUDGET / UNSIZED;

    /// Answers in the same frame, so a test can watch a texture being
    /// allocated without waiting on a decoding thread.
    struct ReadyLoader;

    impl egui::load::ImageLoader for ReadyLoader {
        fn id(&self) -> &str {
            "zapfast::image_cache::tests::ReadyLoader"
        }

        fn load(
            &self,
            _ctx: &egui::Context,
            _uri: &str,
            _size_hint: egui::load::SizeHint,
        ) -> egui::load::ImageLoadResult {
            Ok(egui::load::ImagePoll::Ready {
                image: std::sync::Arc::new(egui::ColorImage::example()),
            })
        }

        fn forget(&self, _uri: &str) {}

        fn forget_all(&self) {}

        fn byte_size(&self) -> usize {
            0
        }
    }

    /// Draws `shown` and then sweeps, the way a frame of the app does.
    fn draw(ctx: &egui::Context, shown: &[String]) -> egui::FullOutput {
        ctx.run_ui(egui::RawInput::default(), |ui| {
            for uri in shown {
                ui.add(egui::Image::from_uri(uri.clone()));
            }
            sweep(ui.ctx());
        })
    }

    fn allocated(ctx: &egui::Context) -> usize {
        let manager = ctx.tex_manager();
        manager.read().num_allocated()
    }

    #[test]
    fn a_forgotten_image_is_released_and_registers_again_when_drawn() {
        let ctx = context();
        include(&ctx, &uri(1), b"image bytes");
        assert!(registered(&ctx, &uri(1)));
        forget(&ctx, &uri(1));
        assert!(
            !registered(&ctx, &uri(1)),
            "forgotten at once, not swept later"
        );
        include(&ctx, &uri(1), b"image bytes");
        assert!(registered(&ctx, &uri(1)), "a later draw registers it again");
    }

    #[test]
    fn forgetting_a_file_forgets_its_scaled_copies() {
        let ctx = context();
        let path = std::path::Path::new("/media/photo.jpg");
        let file = crate::util::image_uri(path);
        let scaled = crate::bounded_image::scaled_uri(path, egui::vec2(100.0, 100.0), 1.0);
        let other = crate::bounded_image::scaled_uri(
            std::path::Path::new("/media/other.jpg"),
            egui::vec2(100.0, 100.0),
            1.0,
        );
        include(&ctx, &scaled, b"photo");
        include(&ctx, &other, b"other");
        forget(&ctx, &file);
        assert!(
            !registered(&ctx, &scaled),
            "the scaled copy goes with its file"
        );
        assert!(registered(&ctx, &other), "another file's copy stays");
    }

    #[test]
    fn images_the_current_frame_drew_are_never_released() {
        let ctx = context();
        let total = UNSIZED_RESIDENT + 40;
        for index in 0..total {
            include(&ctx, &uri(index), b"image bytes");
        }
        // A frame that shows more images than the window holds must not drop
        // the ones it is showing right now.
        sweep(&ctx);
        for index in 0..total {
            assert!(registered(&ctx, &uri(index)), "{} was released", uri(index));
        }
    }

    #[test]
    fn images_that_scroll_away_are_released() {
        let ctx = context();
        let total = UNSIZED_RESIDENT + 40;
        for index in 0..total {
            include(&ctx, &uri(index), b"image bytes");
        }
        frame(&ctx);
        sweep(&ctx);
        let kept = (0..total)
            .filter(|index| registered(&ctx, &uri(*index)))
            .count();
        assert_eq!(
            kept, UNSIZED_RESIDENT,
            "the window should hold exactly its budget"
        );
    }

    #[test]
    fn a_released_image_is_registered_again_when_it_comes_back() {
        let ctx = context();
        for index in 0..UNSIZED_RESIDENT + 40 {
            include(&ctx, &uri(index), b"image bytes");
        }
        frame(&ctx);
        sweep(&ctx);
        // The oldest URI lost its bytes. Drawing it again must put them back,
        // because egui has no other way to resolve a `bytes://` image.
        include(&ctx, &uri(0), b"image bytes");
        assert!(registered(&ctx, &uri(0)));
    }

    /// Images are weighed by their pixels: three times as many small ones
    /// as the budget would hold unweighed all stay, and the one full-budget
    /// photo drawn before them is what goes.
    #[test]
    fn the_budget_counts_bytes_not_images() {
        let ctx = context();
        let photo = uri(9_000);
        include(&ctx, &photo, b"photo bytes");
        sized(&ctx, &photo, BUDGET);
        frame(&ctx);
        let thumbnails = UNSIZED_RESIDENT * 3;
        for index in 0..thumbnails {
            include(&ctx, &uri(index), b"image bytes");
            sized(&ctx, &uri(index), 64 * 64 * 4);
        }
        frame(&ctx);
        sweep(&ctx);
        assert!(!registered(&ctx, &photo), "the big photo off screen goes");
        let kept = (0..thumbnails)
            .filter(|index| registered(&ctx, &uri(*index)))
            .count();
        assert_eq!(kept, thumbnails, "small images all fit the budget");
    }

    #[test]
    fn images_that_scroll_away_free_their_texture() {
        let ctx = context();
        ctx.add_image_loader(std::sync::Arc::new(ReadyLoader));
        let uris: Vec<String> = (0..UNSIZED_RESIDENT + 8).map(uri).collect();
        for uri in &uris {
            include(&ctx, uri, b"image bytes");
        }
        let mut showing = draw(&ctx, &uris);
        let shown = allocated(&ctx);
        assert!(
            shown >= uris.len(),
            "a drawn image should own a texture, saw {shown} for {} images",
            uris.len()
        );
        showing.textures_delta.clear();

        // Nothing on screen: the images past the window go, and the frame that
        // released them is the one that tells the painter to delete them.
        let mut empty = draw(&ctx, &[]);
        assert_eq!(
            empty.textures_delta.free.len(),
            8,
            "the swept textures should be freed by the painter"
        );
        assert_eq!(allocated(&ctx), shown - 8);
        empty.textures_delta.clear();
    }

    #[test]
    fn decode_bounded_image_bytes_downscales_oversized_photos() {
        let big = image::RgbImage::from_pixel(3000, 1500, image::Rgb([12, 34, 56]));
        let mut encoded = Vec::new();
        image::DynamicImage::ImageRgb8(big)
            .write_to(&mut Cursor::new(&mut encoded), image::ImageFormat::Jpeg)
            .expect("encode jpeg");

        let decoded = decode_bounded_image_bytes(&encoded, 1024).expect("decode bounded");
        assert!(decoded.width() <= 1024 && decoded.height() <= 1024);
        assert_eq!(decoded.resolution(), [1024, 512]);
    }
}
