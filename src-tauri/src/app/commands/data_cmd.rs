//! Export the whole TieZ data directory as one ZIP backup.
//!
//! The archive layout mirrors the data directory itself (restore = unzip
//! into an empty folder and point the data path at it):
//! `clipboard.db` (history + settings, which live in its `settings` table),
//! `attachments/`, `emoji_favorites/`, `paste_files/`, `plugins/`,
//! `themes/`, any other files the user keeps there, and the master-key
//! files the encrypted entries need. Transient state is left out:
//! `session/` (swept at startup), `backups/` (old exports would nest),
//! `tiez.log`, `datapath.txt` (points at this machine's folder) and the
//! live `clipboard.db-wal`/`-shm` pair.
//!
//! Adapted from QuickClipboard's `export_data_zip` / `add_dir_to_zip`
//! (src-tauri/src/services/data_management/mod.rs), used under the
//! Apache License, Version 2.0. Unlike QuickClipboard, which closes its
//! database before copying the file, TieZ keeps running: the database is
//! snapshotted with `VACUUM INTO` (consistent, WAL included) and only
//! that snapshot is packed.

use crate::app_state::AppDataDir;
use crate::database::DbState;
use crate::error::{AppError, AppResult};
use std::io::Write;
use std::path::{Path, PathBuf};
use tauri::State;

/// Reserved root entry describing the archive; a user file with this name
/// in the data directory is not packed (it would collide on extraction).
const MANIFEST_NAME: &str = "tiez-export.json";

/// Root entries that never go into the archive. `clipboard.db` itself is
/// packed from the VACUUM snapshot, not from the live file.
const EXCLUDED_ROOT_FILES: &[&str] = &[
    "clipboard.db",
    "clipboard.db-wal",
    "clipboard.db-shm",
    "clipboard.db-journal",
    "datapath.txt",
    "tiez.log",
    MANIFEST_NAME,
];
const EXCLUDED_ROOT_DIRS: &[&str] = &["session", "backups"];

/// Master-key files: without them the encrypted settings/history in the
/// snapshot stay unreadable after a restore, so they travel with the data
/// (same as the data-path migration). Packed owner-only; the UI warns
/// that the ZIP holds sensitive data.
const KEY_FILES: &[&str] = &["master.key", "master.key.dpapi"];

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDataReport {
    pub path: String,
    /// Files packed, manifest included.
    pub files: u64,
    /// Size of the finished ZIP in bytes.
    pub bytes: u64,
    /// Symlinks and in-flight temp files left out.
    pub skipped: u64,
}

#[tauri::command]
pub async fn export_data_zip(
    state: State<'_, DbState>,
    app_data: State<'_, AppDataDir>,
    target_path: String,
) -> AppResult<ExportDataReport> {
    let data_dir = app_data
        .0
        .lock()
        .map_err(|error| AppError::Internal(error.to_string()))?
        .clone();
    let conn = state.conn.clone();
    tauri::async_runtime::spawn_blocking(move || {
        write_export_zip(&conn, &data_dir, Path::new(&target_path))
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))?
}

fn write_export_zip(
    conn: &std::sync::Arc<std::sync::Mutex<rusqlite::Connection>>,
    data_dir: &Path,
    target: &Path,
) -> AppResult<ExportDataReport> {
    if !data_dir.is_dir() {
        return Err(AppError::Validation(format!(
            "Data directory does not exist: {}",
            data_dir.to_string_lossy()
        )));
    }
    let target = normalize_target(target);
    if target.is_dir() {
        return Err(AppError::Validation(
            "Export target is a directory".to_string(),
        ));
    }
    let target_dir = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&target_dir).map_err(AppError::from)?;
    // Canonical forms for the "exporting into the data directory" check:
    // the archive (and its temp sibling) must not pack themselves.
    let canonical_data = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let canonical_target_dir =
        std::fs::canonicalize(&target_dir).unwrap_or_else(|_| target_dir.clone());
    let target_name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    let canonical_target = canonical_target_dir.join(&target_name);

    // Only when the archive lands inside the data directory can the walk
    // meet it; elsewhere no per-file comparison is needed.
    let exclude = canonical_target
        .starts_with(&canonical_data)
        .then_some(canonical_target.as_path());
    let snapshot = snapshot_database(conn)?;
    let result = pack_zip(data_dir, &snapshot, &target, exclude);
    let _ = std::fs::remove_file(&snapshot);
    result
}

/// `VACUUM INTO` a temp file: a consistent snapshot including committed
/// WAL data, taken while the app keeps running. The connection lock is
/// held only for the snapshot, not for the whole packing.
fn snapshot_database(
    conn: &std::sync::Arc<std::sync::Mutex<rusqlite::Connection>>,
) -> AppResult<PathBuf> {
    let snapshot = std::env::temp_dir().join(format!(
        "tiez-export-{}-{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0)
    ));
    let guard = conn
        .lock()
        .map_err(|error| AppError::Internal(error.to_string()))?;
    let snapshot_arg = snapshot.to_string_lossy().to_string();
    if let Err(error) = guard.execute("VACUUM main INTO ?1", [&snapshot_arg]) {
        let _ = std::fs::remove_file(&snapshot);
        return Err(AppError::Database(format!(
            "Cannot snapshot database for export: {error}"
        )));
    }
    drop(guard);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&snapshot, std::fs::Permissions::from_mode(0o600));
    }
    Ok(snapshot)
}

fn pack_zip(
    data_dir: &Path,
    snapshot: &Path,
    target: &Path,
    exclude_canonical: Option<&Path>,
) -> AppResult<ExportDataReport> {
    // Pack into a temp sibling and rename into place, so a failed export
    // never truncates the previous backup sitting at the target path.
    let temp_target = temp_sibling(target);
    let outcome = (|| -> AppResult<(u64, u64)> {
        let file = std::fs::File::create(&temp_target).map_err(AppError::from)?;
        let mut zip = zip::ZipWriter::new(file);
        let mut stats = PackStats::default();

        let manifest = serde_json::json!({
            "app": "TieZ",
            "format": 1,
            "appVersion": env!("CARGO_PKG_VERSION"),
            "exportedAt": chrono::Local::now().to_rfc3339(),
        });
        zip.start_file(MANIFEST_NAME, file_options(MANIFEST_NAME, None, false))
            .map_err(zip_error)?;
        zip.write_all(manifest.to_string().as_bytes())
            .map_err(AppError::from)?;
        stats.files += 1;

        add_file_to_zip(&mut zip, snapshot, "clipboard.db", false)?;
        stats.files += 1;

        add_dir_to_zip(&mut zip, data_dir, data_dir, exclude_canonical, &mut stats)?;

        zip.finish().map_err(zip_error)?;
        Ok((stats.files, stats.skipped))
    })();
    let (files, skipped) = match outcome {
        Ok(stats) => stats,
        Err(error) => {
            let _ = std::fs::remove_file(&temp_target);
            return Err(error);
        }
    };

    replace_file(&temp_target, target)?;
    let bytes = std::fs::metadata(target)
        .map(|meta| meta.len())
        .unwrap_or(0);
    Ok(ExportDataReport {
        path: target.to_string_lossy().to_string(),
        files,
        bytes,
        skipped,
    })
}

#[derive(Default)]
struct PackStats {
    files: u64,
    skipped: u64,
}

/// Recursive walk adapted from QuickClipboard's `add_dir_to_zip`, with
/// forward-slash entry names (theirs kept Windows backslashes), empty
/// directories preserved, and symlinks left out instead of followed
/// (a link could point outside the data directory or loop forever).
fn add_dir_to_zip(
    zip: &mut zip::ZipWriter<std::fs::File>,
    root: &Path,
    dir: &Path,
    exclude_canonical: Option<&Path>,
    stats: &mut PackStats,
) -> AppResult<()> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(AppError::from)?
        .map(|entry| entry.map(|entry| entry.path()).map_err(AppError::from))
        .collect::<AppResult<_>>()?;
    entries.sort();

    for path in entries {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let at_root = dir == root;
        let metadata = std::fs::symlink_metadata(&path).map_err(AppError::from)?;
        if metadata.file_type().is_symlink() {
            stats.skipped += 1;
            continue;
        }
        if metadata.is_dir() {
            if at_root && EXCLUDED_ROOT_DIRS.contains(&name.as_str()) {
                continue;
            }
            let entry_name = format!("{}/", zip_entry_name(root, &path));
            zip.add_directory(entry_name, file_options("", Some(&path), false))
                .map_err(zip_error)?;
            add_dir_to_zip(zip, root, &path, exclude_canonical, stats)?;
            continue;
        }
        if !metadata.is_file() {
            stats.skipped += 1;
            continue;
        }
        if at_root && EXCLUDED_ROOT_FILES.contains(&name.as_str()) {
            continue;
        }
        // In-flight attachment writes (`write_attachment` temp files).
        if name.starts_with('.') && name.ends_with(".tmp") {
            stats.skipped += 1;
            continue;
        }
        // The archive itself when the user exports into the data folder
        // (its temp sibling is already skipped by the .tmp rule above).
        if let Some(excluded) = exclude_canonical {
            if std::fs::canonicalize(&path).ok().as_deref() == Some(excluded) {
                continue;
            }
        }
        let entry_name = zip_entry_name(root, &path);
        let owner_only = at_root && KEY_FILES.contains(&name.as_str());
        add_file_to_zip(zip, &path, &entry_name, owner_only)?;
        stats.files += 1;
    }
    Ok(())
}

fn add_file_to_zip(
    zip: &mut zip::ZipWriter<std::fs::File>,
    source: &Path,
    entry_name: &str,
    owner_only: bool,
) -> AppResult<()> {
    let mut file = std::fs::File::open(source).map_err(|error| {
        AppError::IO(format!("Cannot read {}: {error}", source.to_string_lossy()))
    })?;
    zip.start_file(
        entry_name,
        file_options(entry_name, Some(source), owner_only),
    )
    .map_err(zip_error)?;
    std::io::copy(&mut file, zip).map_err(AppError::from)?;
    Ok(())
}

/// Entry name relative to the data directory, always with `/` separators.
fn zip_entry_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn file_options(
    entry_name: &str,
    source: Option<&Path>,
    owner_only: bool,
) -> zip::write::SimpleFileOptions {
    // Already-compressed payloads (most attachments) are stored as-is;
    // deflating them only burns CPU. Same list as the file-transfer
    // batch archive.
    let extension = Path::new(entry_name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let already_compressed = [
        "zip", "rar", "7z", "gz", "bz2", "xz", "jpg", "jpeg", "png", "gif", "webp", "heic", "avif",
        "mp3", "aac", "m4a", "mp4", "mov", "mkv", "webm", "pdf",
    ]
    .contains(&extension.as_str());
    let method = if already_compressed {
        zip::CompressionMethod::Stored
    } else {
        zip::CompressionMethod::Deflated
    };
    let mut options = zip::write::SimpleFileOptions::default()
        .compression_method(method)
        .unix_permissions(if owner_only { 0o600 } else { 0o644 });
    if let Some(modified) = source.and_then(zip_modified_time) {
        options = options.last_modified_time(modified);
    }
    options
}

/// A file's own modification time for its zip entry (same helper as the
/// file-transfer batch archive). None outside zip's 1980-2107 range.
fn zip_modified_time(path: &Path) -> Option<zip::DateTime> {
    use chrono::{Datelike, Timelike};
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let local: chrono::DateTime<chrono::Local> = modified.into();
    zip::DateTime::from_date_and_time(
        u16::try_from(local.year()).ok()?,
        local.month() as u8,
        local.day() as u8,
        local.hour() as u8,
        local.minute() as u8,
        local.second() as u8,
    )
    .ok()
}

fn zip_error(error: zip::result::ZipError) -> AppError {
    AppError::IO(format!("Cannot write export ZIP: {error}"))
}

/// The save dialog normally supplies `.zip`; add it when the typed name
/// has no (or a different) extension so the backup is recognisable.
fn normalize_target(target: &Path) -> PathBuf {
    let is_zip = target
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.eq_ignore_ascii_case("zip"))
        .unwrap_or(false);
    if is_zip {
        return target.to_path_buf();
    }
    let mut name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "tiez-backup".into());
    name.push(".zip");
    target.with_file_name(name)
}

fn temp_sibling(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "tiez-backup.zip".to_string());
    target.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

/// Rename the finished archive over the target. `fs::rename` refuses to
/// overwrite on Windows, so the old file is parked aside first and put
/// back if the rename fails.
fn replace_file(temp_target: &Path, target: &Path) -> AppResult<()> {
    if !target.exists() {
        return std::fs::rename(temp_target, target).map_err(AppError::from);
    }
    let parked = temp_sibling(target).with_extension("old");
    let _ = std::fs::remove_file(&parked);
    std::fs::rename(target, &parked).map_err(AppError::from)?;
    match std::fs::rename(temp_target, target) {
        Ok(()) => {
            let _ = std::fs::remove_file(&parked);
            Ok(())
        }
        Err(error) => {
            let _ = std::fs::rename(&parked, target);
            let _ = std::fs::remove_file(temp_target);
            Err(AppError::from(error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn test_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tiez-export-test-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn zip_entry_names(path: &Path) -> Vec<String> {
        let file = std::fs::File::open(path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().to_string())
            .collect()
    }

    #[test]
    fn exports_snapshot_attachments_and_settings_excluding_transient_state() {
        let root = test_root("basic");
        let data_dir = root.join("data");
        std::fs::create_dir_all(data_dir.join("attachments")).unwrap();
        std::fs::create_dir_all(data_dir.join("plugins")).unwrap();
        std::fs::create_dir_all(data_dir.join("session/attachments")).unwrap();
        std::fs::create_dir_all(data_dir.join("backups")).unwrap();
        std::fs::create_dir_all(data_dir.join("themes/empty-theme")).unwrap();
        std::fs::write(data_dir.join("attachments/img_1.png"), b"png-bytes").unwrap();
        std::fs::write(data_dir.join("plugins/a.js"), b"// plugin").unwrap();
        std::fs::write(data_dir.join("session/attachments/img_2.png"), b"session").unwrap();
        std::fs::write(data_dir.join("backups/old.zip"), b"old").unwrap();
        std::fs::write(data_dir.join("tiez.log"), b"log").unwrap();
        std::fs::write(data_dir.join("datapath.txt"), b"D:\\elsewhere").unwrap();
        std::fs::write(data_dir.join("master.key"), b"key").unwrap();
        std::fs::write(data_dir.join("attachments/.img_3.png.1.tmp"), b"partial").unwrap();

        let conn = rusqlite::Connection::open(data_dir.join("clipboard.db")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO settings VALUES ('app.theme', 'dark');",
        )
        .unwrap();
        let conn = std::sync::Arc::new(std::sync::Mutex::new(conn));

        // No .zip extension typed: the export adds it.
        let report = write_export_zip(&conn, &data_dir, &root.join("backup")).unwrap();
        let target = root.join("backup.zip");
        assert_eq!(report.path, target.to_string_lossy());
        assert!(report.bytes > 0);
        assert_eq!(report.skipped, 1);

        let names = zip_entry_names(&target);
        for expected in [
            "tiez-export.json",
            "clipboard.db",
            "attachments/img_1.png",
            "plugins/a.js",
            "master.key",
            "themes/empty-theme/",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "missing {expected}: {names:?}"
            );
        }
        for excluded in [
            "session",
            "backups",
            "tiez.log",
            "datapath.txt",
            ".tmp",
            "-wal",
            "-shm",
        ] {
            assert!(
                !names.iter().any(|name| name.contains(excluded)),
                "should not pack {excluded}: {names:?}"
            );
        }

        // The packed database is the snapshot: settings survive, WAL included.
        let file = std::fs::File::open(&target).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut db_bytes = Vec::new();
        archive
            .by_name("clipboard.db")
            .unwrap()
            .read_to_end(&mut db_bytes)
            .unwrap();
        let restored = root.join("restored.db");
        std::fs::write(&restored, db_bytes).unwrap();
        let restored_conn = rusqlite::Connection::open(&restored).unwrap();
        let theme: String = restored_conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'app.theme'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(theme, "dark");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exporting_into_the_data_directory_does_not_pack_the_archive_itself() {
        let root = test_root("inside");
        let data_dir = root.join("data");
        std::fs::create_dir_all(data_dir.join("attachments")).unwrap();
        std::fs::write(data_dir.join("attachments/img_1.png"), b"png").unwrap();
        // A previous export at the same path must not be packed either.
        std::fs::write(data_dir.join("backup.zip"), b"previous export").unwrap();

        let conn = rusqlite::Connection::open(data_dir.join("clipboard.db")).unwrap();
        conn.execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);")
            .unwrap();
        let conn = std::sync::Arc::new(std::sync::Mutex::new(conn));

        let report = write_export_zip(&conn, &data_dir, &data_dir.join("backup.zip")).unwrap();
        let names = zip_entry_names(&data_dir.join("backup.zip"));
        assert!(!names.iter().any(|name| name == "backup.zip"), "{names:?}");
        assert!(names.iter().any(|name| name == "attachments/img_1.png"));
        assert_eq!(
            report.files as usize,
            names.iter().filter(|n| !n.ends_with('/')).count()
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
