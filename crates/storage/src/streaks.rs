//! Streak and breadth projections (spec 12, 13.2; checklist T2).
//!
//! # What a streak is here
//!
//! A run of consecutive `local_date`s on which at least one valid commit was counted,
//! across every repository. Dates are the frozen ones from ingestion (spec 12), so
//! travel and day-boundary changes never rewrite a run that already happened.
//!
//! # Why the run is measured around the event's day, not appended to the latest day
//!
//! Records do not arrive in order: a Spool replay after a weekend, a delayed browser
//! report and a history import all deliver yesterday after today. Measuring the run
//! that contains the event's day, looking both backwards and forwards, gives the same
//! answer whatever the arrival order -- which is what makes a replay equal to live
//! ingestion.
//!
//! # Why the longest streak is stored
//!
//! It only ever grows (spec 13.1: an unlock is never revoked, and the record that
//! justified it should not shrink either), so one row in `schema_meta` is enough and
//! a commit never rescans the whole history.

use crate::StorageResult;
use devchievements_core::achievements::CommitMoment;
use devchievements_events::Event;
use sqlx::{Sqlite, SqlitePool, Transaction};

/// How many active days to read on each side of the event before falling back to a
/// full read. A year and a bit covers every built-in streak; a longer run simply
/// costs one more query.
const WINDOW: i64 = 400;

const LONGEST_KEY: &str = "longest_streak_days";

/// The stored longest streak, or zero before the first commit.
pub async fn longest_streak(pool: &SqlitePool) -> StorageResult<u32> {
    let value: Option<(String,)> = sqlx::query_as("SELECT value FROM schema_meta WHERE key = ?")
        .bind(LONGEST_KEY)
        .fetch_optional(pool)
        .await?;
    Ok(value.and_then(|(v,)| v.parse().ok()).unwrap_or(0))
}

/// Store a new longest streak inside the ingest transaction.
///
/// `MAX` in SQL rather than a blind overwrite: two deliveries racing on different days
/// must not let the smaller run win.
pub async fn write_longest_streak(
    tx: &mut Transaction<'_, Sqlite>,
    days: u32,
) -> StorageResult<()> {
    sqlx::query(
        "INSERT INTO schema_meta (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value =
            CAST(MAX(CAST(schema_meta.value AS INTEGER), CAST(excluded.value AS INTEGER)) AS TEXT)",
    )
    .bind(LONGEST_KEY)
    .bind(days.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Active days strictly before (descending) or after (ascending) `local_date`.
async fn active_days(
    pool: &SqlitePool,
    local_date: &str,
    before: bool,
    limit: Option<i64>,
) -> StorageResult<Vec<i64>> {
    let sql = match (before, limit.is_some()) {
        (true, true) => {
            "SELECT local_date FROM daily_global_projection
             WHERE local_date < ? AND commit_count > 0 ORDER BY local_date DESC LIMIT ?"
        }
        (true, false) => {
            "SELECT local_date FROM daily_global_projection
             WHERE local_date < ? AND commit_count > 0 ORDER BY local_date DESC"
        }
        (false, true) => {
            "SELECT local_date FROM daily_global_projection
             WHERE local_date > ? AND commit_count > 0 ORDER BY local_date ASC LIMIT ?"
        }
        (false, false) => {
            "SELECT local_date FROM daily_global_projection
             WHERE local_date > ? AND commit_count > 0 ORDER BY local_date ASC"
        }
    };
    let mut query = sqlx::query_scalar::<_, String>(sql).bind(local_date);
    if let Some(limit) = limit {
        query = query.bind(limit);
    }
    let dates = query.fetch_all(pool).await?;
    Ok(dates
        .iter()
        .filter_map(|d| devchievements_core::day_number(d))
        .collect())
}

/// Whether a window read might have cut a run short.
///
/// Only when it returned a full window that is unbroken from the event's day: a gap
/// inside the window means the run ended there and nothing beyond can join it.
fn window_is_saturated(day: i64, days: &[i64], step: i64) -> bool {
    days.len() as i64 == WINDOW
        && days
            .iter()
            .enumerate()
            .all(|(i, d)| *d == day + step * (i as i64 + 1))
}

/// The run of consecutive active days containing `local_date`, counting that day.
pub async fn run_through(pool: &SqlitePool, local_date: &str) -> StorageResult<u32> {
    let Some(day) = devchievements_core::day_number(local_date) else {
        // A date that does not parse was already refused by event validation; if one
        // gets here anyway the commit still stands on its own.
        return Ok(1);
    };

    let mut before = active_days(pool, local_date, true, Some(WINDOW)).await?;
    if window_is_saturated(day, &before, -1) {
        before = active_days(pool, local_date, true, None).await?;
    }
    let mut after = active_days(pool, local_date, false, Some(WINDOW)).await?;
    if window_is_saturated(day, &after, 1) {
        after = active_days(pool, local_date, false, None).await?;
    }
    Ok(devchievements_core::run_through(day, &before, &after))
}

/// Recompute the longest streak from every active day and store it.
///
/// Used by the schema upgrade and by a projection rebuild, both of which already read
/// the whole table anyway. Unlike [`write_longest_streak`] this OVERWRITES: a rebuild
/// is allowed to correct a number, an ingest is not allowed to shrink one.
pub async fn recompute_longest_streak(tx: &mut Transaction<'_, Sqlite>) -> StorageResult<u32> {
    let dates: Vec<String> =
        sqlx::query_scalar("SELECT local_date FROM daily_global_projection WHERE commit_count > 0")
            .fetch_all(&mut **tx)
            .await?;
    let days: Vec<i64> = dates
        .iter()
        .filter_map(|d| devchievements_core::day_number(d))
        .collect();
    let longest = devchievements_core::longest_run(&days);
    sqlx::query(
        "INSERT INTO schema_meta (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(LONGEST_KEY)
    .bind(longest.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(longest)
}

/// The current streak: the run that ends today or yesterday, or zero.
///
/// "Yesterday" counts because a streak is not broken until a whole day passes
/// without a commit; showing zero at 9 a.m. would be wrong and discouraging.
pub async fn current_streak(pool: &SqlitePool, today: &str) -> StorageResult<u32> {
    let Some(today_number) = devchievements_core::day_number(today) else {
        return Ok(0);
    };
    let dates: Vec<String> = sqlx::query_scalar(
        "SELECT local_date FROM daily_global_projection
         WHERE local_date <= ? AND commit_count > 0 ORDER BY local_date DESC",
    )
    .bind(today)
    .fetch_all(pool)
    .await?;
    let mut expected = None;
    let mut length = 0u32;
    for date in dates {
        let Some(day) = devchievements_core::day_number(&date) else {
            continue;
        };
        match expected {
            None if day == today_number || day == today_number - 1 => {}
            None => return Ok(0),
            Some(e) if day == e => {}
            Some(_) => break,
        }
        length += 1;
        expected = Some(day - 1);
    }
    Ok(length)
}

/// Distinct repositories with at least one valid commit.
pub async fn repositories_with_commits(pool: &SqlitePool) -> StorageResult<u32> {
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM repository_projection WHERE commit_count > 0")
            .fetch_one(pool)
            .await?;
    Ok(n as u32)
}

/// Whether one repository already has a valid commit.
pub async fn repository_has_commits(pool: &SqlitePool, repository_id: &str) -> StorageResult<bool> {
    let n: Option<i64> = sqlx::query_scalar(
        "SELECT commit_count FROM repository_projection WHERE canonical_repository_id = ?",
    )
    .bind(repository_id)
    .fetch_optional(pool)
    .await?;
    Ok(n.unwrap_or(0) > 0)
}

/// The calendar and clock facts of a commit event.
///
/// The calendar half comes from the frozen `local_date`; the clock half from the
/// instant in the event's own recorded zone. Neither reads the current clock, so the
/// same event always yields the same moment (spec 12).
pub fn commit_moment_of(event: &Event) -> Option<CommitMoment> {
    let day = devchievements_core::calendar_day(event.local_date.as_str())?;
    Some(CommitMoment {
        weekday: day.weekday,
        month: day.month,
        day: day.day,
        local_minute: devchievements_core::local_minute_of_day(event.occurred_at, &event.timezone),
    })
}

/// The best single day on record.
pub async fn best_day(pool: &SqlitePool) -> StorageResult<u32> {
    let n: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(commit_count), 0) FROM daily_global_projection")
            .fetch_one(pool)
            .await?;
    Ok(n as u32)
}
