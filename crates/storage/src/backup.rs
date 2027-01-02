//! Backup and restore of the database (spec 26.4).
//!
//! # Why VACUUM INTO
//!
//! Copying the file while the app runs can capture a torn write. VACUUM INTO asks
//! SQLite for a consistent snapshot into a new file, which is exactly the guarantee a
//! backup needs and costs one statement.
//!
//! # Why restore is not automatic
//!
//! Replacing the database under a running process is not safe, so restore is meant to
//! run while the app is closed. It refuses any file that does not look like a SQLite
//! database, because overwriting user data with the wrong file is unrecoverable.

use std::path::{Path, PathBuf};

use sqlx::SqlitePool;

use crate::StorageResult;

/// `path` with `suffix` after its full name, the way SQLite names its side files.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// What a backup produced.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BackupReport {
    /// Where it was written.
    pub path: String,
    /// Size of the written file.
    pub bytes: i64,
}

/// Write a consistent snapshot of the database to the given destination.
pub async fn backup(pool: &SqlitePool, destination: &Path) -> StorageResult<BackupReport> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| crate::StorageError::DirectoryUnavailable(e.to_string()))?;
    }
    // VACUUM INTO refuses to overwrite. An older backup of the same name is replaced
    // only once the new one is complete.
    let staging = beside(destination, ".tmp");
    if staging.exists() {
        std::fs::remove_file(&staging)
            .map_err(|e| crate::StorageError::DirectoryUnavailable(e.to_string()))?;
    }
    let written = sqlx::query("VACUUM INTO ?")
        .bind(staging.to_string_lossy().to_string())
        .execute(pool)
        .await;
    if let Err(error) = written {
        let _ = std::fs::remove_file(&staging);
        return Err(error.into());
    }
    std::fs::rename(&staging, destination)
        .map_err(|e| crate::StorageError::DirectoryUnavailable(e.to_string()))?;

    let bytes = std::fs::metadata(destination)
        .map(|m| m.len() as i64)
        .unwrap_or(0);

    Ok(BackupReport {
        path: destination.to_string_lossy().to_string(),
        bytes,
    })
}

/// Why a restore was refused.
#[derive(Debug)]
pub enum RestoreError {
    /// The source file does not start with the SQLite header.
    NotADatabase(String),
    /// The file could not be copied.
    Io(String),
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestoreError::NotADatabase(p) => write!(f, "not a SQLite database: {p}"),
            RestoreError::Io(m) => write!(f, "restore io error: {m}"),
        }
    }
}

impl std::error::Error for RestoreError {}

/// Replace the target database with the contents of the source file.
///
/// Refuses anything that is not a SQLite file, because overwriting the user's data with
/// an arbitrary file is unrecoverable.
pub fn restore(source: &Path, target: &Path) -> Result<(), RestoreError> {
    use std::io::Read;

    let mut header = [0u8; 16];
    let mut file = std::fs::File::open(source).map_err(|e| RestoreError::Io(e.to_string()))?;
    file.read_exact(&mut header)
        .map_err(|e| RestoreError::Io(e.to_string()))?;
    if &header != b"SQLite format 3\0" {
        return Err(RestoreError::NotADatabase(
            source.to_string_lossy().to_string(),
        ));
    }
    drop(file);

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| RestoreError::Io(e.to_string()))?;
    }
    // Stage beside the target, so an interrupted restore cannot leave a half-written
    // database in place.
    let staging = target.with_extension("restore-tmp");
    std::fs::copy(source, &staging).map_err(|e| RestoreError::Io(e.to_string()))?;
    // The side files belong to the database being replaced: SQLite would replay that
    // log into the restored one. On Windows this fails while the app is running, which
    // is the moment a restore must not happen anyway.
    for suffix in ["-wal", "-shm"] {
        match std::fs::remove_file(beside(target, suffix)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let _ = std::fs::remove_file(&staging);
                return Err(RestoreError::Io(format!("close Devchievements first: {e}")));
            }
        }
    }
    std::fs::rename(&staging, target).map_err(|e| RestoreError::Io(e.to_string()))?;
    Ok(())
}

/// Delete all recorded activity, keeping the schema.
///
/// Rows rather than files: the app has the database open, and Windows does not delete
/// an open file.
pub async fn clear(pool: &SqlitePool) -> StorageResult<()> {
    let mut tx = pool.begin().await?;
    let tables: Vec<(String,)> = sqlx::query_as(
        "SELECT name FROM sqlite_master
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> 'schema_meta'",
    )
    .fetch_all(&mut *tx)
    .await?;
    // Otherwise the order of the tables would have to follow their references.
    sqlx::query("PRAGMA defer_foreign_keys = ON")
        .execute(&mut *tx)
        .await?;
    for (table,) in tables {
        sqlx::query(&format!("DELETE FROM \"{table}\""))
            .execute(&mut *tx)
            .await?;
    }
    // The rest of this table describes the schema, not the user.
    sqlx::query("DELETE FROM schema_meta WHERE key <> 'schema_version'")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    // Deleted rows stay readable in the file until it is rewritten, and in the log
    // until it is emptied.
    sqlx::query("VACUUM").execute(pool).await?;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(pool)
        .await?;
    Ok(())
}
