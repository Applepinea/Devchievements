//! Update safety net (spec 40.3).
//!
//! Tauri's updater already verifies the signature of every artifact it installs,
//! so the trust question is solved by the plugin plus the pubkey in
//! `tauri.conf.json`. What the plugin cannot know is that this app keeps a SQLite
//! database that a new version may migrate.
//!
//! So the rule implemented here is: before a version change is allowed to touch
//! the database, the database is copied aside. The copy is deleted only after the
//! new version has opened and migrated it successfully. If the open or the
//! migration fails, the copy is put back, which turns "a bad update" into "an
//! update that did not happen" instead of "a user who lost their history".

use std::path::{Path, PathBuf};

/// Update feed endpoints (spec 40.3).
///
/// Empty on a local build: there is no published feed yet, and inventing a URL
/// would make `configured: true` a lie. `tauri.conf.json` carries the same list,
/// and `the_endpoint_list_matches_the_config` keeps the two from drifting.
pub(crate) const ENDPOINTS: &[&str] = &[];

/// Name of the pre-update copy, next to the database it protects.
const SNAPSHOT_NAME: &str = "companion.db.pre-update";

/// Where the pre-update copy lives for a given data directory.
pub(crate) fn snapshot_path(data_dir: &Path) -> PathBuf {
    data_dir.join(SNAPSHOT_NAME)
}

/// Copy the database aside before an update.
///
/// Returns `Ok(None)` when there is no database yet: a fresh install has nothing
/// to protect, and creating an empty snapshot would make the rollback path think
/// there is something to go back to.
///
/// Asked of SQLite, not of the file system: recent commits are in the log beside the
/// database file, and a copy of the file alone would leave them out.
pub(crate) async fn snapshot_database(data_dir: &Path) -> Result<Option<PathBuf>, String> {
    let live = data_dir.join("companion.db");
    if !live.exists() {
        return Ok(None);
    }
    let target = snapshot_path(data_dir);
    let pool = devchievements_storage::open(&live)
        .await
        .map_err(|e| e.to_string())?;
    let copied = devchievements_storage::backup::backup(&pool, &target).await;
    pool.close().await;
    copied.map_err(|e| format!("copy {}: {e}", live.display()))?;
    Ok(Some(target))
}

/// Whether a pre-update copy is waiting to be either confirmed or restored.
pub(crate) fn has_snapshot(data_dir: &Path) -> bool {
    snapshot_path(data_dir).exists()
}

/// Put the pre-update copy back over the live database.
pub(crate) fn restore_snapshot(data_dir: &Path) -> Result<(), String> {
    let snapshot = snapshot_path(data_dir);
    if !snapshot.exists() {
        return Err("no pre-update snapshot to restore".to_string());
    }
    devchievements_storage::backup::restore(&snapshot, &data_dir.join("companion.db"))
        .map_err(|e| e.to_string())?;
    clear_snapshot(data_dir)
}

/// Drop the pre-update copy: the new version started and migrated successfully.
pub(crate) fn clear_snapshot(data_dir: &Path) -> Result<(), String> {
    let snapshot = snapshot_path(data_dir);
    if !snapshot.exists() {
        return Ok(());
    }
    std::fs::remove_file(&snapshot).map_err(|e| format!("remove {}: {e}", snapshot.display()))
}

/// What the UI and `--update-status` report.
///
/// `configured` is false when no endpoint is set in `tauri.conf.json`. That is the
/// honest answer for a local build: there is no feed to ask, so no check happens
/// and nothing pretends to have checked.
pub(crate) fn status(endpoints: usize) -> serde_json::Value {
    let data_dir = crate::default_data_dir();
    serde_json::json!({
        "configured": endpoints > 0,
        "endpoints": endpoints,
        "currentVersion": env!("CARGO_PKG_VERSION"),
        "snapshotPresent": has_snapshot(&data_dir),
        "snapshotPath": snapshot_path(&data_dir).to_string_lossy(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devch-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    /// A database whose only row is still in the log, as after a commit a moment ago.
    async fn live_database(dir: &Path) -> sqlx::SqlitePool {
        let pool = devchievements_storage::open(&dir.join("companion.db"))
            .await
            .expect("open");
        sqlx::raw_sql("CREATE TABLE t (v TEXT); INSERT INTO t VALUES ('old');")
            .execute(&pool)
            .await
            .expect("write");
        pool
    }

    async fn value(path: &Path) -> String {
        let pool = devchievements_storage::open(path).await.expect("open");
        let row: (String,) = sqlx::query_as("SELECT v FROM t")
            .fetch_one(&pool)
            .await
            .expect("read");
        pool.close().await;
        row.0
    }

    #[async_std::test]
    async fn a_fresh_install_has_nothing_to_snapshot() {
        let dir = scratch("fresh");
        assert_eq!(snapshot_database(&dir).await.expect("snapshot"), None);
        assert!(!has_snapshot(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[async_std::test]
    async fn restoring_brings_back_recent_commits_and_drops_the_copy() {
        let dir = scratch("restore");
        let pool = live_database(&dir).await;
        let snapshot = snapshot_database(&dir).await.expect("snapshot");
        assert_eq!(value(&snapshot.expect("some")).await, "old");

        sqlx::query("UPDATE t SET v = 'broken'")
            .execute(&pool)
            .await
            .expect("update");
        pool.close().await;
        restore_snapshot(&dir).expect("restore");
        assert!(!has_snapshot(&dir));
        assert_eq!(value(&dir.join("companion.db")).await, "old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[async_std::test]
    async fn a_successful_start_drops_the_copy_without_touching_the_database() {
        let dir = scratch("clear");
        live_database(&dir).await.close().await;
        snapshot_database(&dir).await.expect("snapshot");
        clear_snapshot(&dir).expect("clear");
        assert!(!has_snapshot(&dir));
        assert_eq!(value(&dir.join("companion.db")).await, "old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_endpoint_list_matches_the_config() {
        let raw = include_str!("../tauri.conf.json");
        let config: serde_json::Value = serde_json::from_str(raw).expect("tauri.conf.json parses");
        let configured = config["plugins"]["updater"]["endpoints"]
            .as_array()
            .expect("plugins.updater.endpoints is an array");
        assert_eq!(
            configured.len(),
            ENDPOINTS.len(),
            "tauri.conf.json and update::ENDPOINTS disagree about the update feed"
        );
        assert!(
            !config["plugins"]["updater"]["pubkey"]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "spec 40.3: updates are signature-verified, so a pubkey is required"
        );
    }

    #[test]
    fn restoring_without_a_copy_is_an_error_not_a_silent_no_op() {
        let dir = scratch("nothing");
        assert!(restore_snapshot(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
