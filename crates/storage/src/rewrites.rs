//! Amended and rebased commits are versions of one commit (spec 8.1, 9.6).
//!
//! Git reports "this commit became that one". Commits linked by such reports form a
//! group, and a group is counted for the commits it started from: one for an amend, two
//! when two commits were squashed. Groups do not depend on the order in which the
//! reports and the commits arrive, and they also cover a rebase that was undone and
//! done again.

use std::collections::BTreeSet;

use devchievements_daily_rank::DailyRankThresholds;
use sqlx::{Sqlite, SqliteConnection, SqlitePool, Transaction};

use crate::StorageResult;

/// The members of a commit's group: itself and everything linked to it, either way.
const GROUP: &str = "WITH RECURSIVE versions (sha) AS (
        SELECT ?2
        UNION
        SELECT CASE WHEN r.old_sha = versions.sha THEN r.new_sha ELSE r.old_sha END
        FROM versions JOIN commit_rewrites r
          ON r.canonical_repository_id = ?1
         AND (r.old_sha = versions.sha OR r.new_sha = versions.sha)
     )";

/// Record which commits became which, and stop counting a version twice.
///
/// Returns how many commits had been counted a second time and no longer are.
pub async fn record(
    pool: &SqlitePool,
    repository_id: &str,
    pairs: &[(String, String)],
    now_ms: i64,
    thresholds: &DailyRankThresholds,
) -> StorageResult<usize> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut changed = BTreeSet::new();
    for (old, new) in pairs.iter().filter(|(old, new)| old != new) {
        let added = sqlx::query(
            "INSERT OR IGNORE INTO commit_rewrites
                (canonical_repository_id, old_sha, new_sha, observed_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(repository_id)
        .bind(old)
        .bind(new)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if added > 0 {
            changed.insert(new.as_str());
        }
    }

    let mut corrected = 0;
    for sha in changed {
        corrected += correct_group(&mut tx, repository_id, sha).await?;
    }
    if corrected > 0 {
        crate::projections::rebuild_within(&mut tx, now_ms, thresholds).await?;
    }
    tx.commit().await?;
    Ok(corrected)
}

/// Keep the events of the commits a group started from. When none of those was seen,
/// the earliest version stands for them.
async fn correct_group(
    tx: &mut Transaction<'_, Sqlite>,
    repository_id: &str,
    sha: &str,
) -> StorageResult<usize> {
    let events: Vec<(String, bool)> = sqlx::query_as(&format!(
        "{GROUP}
         SELECT e.event_id, EXISTS (
                SELECT 1 FROM commit_rewrites r
                WHERE r.canonical_repository_id = ?1 AND r.new_sha = e.commit_sha)
         FROM versions JOIN events e
           ON e.canonical_repository_id = ?1 AND e.commit_sha = versions.sha
         ORDER BY 2, e.occurred_at, e.event_id"
    ))
    .bind(repository_id)
    .bind(sha)
    .fetch_all(&mut **tx)
    .await?;

    let Some((kept, _)) = events.first() else {
        return Ok(0);
    };
    let mut corrected = 0;
    for (event, is_version) in &events[1..] {
        if *is_version {
            crate::repositories::absorb_event(tx, event, kept).await?;
            corrected += 1;
        }
    }
    Ok(corrected)
}

/// Whether some version of this commit is already recorded.
pub(crate) async fn is_recorded(
    connection: &mut SqliteConnection,
    repository_id: &str,
    sha: &str,
) -> StorageResult<bool> {
    let found: Option<(i64,)> = sqlx::query_as(&format!(
        "{GROUP}
         SELECT 1 FROM versions JOIN events e
           ON e.canonical_repository_id = ?1 AND e.commit_sha = versions.sha
         LIMIT 1"
    ))
    .bind(repository_id)
    .bind(sha)
    .fetch_optional(connection)
    .await?;
    Ok(found.is_some())
}
