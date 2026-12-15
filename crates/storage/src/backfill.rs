//! Silent re-evaluation of existing history (spec 13.3 `full_history`, 13.4).
//!
//! # When this runs
//!
//! When the built-in catalogue grows (`CATALOGUE_VERSION`) and the database already
//! holds history. A user who upgrades with forty days of commits has earned "Warming
//! Up" already; making them wait for the next commit would announce an old fact as a
//! live one, and never announcing it would hide it.
//!
//! # What it promises
//!
//! - Unlocks are recorded with source `backfill` and queue **no** notification
//!   (spec 13.4: history is never dressed up as a live unlock).
//! - Nothing already unlocked is touched; the insert is `OR IGNORE`.
//! - Judgement is the achievements crate's, on the official statistics; this module
//!   only gathers numbers and records outcomes (AGENTS.md 6).

use crate::StorageResult;
use devchievements_core::achievements::{
    builtin_achievements, evaluate, Capability, StatisticsSnapshot,
};
use sqlx::{Row, SqlitePool};

const CATALOGUE_KEY: &str = "builtin_catalogue_version";

/// The catalogue version history was last judged against, if any.
pub async fn recorded_catalogue_version(pool: &SqlitePool) -> StorageResult<Option<u32>> {
    let value: Option<(String,)> = sqlx::query_as("SELECT value FROM schema_meta WHERE key = ?")
        .bind(CATALOGUE_KEY)
        .fetch_optional(pool)
        .await?;
    Ok(value.and_then(|(v,)| v.parse().ok()))
}

/// Record the catalogue version without judging anything (a fresh database).
pub async fn record_catalogue_version(pool: &SqlitePool) -> StorageResult<()> {
    sqlx::query(
        "INSERT INTO schema_meta (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(CATALOGUE_KEY)
    .bind(devchievements_core::achievements::CATALOGUE_VERSION.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

/// The official statistics over everything recorded so far.
///
/// `daily_commit_count` is the best day on record, because "20 commits in a day" is
/// a fact about some day, and every day in the store is over or still running.
pub async fn aggregate_statistics(pool: &SqlitePool) -> StorageResult<StatisticsSnapshot> {
    let totals = crate::projections::browser_totals(pool).await?;
    Ok(StatisticsSnapshot {
        commit_count: crate::projections::global_commit_total(pool).await?,
        pull_request_merged_count: totals.pull_request_merged_count,
        release_count: totals.release_count,
        issue_opened_count: totals.issue_opened_count,
        repository_created_count: totals.repositories_created_count,
        star_given_count: totals.star_given_count,
        longest_streak_days: crate::streaks::longest_streak(pool).await?,
        daily_commit_count: crate::streaks::best_day(pool).await?,
        repositories_with_commits: crate::streaks::repositories_with_commits(pool).await?,
        commit_moment: None,
    })
}

/// Judge the built-in catalogue against existing history, silently.
///
/// Returns the ids that were newly recorded. `now_ms` is the unlock time written for
/// them: the moment the product learned the fact, which is the honest answer for an
/// unlock whose source is `backfill`.
pub async fn backfill_builtins(pool: &SqlitePool, now_ms: i64) -> StorageResult<Vec<String>> {
    let catalogue = builtin_achievements();
    let unlocked = crate::projections::unlocked_achievement_ids(pool).await?;
    let capabilities = [Capability::LocalGit, Capability::BrowserGithub];

    let mut statistics = aggregate_statistics(pool).await?;
    let mut newly: Vec<(String, Option<String>)> =
        evaluate(&catalogue, &statistics, &unlocked, &capabilities)
            .newly_unlocked
            .into_iter()
            .map(|id| (id, None))
            .collect();

    // Rules about one commit (time of day, weekend, a calendar day) need a commit to
    // be judged on. Only those are re-run per event, so a store with ten thousand
    // commits costs ten thousand evaluations of a handful of rules, once.
    let per_commit: Vec<_> = catalogue
        .iter()
        .filter(|a| a.condition.is_per_commit())
        .cloned()
        .collect();
    if !per_commit.is_empty() {
        let rows = sqlx::query(
            "SELECT event_id, local_date, occurred_at, timezone FROM events
             WHERE event_type = 'CommitCreated'
             ORDER BY occurred_at ASC, event_id ASC",
        )
        .fetch_all(pool)
        .await?;
        for row in rows {
            let pending: Vec<_> = per_commit
                .iter()
                .filter(|a| {
                    !unlocked.contains(&a.achievement_id)
                        && !newly.iter().any(|(id, _)| id == &a.achievement_id)
                })
                .cloned()
                .collect();
            if pending.is_empty() {
                break;
            }
            let local_date: String = row.get("local_date");
            let Some(day) = devchievements_core::calendar_day(&local_date) else {
                continue;
            };
            let timezone: String = row.get("timezone");
            statistics.commit_moment = Some(devchievements_core::achievements::CommitMoment {
                weekday: day.weekday,
                month: day.month,
                day: day.day,
                local_minute: devchievements_core::local_minute_of_day(
                    row.get::<i64, _>("occurred_at"),
                    &timezone,
                ),
            });
            let event_id: String = row.get("event_id");
            for id in evaluate(&pending, &statistics, &unlocked, &capabilities).newly_unlocked {
                newly.push((id, Some(event_id.clone())));
            }
        }
    }

    let mut tx = pool.begin().await?;
    let mut recorded = Vec::new();
    for (id, event_id) in newly {
        let rule_version = catalogue
            .iter()
            .find(|a| a.achievement_id == id)
            .map(|a| i64::from(a.rule_version))
            .unwrap_or(1);
        let result = sqlx::query(
            "INSERT OR IGNORE INTO unlocked_achievements
                (achievement_id, unlocked_at, unlock_source, rule_version, viewed_at,
                 triggering_event_id)
             VALUES (?, ?, 'backfill', ?, NULL, ?)",
        )
        .bind(&id)
        .bind(now_ms)
        .bind(rule_version)
        .bind(event_id)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() > 0 {
            recorded.push(id);
        }
    }
    sqlx::query(
        "INSERT INTO schema_meta (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(CATALOGUE_KEY)
    .bind(devchievements_core::achievements::CATALOGUE_VERSION.to_string())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(recorded)
}
