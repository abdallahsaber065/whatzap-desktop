//! Bundled and managed FFmpeg discovery for ZapFast Plus.
//!
//! Prioritizes an FFmpeg binary already present on the PC: `ZAPFAST_FFMPEG`,
//! alongside the ZapFast executable, in ZapFast's private state directory
//! (`<state>/bin/ffmpeg`), or on the system `PATH` (verifying `libwebp` +
//! `libopus`). When none is found locally, downloading a pinned, immutable
//! release build requires explicit user consent and strict SHA-256 verification
//! before extraction or execution.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use sha2::{Digest, Sha256};

static RESOLVED: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static DOWNLOAD_CONSENT: AtomicBool = AtomicBool::new(false);
static CONSENT_PROMPT_PENDING: AtomicBool = AtomicBool::new(false);
static DOWNLOAD_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static DOWNLOAD_STATUS: OnceLock<Mutex<Option<Result<PathBuf, String>>>> = OnceLock::new();

const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinnedBuild {
    pub url: &'static str,
    pub kind: &'static str,
    pub sha256: &'static str,
    pub source_label: &'static str,
}

fn bin_name() -> &'static str {
    if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    }
}

/// Private directory where ZapFast keeps its own managed FFmpeg binary.
pub fn managed_binary_path() -> PathBuf {
    crate::paths::AppDirs::discover()
        .state
        .join("bin")
        .join(bin_name())
}

/// Applies platform-specific flags (e.g. hiding the console window on Windows).
fn configure_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = cmd;
}

/// Verifies that `candidate` runs and supports both `libwebp` and `libopus`.
fn supports_sticker_codecs(candidate: &Path) -> bool {
    let mut cmd = Command::new(candidate);
    configure_command(&mut cmd);
    let Ok(out) = cmd
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.contains("libwebp") && text.contains("libopus")
}

/// Candidate bundled locations shipped alongside the `zapfast` binary or on PC.
fn bundled_candidates() -> Vec<PathBuf> {
    let name = bin_name();
    let mut list = Vec::new();
    if let Ok(env_path) = std::env::var("ZAPFAST_FFMPEG") {
        let p = PathBuf::from(env_path.trim());
        if !p.as_os_str().is_empty() {
            list.push(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let exe = exe.canonicalize().unwrap_or(exe);
        if let Some(dir) = exe.parent() {
            // Same directory as zapfast (Windows zip/MSI, Linux tarball, macOS .app/Contents/MacOS, ~/.local/bin).
            list.push(dir.join(name));
            // Standard system / AppImage / Flatpak layouts relative to bin/.
            if let Some(prefix) = dir.parent() {
                list.push(prefix.join("lib").join("zapfast").join(name));
                list.push(prefix.join("share").join("zapfast").join(name));
                list.push(prefix.join("libexec").join("zapfast").join(name));
            }
        }
    }
    list.push(managed_binary_path());
    list
}

/// Resolves the best available FFmpeg binary on the PC without downloading anything.
pub fn resolve() -> Option<PathBuf> {
    let slot = RESOLVED.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = slot.lock()
        && let Some(cached) = guard.as_ref()
        && (cached.is_file() || cached.as_os_str() == bin_name())
    {
        return Some(cached.clone());
    }

    for candidate in bundled_candidates() {
        if candidate.is_file() && supports_sticker_codecs(&candidate) {
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(candidate.clone());
            }
            return Some(candidate);
        }
    }

    let system = PathBuf::from(bin_name());
    if supports_sticker_codecs(&system) {
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(system.clone());
        }
        return Some(system);
    }

    None
}

/// Returns true when a bundled, managed, or compatible system FFmpeg is ready.
pub fn available() -> bool {
    resolve().is_some()
}

/// Builds a `std::process::Command` targeting the resolved FFmpeg binary.
pub fn command() -> Command {
    let program = resolve().unwrap_or_else(|| PathBuf::from(bin_name()));
    let mut cmd = Command::new(program);
    configure_command(&mut cmd);
    cmd
}

/// Returns the immutable pinned FFmpeg release metadata for the current OS/architecture.
pub fn pinned_build_for(os: &str, arch: &str) -> Option<PinnedBuild> {
    match (os, arch) {
        ("linux", "x86_64") => Some(PinnedBuild {
            url: "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-N-129410-g7deb6639f9-linux64-gpl.tar.xz",
            kind: "tar.xz",
            sha256: "d6f0959892078e58b7e1c7f90c00a8385c69bbcbfbce7a26f53892523ab972d7",
            source_label: "github.com/BtbN/FFmpeg-Builds (autobuild-2026-11-30-12-45)",
        }),
        ("linux", "aarch64") => Some(PinnedBuild {
            url: "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-N-129410-g7deb6639f9-linuxarm64-gpl.tar.xz",
            kind: "tar.xz",
            sha256: "6845ae01fb79bd25224c27d63a201eff24888c7c59e7e533c6e4ce07da3fa8ea",
            source_label: "github.com/BtbN/FFmpeg-Builds (autobuild-2026-11-30-12-45)",
        }),
        ("windows", "x86_64") => Some(PinnedBuild {
            url: "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45/ffmpeg-N-129410-g7deb6639f9-win64-gpl.zip",
            kind: "zip",
            sha256: "18fbb8bf7aea6afd9defd850778e71f5944131b7cab49f5e32931fe8826a3822",
            source_label: "github.com/BtbN/FFmpeg-Builds (autobuild-2026-11-30-12-45)",
        }),
        ("macos", "aarch64") => Some(PinnedBuild {
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-darwin-arm64",
            kind: "bin",
            sha256: "a90e3db6a3fd35f6074b013f948b1aa45b31c6375489d39e572bea3f18336584",
            source_label: "github.com/eugeneware/ffmpeg-static (b6.1.1)",
        }),
        ("macos", "x86_64") => Some(PinnedBuild {
            url: "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-darwin-x64",
            kind: "bin",
            sha256: "ebdddc936f61e14049a2d4b549a412b8a40deeff6540e58a9f2a2da9e6b18894",
            source_label: "github.com/eugeneware/ffmpeg-static (b6.1.1)",
        }),
        _ => None,
    }
}

/// Returns the immutable pinned FFmpeg release metadata for this host, if supported.
pub fn pinned_build() -> Option<PinnedBuild> {
    pinned_build_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// Returns true once when a feature tried to use FFmpeg without finding one locally
/// and needs the UI to ask the user before downloading.
pub fn take_consent_prompt() -> bool {
    CONSENT_PROMPT_PENDING.swap(false, Ordering::AcqRel)
}

/// Records the user's explicit consent to download and verify the pinned FFmpeg build.
pub fn grant_download_consent() {
    DOWNLOAD_CONSENT.store(true, Ordering::Release);
}

/// Returns true while a user-approved FFmpeg download is currently running.
pub fn download_in_progress() -> bool {
    DOWNLOAD_IN_PROGRESS.load(Ordering::Acquire)
}

/// Polls the completion result of a background FFmpeg download started by [`start_background_provision`].
pub fn take_download_status() -> Option<Result<PathBuf, String>> {
    DOWNLOAD_STATUS
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// Spawns a background download and SHA-256 verification of the pinned FFmpeg build.
pub fn start_background_provision(ctx: egui::Context) {
    if DOWNLOAD_IN_PROGRESS.swap(true, Ordering::AcqRel) {
        return;
    }
    grant_download_consent();
    std::thread::Builder::new()
        .name("zapfast-ffmpeg-download".into())
        .spawn(move || {
            let result = provision_managed_ffmpeg();
            if let Ok(mut slot) = DOWNLOAD_STATUS.get_or_init(|| Mutex::new(None)).lock() {
                *slot = Some(result);
            }
            DOWNLOAD_IN_PROGRESS.store(false, Ordering::Release);
            ctx.request_repaint();
        })
        .ok();
}

/// Returns the resolved FFmpeg path on the PC, or downloads the pinned, SHA-256
/// verified FFmpeg build only if the user has explicitly consented.
pub fn ensure_available() -> Result<PathBuf, String> {
    if let Some(found) = resolve() {
        return Ok(found);
    }
    if !DOWNLOAD_CONSENT.load(Ordering::Acquire) {
        CONSENT_PROMPT_PENDING.store(true, Ordering::Release);
        return Err(
            "FFmpeg was not found on this PC. Confirm the verified download in the prompt or install ffmpeg on PATH."
                .to_owned(),
        );
    }
    provision_managed_ffmpeg()
}

/// Verifies that `path` matches `expected_sha256` (64 lowercase hex chars).
pub fn verify_file_sha256(path: &Path, expected_sha256: &str) -> Result<(), String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("Could not open FFmpeg download: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Could not hash FFmpeg download: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
        return Err(format!(
            "FFmpeg SHA-256 verification failed (expected {expected_sha256}, got {actual})."
        ));
    }
    Ok(())
}

fn provision_managed_ffmpeg() -> Result<PathBuf, String> {
    let build = pinned_build().ok_or_else(|| {
        "No pinned FFmpeg build is available for this platform. Please install ffmpeg on PATH."
            .to_owned()
    })?;
    let dest = managed_binary_path();
    let dir = dest
        .parent()
        .ok_or_else(|| "Invalid managed FFmpeg directory".to_owned())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create FFmpeg dir: {e}"))?;

    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(format!("WhatZapDesktop/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(120));
    if let Some(proxy) = crate::proxy::reqwest_proxy()? {
        builder = builder.proxy(proxy);
    }
    let client = builder
        .build()
        .map_err(|e| format!("Could not build HTTP client for FFmpeg download: {e}"))?;

    let archive_path = dir.join(format!("ffmpeg-download.{}", build.kind));
    let _ = std::fs::remove_file(&archive_path);
    let mut response = client
        .get(build.url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Failed to download FFmpeg: {e}"))?;

    let download_result = (|| -> Result<(), String> {
        let mut out = std::fs::File::create(&archive_path)
            .map_err(|e| format!("Could not create FFmpeg archive file: {e}"))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = response
                .read(&mut buf)
                .map_err(|e| format!("Failed while saving FFmpeg archive: {e}"))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_ARCHIVE_BYTES {
                return Err("FFmpeg download exceeded maximum allowed size.".to_owned());
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("Failed while writing FFmpeg archive: {e}"))?;
            hasher.update(&buf[..n]);
        }
        out.flush()
            .map_err(|e| format!("Failed to flush FFmpeg archive: {e}"))?;
        let actual: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !actual.eq_ignore_ascii_case(build.sha256) {
            return Err(format!(
                "FFmpeg SHA-256 verification failed (expected {}, got {actual}).",
                build.sha256
            ));
        }
        Ok(())
    })();

    if let Err(err) = download_result {
        let _ = std::fs::remove_file(&archive_path);
        return Err(err);
    }

    let tmp_bin = dir.join(format!("{}.tmp", bin_name()));
    let _ = std::fs::remove_file(&tmp_bin);
    let extract_result = match build.kind {
        "zip" => extract_ffmpeg_from_zip(&archive_path, &tmp_bin),
        "tar.xz" => extract_ffmpeg_from_tar_xz(&archive_path, &tmp_bin),
        "bin" => std::fs::rename(&archive_path, &tmp_bin)
            .map_err(|e| format!("Could not stage FFmpeg binary: {e}")),
        _ => Err("Unsupported FFmpeg archive format".to_owned()),
    };
    let _ = std::fs::remove_file(&archive_path);
    if let Err(err) = extract_result {
        let _ = std::fs::remove_file(&tmp_bin);
        return Err(err);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_bin, std::fs::Permissions::from_mode(0o755));
    }

    std::fs::rename(&tmp_bin, &dest)
        .map_err(|e| format!("Could not install verified FFmpeg binary: {e}"))?;

    if !supports_sticker_codecs(&dest) {
        let _ = std::fs::remove_file(&dest);
        return Err("Downloaded FFmpeg binary is missing libwebp/libopus support.".to_owned());
    }

    if let Ok(mut guard) = RESOLVED.get_or_init(|| Mutex::new(None)).lock() {
        *guard = Some(dest.clone());
    }
    Ok(dest)
}

fn extract_ffmpeg_from_zip(archive_path: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Invalid FFmpeg zip: {e}"))?;
    let target = bin_name();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        let Ok(name) = entry.name() else {
            continue;
        };
        if Path::new(name.as_ref())
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case(target))
        {
            let mut out = std::fs::File::create(dest).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
            return Ok(());
        }
    }
    Err("FFmpeg binary not found inside downloaded zip archive.".to_owned())
}

fn extract_ffmpeg_from_tar_xz(archive_path: &Path, dest: &Path) -> Result<(), String> {
    let list_out = Command::new("tar")
        .arg("-tJf")
        .arg(archive_path)
        .output()
        .map_err(|e| format!("Failed to inspect FFmpeg tar.xz: {e}"))?;
    if !list_out.status.success() {
        return Err("Failed to list FFmpeg tar.xz archive.".to_owned());
    }
    let member = String::from_utf8_lossy(&list_out.stdout)
        .lines()
        .find(|line| {
            !line.starts_with('-')
                && !line.contains("..")
                && (line.ends_with("/bin/ffmpeg") || *line == "ffmpeg")
        })
        .map(str::to_owned)
        .ok_or_else(|| "FFmpeg binary not found inside tar.xz archive.".to_owned())?;

    let extract_out = Command::new("tar")
        .args(["-xJf"])
        .arg(archive_path)
        .args(["-O", &member])
        .output()
        .map_err(|e| format!("Failed to extract FFmpeg from tar.xz: {e}"))?;
    if !extract_out.status.success() || extract_out.stdout.is_empty() {
        return Err("Failed to extract FFmpeg binary from tar.xz.".to_owned());
    }
    std::fs::write(dest, &extract_out.stdout).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_path_points_inside_bin_directory() {
        let path = managed_binary_path();
        assert_eq!(path.file_name().and_then(|s| s.to_str()), Some(bin_name()));
        assert_eq!(
            path.parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str()),
            Some("bin")
        );
    }

    #[test]
    fn all_pinned_builds_are_immutable_github_releases_with_sha256() {
        for (os, arch) in [
            ("windows", "x86_64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("macos", "x86_64"),
            ("macos", "aarch64"),
        ] {
            let build = pinned_build_for(os, arch).expect("pinned build");
            assert!(build.url.starts_with("https://github.com/"));
            assert!(!build.url.contains("/latest/"));
            assert_eq!(build.sha256.len(), 64);
            assert!(build.sha256.chars().all(|c| c.is_ascii_hexdigit()));
        }
    }

    #[test]
    fn sha256_verification_accepts_match_and_rejects_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("payload.bin");
        std::fs::write(&file, b"zapfast-ffmpeg-test").unwrap();
        let expected: String = Sha256::digest(b"zapfast-ffmpeg-test")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert!(verify_file_sha256(&file, &expected).is_ok());
        assert!(verify_file_sha256(&file, &"00".repeat(32)).is_err());
    }
}
