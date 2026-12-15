//! Video trimming, muting, and rotation before sending to a chat or Status.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

const MIN_CLIP_SECS: f32 = 1.0;
const EDIT_TIMEOUT_SECS: u64 = 180;

/// Non-destructive video edits (trim range, mute audio, quarter-turn rotation).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoEditSpec {
    pub start_secs: f32,
    pub end_secs: f32,
    pub total_secs: f32,
    pub muted: bool,
    /// Quarter turns clockwise (`0..=3`).
    pub turns: u8,
}

impl VideoEditSpec {
    /// Creates an identity edit spanning the full clip duration.
    pub fn full(total_secs: f32) -> Self {
        let total = total_secs.max(0.0);
        Self {
            start_secs: 0.0,
            end_secs: total,
            total_secs: total,
            muted: false,
            turns: 0,
        }
    }

    /// Returns a clamped copy guaranteeing `0 <= start < end <= total` and a
    /// minimum clip length of `1.0s` whenever `total >= 1.0s`.
    pub fn clamped(self) -> Self {
        let total = if self.total_secs.is_finite() {
            self.total_secs.max(0.0)
        } else {
            0.0
        };
        if total <= 0.0 {
            return Self {
                start_secs: 0.0,
                end_secs: 0.0,
                total_secs: 0.0,
                muted: self.muted,
                turns: self.turns % 4,
            };
        }
        let min_span = MIN_CLIP_SECS.min(total);
        let mut start = if self.start_secs.is_finite() {
            self.start_secs.clamp(0.0, (total - min_span).max(0.0))
        } else {
            0.0
        };
        let mut end = if self.end_secs.is_finite() {
            self.end_secs.clamp(min_span, total)
        } else {
            total
        };
        if end - start < min_span {
            if start + min_span <= total {
                end = start + min_span;
            } else {
                end = total;
                start = (total - min_span).max(0.0);
            }
        }
        Self {
            start_secs: start,
            end_secs: end,
            total_secs: total,
            muted: self.muted,
            turns: self.turns % 4,
        }
    }

    /// True when no trim, mute, or rotation has been applied.
    pub fn is_identity(self) -> bool {
        let s = self.clamped();
        let trimmed =
            s.total_secs > 0.0 && (s.start_secs > 0.05 || (s.total_secs - s.end_secs) > 0.05);
        !trimmed && !s.muted && s.turns.is_multiple_of(4)
    }

    /// Length of the selected segment in seconds.
    pub fn trimmed_duration(self) -> f32 {
        let s = self.clamped();
        (s.end_secs - s.start_secs).max(0.0)
    }

    /// Rotates clockwise by 90 degrees.
    pub fn turned_clockwise(self) -> Self {
        Self {
            turns: (self.turns + 1) % 4,
            ..self
        }
    }

    /// Resets trim, mute, and rotation while keeping the known duration.
    pub fn reset(self) -> Self {
        Self::full(self.total_secs)
    }
}

/// Fast non-blocking-friendly video duration probe (MP4 header first, then FFmpeg).
pub fn probe_duration_secs(path: &Path) -> Option<f32> {
    if let Ok(file) = std::fs::File::open(path)
        && let Ok(meta) = file.metadata()
        && meta.len() > 0
        && let Ok(reader) = mp4::Mp4Reader::read_header(std::io::BufReader::new(file), meta.len())
    {
        let secs = reader.duration().as_secs_f32();
        if secs.is_finite() && secs > 0.0 {
            return Some(secs);
        }
    }
    crate::animation::probe_video_ffmpeg(path)
        .and_then(|info| info.duration_secs)
        .filter(|secs| secs.is_finite() && *secs > 0.0)
        .map(|secs| secs as f32)
}

/// Builds FFmpeg command-line arguments for trimming, muting, and rotating `source`.
pub fn ffmpeg_args(source: &Path, dest: &Path, spec: VideoEditSpec) -> Vec<String> {
    let spec = spec.clamped();
    let trimmed = spec.total_secs > 0.0
        && (spec.start_secs > 0.05 || (spec.total_secs - spec.end_secs) > 0.05);
    let rotated = !spec.turns.is_multiple_of(4);

    let mut args = vec![
        "-y".to_owned(),
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
    ];

    if trimmed {
        args.push("-ss".to_owned());
        args.push(format!("{:.3}", spec.start_secs));
    }

    args.push("-i".to_owned());
    args.push(source.to_string_lossy().into_owned());

    if trimmed {
        args.push("-t".to_owned());
        args.push(format!("{:.3}", spec.trimmed_duration().max(0.5)));
    }

    // Fast lossless stream-copy when only muting audio (no trim/rotation).
    if !trimmed && !rotated && spec.muted {
        args.extend([
            "-c:v".to_owned(),
            "copy".to_owned(),
            "-an".to_owned(),
            "-movflags".to_owned(),
            "+faststart".to_owned(),
            dest.to_string_lossy().into_owned(),
        ]);
        return args;
    }

    let mut vf_parts: Vec<&str> = Vec::new();
    match spec.turns % 4 {
        1 => vf_parts.push("transpose=1"),
        2 => vf_parts.push("hflip,vflip"),
        3 => vf_parts.push("transpose=2"),
        _ => {}
    }
    vf_parts.push("scale=trunc(iw/2)*2:trunc(ih/2)*2");
    args.push("-vf".to_owned());
    args.push(vf_parts.join(","));

    args.extend([
        "-c:v".to_owned(),
        "libx264".to_owned(),
        "-preset".to_owned(),
        "veryfast".to_owned(),
        "-crf".to_owned(),
        "22".to_owned(),
        "-pix_fmt".to_owned(),
        "yuv420p".to_owned(),
    ]);

    if spec.muted {
        args.push("-an".to_owned());
    } else {
        args.extend([
            "-c:a".to_owned(),
            "aac".to_owned(),
            "-b:a".to_owned(),
            "128k".to_owned(),
        ]);
    }

    args.extend([
        "-movflags".to_owned(),
        "+faststart".to_owned(),
        dest.to_string_lossy().into_owned(),
    ]);
    args
}

/// Applies trim, mute, and rotation edits to `source` via managed FFmpeg, writing
/// a content-hashed MP4 inside `cache_dir`. Returns `source` untouched when the
/// spec is an identity edit.
pub fn render_edited_video(
    source: &Path,
    spec: VideoEditSpec,
    cache_dir: &Path,
) -> Result<PathBuf, String> {
    let spec = spec.clamped();
    if spec.is_identity() {
        return Ok(source.to_path_buf());
    }
    if !source.is_file() {
        return Err("Video file not found.".to_owned());
    }
    let ffmpeg = crate::ffmpeg::ensure_available()?;
    std::fs::create_dir_all(cache_dir).map_err(|err| err.to_string())?;

    let meta = std::fs::metadata(source).map_err(|err| err.to_string())?;
    let mut hasher = Sha256::new();
    hasher.update(source.to_string_lossy().as_bytes());
    hasher.update(meta.len().to_le_bytes());
    hasher.update(spec.start_secs.to_bits().to_le_bytes());
    hasher.update(spec.end_secs.to_bits().to_le_bytes());
    hasher.update([u8::from(spec.muted), spec.turns % 4]);
    let digest: String = hasher
        .finalize()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    let dest = cache_dir.join(format!("edited-video-{digest}.mp4"));
    if dest.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Ok(dest);
    }

    let tmp = cache_dir.join(format!("edited-video-{}.tmp.mp4", &digest[..16]));
    let args = ffmpeg_args(source, &tmp, spec);

    let mut cmd = std::process::Command::new(&ffmpeg);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Failed to start FFmpeg for video editing: {err}"))?;
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + Duration::from_secs(EDIT_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&tmp);
                    return Err("Video editing timed out.".to_owned());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("Failed while editing video: {err}"));
            }
        }
    };

    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        let msg = String::from_utf8_lossy(&stderr_bytes).trim().to_owned();
        return Err(if msg.is_empty() {
            format!("FFmpeg video edit failed with status {status}")
        } else {
            format!("FFmpeg video edit failed: {msg}")
        });
    }
    if !tmp.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        let _ = std::fs::remove_file(&tmp);
        return Err("Edited video output was empty.".to_owned());
    }
    std::fs::rename(&tmp, &dest).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        err.to_string()
    })?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_edit_spec_clamping_and_identity() {
        let full = VideoEditSpec::full(24.0);
        assert!(full.is_identity());
        assert!((full.trimmed_duration() - 24.0).abs() < 0.01);

        let inverted = VideoEditSpec {
            start_secs: 20.0,
            end_secs: 5.0,
            total_secs: 24.0,
            muted: false,
            turns: 5,
        }
        .clamped();
        assert!(!inverted.is_identity());
        assert!(inverted.end_secs - inverted.start_secs >= 1.0);
        assert_eq!(inverted.turns, 1);

        let reset = inverted.reset();
        assert!(reset.is_identity());
    }

    #[test]
    fn ffmpeg_args_handle_mute_only_trim_and_rotate() {
        let src = Path::new("/tmp/in.mp4");
        let dst = Path::new("/tmp/out.mp4");

        // Mute-only uses stream copy for video and -an for audio.
        let mute_only = VideoEditSpec {
            muted: true,
            ..VideoEditSpec::full(15.0)
        };
        let args = ffmpeg_args(src, dst, mute_only);
        assert!(args.contains(&"copy".to_owned()));
        assert!(args.contains(&"-an".to_owned()));

        // Trim + rotate encodes with transpose filter and -ss/-t.
        let trim_rot = VideoEditSpec {
            start_secs: 2.5,
            end_secs: 10.0,
            total_secs: 20.0,
            muted: false,
            turns: 1,
        };
        let args = ffmpeg_args(src, dst, trim_rot);
        assert!(args.contains(&"-ss".to_owned()));
        assert!(args.contains(&"2.500".to_owned()));
        assert!(args.contains(&"-t".to_owned()));
        assert!(args.contains(&"7.500".to_owned()));
        assert!(args.iter().any(|a| a.contains("transpose=1")));
        assert!(args.contains(&"aac".to_owned()));
    }
}
