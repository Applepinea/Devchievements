//! Permanent achievements (spec 13).
//!
//! # The rules that must not be broken
//!
//! 1. Unlocked once, **never revoked** (spec 13.1). Statistics going down later
//!    (deleting a branch, excluding a repo) must not take an achievement away.
//! 2. Built-in achievements use a **fixed, versioned statistics profile**; changing
//!    the user's daily-rank thresholds or filters must not change their outcome
//!    (spec 13.3).
//! 3. Every achievement declares `required_capabilities`, so the UI can say
//!    "needs the browser extension" instead of showing a permanent zero (spec 2.3).
//! 4. Every unlock records its source and the rule version that produced it
//!    (spec 13.4), so a backfilled unlock is never presented as a live one.
//!
//! # What this module deliberately does NOT do
//!
//! It does not read statistics, persist anything, or mutate the unlock store. It is
//! the rule book: given a profile's numbers, say which achievements are satisfied.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod builder;
pub mod definition;

use serde::{Deserialize, Serialize};

/// Rarity, used for notification styling and merge ordering (spec 16.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rarity {
    /// Common.
    Common,
    /// Uncommon.
    Uncommon,
    /// Rare.
    Rare,
    /// Epic.
    Epic,
    /// Legendary, the highest.
    Legendary,
}

impl Rarity {
    /// The stable identifier.
    pub fn as_str(self) -> &'static str {
        match self {
            Rarity::Common => "common",
            Rarity::Uncommon => "uncommon",
            Rarity::Rare => "rare",
            Rarity::Epic => "epic",
            Rarity::Legendary => "legendary",
        }
    }

    /// Default on-screen duration in seconds (spec 28.2).
    pub fn default_display_seconds(self) -> u32 {
        match self {
            Rarity::Common | Rarity::Uncommon => 5,
            Rarity::Rare => 6,
            Rarity::Epic => 7,
            Rarity::Legendary => 8,
        }
    }
}

/// What a rule is allowed to observe.
///
/// This is the mechanism behind spec 13.3: a built-in achievement declares
/// `Official`, and the engine then ignores user filters and custom thresholds
/// entirely. A user achievement declares `UserFiltered`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatisticsProfile {
    /// Fixed official counting rules; ignores user filters and custom thresholds.
    Official,
    /// Whatever the user's filters currently produce.
    UserFiltered,
}

/// When a rule applies to history (spec 13.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetroactivePolicy {
    /// Only events arriving after the rule took effect.
    Never,
    /// Only events produced after first launch.
    FromInstall,
    /// Everything in the event store, including imported history.
    FullHistory,
    /// Ask the user when the rule is created or upgraded.
    UserChoice,
}

impl RetroactivePolicy {
    /// The default for built-in achievements (spec 13.3).
    pub fn default_for_builtin() -> Self {
        RetroactivePolicy::FullHistory
    }

    /// The default for user-authored achievements.
    pub fn default_for_user() -> Self {
        RetroactivePolicy::UserChoice
    }
}

/// A capability an achievement depends on (spec 2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// Local Git hooks (available in Desktop Only).
    LocalGit,
    /// Verifiable GitHub activity observed by the extension.
    BrowserGithub,
}

/// The numbers a rule evaluates against.
///
/// Deliberately a flat, explicit struct rather than a generic map: it makes the
/// read-set of every rule statically obvious (spec 4.3) and prevents a rule from
/// silently depending on a projection nobody loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatisticsSnapshot {
    /// Valid, counted commits (spec 8.1).
    pub commit_count: u32,
    /// PRs merged.
    pub pull_request_merged_count: u32,
    /// Releases published.
    pub release_count: u32,
    /// Issues opened.
    pub issue_opened_count: u32,
    /// Repositories created.
    pub repository_created_count: u32,
    /// Stars given.
    pub star_given_count: u32,
    /// Longest run of consecutive active days.
    pub longest_streak_days: u32,
    /// Valid commits on the triggering event's local day, including it.
    ///
    /// For a backfill over existing history this is the best day on record, which is
    /// what "20 commits in one day" means once the day is over.
    pub daily_commit_count: u32,
    /// Distinct repositories with at least one valid commit.
    pub repositories_with_commits: u32,
    /// When the triggering commit happened.
    ///
    /// `None` for browser activities and for aggregate evaluations: a rule about the
    /// time of day must be judged on a commit, never on a total.
    pub commit_moment: Option<CommitMoment>,
}

/// The calendar and clock facts of one commit.
///
/// Derived by the storage adapter from the event's frozen `local_date` and its
/// instant in the event's own zone (spec 12), so replaying the event always yields
/// the same moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommitMoment {
    /// ISO weekday of the `local_date`: 1 = Monday ... 7 = Sunday.
    pub weekday: u8,
    /// Month of the `local_date`, 1-12.
    pub month: u8,
    /// Day of month of the `local_date`, 1-31.
    pub day: u8,
    /// Minutes since local midnight on the wall clock, if the zone was known.
    pub local_minute: Option<u16>,
}

impl CommitMoment {
    /// Whether the commit's local day is a Saturday or a Sunday.
    pub fn is_weekend(self) -> bool {
        self.weekday >= 6
    }

    /// Whether the wall-clock time falls in `[from, to)`, wrapping past midnight when
    /// `from > to` (so 22:00-02:00 is one window, not an empty one).
    pub fn is_between_minutes(self, from: u16, to: u16) -> bool {
        let Some(minute) = self.local_minute else {
            return false;
        };
        if from <= to {
            minute >= from && minute < to
        } else {
            minute >= from || minute < to
        }
    }
}

/// What a rule requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleCondition {
    /// Total valid commits at least `n`.
    CommitsAtLeast(u32),
    /// Merged PRs at least `n`.
    PullRequestsMergedAtLeast(u32),
    /// Releases at least `n`.
    ReleasesAtLeast(u32),
    /// Consecutive active days at least `n`.
    StreakAtLeast(u32),
    /// Repositories created at least `n`.
    RepositoriesCreatedAtLeast(u32),
    /// Stars given at least `n`.
    StarsGivenAtLeast(u32),
    /// At least `n` valid commits on one local day.
    DailyCommitsAtLeast(u32),
    /// Valid commits in at least `n` distinct repositories.
    RepositoriesWithCommitsAtLeast(u32),
    /// Issues opened at least `n`.
    IssuesOpenedAtLeast(u32),
    /// A commit whose wall-clock time is in `[from, to)` minutes after midnight.
    CommitBetweenMinutes {
        /// Start, inclusive, minutes after local midnight.
        from: u16,
        /// End, exclusive. Smaller than `from` means the window wraps past midnight.
        to: u16,
    },
    /// A commit whose local day is a Saturday or a Sunday.
    CommitOnWeekend,
    /// A commit on a given calendar day of any year.
    CommitOnMonthDay {
        /// Month, 1-12.
        month: u8,
        /// Day of month, 1-31.
        day: u8,
    },
}

impl RuleCondition {
    /// The capability needed to evaluate this condition.
    ///
    /// This is how `required_capabilities` is derived rather than hand-listed,
    /// which keeps the two from drifting apart.
    pub fn required_capability(self) -> Capability {
        match self {
            RuleCondition::CommitsAtLeast(_)
            | RuleCondition::StreakAtLeast(_)
            | RuleCondition::DailyCommitsAtLeast(_)
            | RuleCondition::RepositoriesWithCommitsAtLeast(_)
            | RuleCondition::CommitBetweenMinutes { .. }
            | RuleCondition::CommitOnWeekend
            | RuleCondition::CommitOnMonthDay { .. } => Capability::LocalGit,
            RuleCondition::PullRequestsMergedAtLeast(_)
            | RuleCondition::ReleasesAtLeast(_)
            | RuleCondition::RepositoriesCreatedAtLeast(_)
            | RuleCondition::StarsGivenAtLeast(_)
            | RuleCondition::IssuesOpenedAtLeast(_) => Capability::BrowserGithub,
        }
    }

    /// Whether the condition is about one commit rather than about a total.
    ///
    /// Such a condition has no meaningful progress bar, and an aggregate backfill
    /// cannot satisfy it: only a commit with a known moment can.
    pub fn is_per_commit(self) -> bool {
        matches!(
            self,
            RuleCondition::CommitBetweenMinutes { .. }
                | RuleCondition::CommitOnWeekend
                | RuleCondition::CommitOnMonthDay { .. }
        )
    }

    /// Evaluate against a snapshot.
    pub fn is_satisfied(self, snapshot: &StatisticsSnapshot) -> bool {
        match self {
            RuleCondition::CommitsAtLeast(n) => snapshot.commit_count >= n,
            RuleCondition::PullRequestsMergedAtLeast(n) => snapshot.pull_request_merged_count >= n,
            RuleCondition::ReleasesAtLeast(n) => snapshot.release_count >= n,
            RuleCondition::StreakAtLeast(n) => snapshot.longest_streak_days >= n,
            RuleCondition::RepositoriesCreatedAtLeast(n) => snapshot.repository_created_count >= n,
            RuleCondition::StarsGivenAtLeast(n) => snapshot.star_given_count >= n,
            RuleCondition::DailyCommitsAtLeast(n) => snapshot.daily_commit_count >= n,
            RuleCondition::RepositoriesWithCommitsAtLeast(n) => {
                snapshot.repositories_with_commits >= n
            }
            RuleCondition::IssuesOpenedAtLeast(n) => snapshot.issue_opened_count >= n,
            RuleCondition::CommitBetweenMinutes { from, to } => snapshot
                .commit_moment
                .is_some_and(|m| m.is_between_minutes(from, to)),
            RuleCondition::CommitOnWeekend => {
                snapshot.commit_moment.is_some_and(CommitMoment::is_weekend)
            }
            RuleCondition::CommitOnMonthDay { month, day } => snapshot
                .commit_moment
                .is_some_and(|m| m.month == month && m.day == day),
        }
    }

    /// The current value alongside the requirement, for progress display.
    ///
    /// A per-commit condition reports `(1, 1)` once satisfied and `(0, 1)` before:
    /// there is no partial progress toward "commit at night".
    pub fn progress(self, snapshot: &StatisticsSnapshot) -> (u32, u32) {
        let current = match self {
            RuleCondition::CommitsAtLeast(_) => snapshot.commit_count,
            RuleCondition::PullRequestsMergedAtLeast(_) => snapshot.pull_request_merged_count,
            RuleCondition::ReleasesAtLeast(_) => snapshot.release_count,
            RuleCondition::StreakAtLeast(_) => snapshot.longest_streak_days,
            RuleCondition::RepositoriesCreatedAtLeast(_) => snapshot.repository_created_count,
            RuleCondition::StarsGivenAtLeast(_) => snapshot.star_given_count,
            RuleCondition::DailyCommitsAtLeast(_) => snapshot.daily_commit_count,
            RuleCondition::RepositoriesWithCommitsAtLeast(_) => snapshot.repositories_with_commits,
            RuleCondition::IssuesOpenedAtLeast(_) => snapshot.issue_opened_count,
            RuleCondition::CommitBetweenMinutes { .. }
            | RuleCondition::CommitOnWeekend
            | RuleCondition::CommitOnMonthDay { .. } => u32::from(self.is_satisfied(snapshot)),
        };
        let target = match self {
            RuleCondition::CommitsAtLeast(n)
            | RuleCondition::PullRequestsMergedAtLeast(n)
            | RuleCondition::ReleasesAtLeast(n)
            | RuleCondition::StreakAtLeast(n)
            | RuleCondition::RepositoriesCreatedAtLeast(n)
            | RuleCondition::StarsGivenAtLeast(n)
            | RuleCondition::DailyCommitsAtLeast(n)
            | RuleCondition::RepositoriesWithCommitsAtLeast(n)
            | RuleCondition::IssuesOpenedAtLeast(n) => n,
            RuleCondition::CommitBetweenMinutes { .. }
            | RuleCondition::CommitOnWeekend
            | RuleCondition::CommitOnMonthDay { .. } => 1,
        };
        (current, target)
    }
}

/// A versioned achievement definition (spec 13.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Achievement {
    /// Stable identifier, never reused.
    pub achievement_id: String,
    /// Presentation version (renaming, changing the icon).
    pub achievement_version: u32,
    /// Version of the RULE; bumping this can re-evaluate history.
    pub rule_version: u32,
    /// When it was introduced, Unix epoch milliseconds.
    pub introduced_at: i64,
    /// When it was retired, if it was.
    pub retired_at: Option<i64>,
    /// Which counting rules it observes.
    pub statistics_profile: StatisticsProfile,
    /// Whether it is hidden until unlocked.
    pub hidden: bool,
    /// The requirement.
    pub condition: RuleCondition,
    /// How it applies to existing history.
    pub retroactive_policy: RetroactivePolicy,
    /// Display name (revealed only after unlock when `hidden`).
    pub name: String,
    /// Display description.
    pub description: String,
    /// Rarity, for styling and merge ordering.
    pub rarity: Rarity,
    /// Whether it can unlock more than once. Built-ins are always once.
    pub repeatable: bool,
}

impl Achievement {
    /// The capability this achievement needs to be evaluable.
    pub fn required_capability(&self) -> Capability {
        self.condition.required_capability()
    }

    /// Whether the achievement is satisfiable given the available capabilities.
    ///
    /// The UI uses this to show "needs browser extension" instead of an
    /// unreachable progress bar (spec 2.3, 24.2).
    pub fn is_evaluable_with(&self, available: &[Capability]) -> bool {
        available.contains(&self.required_capability())
    }

    /// Whether a snapshot satisfies the rule.
    ///
    /// Returns false for retired achievements, so a retired rule can never newly
    /// unlock. Already-unlocked ones are kept by the store, per spec 13.3.
    pub fn is_satisfied(&self, snapshot: &StatisticsSnapshot) -> bool {
        if self.retired_at.is_some() {
            return false;
        }
        self.condition.is_satisfied(snapshot)
    }

    /// Whether this achievement can trigger more than once.
    ///
    /// The flag is not a hint: it decides which of the two lifecycles applies, and the
    /// two are stored in different tables with different keys. A repeatable one is
    /// keyed by `(achievement, event)`; a permanent one by the achievement alone.
    /// See [`evaluate`] and [`evaluate_repeatable`].
    pub fn is_repeatable(&self) -> bool {
        self.repeatable
    }
}

/// Why an unlock happened (spec 13.4). Never conflate these in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockSource {
    /// Unlocked while the user was present and the event was fresh.
    Realtime,
    /// Unlocked after a classification wait; still "live" but not instant.
    Delayed,
    /// Unlocked by re-evaluating existing history.
    Backfill,
    /// Unlocked during a history import.
    Import,
}

impl UnlockSource {
    /// Whether this unlock should be announced loudly.
    ///
    /// Spec 13.4: history import and backfill are silent by default; they must not
    /// be dressed up as real-time unlocks.
    pub fn is_silent(self) -> bool {
        matches!(self, UnlockSource::Backfill | UnlockSource::Import)
    }
}

/// An unlock record (spec 13.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlockRecord {
    /// Which achievement.
    pub achievement_id: String,
    /// When it unlocked, Unix epoch milliseconds.
    pub unlocked_at: i64,
    /// Why it unlocked.
    pub source: UnlockSource,
    /// The rule version in force.
    pub rule_version: u32,
    /// When the user first saw it, if they have.
    pub viewed_at: Option<i64>,
}

/// The outcome of evaluating every rule against a snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvaluationResult {
    /// Achievements that are satisfied and have no existing unlock.
    pub newly_unlocked: Vec<String>,
    /// Achievements that are satisfied but already unlocked (no action).
    pub already_unlocked: Vec<String>,
    /// Achievements that are not satisfied.
    pub still_locked: Vec<String>,
    /// Achievements skipped because the capability is unavailable.
    pub unavailable: Vec<String>,
    /// Repeatable achievements handed to [`evaluate`] by mistake.
    ///
    /// Reported rather than silently dropped: the permanent lifecycle cannot describe
    /// them, and a caller that mixes the two has a bug worth seeing in a test.
    pub skipped_repeatable: Vec<String>,
}

/// Evaluate all PERMANENT rules for a snapshot.
///
/// `existing_unlocks` is the set of achievement ids already unlocked. Per spec
/// 13.1 an already-unlocked achievement is never reconsidered or revoked, so it is
/// reported separately and never appears in `newly_unlocked`.
///
/// Repeatable achievements are NOT evaluated here and are reported in
/// `skipped_repeatable`. Their whole point is that a previous trigger must not
/// suppress the next one, so the `existing_unlocks` check above is exactly the wrong
/// rule for them; [`evaluate_repeatable`] applies theirs.
pub fn evaluate(
    achievements: &[Achievement],
    snapshot: &StatisticsSnapshot,
    existing_unlocks: &[String],
    available_capabilities: &[Capability],
) -> EvaluationResult {
    let mut result = EvaluationResult::default();

    for achievement in achievements {
        let id = achievement.achievement_id.clone();

        if achievement.is_repeatable() {
            result.skipped_repeatable.push(id);
            continue;
        }

        if existing_unlocks.iter().any(|e| e == &id) {
            result.already_unlocked.push(id);
            continue;
        }

        if !achievement.is_evaluable_with(available_capabilities) {
            result.unavailable.push(id);
            continue;
        }

        if achievement.is_satisfied(snapshot) {
            result.newly_unlocked.push(id);
        } else {
            result.still_locked.push(id);
        }
    }

    result
}

/// Evaluate repeatable rules for ONE event.
///
/// # Why this ignores `existing_unlocks`
///
/// [`evaluate`] skips an achievement it has already seen, because a permanent unlock
/// is final. A repeatable achievement must fire on every new satisfying event, so the
/// only question here is whether the rule holds now -- and the only thing that may
/// suppress a second record for the same event is the storage layer's unique key on
/// `(achievement_id, triggering_event_id)`.
///
/// The caller therefore evaluates once per event, and idempotency is enforced where it
/// can actually be enforced: in the database, in the same transaction as the event.
pub fn evaluate_repeatable(
    achievements: &[Achievement],
    snapshot: &StatisticsSnapshot,
    available_capabilities: &[Capability],
) -> Vec<String> {
    achievements
        .iter()
        .filter(|a| a.is_repeatable())
        .filter(|a| a.is_evaluable_with(available_capabilities) && a.is_satisfied(snapshot))
        .map(|a| a.achievement_id.clone())
        .collect()
}

/// The built-in launch achievement set (spec 13.2).
///
/// Built-ins are always: official profile, full-history retroactive policy, and
/// non-repeatable. Encoding that here once means a future built-in cannot be added
/// with the wrong semantics by accident.
pub fn builtin_achievements() -> Vec<Achievement> {
    let make = |id: &str,
                name: &str,
                description: &str,
                condition: RuleCondition,
                rarity: Rarity,
                hidden: bool| Achievement {
        achievement_id: id.to_string(),
        achievement_version: 1,
        rule_version: 1,
        introduced_at: 0,
        retired_at: None,
        statistics_profile: StatisticsProfile::Official,
        hidden,
        condition,
        retroactive_policy: RetroactivePolicy::default_for_builtin(),
        name: name.to_string(),
        description: description.to_string(),
        rarity,
        repeatable: false,
    };

    vec![
        make(
            "first_commit",
            "First Commit",
            "Make your very first commit.",
            RuleCondition::CommitsAtLeast(1),
            Rarity::Common,
            false,
        ),
        make(
            "commits_10",
            "Getting Started",
            "Reach 10 commits.",
            RuleCondition::CommitsAtLeast(10),
            Rarity::Common,
            false,
        ),
        make(
            "commits_100",
            "Century",
            "Reach 100 commits.",
            RuleCondition::CommitsAtLeast(100),
            Rarity::Rare,
            false,
        ),
        make(
            "commits_1000",
            "Thousand Commits",
            "Reach 1000 commits.",
            RuleCondition::CommitsAtLeast(1000),
            Rarity::Legendary,
            false,
        ),
        make(
            "first_release",
            "First Release",
            "Publish your first release.",
            RuleCondition::ReleasesAtLeast(1),
            Rarity::Uncommon,
            false,
        ),
        make(
            "first_pr_merged",
            "Merged",
            "Get your first pull request merged.",
            RuleCondition::PullRequestsMergedAtLeast(1),
            Rarity::Uncommon,
            false,
        ),
        make(
            "streak_7",
            "One Week",
            "Stay active for 7 days in a row.",
            RuleCondition::StreakAtLeast(7),
            Rarity::Rare,
            false,
        ),
        make(
            "streak_30",
            "One Month",
            "Stay active for 30 days in a row.",
            RuleCondition::StreakAtLeast(30),
            Rarity::Epic,
            false,
        ),
        make(
            "streak_365",
            "A Year of Code",
            "Stay active for 365 days in a row.",
            RuleCondition::StreakAtLeast(365),
            Rarity::Legendary,
            true,
        ),
        // ---- catalogue version 2 (ADR-0023) ----
        //
        // Tiers in the style of GitHub's profile badges, playful and partly hidden in
        // the style of game achievements, and every one of them judged on a number this
        // product actually records. Nothing here needs data that is not captured: no
        // reviews, no co-authors, no stars received.
        make(
            "commits_500",
            "Half a Thousand",
            "Reach 500 commits.",
            RuleCondition::CommitsAtLeast(500),
            Rarity::Epic,
            false,
        ),
        make(
            "legendary_day",
            "Legendary Day",
            "Make 20 commits in a single day.",
            RuleCondition::DailyCommitsAtLeast(20),
            Rarity::Epic,
            false,
        ),
        make(
            "marathon_day",
            "Commit Marathon",
            "Make 50 commits in a single day. Did you even sleep?",
            RuleCondition::DailyCommitsAtLeast(50),
            Rarity::Legendary,
            true,
        ),
        make(
            "streak_3",
            "Warming Up",
            "Stay active for 3 days in a row.",
            RuleCondition::StreakAtLeast(3),
            Rarity::Common,
            false,
        ),
        make(
            "streak_100",
            "Hundred Days of Code",
            "Stay active for 100 days in a row.",
            RuleCondition::StreakAtLeast(100),
            Rarity::Legendary,
            false,
        ),
        make(
            "repositories_3",
            "Juggler",
            "Commit to 3 different repositories.",
            RuleCondition::RepositoriesWithCommitsAtLeast(3),
            Rarity::Uncommon,
            false,
        ),
        make(
            "repositories_10",
            "Fleet Captain",
            "Commit to 10 different repositories.",
            RuleCondition::RepositoriesWithCommitsAtLeast(10),
            Rarity::Rare,
            false,
        ),
        make(
            "night_owl",
            "Night Owl",
            "Commit between midnight and 5 a.m.",
            RuleCondition::CommitBetweenMinutes {
                from: 0,
                to: 5 * 60,
            },
            Rarity::Uncommon,
            true,
        ),
        make(
            "early_bird",
            "Early Bird",
            "Commit between 5 a.m. and 7 a.m.",
            RuleCondition::CommitBetweenMinutes {
                from: 5 * 60,
                to: 7 * 60,
            },
            Rarity::Uncommon,
            true,
        ),
        make(
            "weekend_warrior",
            "Weekend Warrior",
            "Commit on a Saturday or a Sunday.",
            RuleCondition::CommitOnWeekend,
            Rarity::Common,
            false,
        ),
        make(
            "new_year_commit",
            "Fresh Start",
            "Commit on New Year's Day.",
            RuleCondition::CommitOnMonthDay { month: 1, day: 1 },
            Rarity::Rare,
            true,
        ),
        make(
            "prs_merged_10",
            "Team Player",
            "Get 10 pull requests merged.",
            RuleCondition::PullRequestsMergedAtLeast(10),
            Rarity::Rare,
            false,
        ),
        make(
            "prs_merged_50",
            "Merge Master",
            "Get 50 pull requests merged.",
            RuleCondition::PullRequestsMergedAtLeast(50),
            Rarity::Epic,
            false,
        ),
        make(
            "releases_10",
            "Release Veteran",
            "Publish 10 releases.",
            RuleCondition::ReleasesAtLeast(10),
            Rarity::Rare,
            false,
        ),
        make(
            "first_issue",
            "Bug Reporter",
            "Open your first issue.",
            RuleCondition::IssuesOpenedAtLeast(1),
            Rarity::Common,
            false,
        ),
        make(
            "first_repository",
            "Hello, World",
            "Create your first repository.",
            RuleCondition::RepositoriesCreatedAtLeast(1),
            Rarity::Common,
            false,
        ),
        make(
            "stars_given_10",
            "Stargazer",
            "Star 10 repositories.",
            RuleCondition::StarsGivenAtLeast(10),
            Rarity::Uncommon,
            false,
        ),
    ]
}

/// Version of the built-in catalogue.
///
/// Bumped whenever a built-in is added. The storage layer records the version it last
/// evaluated history against and, when this number is higher, judges the existing
/// event store once more -- silently, as a backfill (spec 13.3 `full_history`,
/// 13.4) -- so a user upgrading with 40 days of history does not have to wait for
/// their next commit, and is never told "just unlocked" about something old.
pub const CATALOGUE_VERSION: u32 = 2;

/// Achievements that may fire more than once (spec 13.2).
///
/// Kept out of [`builtin_achievements`] on purpose. That function is the catalogue of
/// things the user unlocks once and the gallery shows as goals; a repeatable one has
/// no single unlock time to show and would make `evaluate` report it as
/// `already_unlocked` after the first commit, silently stopping it.
///
/// # Why the condition is `CommitsAtLeast(1)`
///
/// The rule is "every valid commit", and the engine calls this once per commit after
/// the empty/merge filter. The condition therefore has to be satisfiable by a single
/// commit; it is not a total and must never be read as one.
pub fn builtin_repeatable_achievements() -> Vec<Achievement> {
    vec![Achievement {
        achievement_id: "commit_complete".to_string(),
        achievement_version: 1,
        rule_version: 1,
        introduced_at: 0,
        retired_at: None,
        statistics_profile: StatisticsProfile::Official,
        hidden: false,
        condition: RuleCondition::CommitsAtLeast(1),
        retroactive_policy: RetroactivePolicy::default_for_builtin(),
        name: "Commit Complete".to_string(),
        description: "Every commit counts once more.".to_string(),
        rarity: Rarity::Common,
        repeatable: true,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> StatisticsSnapshot {
        StatisticsSnapshot::default()
    }

    fn achievement(id: &str, condition: RuleCondition) -> Achievement {
        Achievement {
            achievement_id: id.to_string(),
            achievement_version: 1,
            rule_version: 1,
            introduced_at: 0,
            retired_at: None,
            statistics_profile: StatisticsProfile::Official,
            hidden: false,
            condition,
            retroactive_policy: RetroactivePolicy::FullHistory,
            name: id.to_string(),
            description: String::new(),
            rarity: Rarity::Common,
            repeatable: false,
        }
    }

    #[test]
    fn builtins_all_use_the_official_profile_and_full_history() {
        // Spec 13.3: built-ins may not be user-filtered and default to full history.
        for a in builtin_achievements() {
            assert_eq!(
                a.statistics_profile,
                StatisticsProfile::Official,
                "{}",
                a.achievement_id
            );
            assert_eq!(
                a.retroactive_policy,
                RetroactivePolicy::FullHistory,
                "{}",
                a.achievement_id
            );
            assert!(!a.repeatable, "{}", a.achievement_id);
        }
    }

    #[test]
    fn builtin_legendary_day_is_not_in_the_daily_rank_table() {
        // Guard against the classic confusion: daily ranks are repeatable and live
        // elsewhere; permanent achievements must not appear as daily ranks.
        let ranks = ["common", "uncommon", "rare", "epic", "legendary"];
        for a in builtin_achievements() {
            assert!(
                !ranks.contains(&a.achievement_id.as_str()),
                "achievement id {} collides with a daily rank",
                a.achievement_id
            );
        }
    }

    #[test]
    fn unlock_happens_once_and_is_never_retracted() {
        let a = achievement("c1", RuleCondition::CommitsAtLeast(1));
        let mut s = snap();
        s.commit_count = 5;

        let first = evaluate(std::slice::from_ref(&a), &s, &[], &[Capability::LocalGit]);
        assert_eq!(first.newly_unlocked, vec!["c1".to_string()]);

        // Statistics drop (branch deleted, repo excluded). The unlock stands.
        let second = evaluate(&[a], &snap(), &["c1".to_string()], &[Capability::LocalGit]);
        assert!(second.newly_unlocked.is_empty());
        assert_eq!(second.already_unlocked, vec!["c1".to_string()]);
    }

    #[test]
    fn unavailable_capability_is_reported_separately_not_as_locked_progress() {
        // Spec 2.3 / 24.2: the UI must show "needs browser extension", never a
        // permanently-zero progress bar.
        let a = achievement("rel1", RuleCondition::ReleasesAtLeast(1));
        let result = evaluate(&[a], &snap(), &[], &[Capability::LocalGit]);
        assert!(result.newly_unlocked.is_empty());
        assert!(
            result.still_locked.is_empty(),
            "must not be reported as progress"
        );
        assert_eq!(result.unavailable, vec!["rel1".to_string()]);
    }

    #[test]
    fn capability_is_derived_from_the_condition() {
        assert_eq!(
            RuleCondition::CommitsAtLeast(1).required_capability(),
            Capability::LocalGit
        );
        assert_eq!(
            RuleCondition::StreakAtLeast(7).required_capability(),
            Capability::LocalGit
        );
        assert_eq!(
            RuleCondition::ReleasesAtLeast(1).required_capability(),
            Capability::BrowserGithub
        );
        assert_eq!(
            RuleCondition::PullRequestsMergedAtLeast(1).required_capability(),
            Capability::BrowserGithub
        );
        assert_eq!(
            RuleCondition::StarsGivenAtLeast(1).required_capability(),
            Capability::BrowserGithub
        );
        assert_eq!(
            RuleCondition::RepositoriesCreatedAtLeast(1).required_capability(),
            Capability::BrowserGithub
        );
        assert_eq!(
            RuleCondition::IssuesOpenedAtLeast(1).required_capability(),
            Capability::BrowserGithub
        );
        for local in [
            RuleCondition::DailyCommitsAtLeast(20),
            RuleCondition::RepositoriesWithCommitsAtLeast(3),
            RuleCondition::CommitOnWeekend,
            RuleCondition::CommitBetweenMinutes { from: 0, to: 300 },
            RuleCondition::CommitOnMonthDay { month: 1, day: 1 },
        ] {
            assert_eq!(
                local.required_capability(),
                Capability::LocalGit,
                "{local:?}"
            );
        }
    }

    #[test]
    fn a_retired_achievement_can_never_newly_unlock() {
        let mut a = achievement("old", RuleCondition::CommitsAtLeast(1));
        a.retired_at = Some(1);
        let mut s = snap();
        s.commit_count = 100;
        let result = evaluate(&[a], &s, &[], &[Capability::LocalGit]);
        assert!(result.newly_unlocked.is_empty());
        assert_eq!(result.still_locked, vec!["old".to_string()]);
    }

    #[test]
    fn import_and_backfill_are_silent_but_realtime_is_not() {
        // Spec 13.4: history must never be dressed up as a live unlock.
        assert!(UnlockSource::Import.is_silent());
        assert!(UnlockSource::Backfill.is_silent());
        assert!(!UnlockSource::Realtime.is_silent());
        assert!(!UnlockSource::Delayed.is_silent());
    }

    #[test]
    fn builtin_defaults_for_retroactive_policy_match_the_spec() {
        assert_eq!(
            RetroactivePolicy::default_for_builtin(),
            RetroactivePolicy::FullHistory
        );
        assert_eq!(
            RetroactivePolicy::default_for_user(),
            RetroactivePolicy::UserChoice
        );
    }

    #[test]
    fn rarity_display_durations_match_the_spec() {
        // Spec 28.2.
        assert_eq!(Rarity::Common.default_display_seconds(), 5);
        assert_eq!(Rarity::Uncommon.default_display_seconds(), 5);
        assert_eq!(Rarity::Rare.default_display_seconds(), 6);
        assert_eq!(Rarity::Epic.default_display_seconds(), 7);
        assert_eq!(Rarity::Legendary.default_display_seconds(), 8);
    }

    #[test]
    fn rarity_ordering_puts_legendary_highest() {
        // Needed for notification merging (spec 16.6: highest rarity leads).
        assert!(Rarity::Legendary > Rarity::Epic);
        assert!(Rarity::Epic > Rarity::Rare);
        assert!(Rarity::Rare > Rarity::Uncommon);
        assert!(Rarity::Uncommon > Rarity::Common);
    }

    #[test]
    fn progress_reports_current_and_target() {
        let mut s = snap();
        s.commit_count = 42;
        assert_eq!(RuleCondition::CommitsAtLeast(100).progress(&s), (42, 100));
    }

    #[test]
    fn evaluation_partitions_every_achievement_exactly_once() {
        let all = builtin_achievements();
        let mut s = snap();
        s.commit_count = 10;
        let result = evaluate(
            &all,
            &s,
            &[],
            &[Capability::LocalGit, Capability::BrowserGithub],
        );

        let total = result.newly_unlocked.len()
            + result.already_unlocked.len()
            + result.still_locked.len()
            + result.unavailable.len();
        assert_eq!(
            total,
            all.len(),
            "no achievement may be dropped or double-counted"
        );
    }

    #[test]
    fn hidden_achievements_are_flagged_only_where_intended() {
        let hidden: Vec<String> = builtin_achievements()
            .into_iter()
            .filter(|a| a.hidden)
            .map(|a| a.achievement_id)
            .collect();
        assert_eq!(
            hidden,
            vec![
                "streak_365".to_string(),
                "marathon_day".to_string(),
                "night_owl".to_string(),
                "early_bird".to_string(),
                "new_year_commit".to_string(),
            ]
        );
    }

    #[test]
    fn every_built_in_has_a_chinese_name_in_the_ui() {
        // The UI translates by id (apps/desktop/src/achievement-text.ts). A new
        // built-in without an entry would show English in a Chinese window, which looks
        // like a bug rather than a missing string, so the omission fails here.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/desktop/src/achievement-text.ts");
        let text = std::fs::read_to_string(&path).expect("the UI translation file exists");
        for a in builtin_achievements()
            .into_iter()
            .chain(builtin_repeatable_achievements())
        {
            let key = format!("  {}: {{ name: ", a.achievement_id);
            assert!(
                text.contains(&key),
                "{} has no entry in achievement-text.ts",
                a.achievement_id
            );
        }
    }

    #[test]
    fn built_in_ids_are_unique() {
        let mut ids: Vec<String> = builtin_achievements()
            .into_iter()
            .chain(builtin_repeatable_achievements())
            .map(|a| a.achievement_id)
            .collect();
        let before = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), before, "an id may name only one achievement");
    }

    #[test]
    fn the_first_nine_built_ins_keep_their_ids_and_rules() {
        // Unlocks are stored by id. Renumbering or editing these would orphan or
        // re-judge achievements users already hold (spec 13.3).
        let first: Vec<(String, RuleCondition)> = builtin_achievements()
            .into_iter()
            .take(9)
            .map(|a| (a.achievement_id, a.condition))
            .collect();
        assert_eq!(
            first,
            vec![
                ("first_commit".to_string(), RuleCondition::CommitsAtLeast(1)),
                ("commits_10".to_string(), RuleCondition::CommitsAtLeast(10)),
                (
                    "commits_100".to_string(),
                    RuleCondition::CommitsAtLeast(100)
                ),
                (
                    "commits_1000".to_string(),
                    RuleCondition::CommitsAtLeast(1000)
                ),
                (
                    "first_release".to_string(),
                    RuleCondition::ReleasesAtLeast(1)
                ),
                (
                    "first_pr_merged".to_string(),
                    RuleCondition::PullRequestsMergedAtLeast(1)
                ),
                ("streak_7".to_string(), RuleCondition::StreakAtLeast(7)),
                ("streak_30".to_string(), RuleCondition::StreakAtLeast(30)),
                ("streak_365".to_string(), RuleCondition::StreakAtLeast(365)),
            ]
        );
    }

    #[test]
    fn legendary_day_is_twenty_commits_whatever_the_daily_table_says() {
        // Spec 13.3, its own example: the built-in Legendary Day is 20 valid commits
        // even if the user lowers the daily Legendary threshold to 15.
        let legendary = builtin_achievements()
            .into_iter()
            .find(|a| a.achievement_id == "legendary_day")
            .expect("legendary_day exists");
        assert_eq!(legendary.condition, RuleCondition::DailyCommitsAtLeast(20));
        assert_eq!(legendary.statistics_profile, StatisticsProfile::Official);
    }

    #[test]
    fn a_moment_rule_needs_a_commit_with_a_moment() {
        let night = RuleCondition::CommitBetweenMinutes { from: 0, to: 300 };
        let mut s = snap();
        assert!(!night.is_satisfied(&s), "an aggregate has no time of day");
        s.commit_moment = Some(CommitMoment {
            weekday: 3,
            month: 5,
            day: 4,
            local_minute: Some(150),
        });
        assert!(night.is_satisfied(&s));
        s.commit_moment = Some(CommitMoment {
            local_minute: Some(300),
            ..s.commit_moment.unwrap_or_default()
        });
        assert!(
            !night.is_satisfied(&s),
            "the end of the window is exclusive"
        );
    }

    #[test]
    fn a_window_that_wraps_midnight_covers_both_sides() {
        let moment = |minute| CommitMoment {
            weekday: 1,
            month: 1,
            day: 2,
            local_minute: Some(minute),
        };
        assert!(moment(23 * 60).is_between_minutes(22 * 60, 2 * 60));
        assert!(moment(60).is_between_minutes(22 * 60, 2 * 60));
        assert!(!moment(12 * 60).is_between_minutes(22 * 60, 2 * 60));
    }

    #[test]
    fn weekend_and_calendar_rules_read_the_local_day() {
        let mut s = snap();
        s.commit_moment = Some(CommitMoment {
            weekday: 6,
            month: 1,
            day: 1,
            local_minute: None,
        });
        assert!(RuleCondition::CommitOnWeekend.is_satisfied(&s));
        assert!(RuleCondition::CommitOnMonthDay { month: 1, day: 1 }.is_satisfied(&s));
        assert!(!RuleCondition::CommitOnMonthDay { month: 1, day: 2 }.is_satisfied(&s));
        s.commit_moment = Some(CommitMoment {
            weekday: 5,
            ..s.commit_moment.unwrap_or_default()
        });
        assert!(!RuleCondition::CommitOnWeekend.is_satisfied(&s));
    }

    #[test]
    fn per_commit_conditions_report_all_or_nothing_progress() {
        let mut s = snap();
        assert_eq!(RuleCondition::CommitOnWeekend.progress(&s), (0, 1));
        s.commit_moment = Some(CommitMoment {
            weekday: 7,
            month: 3,
            day: 3,
            local_minute: None,
        });
        assert_eq!(RuleCondition::CommitOnWeekend.progress(&s), (1, 1));
    }

    #[test]
    fn the_repeatable_catalogue_holds_exactly_one_entry() {
        // Permanent achievements and repeatable ones are two catalogues with two
        // lifecycles; mixing them is the bug this test exists to catch.
        let repeatable = builtin_repeatable_achievements();
        assert_eq!(repeatable.len(), 1);
        let a = &repeatable[0];
        assert_eq!(a.achievement_id, "commit_complete");
        assert_eq!(a.name, "Commit Complete");
        assert_eq!(a.rarity, Rarity::Common);
        assert!(!a.hidden, "a repeatable achievement has nothing to hide");
        assert!(a.is_repeatable());
        assert_eq!(a.condition, RuleCondition::CommitsAtLeast(1));
    }

    #[test]
    fn no_repeatable_appears_in_the_permanent_catalogue() {
        let permanent: Vec<String> = builtin_achievements()
            .into_iter()
            .map(|a| a.achievement_id)
            .collect();
        for a in builtin_repeatable_achievements() {
            assert!(
                !permanent.contains(&a.achievement_id),
                "{} must not be listed as a permanent achievement",
                a.achievement_id
            );
        }
    }

    #[test]
    fn evaluate_reports_a_repeatable_instead_of_silently_dropping_it() {
        // Reported, not swallowed: a caller passing the wrong catalogue sees it.
        let mut s = snap();
        s.commit_count = 1;
        let result = evaluate(
            &builtin_repeatable_achievements(),
            &s,
            &[],
            &[Capability::LocalGit],
        );
        assert!(result.newly_unlocked.is_empty());
        assert_eq!(
            result.skipped_repeatable,
            vec!["commit_complete".to_string()]
        );
    }

    #[test]
    fn a_repeatable_fires_again_on_the_next_event() {
        // The whole difference from a permanent achievement: a second event with the
        // same statistics is a second trigger, not a no-op.
        let rules = builtin_repeatable_achievements();
        let mut s = snap();
        s.commit_count = 1;

        let first = evaluate_repeatable(&rules, &s, &[Capability::LocalGit]);
        let second = evaluate_repeatable(&rules, &s, &[Capability::LocalGit]);
        assert_eq!(first, vec!["commit_complete".to_string()]);
        assert_eq!(second, first, "no memory may suppress the second trigger");
    }

    #[test]
    fn a_repeatable_needs_its_capability() {
        // Never bypass the capability check to make a repeatable fire.
        let mut s = snap();
        s.commit_count = 1;
        let fired = evaluate_repeatable(
            &builtin_repeatable_achievements(),
            &s,
            &[Capability::BrowserGithub],
        );
        assert!(
            fired.is_empty(),
            "a LocalGit rule must not run without LocalGit"
        );
    }

    #[test]
    fn a_repeatable_does_not_fire_without_a_satisfying_event() {
        let rules = builtin_repeatable_achievements();
        let s = snap();
        assert!(
            evaluate_repeatable(&rules, &s, &[Capability::LocalGit]).is_empty(),
            "zero commits is not a trigger"
        );
    }

    #[test]
    fn a_retired_repeatable_can_never_fire() {
        let mut rules = builtin_repeatable_achievements();
        rules[0].retired_at = Some(1);
        let mut s = snap();
        s.commit_count = 1;
        assert!(evaluate_repeatable(&rules, &s, &[Capability::LocalGit]).is_empty());
    }
}
