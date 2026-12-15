//! SQLCipher-safe local `.zfbackup` archive backup and restore.
//!
//! Backups export `archive.db` through `sqlcipher_export` from an isolated
//! connection so WAL frames are captured consistently and the portable backup
//! is independent of the source machine's OS keyring. Restores validate the
//! ZIP archive, checksum, and SQLite integrity before re-encrypting into a
//! staged file keyed for the local OS keyring.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::num::NonZeroU32;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;
use zip::write::SimpleFileOptions;

pub const BACKUP_FORMAT_VERSION: u32 = 2;
/// Format 1 bundles kept plaintext media/stickers/statuses beside the
/// encrypted database. Format 2 encrypts every payload entry under the
/// passphrase when one is set.
const BACKUP_MIN_FORMAT_VERSION: u32 = 1;
const BUNDLE_ENTRY_MAGIC: &[u8; 4] = b"ZFB2";
const BUNDLE_ENTRY_CHUNK: usize = 64 * 1024;
const BUNDLE_ENTRY_TAG: usize = 16;
pub(super) const PBKDF2_ROUNDS: u32 = 200_000;
pub(super) const MAX_KDF_ROUNDS: u32 = 2_000_000;
pub(super) const MAX_MANIFEST_BYTES: u64 = 16 * 1024 * 1024;
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// User choices for creating a `.zfbackup` archive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupOptions {
    pub passphrase: Option<String>,
    pub include_media: bool,
    pub include_stickers: bool,
}

/// Summary of a completed backup export or restore finalization.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupResult {
    pub path: PathBuf,
    pub chat_count: usize,
    pub message_count: usize,
    pub media_files: usize,
    pub sticker_files: usize,
    pub total_bytes: u64,
    pub encrypted: bool,
}

/// Metadata written to `manifest.json` inside a `.zfbackup` ZIP.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub created_at: i64,
    pub app_version: String,
    pub me_pn: Option<String>,
    pub chat_count: usize,
    pub message_count: usize,
    pub media_files: usize,
    pub sticker_files: usize,
    pub encrypted: bool,
    pub kdf_salt_hex: Option<String>,
    pub kdf_rounds: Option<u32>,
    pub db_sha256: String,
    #[serde(default)]
    pub has_statuses: bool,
}

/// Validated, locally re-encrypted restore payload ready to be swapped into
/// place on the account's worker thread.
#[derive(Clone, Debug)]
pub struct PreparedRestore {
    pub staged_db: PathBuf,
    pub staging_dir: PathBuf,
    pub manifest: BackupManifest,
    pub media_dir: Option<PathBuf>,
    pub stickers_dir: Option<PathBuf>,
    pub statuses_file: Option<PathBuf>,
}

/// Exports the archive database and optional statuses, stickers, and media
/// cache into an atomic `.zfbackup` ZIP bundle.
pub fn export_backup(
    source_db: &Path,
    media_dir: &Path,
    stickers_dir: &Path,
    statuses_file: &Path,
    me_pn: Option<&str>,
    dest: &Path,
    options: &BackupOptions,
) -> Result<BackupResult, String> {
    if !source_db.is_file() {
        return Err("Source archive database does not exist".into());
    }
    let source_key = if is_sqlite_plaintext(source_db)? {
        None
    } else {
        Some(
            super::encryption::key_for(source_db)
                .map_err(|e| format!("Could not unlock source archive keyring key: {e:#}"))?,
        )
    };
    export_backup_with_optional_key(
        source_db,
        source_key.as_deref(),
        media_dir,
        stickers_dir,
        statuses_file,
        me_pn,
        dest,
        options,
    )
}

/// Explicit-key variant of [`export_backup`] for tests and callers that hold a
/// SQLCipher key directly without consulting the OS keyring.
#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn export_backup_with_key(
    source_db: &Path,
    source_key: &[u8; 32],
    media_dir: &Path,
    stickers_dir: &Path,
    statuses_file: &Path,
    me_pn: Option<&str>,
    dest: &Path,
    options: &BackupOptions,
) -> Result<BackupResult, String> {
    export_backup_with_optional_key(
        source_db,
        Some(source_key),
        media_dir,
        stickers_dir,
        statuses_file,
        me_pn,
        dest,
        options,
    )
}

#[allow(clippy::too_many_arguments)]
fn export_backup_with_optional_key(
    source_db: &Path,
    source_key: Option<&[u8; 32]>,
    media_dir: &Path,
    stickers_dir: &Path,
    statuses_file: &Path,
    me_pn: Option<&str>,
    dest: &Path,
    options: &BackupOptions,
) -> Result<BackupResult, String> {
    if !source_db.is_file() {
        return Err("Source archive database does not exist".into());
    }

    let source = open_db_for_export(source_db, source_key)?;
    let chat_count = query_count(&source, "SELECT COUNT(*) FROM chats")?;
    let message_count = query_count(&source, "SELECT COUNT(*) FROM messages")?;

    let passphrase = options.passphrase.as_deref().filter(|p| !p.is_empty());
    let (encrypted, kdf_salt_hex, kdf_rounds, export_key, entries_key) = match passphrase {
        Some(pass) => {
            let salt = generate_salt()?;
            let key = derive_sqlcipher_key(pass, &salt, PBKDF2_ROUNDS);
            let entries = derive_entries_key(pass, &salt, PBKDF2_ROUNDS);
            (
                true,
                Some(hex_encode(&salt)),
                Some(PBKDF2_ROUNDS),
                Some(key),
                Some(entries),
            )
        }
        None => (false, None, None, None, None),
    };

    let staging = tempfile::Builder::new()
        .prefix("zfbackup-export-")
        .tempdir()
        .map_err(|e| format!("Could not create backup staging directory: {e}"))?;
    let exported_db = staging.path().join("archive.db");

    sqlcipher_export_db(&source, &exported_db, export_key.as_deref())?;
    drop(source);

    // Re-open the exported copy and check integrity before packing.
    let verified = open_and_verify_db(&exported_db, export_key.as_deref())?;
    drop(verified);

    let db_sha256 = sha256_file(&exported_db)?;

    let dest_parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dest_parent)
        .map_err(|e| format!("Could not create backup destination folder: {e}"))?;
    let mut temp_zip = tempfile::NamedTempFile::new_in(dest_parent)
        .map_err(|e| format!("Could not create temporary backup file: {e}"))?;

    let mut media_files = 0usize;
    let mut sticker_files = 0usize;
    let mut has_statuses = false;

    {
        let mut zip = zip::ZipWriter::new(temp_zip.as_file_mut());

        // Write archive.db. Encrypted pages are incompressible, so store them directly.
        let db_method = if encrypted {
            zip::CompressionMethod::Stored
        } else {
            zip::CompressionMethod::Deflated
        };
        write_file_to_zip(&mut zip, "archive.db", &exported_db, db_method)?;

        if statuses_file.is_file() {
            let raw = fs::read_to_string(statuses_file)
                .map_err(|e| format!("Could not read statuses.json: {e}"))?;
            let plain = if crate::archive::is_encrypted_blob(&raw) {
                crate::archive::decrypt_sensitive_text(&raw)
                    .map_err(|e| format!("Could not decrypt statuses.json for backup: {e}"))?
            } else {
                raw
            };
            if let Some(key) = entries_key.as_deref() {
                write_encrypted_bytes_to_zip(
                    &mut zip,
                    "statuses.json",
                    plain.as_bytes(),
                    key,
                    zip::CompressionMethod::Deflated,
                )?;
            } else {
                zip.start_file(
                    "statuses.json",
                    zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )
                .map_err(|e| format!("Could not write statuses.json to backup: {e}"))?;
                zip.write_all(plain.as_bytes())
                    .map_err(|e| format!("Could not write statuses.json bytes to backup: {e}"))?;
            }
            has_statuses = true;
        }

        if options.include_stickers && stickers_dir.is_dir() {
            sticker_files = add_dir_to_zip(
                &mut zip,
                stickers_dir,
                "stickers",
                zip::CompressionMethod::Stored,
                entries_key.as_deref(),
            )?;
        }

        if options.include_media && media_dir.is_dir() {
            media_files = add_dir_to_zip(
                &mut zip,
                media_dir,
                "media",
                zip::CompressionMethod::Stored,
                entries_key.as_deref(),
            )?;
        }

        let manifest = BackupManifest {
            format_version: BACKUP_FORMAT_VERSION,
            created_at: now_unix_secs(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            me_pn: me_pn.map(str::to_owned),
            chat_count,
            message_count,
            media_files,
            sticker_files,
            encrypted,
            kdf_salt_hex,
            kdf_rounds,
            db_sha256,
            has_statuses,
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| format!("Could not serialize backup manifest: {e}"))?;
        zip.start_file(
            "manifest.json",
            SimpleFileOptions::default()
                .large_file(true)
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .map_err(|e| format!("Could not write manifest.json to backup: {e}"))?;
        zip.write_all(&manifest_bytes)
            .map_err(|e| format!("Could not write manifest.json payload: {e}"))?;

        zip.finish()
            .map_err(|e| format!("Could not finalize backup archive: {e}"))?;
    }

    temp_zip
        .as_file()
        .sync_all()
        .map_err(|e| format!("Could not flush backup archive to disk: {e}"))?;
    let total_bytes = temp_zip
        .as_file()
        .metadata()
        .map_err(|e| format!("Could not read backup size: {e}"))?
        .len();
    temp_zip
        .persist(dest)
        .map_err(|e| format!("Could not move backup archive to destination: {}", e.error))?;
    sync_parent_dir(dest);

    Ok(BackupResult {
        path: dest.to_path_buf(),
        chat_count,
        message_count,
        media_files,
        sticker_files,
        total_bytes,
        encrypted,
    })
}

/// Validates a `.zfbackup` ZIP archive, unlocks and integrity-checks its
/// database, and re-encrypts it into a staged `.restoring` database keyed for
/// `target_db`'s local OS keyring.
pub fn prepare_restore(
    archive_zip: &Path,
    passphrase: Option<&str>,
    target_db: &Path,
) -> Result<PreparedRestore, String> {
    let target_key = super::encryption::key_for(target_db)
        .map_err(|e| format!("Could not obtain local archive keyring key: {e:#}"))?;
    prepare_restore_with_key(archive_zip, passphrase, target_db, &target_key)
}

/// Explicit-key variant of [`prepare_restore`] for tests and callers managing
/// the local SQLCipher key directly.
pub(crate) fn prepare_restore_with_key(
    archive_zip: &Path,
    passphrase: Option<&str>,
    target_db: &Path,
    target_key: &[u8; 32],
) -> Result<PreparedRestore, String> {
    if !archive_zip.is_file() {
        return Err("Backup archive file does not exist".into());
    }
    let file =
        fs::File::open(archive_zip).map_err(|e| format!("Could not open backup archive: {e}"))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid backup ZIP archive: {e}"))?;

    // Validate every entry path up front so malicious archives fail before writing anything.
    validate_all_zip_entries(&mut zip)?;

    let manifest: BackupManifest = read_zip_json(&mut zip, "manifest.json")?;
    if !(BACKUP_MIN_FORMAT_VERSION..=BACKUP_FORMAT_VERSION).contains(&manifest.format_version) {
        return Err(format!(
            "Unsupported backup format version: {}",
            manifest.format_version
        ));
    }
    if manifest.db_sha256.len() != 64 || !manifest.db_sha256.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err("Backup manifest has an invalid database checksum".into());
    }

    let mut entries_key: Option<Zeroizing<[u8; 32]>> = None;
    let backup_key = if manifest.encrypted {
        let pass = passphrase
            .filter(|p| !p.is_empty())
            .ok_or_else(|| "Backup is encrypted; a passphrase is required".to_owned())?;
        let salt_hex = manifest
            .kdf_salt_hex
            .as_deref()
            .ok_or_else(|| "Encrypted backup manifest is missing KDF salt".to_owned())?;
        let salt = hex_decode(salt_hex)?;
        if salt.is_empty() || salt.len() > 64 {
            return Err("Encrypted backup manifest has an invalid KDF salt length".into());
        }
        let rounds = manifest
            .kdf_rounds
            .ok_or_else(|| "Encrypted backup manifest is missing KDF rounds".to_owned())?;
        if rounds == 0 || rounds > MAX_KDF_ROUNDS {
            return Err(format!("Backup KDF rounds out of allowed range: {rounds}"));
        }
        if manifest.format_version >= 2 {
            entries_key = Some(derive_entries_key(pass, &salt, rounds));
        }
        Some(derive_sqlcipher_key(pass, &salt, rounds))
    } else {
        None
    };

    let target_parent = target_db
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "Target archive path has no parent directory".to_owned())?;
    fs::create_dir_all(target_parent)
        .map_err(|e| format!("Could not create target archive directory: {e}"))?;

    let staging_dir = tempfile::Builder::new()
        .prefix(".zfbackup-restore-")
        .tempdir_in(target_parent)
        .map_err(|e| format!("Could not create restore staging directory: {e}"))?
        .keep();
    let staged_db = restoring_path_for(target_db);

    let result = (|| -> Result<PreparedRestore, String> {
        let extracted_db = staging_dir.join("archive.db");
        extract_zip_entry(&mut zip, "archive.db", &extracted_db)?;

        let actual_sha256 = sha256_file(&extracted_db)?;
        if !actual_sha256.eq_ignore_ascii_case(&manifest.db_sha256) {
            return Err("Backup archive.db SHA-256 checksum mismatch".into());
        }

        if !manifest.encrypted && !is_sqlite_plaintext(&extracted_db)? {
            return Err("Manifest says unencrypted, but archive.db is not plaintext SQLite".into());
        }

        let extracted_conn =
            open_and_verify_db(&extracted_db, backup_key.as_deref()).map_err(|e| {
                if manifest.encrypted {
                    format!(
                        "Could not unlock encrypted backup (wrong passphrase or corrupted DB): {e}"
                    )
                } else {
                    format!("Could not verify backup database: {e}")
                }
            })?;

        // Ensure core ZapFast archive tables exist before replacing live history.
        let _ = query_count(&extracted_conn, "SELECT COUNT(*) FROM chats")
            .map_err(|e| format!("Backup database is missing chats table: {e}"))?;
        let _ = query_count(&extracted_conn, "SELECT COUNT(*) FROM messages")
            .map_err(|e| format!("Backup database is missing messages table: {e}"))?;

        if staged_db.exists() {
            let _ = fs::remove_file(&staged_db);
        }
        sqlcipher_export_db(&extracted_conn, &staged_db, Some(target_key))?;
        drop(extracted_conn);

        // Verify the locally re-encrypted staged database before accepting it.
        let verified_staged = open_and_verify_db(&staged_db, Some(target_key))?;
        drop(verified_staged);
        sync_file(&staged_db)?;

        // Discard the intermediate backup-keyed / plaintext DB copy immediately.
        let _ = fs::remove_file(&extracted_db);

        let mut extracted_media_dir: Option<PathBuf> = None;
        let mut extracted_stickers_dir: Option<PathBuf> = None;
        let mut extracted_statuses_file: Option<PathBuf> = None;

        for index in 0..zip.len() {
            let mut entry = zip
                .by_index(index)
                .map_err(|e| format!("Could not read ZIP entry {index}: {e}"))?;
            if entry.is_dir() {
                continue;
            }
            let raw_name = entry
                .name()
                .map(|n| n.into_owned())
                .map_err(|e| format!("Invalid ZIP entry filename: {e}"))?;
            let rel = validate_zip_path(&raw_name, entry.enclosed_name())?;

            if rel == Path::new("statuses.json") {
                let dst = staging_dir.join("statuses.json");
                copy_zip_entry_with_key(&mut entry, &dst, entries_key.as_deref(), &raw_name)?;
                extracted_statuses_file = Some(dst);
            } else if rel.starts_with("stickers") {
                let dst = staging_dir.join(&rel);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Could not create sticker staging dir: {e}"))?;
                }
                copy_zip_entry_with_key(&mut entry, &dst, entries_key.as_deref(), &raw_name)?;
                extracted_stickers_dir = Some(staging_dir.join("stickers"));
            } else if rel.starts_with("media") {
                let dst = staging_dir.join(&rel);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("Could not create media staging dir: {e}"))?;
                }
                copy_zip_entry_with_key(&mut entry, &dst, entries_key.as_deref(), &raw_name)?;
                extracted_media_dir = Some(staging_dir.join("media"));
            }
        }

        Ok(PreparedRestore {
            staged_db: staged_db.clone(),
            staging_dir: staging_dir.clone(),
            manifest,
            media_dir: extracted_media_dir,
            stickers_dir: extracted_stickers_dir,
            statuses_file: extracted_statuses_file,
        })
    })();

    if result.is_err() {
        let _ = fs::remove_file(&staged_db);
        let _ = fs::remove_dir_all(&staging_dir);
    }
    result
}

/// Atomically swaps a [`PreparedRestore`] into the live account paths, moving
/// any existing archive database (+ WAL/SHM sidecars) aside to
/// `archive-pre-restore-<ts>.db`, copying optional stickers/statuses/media,
/// and removing the temporary staging directory.
pub fn finalize_restore_files(
    prepared: &PreparedRestore,
    target_db: &Path,
    media_dir: &Path,
    stickers_dir: &Path,
    statuses_file: &Path,
) -> Result<BackupResult, String> {
    if !prepared.staged_db.is_file() {
        return Err("Staged restore database does not exist".into());
    }
    let parent = target_db
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "Target archive path has no parent directory".to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Could not create target archive directory: {e}"))?;

    let mut moved_aside: Option<PathBuf> = None;
    if target_db.exists() {
        let aside = unique_pre_restore_path(parent);
        fs::rename(target_db, &aside)
            .map_err(|e| format!("Could not move existing archive aside: {e}"))?;
        for suffix in ["-wal", "-shm"] {
            let sidecar = append_os_suffix(target_db, suffix);
            if sidecar.exists() {
                let aside_sidecar = append_os_suffix(&aside, suffix);
                let _ = fs::rename(&sidecar, &aside_sidecar);
            }
        }
        moved_aside = Some(aside);
    } else {
        for suffix in ["-wal", "-shm"] {
            let sidecar = append_os_suffix(target_db, suffix);
            if sidecar.exists() {
                let _ = fs::remove_file(&sidecar);
            }
        }
    }

    if let Err(err) = fs::rename(&prepared.staged_db, target_db) {
        if let Some(aside) = moved_aside {
            let _ = fs::rename(&aside, target_db);
            for suffix in ["-wal", "-shm"] {
                let aside_sidecar = append_os_suffix(&aside, suffix);
                if aside_sidecar.exists() {
                    let _ = fs::rename(&aside_sidecar, append_os_suffix(target_db, suffix));
                }
            }
        }
        return Err(format!("Could not move restored archive into place: {err}"));
    }
    sync_parent_dir(target_db);

    let sticker_files = match &prepared.stickers_dir {
        Some(src) if src.is_dir() => copy_dir_recursive(src, stickers_dir, true)?,
        _ => 0,
    };

    if let Some(src_statuses) = &prepared.statuses_file
        && src_statuses.is_file()
    {
        if let Some(st_parent) = statuses_file.parent()
            && !st_parent.as_os_str().is_empty()
        {
            fs::create_dir_all(st_parent)
                .map_err(|e| format!("Could not create statuses directory: {e}"))?;
        }
        let raw_statuses = fs::read_to_string(src_statuses)
            .map_err(|e| format!("Could not read staged statuses.json: {e}"))?;
        let sealed_statuses = if crate::archive::is_encrypted_blob(&raw_statuses) {
            raw_statuses
        } else {
            crate::archive::encrypt_sensitive_text(&raw_statuses)
                .map_err(|e| format!("Could not encrypt restored statuses.json: {e}"))?
        };
        let mut tmp = tempfile::NamedTempFile::new_in(
            statuses_file
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new(".")),
        )
        .map_err(|e| format!("Could not stage statuses.json: {e}"))?;
        tmp.as_file_mut()
            .write_all(sealed_statuses.as_bytes())
            .map_err(|e| format!("Could not copy statuses.json: {e}"))?;
        tmp.as_file()
            .sync_all()
            .map_err(|e| format!("Could not flush statuses.json: {e}"))?;
        tmp.persist(statuses_file)
            .map_err(|e| format!("Could not write statuses.json: {}", e.error))?;
    }

    let media_files = match &prepared.media_dir {
        Some(src) if src.is_dir() => copy_dir_recursive(src, media_dir, true)?,
        _ => 0,
    };

    let _ = fs::remove_dir_all(&prepared.staging_dir);

    let total_bytes = fs::metadata(target_db).map(|m| m.len()).unwrap_or(0);

    Ok(BackupResult {
        path: target_db.to_path_buf(),
        chat_count: prepared.manifest.chat_count,
        message_count: prepared.manifest.message_count,
        media_files,
        sticker_files,
        total_bytes,
        encrypted: prepared.manifest.encrypted,
    })
}

/// Cleans up a [`PreparedRestore`] if the caller aborts before finalizing.
pub fn discard_prepared_restore(prepared: &PreparedRestore) {
    let _ = fs::remove_file(&prepared.staged_db);
    let _ = fs::remove_dir_all(&prepared.staging_dir);
}

// ---------------------------------------------------------------------------
// Shared crypto, SQLCipher, and ZIP helpers (reused by `archive::transfer`)
// ---------------------------------------------------------------------------

pub(super) fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(super) fn generate_salt() -> Result<[u8; 16], String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| format!("Could not generate random salt: {e}"))?;
    Ok(salt)
}

pub(super) fn derive_sqlcipher_key(
    passphrase: &str,
    salt: &[u8],
    rounds: u32,
) -> Zeroizing<[u8; 32]> {
    let iterations = NonZeroU32::new(rounds.max(1)).expect("at least one PBKDF2 round");
    let mut key = Zeroizing::new([0u8; 32]);
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        iterations,
        salt,
        passphrase.as_bytes(),
        key.as_mut(),
    );
    key
}

/// Entry payload key, domain-separated from the SQLCipher key so the same
/// passphrase never reuses a key across two cryptographic constructions.
pub(super) fn derive_entries_key(
    passphrase: &str,
    salt: &[u8],
    rounds: u32,
) -> Zeroizing<[u8; 32]> {
    let mut domain_salt = Vec::with_capacity(salt.len() + 16);
    domain_salt.extend_from_slice(salt);
    domain_salt.extend_from_slice(b":bundle-entries");
    derive_sqlcipher_key(passphrase, &domain_salt, rounds)
}

fn entry_nonce(prefix: &[u8; 8], counter: u32) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..8].copy_from_slice(prefix);
    nonce[8..].copy_from_slice(&counter.to_be_bytes());
    nonce
}

fn entry_aad(entry_name: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(entry_name.len() + 5);
    aad.extend_from_slice(BUNDLE_ENTRY_MAGIC);
    aad.extend_from_slice(entry_name.as_bytes());
    aad
}

/// Writes one payload entry encrypted with AES-256-GCM in bounded chunks:
/// `ZFB2`, an 8-byte nonce prefix, then length-prefixed encrypted chunks and
/// a final encrypted zero-length chunk.
pub(super) fn write_encrypted_bytes_to_zip<W: Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    entry_name: &str,
    bytes: &[u8],
    key: &[u8; 32],
    method: zip::CompressionMethod,
) -> Result<(), String> {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    zip.start_file(
        entry_name,
        SimpleFileOptions::default()
            .large_file(true)
            .compression_method(method),
    )
    .map_err(|e| format!("Could not start ZIP entry {entry_name}: {e}"))?;
    zip.write_all(BUNDLE_ENTRY_MAGIC)
        .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
    let mut prefix = [0u8; 8];
    getrandom::fill(&mut prefix)
        .map_err(|e| format!("Could not generate entry nonce for {entry_name}: {e}"))?;
    zip.write_all(&prefix)
        .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
    let unbound = UnboundKey::new(&AES_256_GCM, key)
        .map_err(|_| format!("Invalid entry encryption key for {entry_name}"))?;
    let aead = LessSafeKey::new(unbound);
    let aad = entry_aad(entry_name);
    let mut offset = 0usize;
    let mut counter = 0u32;
    loop {
        let end = (offset + BUNDLE_ENTRY_CHUNK).min(bytes.len());
        let chunk = &bytes[offset..end];
        let mut in_out = chunk.to_vec();
        let nonce_bytes = entry_nonce(&prefix, counter);
        aead.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(&aad),
            &mut in_out,
        )
        .map_err(|_| format!("Could not encrypt ZIP entry {entry_name}"))?;
        zip.write_all(&(chunk.len() as u32).to_le_bytes())
            .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
        zip.write_all(&in_out)
            .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
        counter = counter
            .checked_add(1)
            .ok_or_else(|| format!("ZIP entry {entry_name} is too large"))?;
        if chunk.is_empty() {
            break;
        }
        offset = end;
    }
    Ok(())
}

pub(super) fn write_encrypted_file_to_zip<W: Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    entry_name: &str,
    source: &Path,
    key: &[u8; 32],
    method: zip::CompressionMethod,
) -> Result<(), String> {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    let mut file = fs::File::open(source)
        .map_err(|e| format!("Could not open {} for packing: {e}", source.display()))?;
    zip.start_file(
        entry_name,
        SimpleFileOptions::default()
            .large_file(true)
            .compression_method(method),
    )
    .map_err(|e| format!("Could not start ZIP entry {entry_name}: {e}"))?;
    zip.write_all(BUNDLE_ENTRY_MAGIC)
        .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
    let mut prefix = [0u8; 8];
    getrandom::fill(&mut prefix)
        .map_err(|e| format!("Could not generate entry nonce for {entry_name}: {e}"))?;
    zip.write_all(&prefix)
        .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
    let unbound = UnboundKey::new(&AES_256_GCM, key)
        .map_err(|_| format!("Invalid entry encryption key for {entry_name}"))?;
    let aead = LessSafeKey::new(unbound);
    let aad = entry_aad(entry_name);
    let mut buffer = vec![0u8; BUNDLE_ENTRY_CHUNK];
    let mut counter = 0u32;
    loop {
        let mut read = 0usize;
        while read < buffer.len() {
            let n = file
                .read(&mut buffer[read..])
                .map_err(|e| format!("Could not read {} for packing: {e}", source.display()))?;
            if n == 0 {
                break;
            }
            read += n;
        }
        let chunk = &buffer[..read];
        let mut in_out = chunk.to_vec();
        let nonce_bytes = entry_nonce(&prefix, counter);
        aead.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(&aad),
            &mut in_out,
        )
        .map_err(|_| format!("Could not encrypt ZIP entry {entry_name}"))?;
        zip.write_all(&(chunk.len() as u32).to_le_bytes())
            .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
        zip.write_all(&in_out)
            .map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
        counter = counter
            .checked_add(1)
            .ok_or_else(|| format!("ZIP entry {entry_name} is too large"))?;
        if read == 0 {
            break;
        }
    }
    Ok(())
}

pub(super) fn copy_zip_entry_with_key(
    entry: &mut impl Read,
    dest: &Path,
    key: Option<&[u8; 32]>,
    entry_name: &str,
) -> Result<(), String> {
    if let Some(key) = key {
        return decrypt_zip_entry_to_file(entry, dest, key, entry_name);
    }
    copy_zip_file(entry, dest)
}

pub(super) fn decrypt_zip_entry_to_file(
    entry: &mut impl Read,
    dest: &Path,
    key: &[u8; 32],
    entry_name: &str,
) -> Result<(), String> {
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create extraction directory: {e}"))?;
    }
    let mut magic = [0u8; 4];
    entry
        .read_exact(&mut magic)
        .map_err(|e| format!("Could not read encrypted entry {entry_name}: {e}"))?;
    if &magic != BUNDLE_ENTRY_MAGIC {
        return Err(format!("Invalid encrypted entry header for {entry_name}"));
    }
    let mut prefix = [0u8; 8];
    entry
        .read_exact(&mut prefix)
        .map_err(|e| format!("Could not read encrypted entry nonce for {entry_name}: {e}"))?;
    let unbound = UnboundKey::new(&AES_256_GCM, key)
        .map_err(|_| format!("Invalid entry encryption key for {entry_name}"))?;
    let aead = LessSafeKey::new(unbound);
    let aad = entry_aad(entry_name);
    let mut out = fs::File::create(dest)
        .map_err(|e| format!("Could not create extracted file {}: {e}", dest.display()))?;
    let mut counter = 0u32;
    loop {
        let mut len_bytes = [0u8; 4];
        entry
            .read_exact(&mut len_bytes)
            .map_err(|e| format!("Truncated encrypted entry {entry_name}: {e}"))?;
        let len = u32::from_le_bytes(len_bytes) as usize;
        if len > BUNDLE_ENTRY_CHUNK {
            return Err(format!("Encrypted entry {entry_name} chunk is too large"));
        }
        let mut ciphertext = vec![0u8; len + BUNDLE_ENTRY_TAG];
        entry
            .read_exact(&mut ciphertext)
            .map_err(|e| format!("Truncated encrypted entry {entry_name}: {e}"))?;
        let nonce_bytes = entry_nonce(&prefix, counter);
        let plaintext = aead
            .open_in_place(
                Nonce::assume_unique_for_key(nonce_bytes),
                Aad::from(&aad),
                &mut ciphertext,
            )
            .map_err(|_| {
                format!("Could not decrypt {entry_name} (wrong passphrase or corrupted bundle)")
            })?;
        if len == 0 {
            break;
        }
        out.write_all(plaintext)
            .map_err(|e| format!("Could not extract file {}: {e}", dest.display()))?;
        counter = counter
            .checked_add(1)
            .ok_or_else(|| format!("Encrypted entry {entry_name} is too large"))?;
    }
    out.sync_all()
        .map_err(|e| format!("Could not flush extracted file {}: {e}", dest.display()))?;
    Ok(())
}

pub(super) fn key_literal(key: &[u8; 32]) -> Zeroizing<String> {
    use std::fmt::Write as _;
    let mut literal = Zeroizing::new(String::with_capacity(67));
    literal.push_str("x'");
    for byte in key {
        let _ = write!(&mut *literal, "{byte:02x}");
    }
    literal.push('\'');
    literal
}

pub(super) fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub(super) fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err("Invalid hex string length".into());
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).map_err(|_| "Invalid UTF-8 in hex string".to_owned())?;
        let val = u8::from_str_radix(s, 16).map_err(|_| "Invalid hex character".to_owned())?;
        out.push(val);
    }
    Ok(out)
}

pub(super) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Could not open file for hashing: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|e| format!("Could not read file for hashing: {e}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

pub(super) fn is_sqlite_plaintext(path: &Path) -> Result<bool, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Could not inspect database header: {e}"))?;
    let len = file
        .metadata()
        .map_err(|e| format!("Could not read database metadata: {e}"))?
        .len();
    if len < 16 {
        return Ok(false);
    }
    let mut header = [0u8; 16];
    file.read_exact(&mut header)
        .map_err(|e| format!("Could not read database header: {e}"))?;
    Ok(&header == SQLITE_HEADER)
}

pub(super) fn private_file(path: &Path) -> Result<(), String> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(|e| format!("Could not create private database file: {e}"))?
        .sync_all()
        .map_err(|e| format!("Could not flush private database file: {e}"))?;
    Ok(())
}

/// Opens an existing database without creating one, applying an optional
/// SQLCipher raw key and verifying that page 1 is readable.
pub(super) fn open_db_for_export(
    path: &Path,
    key: Option<&[u8; 32]>,
) -> Result<Connection, String> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("Could not open source database: {e}"))?;
    unlock_and_configure(&conn, key)?;
    Ok(conn)
}

/// Opens an existing database, applies an optional SQLCipher key, and runs
/// `PRAGMA integrity_check` to verify it equals `"ok"`.
pub(super) fn open_and_verify_db(
    path: &Path,
    key: Option<&[u8; 32]>,
) -> Result<Connection, String> {
    let conn = open_db_for_export(path, key)?;
    verify_integrity(&conn)?;
    Ok(conn)
}

fn unlock_and_configure(conn: &Connection, key: Option<&[u8; 32]>) -> Result<(), String> {
    conn.pragma_update(None, "busy_timeout", 5_000)
        .map_err(|e| format!("Could not set busy_timeout: {e}"))?;
    if let Some(key) = key {
        conn.pragma_update(None, "key", &*key_literal(key))
            .map_err(|e| format!("Could not apply SQLCipher key: {e}"))?;
        let cipher_version: String = conn
            .query_row("PRAGMA cipher_version", [], |row| row.get(0))
            .map_err(|e| format!("SQLCipher is unavailable: {e}"))?;
        if cipher_version.is_empty() {
            return Err("This build does not support SQLCipher encryption".into());
        }
    }
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| {
        row.get::<_, i64>(0)
    })
    .map_err(|e| format!("Database could not be read: {e}"))?;
    conn.pragma_update(None, "temp_store", "MEMORY")
        .map_err(|e| format!("Could not configure temp_store: {e}"))?;
    Ok(())
}

pub(super) fn verify_integrity(conn: &Connection) -> Result<(), String> {
    let result: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| format!("PRAGMA integrity_check failed: {e}"))?;
    if result != "ok" {
        return Err(format!("Database integrity check failed: {result}"));
    }
    Ok(())
}

/// Runs `sqlcipher_export` from `source` to a freshly created `dest_path`,
/// encrypting with `dest_key` (or plaintext `KEY ''` when `None`), while
/// preserving `user_version` and `application_id`.
pub(super) fn sqlcipher_export_db(
    source: &Connection,
    dest_path: &Path,
    dest_key: Option<&[u8; 32]>,
) -> Result<(), String> {
    if let Some(parent) = dest_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create export DB directory: {e}"))?;
    }
    private_file(dest_path)?;
    let dest_str = dest_path
        .to_str()
        .ok_or_else(|| "Export database path is not valid UTF-8".to_owned())?;
    let key_param: Zeroizing<String> = match dest_key {
        Some(key) => key_literal(key),
        None => Zeroizing::new(String::new()),
    };

    source
        .execute(
            "ATTACH DATABASE ?1 AS zf_export KEY ?2",
            rusqlite::params![dest_str, &*key_param],
        )
        .map_err(|e| format!("Could not attach export database: {e}"))?;

    let export_res = (|| -> Result<(), String> {
        source
            .query_row("SELECT sqlcipher_export('zf_export')", [], |_| Ok(()))
            .map_err(|e| format!("sqlcipher_export failed: {e}"))?;
        for pragma in ["user_version", "application_id"] {
            let value: i64 = source
                .pragma_query_value(None, pragma, |row| row.get(0))
                .map_err(|e| format!("Could not read {pragma}: {e}"))?;
            source
                .pragma_update(Some("zf_export"), pragma, value)
                .map_err(|e| format!("Could not preserve {pragma}: {e}"))?;
        }
        Ok(())
    })();

    let detach_res = source
        .execute_batch("DETACH DATABASE zf_export")
        .map_err(|e| format!("Could not detach export database: {e}"));

    export_res?;
    detach_res?;
    Ok(())
}

pub(super) fn query_count(conn: &Connection, sql: &str) -> Result<usize, String> {
    let count: i64 = conn
        .query_row(sql, [], |row| row.get(0))
        .map_err(|e| format!("Count query failed: {e}"))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

pub(super) fn validate_zip_path(raw: &str, enclosed: Option<PathBuf>) -> Result<PathBuf, String> {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.contains('\0')
        || raw.contains('\\')
    {
        return Err(format!("Unsafe ZIP archive entry path: {raw}"));
    }
    let rel = enclosed.ok_or_else(|| format!("Unsafe ZIP archive entry path: {raw}"))?;
    if rel.is_absolute() {
        return Err(format!("Unsafe absolute ZIP archive path: {raw}"));
    }
    for component in rel.components() {
        match component {
            Component::Normal(_) => {}
            _ => return Err(format!("Unsafe ZIP archive path component: {raw}")),
        }
    }
    Ok(rel)
}

pub(super) fn validate_all_zip_entries<R: Read + io::Seek>(
    zip: &mut zip::ZipArchive<R>,
) -> Result<(), String> {
    const S_IFMT: u32 = 0o170000;
    const S_IFLNK: u32 = 0o120000;
    for index in 0..zip.len() {
        let entry = zip
            .by_index(index)
            .map_err(|e| format!("Could not inspect ZIP entry {index}: {e}"))?;
        let raw_name = entry
            .name()
            .map(|n| n.into_owned())
            .map_err(|e| format!("Invalid ZIP entry name at index {index}: {e}"))?;
        if entry.unix_mode().is_some_and(|m| (m & S_IFMT) == S_IFLNK) {
            return Err(format!(
                "ZIP archive contains forbidden symlink: {raw_name}"
            ));
        }
        let _ = validate_zip_path(&raw_name, entry.enclosed_name())?;
    }
    Ok(())
}

pub(super) fn read_zip_json<R: Read + io::Seek, T: serde::de::DeserializeOwned>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<T, String> {
    let entry = zip
        .by_name(name)
        .map_err(|e| format!("Archive is missing {name}: {e}"))?;
    if entry.size() > MAX_MANIFEST_BYTES {
        return Err(format!("{name} exceeds maximum allowed size"));
    }
    let mut bytes = Vec::new();
    entry
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read {name}: {e}"))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!("{name} exceeds maximum allowed size"));
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("Invalid {name} JSON: {e}"))
}

pub(super) fn extract_zip_entry<R: Read + io::Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    dest: &Path,
) -> Result<(), String> {
    let mut entry = zip
        .by_name(name)
        .map_err(|e| format!("Archive is missing {name}: {e}"))?;
    copy_zip_file(&mut entry, dest)
}

pub(super) fn copy_zip_file(entry: &mut impl Read, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create extraction directory: {e}"))?;
    }
    let mut out = fs::File::create(dest)
        .map_err(|e| format!("Could not create extracted file {}: {e}", dest.display()))?;
    io::copy(entry, &mut out)
        .map_err(|e| format!("Could not extract file {}: {e}", dest.display()))?;
    out.sync_all()
        .map_err(|e| format!("Could not flush extracted file {}: {e}", dest.display()))?;
    Ok(())
}

pub(super) fn write_file_to_zip<W: Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    entry_name: &str,
    source: &Path,
    method: zip::CompressionMethod,
) -> Result<(), String> {
    let mut file = fs::File::open(source)
        .map_err(|e| format!("Could not open {} for packing: {e}", source.display()))?;
    zip.start_file(
        entry_name,
        SimpleFileOptions::default()
            .large_file(true)
            .compression_method(method),
    )
    .map_err(|e| format!("Could not start ZIP entry {entry_name}: {e}"))?;
    io::copy(&mut file, zip).map_err(|e| format!("Could not write ZIP entry {entry_name}: {e}"))?;
    Ok(())
}

fn add_dir_to_zip<W: Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    root: &Path,
    zip_prefix: &str,
    method: zip::CompressionMethod,
    entries_key: Option<&[u8; 32]>,
) -> Result<usize, String> {
    let mut files = Vec::new();
    collect_regular_files(root, root, &mut files)?;
    files.sort();
    let mut count = 0usize;
    for rel in files {
        let full = root.join(&rel);
        let entry_name = format!("{zip_prefix}/{}", path_to_zip_slashes(&rel)?);
        match entries_key {
            Some(key) => write_encrypted_file_to_zip(zip, &entry_name, &full, key, method)?,
            None => write_file_to_zip(zip, &entry_name, &full, method)?,
        }
        count += 1;
    }
    Ok(count)
}

fn collect_regular_files(
    root: &Path,
    current: &Path,
    out: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let entries = fs::read_dir(current)
        .map_err(|e| format!("Could not read directory {}: {e}", current.display()))?;
    for entry in entries {
        let entry =
            entry.map_err(|e| format!("Could not list directory {}: {e}", current.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("Could not inspect entry {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_regular_files(root, &path, out)?;
        } else if file_type.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|e| format!("Could not compute relative path: {e}"))?;
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

fn path_to_zip_slashes(rel: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(s) => {
                let text = s
                    .to_str()
                    .ok_or_else(|| "Non-UTF-8 path component in archive".to_owned())?;
                parts.push(text);
            }
            _ => return Err("Unexpected non-normal path component while packing ZIP".into()),
        }
    }
    Ok(parts.join("/"))
}

fn copy_dir_recursive(src: &Path, dst: &Path, overwrite: bool) -> Result<usize, String> {
    fs::create_dir_all(dst)
        .map_err(|e| format!("Could not create directory {}: {e}", dst.display()))?;
    let mut files = Vec::new();
    collect_regular_files(src, src, &mut files)?;
    let mut copied = 0usize;
    for rel in files {
        let from = src.join(&rel);
        let to = dst.join(&rel);
        if !overwrite && to.exists() {
            continue;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create directory {}: {e}", parent.display()))?;
        }
        fs::copy(&from, &to)
            .map_err(|e| format!("Could not restore file {}: {e}", to.display()))?;
        copied += 1;
    }
    Ok(copied)
}

fn restoring_path_for(target_db: &Path) -> PathBuf {
    append_os_suffix(target_db, ".restoring")
}

fn unique_pre_restore_path(parent: &Path) -> PathBuf {
    let ts = now_unix_secs();
    let candidate = parent.join(format!("archive-pre-restore-{ts}.db"));
    if !candidate.exists() {
        return candidate;
    }
    for n in 1..10_000 {
        let next = parent.join(format!("archive-pre-restore-{ts}-{n}.db"));
        if !next.exists() {
            return next;
        }
    }
    parent.join(format!("archive-pre-restore-{ts}-overflow.db"))
}

fn append_os_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = OsString::from(path.as_os_str());
    os.push(suffix);
    PathBuf::from(os)
}

pub(super) fn sync_file(path: &Path) -> Result<(), String> {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| format!("Could not open {} for fsync: {e}", path.display()))?
        .sync_all()
        .map_err(|e| format!("Could not fsync {}: {e}", path.display()))
}

pub(super) fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Ok(dir) = fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Archive;
    use crate::archive::tests::message;

    fn populate_encrypted_archive(db_path: &Path, key: &[u8; 32]) -> Archive {
        let archive = Archive::open_encrypted_for_test(db_path, key).unwrap();
        archive
            .connection
            .execute_batch("PRAGMA user_version = 7; PRAGMA application_id = 1337;")
            .unwrap();
        archive.ensure_chat("1@s.whatsapp.net", "Alice").unwrap();
        archive.ensure_chat("2@g.us", "Friends").unwrap();
        archive
            .insert_message(
                &message("1@s.whatsapp.net", "m1", 1000, false),
                Some(b"raw-1"),
            )
            .unwrap();
        archive
            .insert_message(&message("2@g.us", "m2", 2000, true), Some(b"raw-2"))
            .unwrap();
        archive
    }

    #[test]
    fn encrypted_backup_and_restore_round_trip_preserves_data_and_pragmas() {
        let src_dir = tempfile::tempdir().unwrap();
        let src_db = src_dir.path().join("archive.db");
        let src_media = src_dir.path().join("media");
        let src_stickers = src_dir.path().join("stickers");
        let src_statuses = src_dir.path().join("statuses.json");
        fs::create_dir_all(&src_media).unwrap();
        fs::create_dir_all(&src_stickers).unwrap();
        fs::write(src_media.join("photo.jpg"), b"jpeg-payload").unwrap();
        fs::write(src_stickers.join("pack1.webp"), b"webp-payload").unwrap();
        fs::write(&src_statuses, br#"[{"id":"s1"}]"#).unwrap();

        let src_key = [11u8; 32];
        // Keep the source archive open in WAL mode with uncheckpointed data to verify live export.
        let src_archive = populate_encrypted_archive(&src_db, &src_key);
        src_archive
            .connection
            .execute_batch("PRAGMA wal_autocheckpoint = 0;")
            .unwrap();
        src_archive
            .insert_message(&message("1@s.whatsapp.net", "m3-wal", 3000, false), None)
            .unwrap();

        let bundle = src_dir.path().join("account.zfbackup");
        let exported = export_backup_with_key(
            &src_db,
            &src_key,
            &src_media,
            &src_stickers,
            &src_statuses,
            Some("5511999998888"),
            &bundle,
            &BackupOptions {
                passphrase: Some("hunter2-secret".into()),
                include_media: true,
                include_stickers: true,
            },
        )
        .unwrap();

        assert!(exported.encrypted);
        assert_eq!(exported.chat_count, 2);
        assert_eq!(exported.message_count, 3);
        assert_eq!(exported.media_files, 1);
        assert_eq!(exported.sticker_files, 1);
        assert!(exported.total_bytes > 0);
        drop(src_archive);

        // Wrong passphrase must be rejected before creating persistent files.
        let dst_dir = tempfile::tempdir().unwrap();
        let dst_db = dst_dir.path().join("archive.db");
        let dst_key = [22u8; 32];
        let wrong = prepare_restore_with_key(&bundle, Some("wrong-pass"), &dst_db, &dst_key);
        assert!(wrong.is_err());
        assert!(!dst_db.exists());
        assert!(!restoring_path_for(&dst_db).exists());

        // Missing passphrase on encrypted backup must also be rejected.
        assert!(prepare_restore_with_key(&bundle, None, &dst_db, &dst_key).is_err());

        // Existing destination DB should be moved aside to archive-pre-restore-<ts>.db.
        let existing = Archive::open_encrypted_for_test(&dst_db, &dst_key).unwrap();
        existing.ensure_chat("old@s.whatsapp.net", "Old").unwrap();
        drop(existing);

        let prepared =
            prepare_restore_with_key(&bundle, Some("hunter2-secret"), &dst_db, &dst_key).unwrap();
        assert_eq!(prepared.manifest.me_pn.as_deref(), Some("5511999998888"));
        assert!(prepared.staged_db.is_file());

        let dst_media = dst_dir.path().join("media");
        let dst_stickers = dst_dir.path().join("stickers");
        let dst_statuses = dst_dir.path().join("statuses.json");
        let restored =
            finalize_restore_files(&prepared, &dst_db, &dst_media, &dst_stickers, &dst_statuses)
                .unwrap();
        assert_eq!(restored.chat_count, 2);
        assert_eq!(restored.message_count, 3);
        assert_eq!(restored.media_files, 1);
        assert_eq!(restored.sticker_files, 1);
        assert!(!prepared.staging_dir.exists());
        assert!(!prepared.staged_db.exists());

        // Verify pre-restore backup exists.
        let aside_exists = fs::read_dir(dst_dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("archive-pre-restore-")
            });
        assert!(aside_exists);

        // Verify restored DB unlocks with destination's own local key and passes integrity_check.
        let reopened = Archive::open_encrypted_for_test(&dst_db, &dst_key).unwrap();
        let integrity: String = reopened
            .connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        assert_eq!(
            reopened
                .connection
                .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            7
        );
        assert_eq!(
            reopened
                .connection
                .pragma_query_value(None, "application_id", |r| r.get::<_, i64>(0))
                .unwrap(),
            1337
        );
        assert!(
            reopened
                .message("1@s.whatsapp.net", "m1")
                .unwrap()
                .is_some()
        );
        assert!(
            reopened
                .message("1@s.whatsapp.net", "m3-wal")
                .unwrap()
                .is_some()
        );
        assert!(reopened.message("2@g.us", "m2").unwrap().is_some());
        assert!(reopened.chat("old@s.whatsapp.net").unwrap().is_none());

        assert_eq!(
            fs::read(dst_media.join("photo.jpg")).unwrap(),
            b"jpeg-payload"
        );
        assert_eq!(
            fs::read(dst_stickers.join("pack1.webp")).unwrap(),
            b"webp-payload"
        );
        let restored_statuses = fs::read_to_string(&dst_statuses).unwrap();
        assert!(crate::archive::is_encrypted_blob(&restored_statuses));
        assert_eq!(
            crate::archive::decrypt_sensitive_text(&restored_statuses).unwrap(),
            r#"[{"id":"s1"}]"#
        );
    }

    #[test]
    fn unencrypted_backup_round_trip_produces_plaintext_db_and_reencrypts_on_restore() {
        let src_dir = tempfile::tempdir().unwrap();
        let src_db = src_dir.path().join("archive.db");
        let src_key = [33u8; 32];
        let src_archive = populate_encrypted_archive(&src_db, &src_key);
        drop(src_archive);

        let bundle = src_dir.path().join("plain.zfbackup");
        let exported = export_backup_with_key(
            &src_db,
            &src_key,
            &src_dir.path().join("no-media"),
            &src_dir.path().join("no-stickers"),
            &src_dir.path().join("no-statuses.json"),
            None,
            &bundle,
            &BackupOptions {
                passphrase: Some(String::new()),
                include_media: false,
                include_stickers: false,
            },
        )
        .unwrap();
        assert!(!exported.encrypted);
        assert_eq!(exported.chat_count, 2);
        assert_eq!(exported.message_count, 2);

        // Check archive.db inside ZIP is actually plaintext SQLite.
        {
            let mut zip = zip::ZipArchive::new(fs::File::open(&bundle).unwrap()).unwrap();
            let mut entry = zip.by_name("archive.db").unwrap();
            let mut header = [0u8; 16];
            entry.read_exact(&mut header).unwrap();
            assert_eq!(&header, SQLITE_HEADER);
        }

        let dst_dir = tempfile::tempdir().unwrap();
        let dst_db = dst_dir.path().join("archive.db");
        let dst_key = [44u8; 32];
        let prepared = prepare_restore_with_key(&bundle, None, &dst_db, &dst_key).unwrap();
        assert!(!prepared.manifest.encrypted);
        assert!(!is_sqlite_plaintext(&prepared.staged_db).unwrap());

        finalize_restore_files(
            &prepared,
            &dst_db,
            &dst_dir.path().join("media"),
            &dst_dir.path().join("stickers"),
            &dst_dir.path().join("statuses.json"),
        )
        .unwrap();

        let reopened = Archive::open_encrypted_for_test(&dst_db, &dst_key).unwrap();
        assert!(
            reopened
                .message("1@s.whatsapp.net", "m1")
                .unwrap()
                .is_some()
        );
        assert!(reopened.message("2@g.us", "m2").unwrap().is_some());
    }

    /// A passphrase-protected backup must not leave media, stickers or
    /// statuses readable in the ZIP, and a wrong passphrase must not restore.
    #[test]
    fn encrypted_backup_encrypts_every_payload_entry() {
        let src_dir = tempfile::tempdir().unwrap();
        let src_db = src_dir.path().join("archive.db");
        let src_media = src_dir.path().join("media");
        let src_stickers = src_dir.path().join("stickers");
        let src_statuses = src_dir.path().join("statuses.json");
        fs::create_dir_all(&src_media).unwrap();
        fs::create_dir_all(&src_stickers).unwrap();
        fs::write(src_media.join("photo.jpg"), b"SECRET-JPEG-PAYLOAD").unwrap();
        fs::write(src_stickers.join("pack.webp"), b"SECRET-WEBP-PAYLOAD").unwrap();
        fs::write(&src_statuses, br#"[{"id":"SECRET-STATUS"}]"#).unwrap();
        let src_key = [91u8; 32];
        drop(populate_encrypted_archive(&src_db, &src_key));

        let bundle = src_dir.path().join("secret.zfbackup");
        let exported = export_backup_with_key(
            &src_db,
            &src_key,
            &src_media,
            &src_stickers,
            &src_statuses,
            None,
            &bundle,
            &BackupOptions {
                passphrase: Some("correct horse".into()),
                include_media: true,
                include_stickers: true,
            },
        )
        .unwrap();
        assert!(exported.encrypted);
        assert_eq!(exported.media_files, 1);
        assert_eq!(exported.sticker_files, 1);

        let raw = fs::read(&bundle).unwrap();
        for marker in [
            b"SECRET-JPEG-PAYLOAD".as_slice(),
            b"SECRET-WEBP-PAYLOAD",
            b"SECRET-STATUS",
        ] {
            assert!(
                !raw.windows(marker.len()).any(|window| window == marker),
                "plaintext leaked into encrypted backup"
            );
        }

        let dst_dir = tempfile::tempdir().unwrap();
        let dst_db = dst_dir.path().join("archive.db");
        let dst_key = [92u8; 32];
        let wrong = prepare_restore_with_key(&bundle, Some("wrong"), &dst_db, &dst_key);
        assert!(wrong.is_err());

        let prepared =
            prepare_restore_with_key(&bundle, Some("correct horse"), &dst_db, &dst_key).unwrap();
        finalize_restore_files(
            &prepared,
            &dst_db,
            &dst_dir.path().join("media"),
            &dst_dir.path().join("stickers"),
            &dst_dir.path().join("statuses.json"),
        )
        .unwrap();
        assert_eq!(
            fs::read(dst_dir.path().join("media/photo.jpg")).unwrap(),
            b"SECRET-JPEG-PAYLOAD"
        );
        assert_eq!(
            fs::read(dst_dir.path().join("stickers/pack.webp")).unwrap(),
            b"SECRET-WEBP-PAYLOAD"
        );
        let statuses = fs::read_to_string(dst_dir.path().join("statuses.json")).unwrap();
        assert!(crate::archive::is_encrypted_blob(&statuses));
    }

    #[test]
    fn rejects_zip_slip_and_checksum_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let evil_zip = dir.path().join("evil.zfbackup");
        {
            let file = fs::File::create(&evil_zip).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            zip.start_file("../escape.txt", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"pwned").unwrap();
            zip.finish().unwrap();
        }
        let target_db = dir.path().join("sub").join("archive.db");
        let err = prepare_restore_with_key(&evil_zip, None, &target_db, &[55u8; 32]).unwrap_err();
        assert!(
            err.to_lowercase().contains("unsafe"),
            "expected zip-slip rejection, got: {err}"
        );
        assert!(!dir.path().join("escape.txt").exists());

        // Checksum mismatch detection.
        let tampered_zip = dir.path().join("tampered.zfbackup");
        {
            let file = fs::File::create(&tampered_zip).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let manifest = BackupManifest {
                format_version: BACKUP_FORMAT_VERSION,
                created_at: 1,
                app_version: "0.0.0".into(),
                me_pn: None,
                chat_count: 0,
                message_count: 0,
                media_files: 0,
                sticker_files: 0,
                encrypted: false,
                kdf_salt_hex: None,
                kdf_rounds: None,
                db_sha256: "0".repeat(64),
                has_statuses: false,
            };
            zip.start_file("manifest.json", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&serde_json::to_vec(&manifest).unwrap())
                .unwrap();
            zip.start_file("archive.db", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"not-a-valid-db").unwrap();
            zip.finish().unwrap();
        }
        let err =
            prepare_restore_with_key(&tampered_zip, None, &target_db, &[55u8; 32]).unwrap_err();
        assert!(
            err.contains("checksum mismatch"),
            "expected checksum mismatch, got: {err}"
        );
    }

    /// Format 1 bundles kept plaintext media, stickers and statuses beside the
    /// encrypted database. Restoring one must still work and re-encrypt the
    /// restored statuses inside the local archive layout.
    #[test]
    fn legacy_format_one_bundle_still_restores_plaintext_attachments() {
        let src_dir = tempfile::tempdir().unwrap();
        let src_db = src_dir.path().join("archive.db");
        let src_key = [61u8; 32];
        drop(populate_encrypted_archive(&src_db, &src_key));

        let passphrase = "legacy-passphrase";
        let salt = [7u8; 16];
        let backup_key = derive_sqlcipher_key(passphrase, &salt, PBKDF2_ROUNDS);
        let exported_db = src_dir.path().join("exported.db");
        let source = open_db_for_export(&src_db, Some(&src_key)).unwrap();
        sqlcipher_export_db(&source, &exported_db, Some(&backup_key)).unwrap();
        drop(source);
        let db_sha256 = sha256_file(&exported_db).unwrap();

        let bundle = src_dir.path().join("legacy.zfbackup");
        {
            let file = fs::File::create(&bundle).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options = SimpleFileOptions::default();
            write_file_to_zip(
                &mut zip,
                "archive.db",
                &exported_db,
                zip::CompressionMethod::Stored,
            )
            .unwrap();
            zip.start_file("statuses.json", options).unwrap();
            zip.write_all(br#"[{"id":"legacy-status"}]"#).unwrap();
            zip.start_file("stickers/pack.webp", options).unwrap();
            zip.write_all(b"legacy-sticker").unwrap();
            zip.start_file("media/photo.jpg", options).unwrap();
            zip.write_all(b"legacy-media").unwrap();
            let manifest = BackupManifest {
                format_version: 1,
                created_at: 1,
                app_version: "0.0.1".into(),
                me_pn: None,
                chat_count: 2,
                message_count: 2,
                media_files: 1,
                sticker_files: 1,
                encrypted: true,
                kdf_salt_hex: Some(hex_encode(&salt)),
                kdf_rounds: Some(PBKDF2_ROUNDS),
                db_sha256,
                has_statuses: true,
            };
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(&serde_json::to_vec_pretty(&manifest).unwrap())
                .unwrap();
            zip.finish().unwrap();
        }

        let dst_dir = tempfile::tempdir().unwrap();
        let dst_db = dst_dir.path().join("archive.db");
        let dst_key = [62u8; 32];
        assert!(
            prepare_restore_with_key(&bundle, Some("wrong"), &dst_db, &dst_key).is_err(),
            "a format 1 encrypted database still requires its passphrase"
        );
        let prepared =
            prepare_restore_with_key(&bundle, Some(passphrase), &dst_db, &dst_key).unwrap();
        assert_eq!(prepared.manifest.format_version, 1);
        finalize_restore_files(
            &prepared,
            &dst_db,
            &dst_dir.path().join("media"),
            &dst_dir.path().join("stickers"),
            &dst_dir.path().join("statuses.json"),
        )
        .unwrap();

        assert_eq!(
            fs::read(dst_dir.path().join("media/photo.jpg")).unwrap(),
            b"legacy-media"
        );
        assert_eq!(
            fs::read(dst_dir.path().join("stickers/pack.webp")).unwrap(),
            b"legacy-sticker"
        );
        let statuses = fs::read_to_string(dst_dir.path().join("statuses.json")).unwrap();
        assert!(crate::archive::is_encrypted_blob(&statuses));
        let reopened = Archive::open_encrypted_for_test(&dst_db, &dst_key).unwrap();
        assert!(
            reopened
                .message("1@s.whatsapp.net", "m1")
                .unwrap()
                .is_some()
        );
        assert!(reopened.message("2@g.us", "m2").unwrap().is_some());
    }

    #[test]
    fn unsupported_backup_format_versions_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target_db = dir.path().join("archive.db");
        for version in [0u32, BACKUP_FORMAT_VERSION + 1] {
            let bundle = dir.path().join(format!("format-{version}.zfbackup"));
            {
                let file = fs::File::create(&bundle).unwrap();
                let mut zip = zip::ZipWriter::new(file);
                let manifest = BackupManifest {
                    format_version: version,
                    created_at: 1,
                    app_version: "0.0.0".into(),
                    me_pn: None,
                    chat_count: 0,
                    message_count: 0,
                    media_files: 0,
                    sticker_files: 0,
                    encrypted: false,
                    kdf_salt_hex: None,
                    kdf_rounds: None,
                    db_sha256: "0".repeat(64),
                    has_statuses: false,
                };
                zip.start_file("manifest.json", SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(&serde_json::to_vec(&manifest).unwrap())
                    .unwrap();
                zip.finish().unwrap();
            }
            let error =
                prepare_restore_with_key(&bundle, None, &target_db, &[63u8; 32]).unwrap_err();
            assert!(
                error.contains(&format!("Unsupported backup format version: {version}")),
                "got: {error}"
            );
        }
    }
}
