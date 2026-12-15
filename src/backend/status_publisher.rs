//! Status media preparation: Standard/HD photo encoding and long video auto-splitting
//! into WhatsApp-compatible H.264/AAC MP4 segments via managed `crate::ffmpeg`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Default segment duration (in seconds) when splitting long status videos.
pub const DEFAULT_SEGMENT_SECS: u32 = 30;
/// Minimum allowed segment duration for production status publishing.
pub const MIN_SEGMENT_SECS: u32 = 15;
/// Maximum allowed segment duration for production status publishing.
pub const MAX_SEGMENT_SECS: u32 = 60;

const STANDARD_IMAGE_MAX_EDGE: u32 = 1280;
const STANDARD_JPEG_QUALITY: u8 = 82;
const HD_IMAGE_FALLBACK_EDGE: u32 = 2048;
const HD_IMAGE_MAX_EDGE: u32 = 4096;
const HD_IMAGE_MAX_BYTES: usize = 5 * 1024 * 1024;
const HD_JPEG_QUALITY: u8 = 95;
const THUMBNAIL_MAX_EDGE: u32 = 320;
const THUMBNAIL_JPEG_QUALITY: u8 = 72;
const MIN_TRAILING_CLIP_SECS: f64 = 0.4;
const DIRECT_VIDEO_HD_MAX_BYTES: u64 = 32 * 1024 * 1024;
const DIRECT_VIDEO_SD_MAX_BYTES: u64 = 16 * 1024 * 1024;
const FFMPEG_SEGMENT_TIMEOUT_SECS: u64 = 180;

/// Encoding and segmentation options for publishing WhatsApp Status media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusMediaOptions {
    pub hd: bool,
    pub segment_secs: u32,
}

impl Default for StatusMediaOptions {
    fn default() -> Self {
        Self {
            hd: true,
            segment_secs: DEFAULT_SEGMENT_SECS,
        }
    }
}

/// Prepared JPEG payload and thumbnail for an image Status update.
#[derive(Clone, Debug)]
pub struct PreparedStatusImage {
    pub jpeg_bytes: Vec<u8>,
    pub thumbnail: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// One WhatsApp-ready MP4 segment prepared for a video Status update.
#[derive(Clone, Debug)]
pub struct PreparedStatusVideoClip {
    pub path: PathBuf,
    pub thumbnail: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub seconds: u32,
}

/// Returns true when `path` has a recognized video file extension.
pub fn is_video_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4"
            | "m4v"
            | "mov"
            | "mkv"
            | "webm"
            | "avi"
            | "3gp"
            | "3gpp"
            | "flv"
            | "wmv"
            | "ts"
            | "mts"
            | "mpeg"
            | "mpg"
            | "ogv"
    )
}

/// Normalizes a requested segment length into `15..=60` (defaulting `0` to `30`).
fn normalize_segment_secs(segment_secs: u32) -> u32 {
    if segment_secs == 0 {
        DEFAULT_SEGMENT_SECS
    } else {
        segment_secs.clamp(MIN_SEGMENT_SECS, MAX_SEGMENT_SECS)
    }
}

fn encode_jpeg(image: &image::DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
    encoder
        .encode_image(&image.to_rgb8())
        .map_err(|error| format!("Failed to encode JPEG: {error}"))?;
    Ok(bytes)
}

fn resize_long_edge(image: &image::DynamicImage, max_edge: u32) -> image::DynamicImage {
    if image.width().max(image.height()) <= max_edge {
        image.clone()
    } else {
        image.resize(max_edge, max_edge, image::imageops::FilterType::Lanczos3)
    }
}

fn build_thumbnail_jpeg(image: &image::DynamicImage) -> Result<Vec<u8>, String> {
    let thumb = if image.width() > THUMBNAIL_MAX_EDGE || image.height() > THUMBNAIL_MAX_EDGE {
        image.thumbnail(THUMBNAIL_MAX_EDGE, THUMBNAIL_MAX_EDGE)
    } else {
        image.clone()
    };
    encode_jpeg(&thumb, THUMBNAIL_JPEG_QUALITY)
}

/// Prepares an image file for WhatsApp Status publishing.
///
/// - Standard (`hd == false`): caps long edge to 1280px, JPEG quality 82.
/// - HD (`hd == true`): keeps up to 4096px when encoded size is `<= 5 MiB`, otherwise
///   falls back to 2048px, JPEG quality 95.
/// - Always generates a `<= 320px` JPEG thumbnail (quality 72) and exact `(width, height)`.
pub fn prepare_status_image(path: &Path, hd: bool) -> Result<PreparedStatusImage, String> {
    use image::ImageDecoder;

    let reader = image::ImageReader::open(path)
        .map_err(|error| format!("Could not open status image: {error}"))?
        .with_guessed_format()
        .map_err(|error| format!("Could not detect status image format: {error}"))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|error| format!("Could not decode status image: {error}"))?;
    let orientation = decoder.orientation().ok();
    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|error| format!("Could not read status image pixels: {error}"))?;
    if let Some(orientation) = orientation {
        decoded.apply_orientation(orientation);
    }
    if decoded.width() == 0 || decoded.height() == 0 {
        return Err("Status image has zero dimensions.".to_owned());
    }

    let (final_img, jpeg_bytes) = if !hd {
        let resized = resize_long_edge(&decoded, STANDARD_IMAGE_MAX_EDGE);
        let bytes = encode_jpeg(&resized, STANDARD_JPEG_QUALITY)?;
        (resized, bytes)
    } else {
        let high_res = resize_long_edge(&decoded, HD_IMAGE_MAX_EDGE);
        let high_bytes = encode_jpeg(&high_res, HD_JPEG_QUALITY)?;
        if high_bytes.len() <= HD_IMAGE_MAX_BYTES {
            (high_res, high_bytes)
        } else {
            let fallback = resize_long_edge(&decoded, HD_IMAGE_FALLBACK_EDGE);
            let mut fallback_bytes = encode_jpeg(&fallback, HD_JPEG_QUALITY)?;
            if fallback_bytes.len() > HD_IMAGE_MAX_BYTES {
                fallback_bytes = encode_jpeg(&fallback, 88)?;
            }
            (fallback, fallback_bytes)
        }
    };

    let thumbnail = build_thumbnail_jpeg(&final_img)?;
    let (width, height) = (final_img.width(), final_img.height());
    Ok(PreparedStatusImage {
        jpeg_bytes,
        thumbnail,
        width,
        height,
    })
}

/// Encodes and splits `source` into one or more WhatsApp Status MP4 clips (`part_000.mp4`,
/// `part_001.mp4`, ...) inside `work_dir` using managed `crate::ffmpeg`.
///
/// `options.segment_secs` is clamped to `15..=60` (with `0` defaulting to `30`).
pub fn prepare_status_video_segments(
    source: &Path,
    options: StatusMediaOptions,
    work_dir: &Path,
) -> Result<Vec<PreparedStatusVideoClip>, String> {
    let segment_secs = normalize_segment_secs(options.segment_secs);
    prepare_status_video_segments_with_secs(source, options.hd, segment_secs, work_dir)
}

fn mp4_duration_secs(path: &Path) -> Option<f64> {
    let file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size == 0 {
        return None;
    }
    let mp4 = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size).ok()?;
    Some(mp4.duration().as_secs_f64())
}

fn clear_stale_segments(work_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(work_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.starts_with("part_")
            && name.ends_with(".mp4")
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn collect_segment_files(work_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(work_dir)
        .map_err(|error| format!("Could not read status work directory: {error}"))?;
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("part_") && name.ends_with(".mp4"))
        })
        .collect();
    paths.sort();
    Ok(paths)
}

fn mp4_h264_duration_secs(path: &Path) -> Option<f64> {
    let file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    if size == 0 {
        return None;
    }
    let mp4 = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), size).ok()?;
    let has_h264 = mp4
        .tracks()
        .values()
        .any(|track| track.media_type().ok() == Some(mp4::MediaType::H264));
    has_h264.then(|| mp4.duration().as_secs_f64())
}

fn try_prepare_direct_mp4_segment(
    source: &Path,
    file_len: u64,
    hd: bool,
    segment_secs: u32,
    work_dir: &Path,
) -> Result<Option<PreparedStatusVideoClip>, String> {
    let max_bytes = if hd {
        DIRECT_VIDEO_HD_MAX_BYTES
    } else {
        DIRECT_VIDEO_SD_MAX_BYTES
    };
    if file_len > max_bytes {
        return Ok(None);
    }
    let Some(ext) = source.extension().and_then(|e| e.to_str()) else {
        return Ok(None);
    };
    if !matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "m4v") {
        return Ok(None);
    }
    let Some(duration) = mp4_h264_duration_secs(source) else {
        return Ok(None);
    };
    if duration <= 0.0 || duration > segment_secs as f64 + 0.5 {
        return Ok(None);
    }
    let Some(poster) = crate::animation::poster_file(source) else {
        return Ok(None);
    };
    let part_path = work_dir.join("part_000.mp4");
    std::fs::copy(source, &part_path)
        .map_err(|error| format!("Could not stage status MP4 clip: {error}"))?;
    let thumbnail = match poster.picture {
        Some(rgb) => build_thumbnail_jpeg(&image::DynamicImage::ImageRgb8(rgb))?,
        None => Vec::new(),
    };
    let seconds = if poster.seconds > 0 {
        poster.seconds
    } else {
        duration.round().max(1.0) as u32
    };
    Ok(Some(PreparedStatusVideoClip {
        path: part_path,
        thumbnail,
        width: poster.width,
        height: poster.height,
        seconds,
    }))
}

fn prepare_status_video_segments_with_secs(
    source: &Path,
    hd: bool,
    segment_secs: u32,
    work_dir: &Path,
) -> Result<Vec<PreparedStatusVideoClip>, String> {
    let meta = std::fs::metadata(source)
        .map_err(|error| format!("Could not inspect source status video: {error}"))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err("Source status video is missing or empty.".to_owned());
    }

    std::fs::create_dir_all(work_dir)
        .map_err(|error| format!("Could not create status work directory: {error}"))?;
    clear_stale_segments(work_dir);

    let seg = segment_secs.max(1);
    if let Some(direct_clip) =
        try_prepare_direct_mp4_segment(source, meta.len(), hd, seg, work_dir)?
    {
        return Ok(vec![direct_clip]);
    }

    crate::ffmpeg::ensure_available()?;

    let probe = crate::animation::probe_video_ffmpeg(source);
    if probe.is_none() && crate::animation::poster_file(source).is_none() {
        return Err("Could not read video metadata from source file.".to_owned());
    }

    let (scale_vf, crf, maxrate, bufsize, audio_bitrate) = if hd {
        (
            "scale='if(gt(iw,ih),min(1920,iw),min(1080,iw))':'if(gt(iw,ih),min(1080,ih),min(1920,ih))':force_original_aspect_ratio=decrease:force_divisible_by=2",
            "18",
            "8000k",
            "16000k",
            "192k",
        )
    } else {
        (
            "scale='if(gt(iw,ih),min(1280,iw),min(720,iw))':'if(gt(iw,ih),min(720,ih),min(1280,ih))':force_original_aspect_ratio=decrease:force_divisible_by=2",
            "24",
            "2500k",
            "5000k",
            "128k",
        )
    };

    let keyframe_expr = format!("expr:gte(t,n_forced*{seg})");
    let seg_str = seg.to_string();
    let out_pattern = work_dir.join("part_%03d.mp4");

    let mut cmd = crate::ffmpeg::command();
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(source)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            "veryfast",
            "-crf",
            crf,
            "-maxrate",
            maxrate,
            "-bufsize",
            bufsize,
            "-vf",
            scale_vf,
            "-force_key_frames",
            &keyframe_expr,
            "-c:a",
            "aac",
            "-b:a",
            audio_bitrate,
            "-f",
            "segment",
            "-segment_format",
            "mp4",
            "-segment_format_options",
            "movflags=+faststart",
            "-segment_time",
            &seg_str,
            "-reset_timestamps",
            "1",
        ])
        .arg(&out_pattern)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|error| format!("Failed to start FFmpeg for status video splitting: {error}"))?;
    let mut stderr_pipe = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(FFMPEG_SEGMENT_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stderr_reader.join();
                    return Err(format!(
                        "FFmpeg status video encoding timed out after {FFMPEG_SEGMENT_TIMEOUT_SECS}s."
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_reader.join();
                return Err(format!("Failed while waiting for FFmpeg: {error}"));
            }
        }
    };
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("FFmpeg status video splitting failed with status {status}")
        } else {
            format!("FFmpeg status video splitting failed: {stderr}")
        });
    }

    let segment_files = collect_segment_files(work_dir)?;
    if segment_files.is_empty() {
        return Err("FFmpeg produced no status video segments.".to_owned());
    }

    let total_raw = segment_files.len();
    let mut clips = Vec::with_capacity(total_raw);

    for (index, part_path) in segment_files.into_iter().enumerate() {
        let file_len = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        if file_len == 0 {
            let _ = std::fs::remove_file(&part_path);
            continue;
        }

        let exact_secs = mp4_duration_secs(&part_path).or_else(|| {
            crate::animation::probe_video_ffmpeg(&part_path).and_then(|p| p.duration_secs)
        });
        let is_trailing = index + 1 == total_raw;
        if is_trailing
            && total_raw > 1
            && exact_secs.is_some_and(|secs| secs < MIN_TRAILING_CLIP_SECS)
        {
            let _ = std::fs::remove_file(&part_path);
            continue;
        }

        let poster = crate::animation::poster_file(&part_path).ok_or_else(|| {
            format!(
                "Could not extract poster metadata from segment {}",
                part_path.display()
            )
        })?;
        let thumbnail = match poster.picture {
            Some(rgb) => build_thumbnail_jpeg(&image::DynamicImage::ImageRgb8(rgb))?,
            None => Vec::new(),
        };
        let seconds = if poster.seconds > 0 {
            poster.seconds
        } else {
            exact_secs.map_or(1, |secs| secs.round().max(1.0) as u32)
        };

        clips.push(PreparedStatusVideoClip {
            path: part_path,
            thumbnail,
            width: poster.width,
            height: poster.height,
            seconds,
        });
    }

    if clips.is_empty() {
        return Err("No valid status video clips were generated.".to_owned());
    }
    Ok(clips)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textured_image(width: u32, height: u32) -> image::RgbImage {
        image::RgbImage::from_fn(width, height, |x, y| {
            let r = ((x * 7 + y * 3) ^ (x >> 2)) as u8;
            let g = ((y * 11 + x * 5) ^ (y >> 1)) as u8;
            let b = ((x.wrapping_mul(13).wrapping_add(y.wrapping_mul(17))) ^ 0x5A) as u8;
            image::Rgb([r, g, b])
        })
    }

    #[test]
    fn is_video_path_recognizes_common_video_extensions() {
        for name in [
            "clip.mp4",
            "VIDEO.MOV",
            "movie.mkv",
            "stream.WebM",
            "phone.3gp",
            "capture.m4v",
            "old.avi",
        ] {
            assert!(is_video_path(Path::new(name)), "{name} should be video");
        }
        for name in [
            "photo.jpg",
            "pic.JPEG",
            "graphic.png",
            "sticker.webp",
            "doc.pdf",
            "noext",
        ] {
            assert!(
                !is_video_path(Path::new(name)),
                "{name} should not be video"
            );
        }
    }

    #[test]
    fn normalize_segment_secs_defaults_and_clamps() {
        assert_eq!(normalize_segment_secs(0), 30);
        assert_eq!(normalize_segment_secs(2), 15);
        assert_eq!(normalize_segment_secs(15), 15);
        assert_eq!(normalize_segment_secs(30), 30);
        assert_eq!(normalize_segment_secs(60), 60);
        assert_eq!(normalize_segment_secs(120), 60);
        assert_eq!(
            StatusMediaOptions::default(),
            StatusMediaOptions {
                hd: true,
                segment_secs: 30
            }
        );
    }

    #[test]
    fn prepare_status_image_standard_vs_hd_sizing_and_quality() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Large 3000x2000 photo: Standard caps at 1280px (q=82), HD keeps >2048px up to 4096px (q=95).
        let large_path = dir.path().join("large.png");
        textured_image(3000, 2000)
            .save(&large_path)
            .expect("saves large png");

        let standard = prepare_status_image(&large_path, false).expect("standard image");
        let hd = prepare_status_image(&large_path, true).expect("hd image");

        assert_eq!(standard.width, 1280);
        assert!(standard.height <= 1280 && standard.height > 800);
        assert!(hd.width >= 2048 && hd.width <= 4096);
        assert!(hd.width > standard.width);
        assert!(hd.jpeg_bytes.len() > standard.jpeg_bytes.len());
        assert!(hd.jpeg_bytes.len() <= HD_IMAGE_MAX_BYTES);

        // Decoded JPEG dimensions must exactly match reported (width, height).
        let std_decoded =
            image::load_from_memory(&standard.jpeg_bytes).expect("valid standard jpeg");
        assert_eq!(
            (std_decoded.width(), std_decoded.height()),
            (standard.width, standard.height)
        );
        let hd_decoded = image::load_from_memory(&hd.jpeg_bytes).expect("valid hd jpeg");
        assert_eq!(
            (hd_decoded.width(), hd_decoded.height()),
            (hd.width, hd.height)
        );

        // Thumbnails must always be valid JPEGs bounded to <= 320px.
        for thumb_bytes in [&standard.thumbnail, &hd.thumbnail] {
            let thumb = image::load_from_memory(thumb_bytes).expect("valid thumbnail jpeg");
            assert!(thumb.width() <= THUMBNAIL_MAX_EDGE);
            assert!(thumb.height() <= THUMBNAIL_MAX_EDGE);
            assert!(thumb.width() > 0 && thumb.height() > 0);
        }

        // Small photo: neither mode upscales, and HD quality (95) retains more detail than Standard (82).
        let small_path = dir.path().join("small.png");
        textured_image(640, 480)
            .save(&small_path)
            .expect("saves small png");
        let small_std = prepare_status_image(&small_path, false).expect("small standard");
        let small_hd = prepare_status_image(&small_path, true).expect("small hd");
        assert_eq!((small_std.width, small_std.height), (640, 480));
        assert_eq!((small_hd.width, small_hd.height), (640, 480));
        assert!(small_hd.jpeg_bytes.len() > small_std.jpeg_bytes.len());
    }

    #[test]
    fn prepare_status_video_segments_splits_synthetic_video_with_ffmpeg() {
        if !crate::ffmpeg::available() {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");

        // 1. Split a 5-second synthetic test video with segment_secs = 2 into 2–3 valid MP4 clips.
        let src_5s = dir.path().join("five_sec.mp4");
        let made = crate::ffmpeg::command()
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=5:size=320x180:rate=15",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=5",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&src_5s)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }

        let work_5s = dir.path().join("work_5s");
        let clips = prepare_status_video_segments_with_secs(&src_5s, false, 2, &work_5s)
            .expect("splits 5s video");
        assert!(
            (2..=3).contains(&clips.len()),
            "expected 2-3 clips, got {}",
            clips.len()
        );
        for clip in &clips {
            assert!(clip.path.is_file(), "clip exists: {}", clip.path.display());
            assert_eq!((clip.width, clip.height), (320, 180));
            assert!(clip.seconds >= 1, "clip seconds={}", clip.seconds);
            assert!(!clip.thumbnail.is_empty());
            let thumb = image::load_from_memory(&clip.thumbnail).expect("valid clip thumbnail");
            assert!(thumb.width() <= THUMBNAIL_MAX_EDGE && thumb.height() <= THUMBNAIL_MAX_EDGE);
            assert!(crate::animation::poster_file(&clip.path).is_some());
        }

        // 2. Degenerate trailing stub (< 0.4s) is dropped cleanly.
        let src_stub = dir.path().join("stub.mp4");
        let made_stub = crate::ffmpeg::command()
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=4.15:size=160x120:rate=20",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&src_stub)
            .status()
            .is_ok_and(|s| s.success());
        if made_stub {
            let work_stub = dir.path().join("work_stub");
            let stub_clips =
                prepare_status_video_segments_with_secs(&src_stub, false, 2, &work_stub)
                    .expect("splits stub video");
            assert_eq!(
                stub_clips.len(),
                2,
                "trailing <0.4s stub should be dropped; got {}",
                stub_clips.len()
            );
        }

        // 3. Public API clamps segment_secs and splits a 16-second tiny clip at 15s into 2 clips.
        let src_16s = dir.path().join("sixteen_sec.mp4");
        let made_16s = crate::ffmpeg::command()
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=16:size=64x48:rate=5",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&src_16s)
            .status()
            .is_ok_and(|s| s.success());
        if made_16s {
            let work_16s = dir.path().join("work_16s");
            let public_clips = prepare_status_video_segments(
                &src_16s,
                StatusMediaOptions {
                    hd: false,
                    segment_secs: 2, // clamps to 15s
                },
                &work_16s,
            )
            .expect("public API splits 16s clip");
            assert_eq!(
                public_clips.len(),
                2,
                "16s video clamped to 15s produces 2 clips"
            );
        }
    }

    #[test]
    fn short_h264_mp4_uses_direct_fast_path_without_ffmpeg_reencode() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/video/sample.mp4");
        assert!(fixture.is_file(), "sample.mp4 fixture must exist");
        let dir = tempfile::tempdir().expect("tempdir");
        let clips = prepare_status_video_segments(
            &fixture,
            StatusMediaOptions {
                hd: true,
                segment_secs: 30,
            },
            dir.path(),
        )
        .expect("short H.264 MP4 prepares cleanly");
        assert_eq!(clips.len(), 1);
        assert!(clips[0].path.is_file());
        assert_eq!(
            std::fs::metadata(&clips[0].path).unwrap().len(),
            std::fs::metadata(&fixture).unwrap().len(),
            "direct fast path should copy the short H.264 MP4 without re-encoding"
        );
        assert!(clips[0].seconds >= 1);
    }
}
