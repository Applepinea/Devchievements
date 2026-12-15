//! The read-only summary the browser extension shows (ADR-0018, ADR-0025).
//!
//! # Why a file and not a query
//!
//! The extension only detects; judgement and the database stay with the desktop
//! companion (ADR-0018). The extension's popup still needs to answer "what have I
//! unlocked?", and the native host is the only thing it can talk to. Letting that host
//! open the database would make a second process reach into the single writer's store
//! for every popup click. Instead the companion writes this summary after it changes
//! something, and the host hands the file over unchanged.
//!
//! # What it never contains
//!
//! Repository names, commit messages, paths. Only achievements and totals -- the
//! extension is a public-facing surface and spec 26 keeps those details local to the
//! desktop. A hidden achievement that is still locked is listed without its name or
//! description, so the popup cannot spoil it (spec 13.5).

use devchievements_achievements::definition::UserAchievement;
use serde::Serialize;
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};

/// File name inside the data directory.
pub const SNAPSHOT_FILE: &str = "extension-snapshot.json";

/// Wire version of the summary.
pub const SNAPSHOT_VERSION: u32 = 1;

/// One achievement as the extension shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotAchievement {
    /// Stable id.
    pub id: String,
    /// Name, or `None` while hidden and locked.
    pub name: Option<String>,
    /// Description, or `None` while hidden and locked.
    pub description: Option<String>,
    /// Rarity key.
    pub rarity: String,
    /// Hidden until unlocked.
    pub hidden: bool,
    /// Unlocked yet.
    pub unlocked: bool,
    /// When, if unlocked.
    pub unlocked_at: Option<i64>,
    /// `builtin` or `user`.
    pub source: String,
}

/// Headline numbers, the user's totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotTotals {
    /// Valid commits.
    pub commits: u32,
    /// Longest run of active days.
    pub longest_streak_days: u32,
    /// Repositories with commits.
    pub repositories: u32,
    /// Merged pull requests.
    pub pull_requests_merged: u32,
    /// Releases.
    pub releases: u32,
    /// Issues opened.
    pub issues_opened: u32,
}

/// The whole summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// Wire version.
    pub version: u32,
    /// When it was written, Unix ms; the popup says "as of".
    pub generated_at: i64,
    /// Totals.
    pub totals: SnapshotTotals,
    /// Every built-in and every permanent user achievement.
    pub achievements: Vec<SnapshotAchievement>,
}

/// Build the summary from the database.
pub async fn build(
    pool: &SqlitePool,
    user_rules: &[UserAchievement],
    now_ms: i64,
) -> Result<Snapshot, String> {
    let statistics = devchievements_storage::backfill::aggregate_statistics(pool)
        .await
        .map_err(|e| e.to_string())?;
    let builtins = devchievements_achievements::builtin_achievements();
    let ids: Vec<String> = builtins
        .iter()
        .map(|a| a.achievement_id.clone())
        .chain(
            user_rules
                .iter()
                .filter(|r| !r.repeatable)
                .map(|r| r.id.clone()),
        )
        .collect();
    let entries = devchievements_storage::read_models::gallery(pool, &ids)
        .await
        .map_err(|e| e.to_string())?;

    let mut achievements = Vec::new();
    for id in &ids {
        let entry = entries.iter().find(|e| &e.achievement_id == id);
        let unlocked = entry.is_some_and(|e| e.unlocked);
        let unlocked_at = entry.and_then(|e| e.unlocked_at);
        let (name, description, rarity, hidden, source) =
            if let Some(a) = builtins.iter().find(|a| &a.achievement_id == id) {
                (
                    a.name.clone(),
                    a.description.clone(),
                    a.rarity.as_str().to_string(),
                    a.hidden,
                    "builtin",
                )
            } else if let Some(r) = user_rules.iter().find(|r| &r.id == id) {
                (
                    r.name.clone(),
                    r.description.clone(),
                    r.rarity.as_str().to_string(),
                    r.hidden,
                    "user",
                )
            } else {
                continue;
            };
        let reveal = unlocked || !hidden;
        achievements.push(SnapshotAchievement {
            id: id.clone(),
            name: reveal.then_some(name),
            description: reveal.then_some(description),
            rarity,
            hidden,
            unlocked,
            unlocked_at,
            source: source.to_string(),
        });
    }

    Ok(Snapshot {
        version: SNAPSHOT_VERSION,
        generated_at: now_ms,
        totals: SnapshotTotals {
            commits: statistics.commit_count,
            longest_streak_days: statistics.longest_streak_days,
            repositories: statistics.repositories_with_commits,
            pull_requests_merged: statistics.pull_request_merged_count,
            releases: statistics.release_count,
            issues_opened: statistics.issue_opened_count,
        },
        achievements,
    })
}

/// Where the summary is written for a data directory.
pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(SNAPSHOT_FILE)
}

/// Build and write the summary, replacing the old one atomically.
///
/// Written to a temporary name and renamed, so the host never hands the extension a
/// half-written file.
pub async fn write(
    pool: &SqlitePool,
    data_dir: &Path,
    user_rules: &[UserAchievement],
    now_ms: i64,
) -> Result<PathBuf, String> {
    let snapshot = build(pool, user_rules, now_ms).await?;
    let text = serde_json::to_string(&snapshot).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let target = path_in(data_dir);
    let temporary = data_dir.join(format!("{SNAPSHOT_FILE}.tmp"));
    std::fs::write(&temporary, text).map_err(|e| e.to_string())?;
    std::fs::rename(&temporary, &target).map_err(|e| e.to_string())?;
    Ok(target)
}
