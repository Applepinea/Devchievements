//! One repository, one id (spec 6.1).
//!
//! A repository without a remote is known by its folder. Once it has a remote, or once
//! an older build recorded it under another spelling of that folder, its rows have to
//! move: otherwise the same commits are counted once per id.

use devchievements_daily_rank::DailyRankThresholds;
use devchievements_events::repository::{local_key, RepositoryIdentity};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::StorageResult;

/// The id to store new events of a repository under.
///
/// `git_dir` is any spelling of its git directory or folder. Rows recorded under the
/// folder are moved to the returned id first.
pub async fn resolve(
    pool: &SqlitePool,
    remote_url: Option<&str>,
    git_dir: &str,
    now_ms: i64,
    thresholds: &DailyRankThresholds,
) -> StorageResult<String> {
    let key = local_key(git_dir);
    let known: Vec<(String,)> = sqlx::query_as(
        "SELECT canonical_repository_id FROM repository_projection
         WHERE canonical_repository_id LIKE 'local:%'
         ORDER BY first_seen_at, canonical_repository_id",
    )
    .fetch_all(pool)
    .await?;
    let mut recorded: Vec<String> = known
        .into_iter()
        .map(|(id,)| id)
        .filter(|id| local_key(&id["local:".len()..]) == key)
        .collect();

    let id = match remote_url.and_then(RepositoryIdentity::from_remote_url) {
        Some(remote) => remote.canonical_id,
        // The id shown so far stays, so that the alias of the repository does too.
        None => recorded
            .first()
            .cloned()
            .unwrap_or_else(|| format!("local:{key}")),
    };
    recorded.retain(|other| *other != id);
    if recorded.is_empty() {
        return Ok(id);
    }

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for old in &recorded {
        move_events(&mut tx, old, &id).await?;
    }
    crate::projections::rebuild_within(&mut tx, now_ms, thresholds).await?;
    tx.commit().await?;
    println!("REPOSITORY merged {} earlier record(s)", recorded.len());
    Ok(id)
}

async fn move_events(tx: &mut Transaction<'_, Sqlite>, from: &str, to: &str) -> StorageResult<()> {
    // Commits recorded under both ids: the one under the new id stays.
    let twice: Vec<(String, String)> = sqlx::query_as(
        "SELECT a.event_id, b.event_id FROM events a
         JOIN events b ON b.canonical_repository_id = ? AND b.commit_sha = a.commit_sha
         WHERE a.canonical_repository_id = ?",
    )
    .bind(to)
    .bind(from)
    .fetch_all(&mut **tx)
    .await?;
    for (duplicate, kept) in twice {
        absorb_event(tx, &duplicate, &kept).await?;
    }
    for sql in [
        "UPDATE events SET canonical_repository_id = ? WHERE canonical_repository_id = ?",
        "UPDATE repeatable_achievement_events SET canonical_repository_id = ?
         WHERE canonical_repository_id = ?",
        "UPDATE import_batches SET repository_id = ? WHERE repository_id = ?",
        "UPDATE OR IGNORE commit_rewrites SET canonical_repository_id = ?
         WHERE canonical_repository_id = ?",
    ] {
        sqlx::query(sql)
            .bind(to)
            .bind(from)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

/// Remove an event that turned out to be the same commit as another one.
///
/// What it unlocked stays unlocked (spec 13.4) and points at the remaining event. Its
/// notifications go with it, except that one already shown cannot be taken back.
pub(crate) async fn absorb_event(
    tx: &mut Transaction<'_, Sqlite>,
    duplicate: &str,
    kept: &str,
) -> StorageResult<()> {
    for sql in [
        "UPDATE OR IGNORE repeatable_achievement_events SET triggering_event_id = ?
         WHERE triggering_event_id = ?",
        "UPDATE unlocked_achievements SET triggering_event_id = ?
         WHERE triggering_event_id = ?",
    ] {
        sqlx::query(sql)
            .bind(kept)
            .bind(duplicate)
            .execute(&mut **tx)
            .await?;
    }
    for sql in [
        "DELETE FROM repeatable_achievement_events WHERE triggering_event_id = ?",
        "DELETE FROM events WHERE event_id = ?",
    ] {
        sqlx::query(sql).bind(duplicate).execute(&mut **tx).await?;
    }
    Ok(())
}
