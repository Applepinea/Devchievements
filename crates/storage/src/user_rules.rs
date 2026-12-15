//! The numbers a user's own rule is judged on (spec 22, 13.3).
//!
//! # What this module does and does not do
//!
//! It gathers statistics -- narrowed to a rule's time range and repositories when it
//! has them -- as they stood just before an event and just after it. Judging them is
//! the achievements crate's job ([`UserAchievement::judge`]); this module never
//! decides whether a rule holds (AGENTS.md 6).
//!
//! # Why "before" and "after" are both needed
//!
//! A repeatable rule fires when the event makes it true, not on every event while it
//! stays true (otherwise "5 commits in a day" fires on the 6th and 7th as well). That
//! needs the statistics on both sides of the event.
//!
//! # Where the numbers come from
//!
//! - Commit figures: the per-repository day rows, which hold COUNTED commits (empty
//!   and merge commits excluded at ingestion), so a scoped rule counts what the
//!   built-ins count.
//! - GitHub figures: the event log, filtered by type, repository and `local_date`;
//!   a refused report is never in the log, so nothing unattributed is counted.
//!
//! Reads go through the pool, outside the ingest transaction, exactly like the
//! Engine's snapshot: they see the store as it was before this event, which is what
//! "before" means. "After" adds this event's own contribution.

use crate::StorageResult;
use devchievements_core::achievements::builder::{UserMetric, UserStatistics};
use devchievements_core::achievements::definition::{Judgement, RuleScope, UserAchievement};
use devchievements_core::BrowserActivity;
use devchievements_events::Event;
use sqlx::SqlitePool;

/// What the event being ingested adds to the statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contribution {
    /// A counted commit.
    Commit,
    /// A GitHub activity reported by the extension.
    Browser(BrowserActivity),
    /// Nothing (an empty or merge commit, or an activity no metric counts).
    Nothing,
}

/// The statistics for one scope on both sides of one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Around {
    /// Just before the event.
    pub before: UserStatistics,
    /// Just after it.
    pub after: UserStatistics,
}

/// A WHERE clause and its bindings for a scope over a table with
/// `canonical_repository_id` and `local_date` columns.
struct Filter {
    clause: String,
    binds: Vec<String>,
}

fn filter_for(scope: &RuleScope) -> Filter {
    let mut parts = vec!["1 = 1".to_string()];
    let mut binds = Vec::new();
    if !scope.repositories.is_empty() {
        let marks = vec!["?"; scope.repositories.len()].join(", ");
        parts.push(format!("canonical_repository_id IN ({marks})"));
        binds.extend(scope.repositories.iter().cloned());
    }
    if let Some(from) = &scope.from_date {
        parts.push("local_date >= ?".to_string());
        binds.push(from.clone());
    }
    if let Some(to) = &scope.to_date {
        parts.push("local_date <= ?".to_string());
        binds.push(to.clone());
    }
    Filter {
        clause: parts.join(" AND "),
        binds,
    }
}

async fn scalar(pool: &SqlitePool, sql: &str, binds: &[String]) -> StorageResult<u32> {
    let mut query = sqlx::query_scalar::<_, i64>(sql);
    for bind in binds {
        query = query.bind(bind);
    }
    Ok(query.fetch_one(pool).await?.max(0) as u32)
}

/// The event-log type name a browser metric counts.
fn event_type_for(metric: UserMetric) -> Option<&'static str> {
    match metric {
        UserMetric::PullRequestsMerged => Some("PullRequestMerged"),
        UserMetric::Releases => Some("ReleasePublished"),
        UserMetric::IssuesOpened => Some("IssueOpened"),
        UserMetric::RepositoriesCreated => Some("RepositoryCreated"),
        UserMetric::StarsGiven => Some("StarGiven"),
        _ => None,
    }
}

/// The metric a browser activity adds to.
fn metric_for(activity: BrowserActivity) -> UserMetric {
    match activity {
        BrowserActivity::PullRequestMerged => UserMetric::PullRequestsMerged,
        BrowserActivity::ReleasePublished => UserMetric::Releases,
        BrowserActivity::RepositoryCreated => UserMetric::RepositoriesCreated,
        BrowserActivity::StarGiven => UserMetric::StarsGiven,
        BrowserActivity::IssueOpened => UserMetric::IssuesOpened,
    }
}

fn set(stats: &mut UserStatistics, metric: UserMetric, value: u32) {
    match metric {
        UserMetric::Commits => stats.commits = value,
        UserMetric::PullRequestsMerged => stats.pull_requests_merged = value,
        UserMetric::Releases => stats.releases = value,
        UserMetric::StreakDays => stats.streak_days = value,
        UserMetric::IssuesOpened => stats.issues_opened = value,
        UserMetric::RepositoriesCreated => stats.repositories_created = value,
        UserMetric::StarsGiven => stats.stars_given = value,
        UserMetric::DailyCommits => stats.daily_commits = value,
        UserMetric::ActiveDays => stats.active_days = value,
        UserMetric::Repositories => stats.repositories = value,
    }
}

/// The statistics one scope sees around one event, for the metrics a rule reads.
pub async fn around(
    pool: &SqlitePool,
    scope: &RuleScope,
    metrics: &[UserMetric],
    event: &Event,
    contribution: Contribution,
) -> StorageResult<Around> {
    let filter = filter_for(scope);
    let repository = event.canonical_repository_id.as_str();
    let local_date = event.local_date.as_str();
    let in_scope = scope.contains(repository, local_date);
    let counts_commit = in_scope && contribution == Contribution::Commit;

    let mut result = Around::default();

    let needs_days = metrics
        .iter()
        .any(|m| matches!(m, UserMetric::StreakDays | UserMetric::ActiveDays));
    let mut days: Vec<i64> = Vec::new();
    if needs_days {
        let sql = format!(
            "SELECT local_date FROM daily_projection WHERE {}
             GROUP BY local_date HAVING SUM(commit_count) > 0",
            filter.clause
        );
        let mut query = sqlx::query_scalar::<_, String>(&sql);
        for bind in &filter.binds {
            query = query.bind(bind);
        }
        days = query
            .fetch_all(pool)
            .await?
            .iter()
            .filter_map(|d| devchievements_core::day_number(d))
            .collect();
    }
    let event_day = devchievements_core::day_number(local_date);
    let day_was_active = event_day.is_some_and(|d| days.contains(&d));

    for metric in metrics {
        let (before, after) = match metric {
            UserMetric::Commits => {
                let sql = format!(
                    "SELECT COALESCE(SUM(commit_count), 0) FROM daily_projection WHERE {}",
                    filter.clause
                );
                let n = scalar(pool, &sql, &filter.binds).await?;
                (n, n + u32::from(counts_commit))
            }
            UserMetric::DailyCommits => {
                let n = if in_scope {
                    let sql = format!(
                        "SELECT COALESCE(SUM(commit_count), 0) FROM daily_projection
                         WHERE {} AND local_date = ?",
                        filter.clause
                    );
                    let mut binds = filter.binds.clone();
                    binds.push(local_date.to_string());
                    scalar(pool, &sql, &binds).await?
                } else {
                    0
                };
                (n, n + u32::from(counts_commit))
            }
            UserMetric::ActiveDays => {
                let n = days.len() as u32;
                (n, n + u32::from(counts_commit && !day_was_active))
            }
            UserMetric::StreakDays => {
                let n = devchievements_core::longest_run(&days);
                let after = match (counts_commit, event_day) {
                    (true, Some(day)) => {
                        let before: Vec<i64> = days.iter().copied().filter(|d| *d < day).collect();
                        let later: Vec<i64> = days.iter().copied().filter(|d| *d > day).collect();
                        n.max(devchievements_core::run_through(day, &before, &later))
                    }
                    _ => n,
                };
                (n, after)
            }
            UserMetric::Repositories => {
                let sql = format!(
                    "SELECT COUNT(DISTINCT canonical_repository_id) FROM daily_projection
                     WHERE {} AND commit_count > 0",
                    filter.clause
                );
                let n = scalar(pool, &sql, &filter.binds).await?;
                let had = if counts_commit {
                    let sql = format!(
                        "SELECT COALESCE(SUM(commit_count), 0) FROM daily_projection
                         WHERE {} AND canonical_repository_id = ?",
                        filter.clause
                    );
                    let mut binds = filter.binds.clone();
                    binds.push(repository.to_string());
                    scalar(pool, &sql, &binds).await? > 0
                } else {
                    true
                };
                (n, n + u32::from(!had))
            }
            UserMetric::PullRequestsMerged
            | UserMetric::Releases
            | UserMetric::IssuesOpened
            | UserMetric::RepositoriesCreated
            | UserMetric::StarsGiven => {
                let Some(event_type) = event_type_for(*metric) else {
                    continue;
                };
                let sql = format!(
                    "SELECT COUNT(*) FROM events WHERE event_type = ? AND {}",
                    filter.clause
                );
                let mut binds = vec![event_type.to_string()];
                binds.extend(filter.binds.iter().cloned());
                let n = scalar(pool, &sql, &binds).await?;
                let adds = in_scope
                    && matches!(contribution, Contribution::Browser(a) if metric_for(a) == *metric);
                (n, n + u32::from(adds))
            }
        };
        set(&mut result.before, *metric, before);
        set(&mut result.after, *metric, after);
    }

    Ok(result)
}

/// One user rule's verdict on one event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// The rule's id.
    pub id: String,
    /// What the event means for it.
    pub judgement: Judgement,
}

/// Judge every user rule on one event.
///
/// Rules sharing a scope and a metric set share one read, so a dozen rules about
/// "this year" cost the same as one.
pub async fn judge_all(
    pool: &SqlitePool,
    rules: &[UserAchievement],
    event: &Event,
    contribution: Contribution,
    unlocked: &[String],
) -> StorageResult<Vec<Verdict>> {
    let mut cache: Vec<(RuleScope, Vec<UserMetric>, Around)> = Vec::new();
    let mut verdicts = Vec::new();
    for rule in rules {
        let already = unlocked.iter().any(|id| id == &rule.id);
        // A permanent rule that already fired costs nothing (spec 13.1).
        if !rule.repeatable && already {
            continue;
        }
        let metrics = rule.rule.metrics();
        let cached = cache
            .iter()
            .find(|(scope, m, _)| scope == &rule.scope && m == &metrics)
            .map(|(_, _, around)| *around);
        let around = match cached {
            Some(around) => around,
            None => {
                let computed = around(pool, &rule.scope, &metrics, event, contribution).await?;
                cache.push((rule.scope.clone(), metrics, computed));
                computed
            }
        };
        let judgement = rule.judge(&around.before, &around.after, already);
        if judgement != Judgement::Nothing {
            verdicts.push(Verdict {
                id: rule.id.clone(),
                judgement,
            });
        }
    }
    Ok(verdicts)
}

/// Judge one rule against everything already stored, for "include my history" when a
/// rule is saved (spec 13.3 `user_choice`).
///
/// Returns whether it holds now. Only a permanent rule can be backfilled: a
/// repeatable one fires on events, and replaying old events as fresh triggers would
/// be exactly the "history dressed up as live" that spec 13.4 forbids.
pub async fn holds_on_history(pool: &SqlitePool, rule: &UserAchievement) -> StorageResult<bool> {
    if rule.repeatable {
        return Ok(false);
    }
    let metrics = rule.rule.metrics();
    let filter = filter_for(&rule.scope);
    let mut stats = UserStatistics::default();
    let needs_days = metrics
        .iter()
        .any(|m| matches!(m, UserMetric::StreakDays | UserMetric::ActiveDays));
    let mut days: Vec<i64> = Vec::new();
    if needs_days {
        let sql = format!(
            "SELECT local_date FROM daily_projection WHERE {}
             GROUP BY local_date HAVING SUM(commit_count) > 0",
            filter.clause
        );
        let mut query = sqlx::query_scalar::<_, String>(&sql);
        for bind in &filter.binds {
            query = query.bind(bind);
        }
        days = query
            .fetch_all(pool)
            .await?
            .iter()
            .filter_map(|d| devchievements_core::day_number(d))
            .collect();
    }
    for metric in &metrics {
        let value = match metric {
            UserMetric::Commits => {
                let sql = format!(
                    "SELECT COALESCE(SUM(commit_count), 0) FROM daily_projection WHERE {}",
                    filter.clause
                );
                scalar(pool, &sql, &filter.binds).await?
            }
            UserMetric::DailyCommits => {
                // The best day in scope: "20 in a day" is a fact about some day.
                let sql = format!(
                    "SELECT COALESCE(MAX(total), 0) FROM (
                        SELECT SUM(commit_count) AS total FROM daily_projection
                        WHERE {} GROUP BY local_date)",
                    filter.clause
                );
                scalar(pool, &sql, &filter.binds).await?
            }
            UserMetric::ActiveDays => days.len() as u32,
            UserMetric::StreakDays => devchievements_core::longest_run(&days),
            UserMetric::Repositories => {
                let sql = format!(
                    "SELECT COUNT(DISTINCT canonical_repository_id) FROM daily_projection
                     WHERE {} AND commit_count > 0",
                    filter.clause
                );
                scalar(pool, &sql, &filter.binds).await?
            }
            other => {
                let Some(event_type) = event_type_for(*other) else {
                    continue;
                };
                let sql = format!(
                    "SELECT COUNT(*) FROM events WHERE event_type = ? AND {}",
                    filter.clause
                );
                let mut binds = vec![event_type.to_string()];
                binds.extend(filter.binds.iter().cloned());
                scalar(pool, &sql, &binds).await?
            }
        };
        set(&mut stats, *metric, value);
    }
    let outcome = rule.evaluate_user(&stats);
    Ok(outcome.satisfied && !outcome.exhausted)
}

/// Record a silent backfill unlock for a user rule that already holds on history.
///
/// Source `backfill`, no outbox row (spec 13.4). Returns whether a row was written;
/// an already-unlocked id is left as it is.
pub async fn record_backfill_unlock(
    pool: &SqlitePool,
    rule: &UserAchievement,
    now_ms: i64,
) -> StorageResult<bool> {
    let result = sqlx::query(
        "INSERT OR IGNORE INTO unlocked_achievements
            (achievement_id, unlocked_at, unlock_source, rule_version, viewed_at,
             triggering_event_id)
         VALUES (?, ?, 'backfill', ?, NULL, NULL)",
    )
    .bind(&rule.id)
    .bind(now_ms)
    .bind(i64::from(rule.version))
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}
