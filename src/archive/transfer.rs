//! Encrypted `.zftransfer` device-to-device history export and idempotent merge
//! import.
//!
//! Transfers NEVER copy `session.db` (which holds Signal ratchets bound to one
//! linked device). Instead, they export an encrypted, path-scrubbed
//! `history.db` plus content-addressed `media/<sha256>.<ext>` files, and merge
//! them idempotently into the destination device's live archive.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;

use super::backup::{
    MAX_KDF_ROUNDS, PBKDF2_ROUNDS, copy_zip_entry_with_key, derive_entries_key,
    derive_sqlcipher_key, extract_zip_entry, generate_salt, hex_decode, hex_encode,
    is_sqlite_plaintext, now_unix_secs, open_and_verify_db, open_db_for_export, query_count,
    read_zip_json, sha256_file, sqlcipher_export_db, sync_parent_dir, validate_all_zip_entries,
    validate_zip_path, verify_integrity, write_encrypted_file_to_zip, write_file_to_zip,
};
use super::{Archive, Batch};

pub const TRANSFER_FORMAT_VERSION: u32 = 2;
const TRANSFER_MIN_FORMAT_VERSION: u32 = 1;
pub const MIN_TRANSFER_PASSPHRASE_CHARS: usize = 4;

/// User choices for exporting a `.zftransfer` device-to-device history bundle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferOptions {
    pub passphrase: String,
    pub include_media: bool,
}

/// Summary of a completed `.zftransfer` export.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferExportResult {
    pub path: PathBuf,
    pub chat_count: usize,
    pub message_count: usize,
    pub media_files: usize,
    pub total_bytes: u64,
}

/// Summary of a completed `.zftransfer` merge import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransferImportResult {
    pub chats_merged: usize,
    pub messages_imported: usize,
    pub messages_skipped: usize,
    pub media_copied: usize,
    pub source_me_pn: Option<String>,
}

/// Metadata written to `manifest.json` inside a `.zftransfer` ZIP.
/// Contains zero source machine absolute paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferManifest {
    pub format_version: u32,
    pub created_at: i64,
    pub app_version: String,
    pub source_os: String,
    pub me_pn: Option<String>,
    pub chat_count: usize,
    pub message_count: usize,
    pub media_files: usize,
    pub kdf_salt_hex: String,
    pub kdf_rounds: u32,
    pub db_sha256: String,
    /// Maps portable ZIP paths (`media/<sha256>.<ext>`) to destination file
    /// names (`<sha256>.<ext>`), never exposing source absolute paths.
    #[serde(default)]
    pub media_map: BTreeMap<String, String>,
}

/// Exports history from `source_db` (`archive.db`, NEVER `session.db`) into an
/// encrypted `.zftransfer` ZIP bundle with portable, content-addressed media.
pub fn export_transfer(
    source_db: &Path,
    media_dir: &Path,
    me_pn: Option<&str>,
    dest: &Path,
    options: &TransferOptions,
) -> Result<TransferExportResult, String> {
    reject_session_db(source_db)?;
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
    export_transfer_with_optional_key(
        source_db,
        source_key.as_deref(),
        media_dir,
        me_pn,
        dest,
        options,
    )
}

/// Explicit-key variant of [`export_transfer`] for tests and callers that hold
/// the source SQLCipher key directly without consulting the OS keyring.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn export_transfer_with_key(
    source_db: &Path,
    source_key: &[u8; 32],
    media_dir: &Path,
    me_pn: Option<&str>,
    dest: &Path,
    options: &TransferOptions,
) -> Result<TransferExportResult, String> {
    export_transfer_with_optional_key(source_db, Some(source_key), media_dir, me_pn, dest, options)
}

fn export_transfer_with_optional_key(
    source_db: &Path,
    source_key: Option<&[u8; 32]>,
    media_dir: &Path,
    me_pn: Option<&str>,
    dest: &Path,
    options: &TransferOptions,
) -> Result<TransferExportResult, String> {
    reject_session_db(source_db)?;
    if options.passphrase.chars().count() < MIN_TRANSFER_PASSPHRASE_CHARS {
        return Err(format!(
            "Transfer passphrase must be at least {MIN_TRANSFER_PASSPHRASE_CHARS} characters"
        ));
    }
    if !source_db.is_file() {
        return Err("Source archive database does not exist".into());
    }

    let source = open_db_for_export(source_db, source_key)?;
    let chat_count = query_count(&source, "SELECT COUNT(*) FROM chats")?;
    let message_count = query_count(&source, "SELECT COUNT(*) FROM messages")?;

    let salt = generate_salt()?;
    let transfer_key = derive_sqlcipher_key(&options.passphrase, &salt, PBKDF2_ROUNDS);
    let entries_key = derive_entries_key(&options.passphrase, &salt, PBKDF2_ROUNDS);

    let staging = tempfile::Builder::new()
        .prefix("zftransfer-export-")
        .tempdir()
        .map_err(|e| format!("Could not create transfer staging directory: {e}"))?;
    let history_db = staging.path().join("history.db");

    sqlcipher_export_db(&source, &history_db, Some(&*transfer_key))?;
    drop(source);

    // Open exported history.db to scrub source absolute paths and collect referenced media.
    let history_conn = open_and_verify_db(&history_db, Some(&*transfer_key))?;
    let mut media_map: BTreeMap<String, String> = BTreeMap::new();
    let mut media_sources: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut path_cache: HashMap<PathBuf, Option<String>> = HashMap::new();

    rewrite_exported_history_paths(
        &history_conn,
        media_dir,
        options.include_media,
        &mut media_map,
        &mut media_sources,
        &mut path_cache,
    )?;
    verify_integrity(&history_conn)?;
    drop(history_conn);

    let db_sha256 = sha256_file(&history_db)?;
    let media_files = media_sources.len();

    let dest_parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dest_parent)
        .map_err(|e| format!("Could not create transfer destination folder: {e}"))?;
    let mut temp_zip = tempfile::NamedTempFile::new_in(dest_parent)
        .map_err(|e| format!("Could not create temporary transfer file: {e}"))?;

    {
        let mut zip = zip::ZipWriter::new(temp_zip.as_file_mut());

        // Encrypted history.db is incompressible, so store directly.
        write_file_to_zip(
            &mut zip,
            "history.db",
            &history_db,
            zip::CompressionMethod::Stored,
        )?;

        for (bundle_rel, src_file) in &media_sources {
            write_encrypted_file_to_zip(
                &mut zip,
                bundle_rel,
                src_file,
                &entries_key,
                zip::CompressionMethod::Stored,
            )?;
        }

        let manifest = TransferManifest {
            format_version: TRANSFER_FORMAT_VERSION,
            created_at: now_unix_secs(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            source_os: std::env::consts::OS.to_owned(),
            me_pn: me_pn.map(str::to_owned),
            chat_count,
            message_count,
            media_files,
            kdf_salt_hex: hex_encode(&salt),
            kdf_rounds: PBKDF2_ROUNDS,
            db_sha256,
            media_map,
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| format!("Could not serialize transfer manifest: {e}"))?;
        zip.start_file(
            "manifest.json",
            SimpleFileOptions::default()
                .large_file(true)
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .map_err(|e| format!("Could not write manifest.json to transfer bundle: {e}"))?;
        zip.write_all(&manifest_bytes)
            .map_err(|e| format!("Could not write transfer manifest payload: {e}"))?;

        zip.finish()
            .map_err(|e| format!("Could not finalize transfer bundle: {e}"))?;
    }

    temp_zip
        .as_file()
        .sync_all()
        .map_err(|e| format!("Could not flush transfer bundle to disk: {e}"))?;
    let total_bytes = temp_zip
        .as_file()
        .metadata()
        .map_err(|e| format!("Could not read transfer bundle size: {e}"))?
        .len();
    temp_zip
        .persist(dest)
        .map_err(|e| format!("Could not save transfer bundle: {}", e.error))?;
    sync_parent_dir(dest);

    Ok(TransferExportResult {
        path: dest.to_path_buf(),
        chat_count,
        message_count,
        media_files,
        total_bytes,
    })
}

/// Validates and decrypts a `.zftransfer` bundle, extracts missing media files
/// into `dest_media_dir`, rewrites message media paths, and idempotently
/// merges all history tables into `dest_archive` inside one transaction.
pub fn import_transfer_merge(
    dest_archive: &Archive,
    dest_media_dir: &Path,
    bundle_zip: &Path,
    passphrase: &str,
) -> Result<TransferImportResult, String> {
    if passphrase.is_empty() {
        return Err("Transfer passphrase is required".into());
    }
    if !bundle_zip.is_file() {
        return Err("Transfer bundle file does not exist".into());
    }

    let file =
        fs::File::open(bundle_zip).map_err(|e| format!("Could not open transfer bundle: {e}"))?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid transfer ZIP bundle: {e}"))?;

    validate_all_zip_entries(&mut zip)?;

    let manifest: TransferManifest = read_zip_json(&mut zip, "manifest.json")?;
    if !(TRANSFER_MIN_FORMAT_VERSION..=TRANSFER_FORMAT_VERSION).contains(&manifest.format_version) {
        return Err(format!(
            "Unsupported transfer format version: {}",
            manifest.format_version
        ));
    }
    if manifest.db_sha256.len() != 64 || !manifest.db_sha256.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err("Transfer manifest has an invalid database checksum".into());
    }
    let salt = hex_decode(&manifest.kdf_salt_hex)?;
    if salt.is_empty() || salt.len() > 64 {
        return Err("Transfer manifest has an invalid KDF salt length".into());
    }
    if manifest.kdf_rounds == 0 || manifest.kdf_rounds > MAX_KDF_ROUNDS {
        return Err(format!(
            "Transfer KDF rounds out of allowed range: {}",
            manifest.kdf_rounds
        ));
    }

    let staging = tempfile::Builder::new()
        .prefix("zftransfer-import-")
        .tempdir()
        .map_err(|e| format!("Could not create transfer import staging directory: {e}"))?;
    let history_db = staging.path().join("history.db");
    extract_zip_entry(&mut zip, "history.db", &history_db)?;

    let actual_sha256 = sha256_file(&history_db)?;
    if !actual_sha256.eq_ignore_ascii_case(&manifest.db_sha256) {
        return Err("Transfer history.db SHA-256 checksum mismatch".into());
    }

    let transfer_key = derive_sqlcipher_key(passphrase, &salt, manifest.kdf_rounds);
    let entries_key = (manifest.format_version >= 2)
        .then(|| derive_entries_key(passphrase, &salt, manifest.kdf_rounds));
    let src_conn = open_and_verify_db(&history_db, Some(&*transfer_key)).map_err(|e| {
        format!("Could not unlock transfer history (wrong passphrase or corrupted bundle): {e}")
    })?;

    // Copy bundled media files into destination media cache (skip existing).
    fs::create_dir_all(dest_media_dir)
        .map_err(|e| format!("Could not create destination media directory: {e}"))?;
    let mut extracted_media: HashMap<String, PathBuf> = HashMap::new();
    let mut media_copied = 0usize;

    for index in 0..zip.len() {
        let mut entry = zip
            .by_index(index)
            .map_err(|e| format!("Could not inspect transfer ZIP entry {index}: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry
            .name()
            .map(|n| n.into_owned())
            .map_err(|e| format!("Invalid ZIP entry filename: {e}"))?;
        let rel = validate_zip_path(&raw_name, entry.enclosed_name())?;
        if !rel.starts_with("media") {
            continue;
        }
        let file_name = single_media_filename(&rel)?;
        let bundle_key = format!("media/{file_name}");
        let dest_file = dest_media_dir.join(&file_name);
        if !dest_file.exists() {
            let tmp = tempfile::NamedTempFile::new_in(dest_media_dir)
                .map_err(|e| format!("Could not stage extracted media file: {e}"))?;
            copy_zip_entry_with_key(&mut entry, tmp.path(), entries_key.as_deref(), &raw_name)?;
            tmp.as_file()
                .sync_all()
                .map_err(|e| format!("Could not flush media file {file_name}: {e}"))?;
            tmp.persist(&dest_file)
                .map_err(|e| format!("Could not save media file {file_name}: {}", e.error))?;
            media_copied += 1;
        }
        extracted_media.insert(bundle_key, dest_file);
    }

    // Also resolve any manifest media_map entries that already exist at destination.
    for (bundle_key, file_name) in &manifest.media_map {
        if !extracted_media.contains_key(bundle_key) && is_safe_single_filename(file_name) {
            let candidate = dest_media_dir.join(file_name);
            if candidate.is_file() {
                extracted_media.insert(bundle_key.clone(), candidate);
            }
        }
    }

    let transaction = Batch::begin(&dest_archive.connection)
        .map_err(|e| format!("Could not begin merge transaction: {e}"))?;

    // 1. Merge LID mappings first so all subsequent tables normalize consistently.
    merge_lids(&src_conn, &transaction)?;
    let lid_to_pn = load_lid_map(&transaction)?;

    // 2. Contacts.
    merge_contacts(&src_conn, &transaction, &lid_to_pn)?;

    // 3. Chats (preserving destination's live unread/locked/pinned flags and taking MAX(last_activity)).
    let mut touched_chats = merge_chats(&src_conn, &transaction, &lid_to_pn)?;

    // 4. Messages (rewriting portable media paths to destination paths, INSERT OR IGNORE).
    let (messages_imported, messages_skipped) = merge_messages(
        &src_conn,
        &transaction,
        &lid_to_pn,
        &extracted_media,
        &mut touched_chats,
    )?;

    // 5. Supporting message/chat tables.
    merge_stars(&src_conn, &transaction, &lid_to_pn)?;
    merge_pins(&src_conn, &transaction, &lid_to_pn)?;
    merge_polls(&src_conn, &transaction, &lid_to_pn)?;
    merge_poll_votes(&src_conn, &transaction, &lid_to_pn)?;
    merge_local_labels(&src_conn, &transaction)?;
    merge_local_chat_labels(&src_conn, &transaction, &lid_to_pn)?;
    merge_drafts(&src_conn, &transaction, &lid_to_pn)?;
    merge_motion_clips(&src_conn, &transaction, &lid_to_pn)?;
    merge_group_receipts(&src_conn, &transaction, &lid_to_pn)?;
    merge_favorites(&src_conn, &transaction, &lid_to_pn)?;

    // Keep last_activity monotonic for every merged chat without clobbering newer destination timestamps.
    {
        let mut bump = transaction
            .prepare(
                "UPDATE chats
                 SET last_activity = MAX(
                     last_activity,
                     COALESCE((SELECT MAX(timestamp) FROM messages WHERE chat = ?1), 0)
                 )
                 WHERE id = ?1",
            )
            .map_err(|e| format!("Could not prepare chat activity refresh: {e}"))?;
        for chat in &touched_chats {
            bump.execute(params![chat])
                .map_err(|e| format!("Could not update chat last_activity: {e}"))?;
        }
    }

    transaction
        .commit()
        .map_err(|e| format!("Could not commit merged history: {e}"))?;

    Ok(TransferImportResult {
        chats_merged: touched_chats.len(),
        messages_imported,
        messages_skipped,
        media_copied,
        source_me_pn: manifest.me_pn,
    })
}

fn reject_session_db(path: &Path) -> Result<(), String> {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("session.db"))
    {
        return Err("Refusing to export session.db; device transfers copy history only".into());
    }
    Ok(())
}

fn rewrite_exported_history_paths(
    conn: &Connection,
    media_dir: &Path,
    include_media: bool,
    media_map: &mut BTreeMap<String, String>,
    media_sources: &mut BTreeMap<String, PathBuf>,
    path_cache: &mut HashMap<PathBuf, Option<String>>,
) -> Result<(), String> {
    let tx =
        Batch::begin(conn).map_err(|e| format!("Could not start path-scrub transaction: {e}"))?;

    // Clear device-local sticker paths so no source absolute paths remain in history.db.
    if table_exists(&tx, "stickers")? {
        tx.execute("UPDATE stickers SET path = NULL WHERE path IS NOT NULL", [])
            .map_err(|e| format!("Could not scrub sticker paths: {e}"))?;
    }

    let rows: Vec<(String, String, String)> = {
        let mut stmt = tx
            .prepare("SELECT chat, id, content FROM messages")
            .map_err(|e| format!("Could not scan exported messages: {e}"))?;
        let mapped = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(|e| format!("Could not read exported messages: {e}"))?;
        mapped
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| format!("Could not collect exported messages: {e}"))?
    };

    let mut update = tx
        .prepare("UPDATE messages SET content = ?3 WHERE chat = ?1 AND id = ?2")
        .map_err(|e| format!("Could not prepare content rewrite statement: {e}"))?;

    for (chat, id, content) in rows {
        let rewritten = rewrite_content_media_paths(&content, |raw_path| {
            if !include_media {
                return None;
            }
            resolve_and_register_media(
                Path::new(raw_path),
                media_dir,
                media_map,
                media_sources,
                path_cache,
            )
        });
        if let Some(new_json) = rewritten {
            update
                .execute(params![chat, id, new_json])
                .map_err(|e| format!("Could not update scrubbed message content: {e}"))?;
        }
    }
    drop(update);

    tx.commit()
        .map_err(|e| format!("Could not commit scrubbed history.db: {e}"))
}

fn resolve_and_register_media(
    raw_path: &Path,
    media_dir: &Path,
    media_map: &mut BTreeMap<String, String>,
    media_sources: &mut BTreeMap<String, PathBuf>,
    path_cache: &mut HashMap<PathBuf, Option<String>>,
) -> Option<String> {
    if let Some(cached) = path_cache.get(raw_path) {
        return cached.clone();
    }

    let resolved = if raw_path.is_file() {
        Some(raw_path.to_path_buf())
    } else {
        raw_path
            .file_name()
            .map(|name| media_dir.join(name))
            .filter(|candidate| candidate.is_file())
    };

    let result = resolved.and_then(|file_path| {
        let hash = sha256_file(&file_path).ok()?;
        let ext = safe_extension(&file_path);
        let file_name = format!("{hash}.{ext}");
        let bundle_rel = format!("media/{file_name}");
        media_map.entry(bundle_rel.clone()).or_insert(file_name);
        media_sources.entry(bundle_rel.clone()).or_insert(file_path);
        Some(bundle_rel)
    });

    path_cache.insert(raw_path.to_path_buf(), result.clone());
    result
}

fn safe_extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            e.chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(12)
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "bin".to_owned())
}

fn single_media_filename(rel: &Path) -> Result<String, String> {
    let mut comps = rel.components();
    let first = comps.next();
    let second = comps.next();
    let third = comps.next();
    match (first, second, third) {
        (Some(Component::Normal(dir)), Some(Component::Normal(file)), None) if dir == "media" => {
            let name = file
                .to_str()
                .ok_or_else(|| "Non-UTF-8 media filename in transfer bundle".to_owned())?;
            if !is_safe_single_filename(name) {
                return Err(format!("Unsafe media filename in transfer bundle: {name}"));
            }
            Ok(name.to_owned())
        }
        _ => Err(format!(
            "Unexpected nested path inside transfer media/: {}",
            rel.display()
        )),
    }
}

fn is_safe_single_filename(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

/// Visits `$.media.path`, `$.motion.path`, `$.audio.path`, `$.card.image.path`,
/// and `$.card.carousel[*].image.path` in a message's content JSON, rewriting
/// each path via `transform` (or setting it to `null` when `None`).
fn rewrite_content_media_paths(
    json_str: &str,
    mut transform: impl FnMut(&str) -> Option<String>,
) -> Option<String> {
    let mut root: serde_json::Value = serde_json::from_str(json_str).ok()?;
    let mut changed = false;

    let mut visit_slot = |slot: &mut serde_json::Value| {
        if let Some(obj) = slot.as_object_mut()
            && let Some(path_val) = obj.get_mut("path")
            && let Some(existing) = path_val.as_str()
        {
            match transform(existing) {
                Some(new_path) => {
                    if new_path != existing {
                        *path_val = serde_json::Value::String(new_path);
                        changed = true;
                    }
                }
                None => {
                    *path_val = serde_json::Value::Null;
                    changed = true;
                }
            }
        }
    };

    if let Some(obj) = root.as_object_mut() {
        if let Some(media) = obj.get_mut("media") {
            visit_slot(media);
        }
        if let Some(motion) = obj.get_mut("motion") {
            visit_slot(motion);
        }
        if let Some(audio) = obj.get_mut("audio") {
            visit_slot(audio);
        }
        if let Some(card) = obj.get_mut("card")
            && let Some(card_obj) = card.as_object_mut()
        {
            if let Some(image) = card_obj.get_mut("image") {
                visit_slot(image);
            }
            if let Some(carousel) = card_obj.get_mut("carousel")
                && let Some(items) = carousel.as_array_mut()
            {
                for item in items {
                    if let Some(item_obj) = item.as_object_mut()
                        && let Some(image) = item_obj.get_mut("image")
                    {
                        visit_slot(image);
                    }
                }
            }
        }
    }

    if changed {
        serde_json::to_string(&root).ok()
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Table-by-table idempotent merge helpers
// ---------------------------------------------------------------------------

fn table_exists(conn: &Connection, table: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .map_err(|e| format!("Could not inspect table {table}: {e}"))
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("Could not inspect columns of {table}: {e}"))?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("Could not read columns of {table}: {e}"))?;
    rows.collect::<rusqlite::Result<HashSet<_>>>()
        .map_err(|e| format!("Could not collect columns of {table}: {e}"))
}

fn col_or(cols: &HashSet<String>, name: &str, fallback_sql: &str) -> String {
    if cols.contains(name) {
        name.to_owned()
    } else {
        format!("{fallback_sql} AS {name}")
    }
}

fn load_lid_map(conn: &Connection) -> Result<HashMap<String, String>, String> {
    let mut stmt = conn
        .prepare("SELECT lid, pn FROM lids")
        .map_err(|e| format!("Could not read destination lids: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("Could not query destination lids: {e}"))?;
    rows.collect::<rusqlite::Result<HashMap<_, _>>>()
        .map_err(|e| format!("Could not collect destination lids: {e}"))
}

fn canonical_jid(jid: &str, lid_to_pn: &HashMap<String, String>) -> String {
    if let Some(lid) = jid.strip_suffix("@lid")
        && let Some(pn) = lid_to_pn.get(lid)
    {
        return format!("{pn}@s.whatsapp.net");
    }
    jid.to_owned()
}

fn merge_lids(src: &Connection, dst: &Connection) -> Result<(), String> {
    if !table_exists(src, "lids")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT lid, pn FROM lids")
        .map_err(|e| format!("Could not read source lids: {e}"))?;
    let mut write = dst
        .prepare("INSERT OR IGNORE INTO lids (lid, pn) VALUES (?1, ?2)")
        .map_err(|e| format!("Could not prepare lids merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("Could not iterate source lids: {e}"))?;
    for row in rows {
        let (lid, pn) = row.map_err(|e| format!("Could not read lid row: {e}"))?;
        write
            .execute(params![lid, pn])
            .map_err(|e| format!("Could not merge lid row: {e}"))?;
    }
    Ok(())
}

fn merge_contacts(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "contacts")? {
        return Ok(());
    }
    let cols = table_columns(src, "contacts")?;
    let sql = format!(
        "SELECT id, full_name, {}, push_name FROM contacts",
        col_or(&cols, "first_name", "NULL")
    );
    let mut read = src
        .prepare(&sql)
        .map_err(|e| format!("Could not read source contacts: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO contacts (id, full_name, first_name, push_name)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(|e| format!("Could not prepare contacts merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source contacts: {e}"))?;
    for row in rows {
        let (id, full_name, first_name, push_name) =
            row.map_err(|e| format!("Could not read contact row: {e}"))?;
        let id = canonical_jid(&id, lid_to_pn);
        write
            .execute(params![id, full_name, first_name, push_name])
            .map_err(|e| format!("Could not merge contact row: {e}"))?;
    }
    Ok(())
}

fn merge_chats(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<HashSet<String>, String> {
    let mut touched = HashSet::new();
    if !table_exists(src, "chats")? {
        return Ok(touched);
    }
    let cols = table_columns(src, "chats")?;
    let sql = format!(
        "SELECT id, name, kind, last_activity, unread, archived, pinned, muted_until, locked,
                {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}
         FROM chats",
        col_or(&cols, "participants", "'[]'"),
        col_or(&cols, "read_only", "0"),
        col_or(&cols, "pinned_at", "0"),
        col_or(&cols, "ephemeral_expiration", "NULL"),
        col_or(&cols, "ephemeral_setting_timestamp", "NULL"),
        col_or(&cols, "group_subject_known", "0"),
        col_or(&cols, "notification_sound", "NULL"),
        col_or(&cols, "left", "0"),
        col_or(&cols, "info_locked", "NULL"),
        col_or(&cols, "group_admin", "0"),
        col_or(&cols, "group_description", "NULL"),
        col_or(&cols, "history_start", "0"),
        col_or(&cols, "voice_speed", "NULL"),
        col_or(&cols, "group_settings", "NULL"),
    );

    let mut read = src
        .prepare(&sql)
        .map_err(|e| format!("Could not read source chats: {e}"))?;
    let mut insert_new = dst
        .prepare(
            "INSERT OR IGNORE INTO chats (
                 id, name, kind, last_activity, unread, archived, pinned, muted_until, locked,
                 participants, read_only, pinned_at, ephemeral_expiration, ephemeral_setting_timestamp,
                 group_subject_known, notification_sound, left, info_locked, group_admin,
                 group_description, history_start, voice_speed, group_settings
             ) VALUES (
                 ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                 ?10, ?11, ?12, ?13, ?14,
                 ?15, ?16, ?17, ?18, ?19,
                 ?20, ?21, ?22, ?23
             )",
        )
        .map_err(|e| format!("Could not prepare chat insert: {e}"))?;
    let mut bump_existing = dst
        .prepare(
            "UPDATE chats SET last_activity = MAX(last_activity, ?2)
             WHERE id = ?1 AND last_activity < ?2",
        )
        .map_err(|e| format!("Could not prepare chat activity update: {e}"))?;

    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, i64>(11)?,
                row.get::<_, Option<i64>>(12)?,
                row.get::<_, Option<i64>>(13)?,
                row.get::<_, i64>(14)?,
                row.get::<_, Option<String>>(15)?,
                row.get::<_, i64>(16)?,
                row.get::<_, Option<i64>>(17)?,
                row.get::<_, i64>(18)?,
                row.get::<_, Option<String>>(19)?,
                row.get::<_, i64>(20)?,
                row.get::<_, Option<f64>>(21)?,
                row.get::<_, Option<String>>(22)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source chats: {e}"))?;

    for row in rows {
        let (
            id,
            name,
            kind,
            last_activity,
            unread,
            archived,
            pinned,
            muted_until,
            locked,
            participants,
            read_only,
            pinned_at,
            ephemeral_expiration,
            ephemeral_setting_timestamp,
            group_subject_known,
            notification_sound,
            left,
            info_locked,
            group_admin,
            group_description,
            history_start,
            voice_speed,
            group_settings,
        ) = row.map_err(|e| format!("Could not read chat row: {e}"))?;

        let id = canonical_jid(&id, lid_to_pn);
        let inserted = insert_new
            .execute(params![
                id,
                name,
                kind,
                last_activity,
                unread,
                archived,
                pinned,
                muted_until,
                locked,
                participants,
                read_only,
                pinned_at,
                ephemeral_expiration,
                ephemeral_setting_timestamp,
                group_subject_known,
                notification_sound,
                left,
                info_locked,
                group_admin,
                group_description,
                history_start,
                voice_speed,
                group_settings,
            ])
            .map_err(|e| format!("Could not merge chat row: {e}"))?;
        if inserted > 0 {
            touched.insert(id);
        } else {
            // Existing chat: preserve live unread/locked/pinned flags and take MAX(last_activity).
            let bumped = bump_existing
                .execute(params![id, last_activity])
                .map_err(|e| format!("Could not update existing chat last_activity: {e}"))?;
            if bumped > 0 {
                touched.insert(id);
            }
        }
    }
    Ok(touched)
}

fn merge_messages(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
    extracted_media: &HashMap<String, PathBuf>,
    touched_chats: &mut HashSet<String>,
) -> Result<(usize, usize), String> {
    if !table_exists(src, "messages")? {
        return Ok((0, 0));
    }
    let cols = table_columns(src, "messages")?;
    let sql = format!(
        "SELECT chat, id, sender, sender_name, from_me, timestamp, content, status,
                quoted, reactions, edited, raw,
                {}, {}, {}, {}, {}, {}, {}
         FROM messages",
        col_or(&cols, "history_order", "NULL"),
        col_or(&cols, "thumbnail", "NULL"),
        col_or(&cols, "mentions", "'[]'"),
        col_or(&cols, "forwarded", "0"),
        col_or(&cols, "delivered_at", "NULL"),
        col_or(&cols, "read_at", "NULL"),
        col_or(&cols, "broadcast_list", "NULL"),
    );

    let mut read = src
        .prepare(&sql)
        .map_err(|e| format!("Could not read source messages: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO messages (
                 chat, id, sender, sender_name, from_me, timestamp, content, status,
                 quoted, reactions, edited, raw,
                 history_order, thumbnail, mentions, forwarded, delivered_at, read_at, broadcast_list
             ) VALUES (
                 ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                 ?9, ?10, ?11, ?12,
                 ?13, ?14, ?15, ?16, ?17, ?18, ?19
             )",
        )
        .map_err(|e| format!("Could not prepare message merge: {e}"))?;

    let mut imported = 0usize;
    let mut skipped = 0usize;

    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, String>(9)?,
                row.get::<_, i64>(10)?,
                row.get::<_, Option<Vec<u8>>>(11)?,
                row.get::<_, Option<i64>>(12)?,
                row.get::<_, Option<Vec<u8>>>(13)?,
                row.get::<_, String>(14)?,
                row.get::<_, i64>(15)?,
                row.get::<_, Option<i64>>(16)?,
                row.get::<_, Option<i64>>(17)?,
                row.get::<_, Option<String>>(18)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source messages: {e}"))?;

    for row in rows {
        let (
            chat,
            id,
            sender,
            sender_name,
            from_me,
            timestamp,
            content,
            status,
            quoted,
            reactions,
            edited,
            raw,
            history_order,
            thumbnail,
            mentions,
            forwarded,
            delivered_at,
            read_at,
            broadcast_list,
        ) = row.map_err(|e| format!("Could not read message row: {e}"))?;

        let chat = canonical_jid(&chat, lid_to_pn);
        let sender = canonical_jid(&sender, lid_to_pn);
        let final_content = rewrite_content_media_paths(&content, |bundle_path| {
            extracted_media
                .get(bundle_path)
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or(content);

        let changed = write
            .execute(params![
                chat,
                id,
                sender,
                sender_name,
                from_me,
                timestamp,
                final_content,
                status,
                quoted,
                reactions,
                edited,
                raw,
                history_order,
                thumbnail,
                mentions,
                forwarded,
                delivered_at,
                read_at,
                broadcast_list,
            ])
            .map_err(|e| format!("Could not merge message row: {e}"))?;

        if changed > 0 {
            imported += 1;
            touched_chats.insert(chat);
        } else {
            skipped += 1;
        }
    }

    Ok((imported, skipped))
}

fn merge_stars(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "stars")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT chat, id, starred, starred_at FROM stars")
        .map_err(|e| format!("Could not read source stars: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO stars (chat, id, starred, starred_at)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(|e| format!("Could not prepare stars merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source stars: {e}"))?;
    for row in rows {
        let (chat, id, starred, starred_at) =
            row.map_err(|e| format!("Could not read star row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        write
            .execute(params![chat, id, starred, starred_at])
            .map_err(|e| format!("Could not merge star row: {e}"))?;
    }
    Ok(())
}

fn merge_pins(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "message_pins")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT chat, id, pinned, pinned_at, expires_at, by_me, sender FROM message_pins")
        .map_err(|e| format!("Could not read source pins: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO message_pins (chat, id, pinned, pinned_at, expires_at, by_me, sender)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .map_err(|e| format!("Could not prepare pins merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source pins: {e}"))?;
    for row in rows {
        let (chat, id, pinned, pinned_at, expires_at, by_me, sender) =
            row.map_err(|e| format!("Could not read pin row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        let sender = if sender.is_empty() {
            sender
        } else {
            canonical_jid(&sender, lid_to_pn)
        };
        write
            .execute(params![
                chat, id, pinned, pinned_at, expires_at, by_me, sender
            ])
            .map_err(|e| format!("Could not merge pin row: {e}"))?;
    }
    Ok(())
}

fn merge_polls(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "polls")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT chat, id, creator, secret FROM polls")
        .map_err(|e| format!("Could not read source polls: {e}"))?;
    let mut write = dst
        .prepare("INSERT OR IGNORE INTO polls (chat, id, creator, secret) VALUES (?1, ?2, ?3, ?4)")
        .map_err(|e| format!("Could not prepare polls merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Vec<u8>>(3)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source polls: {e}"))?;
    for row in rows {
        let (chat, id, creator, secret) =
            row.map_err(|e| format!("Could not read poll row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        let creator = canonical_jid(&creator, lid_to_pn);
        write
            .execute(params![chat, id, creator, secret])
            .map_err(|e| format!("Could not merge poll row: {e}"))?;
    }
    Ok(())
}

fn merge_poll_votes(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "poll_votes")? {
        return Ok(());
    }
    let mut read = src
        .prepare(
            "SELECT chat, poll, voter, sender, update_id, at, from_me, choices, encrypted, attempted
             FROM poll_votes",
        )
        .map_err(|e| format!("Could not read source poll_votes: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO poll_votes (
                 chat, poll, voter, sender, update_id, at, from_me, choices, encrypted, attempted
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        )
        .map_err(|e| format!("Could not prepare poll_votes merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<Vec<u8>>>(8)?,
                row.get::<_, i64>(9)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source poll_votes: {e}"))?;
    for row in rows {
        let (chat, poll, voter, sender, update_id, at, from_me, choices, encrypted, attempted) =
            row.map_err(|e| format!("Could not read poll_vote row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        let voter = canonical_jid(&voter, lid_to_pn);
        write
            .execute(params![
                chat, poll, voter, sender, update_id, at, from_me, choices, encrypted, attempted
            ])
            .map_err(|e| format!("Could not merge poll_vote row: {e}"))?;
    }
    Ok(())
}

fn merge_local_labels(src: &Connection, dst: &Connection) -> Result<(), String> {
    if !table_exists(src, "local_labels")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT id, name, color, created_at FROM local_labels")
        .map_err(|e| format!("Could not read source local_labels: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO local_labels (id, name, color, created_at)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(|e| format!("Could not prepare local_labels merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source local_labels: {e}"))?;
    for row in rows {
        let (id, name, color, created_at) =
            row.map_err(|e| format!("Could not read local_label row: {e}"))?;
        write
            .execute(params![id, name, color, created_at])
            .map_err(|e| format!("Could not merge local_label row: {e}"))?;
    }
    Ok(())
}

fn merge_local_chat_labels(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "local_chat_labels")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT chat, label FROM local_chat_labels")
        .map_err(|e| format!("Could not read source local_chat_labels: {e}"))?;
    let mut write = dst
        .prepare("INSERT OR IGNORE INTO local_chat_labels (chat, label) VALUES (?1, ?2)")
        .map_err(|e| format!("Could not prepare local_chat_labels merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("Could not iterate source local_chat_labels: {e}"))?;
    for row in rows {
        let (chat, label) = row.map_err(|e| format!("Could not read local_chat_label row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        write
            .execute(params![chat, label])
            .map_err(|e| format!("Could not merge local_chat_label row: {e}"))?;
    }
    Ok(())
}

fn merge_drafts(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "drafts")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT chat, text, updated_at FROM drafts")
        .map_err(|e| format!("Could not read source drafts: {e}"))?;
    let mut write = dst
        .prepare("INSERT OR IGNORE INTO drafts (chat, text, updated_at) VALUES (?1, ?2, ?3)")
        .map_err(|e| format!("Could not prepare drafts merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source drafts: {e}"))?;
    for row in rows {
        let (chat, text, updated_at) = row.map_err(|e| format!("Could not read draft row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        write
            .execute(params![chat, text, updated_at])
            .map_err(|e| format!("Could not merge draft row: {e}"))?;
    }
    Ok(())
}

fn merge_motion_clips(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "motion_clips")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT chat, parent, sender, raw FROM motion_clips")
        .map_err(|e| format!("Could not read source motion_clips: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO motion_clips (chat, parent, sender, raw)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(|e| format!("Could not prepare motion_clips merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Vec<u8>>(3)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source motion_clips: {e}"))?;
    for row in rows {
        let (chat, parent, sender, raw) =
            row.map_err(|e| format!("Could not read motion_clip row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        let sender = canonical_jid(&sender, lid_to_pn);
        write
            .execute(params![chat, parent, sender, raw])
            .map_err(|e| format!("Could not merge motion_clip row: {e}"))?;
    }
    Ok(())
}

fn merge_group_receipts(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "group_receipts")? {
        return Ok(());
    }
    let mut read = src
        .prepare(
            "SELECT chat, id, recipient, expected, status, delivered_at, read_at, played_at
             FROM group_receipts",
        )
        .map_err(|e| format!("Could not read source group_receipts: {e}"))?;
    let mut write = dst
        .prepare(
            "INSERT OR IGNORE INTO group_receipts (
                 chat, id, recipient, expected, status, delivered_at, read_at, played_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .map_err(|e| format!("Could not prepare group_receipts merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<i64>>(6)?,
                row.get::<_, Option<i64>>(7)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source group_receipts: {e}"))?;
    for row in rows {
        let (chat, id, recipient, expected, status, delivered_at, read_at, played_at) =
            row.map_err(|e| format!("Could not read group_receipt row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        let recipient = canonical_jid(&recipient, lid_to_pn);
        write
            .execute(params![
                chat,
                id,
                recipient,
                expected,
                status,
                delivered_at,
                read_at,
                played_at
            ])
            .map_err(|e| format!("Could not merge group_receipt row: {e}"))?;
    }
    Ok(())
}

fn merge_favorites(
    src: &Connection,
    dst: &Connection,
    lid_to_pn: &HashMap<String, String>,
) -> Result<(), String> {
    if !table_exists(src, "favorites")? {
        return Ok(());
    }
    let mut read = src
        .prepare("SELECT chat, jid, position FROM favorites")
        .map_err(|e| format!("Could not read source favorites: {e}"))?;
    let mut write = dst
        .prepare("INSERT OR IGNORE INTO favorites (chat, jid, position) VALUES (?1, ?2, ?3)")
        .map_err(|e| format!("Could not prepare favorites merge: {e}"))?;
    let rows = read
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|e| format!("Could not iterate source favorites: {e}"))?;
    for row in rows {
        let (chat, jid, position) = row.map_err(|e| format!("Could not read favorite row: {e}"))?;
        let chat = canonical_jid(&chat, lid_to_pn);
        write
            .execute(params![chat, jid, position])
            .map_err(|e| format!("Could not merge favorite row: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;
    use crate::archive::tests::message;
    use crate::model::{Content, Media, MediaState, Motion, StickerAudio};

    fn make_media(path: PathBuf, mime: &str) -> Media {
        Media {
            mime: mime.into(),
            size: 100,
            width: Some(100),
            height: Some(100),
            album: None,
            path: Some(path),
            view_once: false,
            state: MediaState::Idle,
        }
    }

    #[test]
    fn export_and_idempotent_double_import_remaps_all_media_paths_without_leaking_source_paths() {
        let src_dir = tempfile::tempdir().unwrap();
        let src_db = src_dir.path().join("archive.db");
        let src_media = src_dir.path().join("src_media_secret_folder");
        fs::create_dir_all(&src_media).unwrap();

        let photo = src_media.join("holiday.jpg");
        let motion_clip = src_media.join("motion.mp4");
        let sticker_img = src_media.join("sticker.webp");
        let sticker_audio = src_media.join("sticker.ogg");
        fs::write(&photo, b"jpg-bytes-123").unwrap();
        fs::write(&motion_clip, b"mp4-motion-bytes").unwrap();
        fs::write(&sticker_img, b"webp-sticker-bytes").unwrap();
        fs::write(&sticker_audio, b"ogg-audio-bytes").unwrap();

        let src_key = [61u8; 32];
        let src_archive = Archive::open_encrypted_for_test(&src_db, &src_key).unwrap();
        let chat_a = "alice@s.whatsapp.net";
        let chat_b = "bob@s.whatsapp.net";
        src_archive.ensure_chat(chat_a, "Alice").unwrap();
        src_archive.ensure_chat(chat_b, "Bob").unwrap();

        let mut img_msg = message(chat_a, "img1", 1000, false);
        img_msg.content = Content::Image {
            caption: Some("Motion photo".into()),
            media: make_media(photo.clone(), "image/jpeg"),
            motion: Some(Motion {
                path: Some(motion_clip.clone()),
                state: MediaState::Idle,
            }),
        };
        src_archive
            .insert_message(&img_msg, Some(b"raw-proto-img"))
            .unwrap();

        let mut sticker_msg = message(chat_b, "stk1", 1500, true);
        sticker_msg.content = Content::Sticker {
            media: make_media(sticker_img.clone(), "image/webp"),
            animated: false,
            audio: Some(StickerAudio {
                path: Some(sticker_audio.clone()),
                mime: "audio/ogg".into(),
                seconds: Some(2),
                size: 16,
                state: MediaState::Idle,
            }),
        };
        src_archive.insert_message(&sticker_msg, None).unwrap();

        src_archive.star(chat_a, "img1", 1100).unwrap();
        src_archive.pin(chat_a, "img1", 1100, 9_999_999).unwrap();
        src_archive.set_draft(chat_b, "draft text", 1600).unwrap();
        let label = src_archive
            .create_label("Work", "#22c55e", 100)
            .unwrap()
            .unwrap();
        src_archive
            .set_chat_labels(chat_a, std::slice::from_ref(&label.id))
            .unwrap();
        drop(src_archive);

        let bundle = src_dir.path().join("device.zftransfer");
        let exported = export_transfer_with_key(
            &src_db,
            &src_key,
            &src_media,
            Some("5511999990001"),
            &bundle,
            &TransferOptions {
                passphrase: "transfer-pin-9942".into(),
                include_media: true,
            },
        )
        .unwrap();

        assert_eq!(exported.chat_count, 2);
        assert_eq!(exported.message_count, 2);
        assert_eq!(exported.media_files, 4);
        assert!(exported.total_bytes > 0);

        // Verify manifest.json never leaks any source absolute path.
        {
            let mut zip = zip::ZipArchive::new(fs::File::open(&bundle).unwrap()).unwrap();
            let mut raw_manifest = String::new();
            zip.by_name("manifest.json")
                .unwrap()
                .read_to_string(&mut raw_manifest)
                .unwrap();
            assert!(!raw_manifest.contains("src_media_secret_folder"));
            assert!(!raw_manifest.contains(&src_dir.path().to_string_lossy().into_owned()));
            let manifest: TransferManifest = serde_json::from_str(&raw_manifest).unwrap();
            assert_eq!(manifest.media_map.len(), 4);
            for (k, v) in &manifest.media_map {
                assert!(k.starts_with("media/"));
                assert!(!v.contains('/'));
                assert!(!v.contains('\\'));
            }
        }

        // Media entries are encrypted inside the bundle, not stored as plaintext.
        let raw_bundle = fs::read(&bundle).unwrap();
        for marker in [
            b"jpg-bytes-123".as_slice(),
            b"mp4-motion-bytes",
            b"webp-sticker-bytes",
            b"ogg-audio-bytes",
        ] {
            assert!(
                !raw_bundle
                    .windows(marker.len())
                    .any(|window| window == marker),
                "plaintext media leaked into transfer bundle"
            );
        }

        // Import into a fresh destination archive.
        let dst_dir = tempfile::tempdir().unwrap();
        let dst_media = dst_dir.path().join("dst_media");
        let dst_archive = Archive::in_memory().unwrap();

        // Wrong passphrase must fail cleanly without copying files or inserting rows.
        let bad = import_transfer_merge(&dst_archive, &dst_media, &bundle, "wrong-pin");
        assert!(bad.is_err());
        assert_eq!(dst_archive.count_messages_for_test().unwrap(), 0);

        // First import.
        let first =
            import_transfer_merge(&dst_archive, &dst_media, &bundle, "transfer-pin-9942").unwrap();
        assert_eq!(first.chats_merged, 2);
        assert_eq!(first.messages_imported, 2);
        assert_eq!(first.messages_skipped, 0);
        assert_eq!(first.media_copied, 4);
        assert_eq!(first.source_me_pn.as_deref(), Some("5511999990001"));

        // Verify media paths were remapped to dst_media and files exist there.
        let imported_img = dst_archive.message(chat_a, "img1").unwrap().unwrap();
        match &imported_img.content {
            Content::Image {
                media,
                motion: Some(motion),
                ..
            } => {
                let p = media.path.as_ref().unwrap();
                let m = motion.path.as_ref().unwrap();
                assert!(p.starts_with(&dst_media));
                assert!(m.starts_with(&dst_media));
                assert_eq!(fs::read(p).unwrap(), b"jpg-bytes-123");
                assert_eq!(fs::read(m).unwrap(), b"mp4-motion-bytes");
            }
            other => panic!("unexpected image content: {other:?}"),
        }

        let imported_stk = dst_archive.message(chat_b, "stk1").unwrap().unwrap();
        match &imported_stk.content {
            Content::Sticker {
                media,
                audio: Some(audio),
                ..
            } => {
                let p = media.path.as_ref().unwrap();
                let a = audio.path.as_ref().unwrap();
                assert!(p.starts_with(&dst_media));
                assert!(a.starts_with(&dst_media));
                assert_eq!(fs::read(p).unwrap(), b"webp-sticker-bytes");
                assert_eq!(fs::read(a).unwrap(), b"ogg-audio-bytes");
            }
            other => panic!("unexpected sticker content: {other:?}"),
        }

        assert!(dst_archive.starred_ids(chat_a).unwrap().contains("img1"));
        assert!(
            dst_archive
                .pinned_ids(chat_a, 2000)
                .unwrap()
                .contains("img1")
        );
        assert_eq!(
            dst_archive.drafts().unwrap(),
            vec![(chat_b.to_owned(), "draft text".to_owned())]
        );
        assert_eq!(dst_archive.chat_labels(chat_a).unwrap(), vec![label.id]);

        // Second import must be 100% idempotent.
        let second =
            import_transfer_merge(&dst_archive, &dst_media, &bundle, "transfer-pin-9942").unwrap();
        assert_eq!(second.chats_merged, 0);
        assert_eq!(second.messages_imported, 0);
        assert_eq!(second.messages_skipped, 2);
        assert_eq!(second.media_copied, 0);
        assert_eq!(dst_archive.count_messages_for_test().unwrap(), 2);
    }

    #[test]
    fn merge_preserves_destination_newer_messages_and_live_chat_flags() {
        let src_dir = tempfile::tempdir().unwrap();
        let src_db = src_dir.path().join("archive.db");
        let src_key = [71u8; 32];
        let src_archive = Archive::open_encrypted_for_test(&src_db, &src_key).unwrap();
        let chat = "carol@s.whatsapp.net";
        src_archive.ensure_chat(chat, "Carol Old Name").unwrap();
        src_archive
            .insert_message(&message(chat, "old-1", 1000, false), None)
            .unwrap();
        src_archive
            .insert_message(&message(chat, "shared-2", 2000, true), None)
            .unwrap();
        src_archive
            .connection
            .execute(
                "UPDATE chats SET unread = 0, locked = 0, pinned = 0, last_activity = 2000 WHERE id = ?1",
                params![chat],
            )
            .unwrap();
        drop(src_archive);

        let bundle = src_dir.path().join("history.zftransfer");
        export_transfer_with_key(
            &src_db,
            &src_key,
            &src_dir.path().join("media"),
            None,
            &bundle,
            &TransferOptions {
                passphrase: "pass1234".into(),
                include_media: false,
            },
        )
        .unwrap();

        // Destination already has a newer message and live unread/locked/pinned flags.
        let dst_dir = tempfile::tempdir().unwrap();
        let dst_archive = Archive::in_memory().unwrap();
        dst_archive.ensure_chat(chat, "Carol Live").unwrap();
        dst_archive
            .insert_message(&message(chat, "shared-2", 2000, true), None)
            .unwrap();
        dst_archive
            .insert_message(&message(chat, "new-3", 5000, false), None)
            .unwrap();
        dst_archive
            .connection
            .execute(
                "UPDATE chats SET unread = 4, locked = 1, pinned = 1, last_activity = 5000 WHERE id = ?1",
                params![chat],
            )
            .unwrap();

        let imported = import_transfer_merge(
            &dst_archive,
            &dst_dir.path().join("media"),
            &bundle,
            "pass1234",
        )
        .unwrap();
        assert_eq!(imported.chats_merged, 1);
        assert_eq!(imported.messages_imported, 1);
        assert_eq!(imported.messages_skipped, 1);

        // Both older imported message and destination's newer message exist.
        assert!(dst_archive.message(chat, "old-1").unwrap().is_some());
        assert!(dst_archive.message(chat, "shared-2").unwrap().is_some());
        assert!(dst_archive.message(chat, "new-3").unwrap().is_some());

        // Destination's live chat state and newer last_activity were preserved.
        let live = dst_archive.chat(chat).unwrap().unwrap();
        assert_eq!(live.unread, 4);
        assert!(live.locked);
        assert!(live.pinned);
        assert_eq!(live.last_activity, 5000);
        assert_eq!(live.name, "Carol Live");
    }

    #[test]
    fn rejects_short_passphrase_and_session_db_export() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("archive.db");
        let key = [81u8; 32];
        let archive = Archive::open_encrypted_for_test(&db, &key).unwrap();
        drop(archive);

        let bundle = dir.path().join("out.zftransfer");
        let short = export_transfer_with_key(
            &db,
            &key,
            &dir.path().join("media"),
            None,
            &bundle,
            &TransferOptions {
                passphrase: "123".into(),
                include_media: false,
            },
        );
        assert!(short.is_err());
        assert!(!bundle.exists());

        let session_db = dir.path().join("session.db");
        fs::write(&session_db, b"not-for-transfer").unwrap();
        let refused = export_transfer(
            &session_db,
            &dir.path().join("media"),
            None,
            &bundle,
            &TransferOptions {
                passphrase: "valid-pass".into(),
                include_media: false,
            },
        );
        assert!(refused.is_err());
        assert!(refused.unwrap_err().contains("session.db"));
    }

    /// Format 1 transfer bundles encrypted the history database but stored
    /// media files as plaintext ZIP entries. Importing one must still merge
    /// the history and copy its media into the destination cache.
    #[test]
    fn legacy_format_one_transfer_imports_plaintext_media() {
        let src_dir = tempfile::tempdir().unwrap();
        let src_db = src_dir.path().join("archive.db");
        let src_media = src_dir.path().join("media");
        fs::create_dir_all(&src_media).unwrap();
        let photo = src_media.join("legacy.jpg");
        fs::write(&photo, b"legacy-media-bytes").unwrap();

        let src_key = [71u8; 32];
        let src_archive = Archive::open_encrypted_for_test(&src_db, &src_key).unwrap();
        let chat = "alice@s.whatsapp.net";
        src_archive.ensure_chat(chat, "Alice").unwrap();
        let mut message = message(chat, "photo-1", 1000, false);
        message.content = Content::Image {
            caption: None,
            media: make_media(photo.clone(), "image/jpeg"),
            motion: None,
        };
        src_archive.insert_message(&message, None).unwrap();
        drop(src_archive);

        let passphrase = "legacy-pass";
        let bundle = src_dir.path().join("v2.zftransfer");
        export_transfer_with_key(
            &src_db,
            &src_key,
            &src_media,
            None,
            &bundle,
            &TransferOptions {
                passphrase: passphrase.into(),
                include_media: true,
            },
        )
        .unwrap();

        let manifest: TransferManifest = {
            let mut zip = zip::ZipArchive::new(fs::File::open(&bundle).unwrap()).unwrap();
            read_zip_json(&mut zip, "manifest.json").unwrap()
        };
        let salt = hex_decode(&manifest.kdf_salt_hex).unwrap();
        let entries_key = derive_entries_key(passphrase, &salt, manifest.kdf_rounds);
        let legacy = src_dir.path().join("legacy.zftransfer");
        {
            let file = fs::File::create(&legacy).unwrap();
            let mut output = zip::ZipWriter::new(file);
            let mut input = zip::ZipArchive::new(fs::File::open(&bundle).unwrap()).unwrap();
            for index in 0..input.len() {
                let mut entry = input.by_index(index).unwrap();
                let name = entry.name().unwrap().into_owned();
                if name == "manifest.json" {
                    let mut old = manifest.clone();
                    old.format_version = 1;
                    output
                        .start_file("manifest.json", SimpleFileOptions::default())
                        .unwrap();
                    output
                        .write_all(&serde_json::to_vec_pretty(&old).unwrap())
                        .unwrap();
                } else if name.starts_with("media/") {
                    let temp = tempfile::NamedTempFile::new().unwrap();
                    copy_zip_entry_with_key(&mut entry, temp.path(), Some(&entries_key), &name)
                        .unwrap();
                    let bytes = fs::read(temp.path()).unwrap();
                    output
                        .start_file(
                            &name,
                            SimpleFileOptions::default()
                                .compression_method(zip::CompressionMethod::Stored),
                        )
                        .unwrap();
                    output.write_all(&bytes).unwrap();
                } else {
                    let mut bytes = Vec::new();
                    entry.read_to_end(&mut bytes).unwrap();
                    output
                        .start_file(
                            &name,
                            SimpleFileOptions::default()
                                .compression_method(zip::CompressionMethod::Stored),
                        )
                        .unwrap();
                    output.write_all(&bytes).unwrap();
                }
            }
            output.finish().unwrap();
        }

        let dst_dir = tempfile::tempdir().unwrap();
        let dst_media = dst_dir.path().join("media");
        let dst_archive = Archive::in_memory().unwrap();
        let imported =
            import_transfer_merge(&dst_archive, &dst_media, &legacy, passphrase).unwrap();
        assert_eq!(imported.chats_merged, 1);
        assert_eq!(imported.messages_imported, 1);
        assert_eq!(imported.media_copied, 1);
        let imported_message = dst_archive.message(chat, "photo-1").unwrap().unwrap();
        match imported_message.content {
            Content::Image { media, .. } => {
                let path = media.path.expect("media path");
                assert!(path.starts_with(&dst_media));
                assert_eq!(fs::read(path).unwrap(), b"legacy-media-bytes");
            }
            other => panic!("unexpected content: {other:?}"),
        }
    }
}
