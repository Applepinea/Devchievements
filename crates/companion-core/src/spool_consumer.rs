//! Draining the Spool into the database (spec 32.1, 32.3).
//!
//! # The ordering that makes this safe
//!
//! 1. Read the pending files.
//! 2. Ingest each record **idempotently** (the event id is the primary key).
//! 3. Only after all records of a file are durable, move that file to `consumed/`.
//!
//! Step 3 must come last. If the process dies between 2 and 3, the same records are
//! re-read on the next start and rejected as duplicates; nothing is lost and nothing
//! is double-counted. Doing it the other way round would lose events on a crash,
//! which spec 10.5 forbids outright.
//!
//! It must also move what step 1 read and nothing else: commits keep arriving while
//! step 2 runs, and moving "whatever is pending now" throws those away unread.
//!
//! # Freshness
//!
//! A Hook that ran while the Companion was closed produces records whose
//! `occurred_ms` may be days old. Spec 16.3 requires those to be handled by age:
//! silent after 24 hours, digested in between. That decision happens here, at drain
//! time, not at display time.
//!
//! The age becomes a [`ingest::NotificationPolicy`] and is handed to storage, which
//! decides what to write: a celebration row, one summary row, or nothing at all. If
//! this layer only filtered the report counters, the rows would still be written and
//! a Spool replayed after a weekend would open a window per record.

use std::path::{Path, PathBuf};

use devchievements_core::{BundledTimezoneProvider, Engine, InjectedContext};
use devchievements_events::{
    CanonicalRepositoryId, Event, EventId, EventSource, EventType, Identity, LocalDate,
    SchemaVersion, SourceConfidence,
};
use devchievements_git_hooks::spool::{Record, Spool, SpoolError, CONSUMED_RETENTION};
use devchievements_notifications::{freshness_action_with, FreshnessBands};
use devchievements_storage::ingest::{self, IngestOutcome};
use devchievements_storage::projections;
use sqlx::SqlitePool;

/// How the Companion is configured.
#[derive(Debug, Clone)]
pub struct CompanionConfig {
    /// Where the Spool lives.
    pub spool_dir: PathBuf,
    /// The IANA zone used to compute `local_date` for incoming events.
    pub timezone: String,
    /// Day boundary in minutes from local midnight (spec 12).
    pub day_start_minutes: u16,
    /// The user's own achievement rules (spec 22).
    ///
    /// They live in the settings document, which the storage layer never reads and
    /// the Engine never receives, so they arrive through the caller that owns both.
    pub user_rules: Vec<devchievements_achievements::definition::UserAchievement>,
    /// The user's daily-rank table (spec 14.2), or `None` for the official one.
    ///
    /// Only the daily rank reads it; built-in achievements keep their fixed numbers
    /// (spec 13.3), which the Engine guarantees, not this field.
    pub daily_rank_thresholds: Option<devchievements_core::daily_rank::DailyRankThresholds>,
    /// Where the full-notification, summary and silent bands begin (spec 16.3).
    pub freshness: FreshnessBands,
}

impl CompanionConfig {
    /// Defaults matching ADR-0005 (midnight boundary, no zone hard-coded).
    pub fn new(spool_dir: impl Into<PathBuf>, timezone: impl Into<String>) -> Self {
        CompanionConfig {
            spool_dir: spool_dir.into(),
            timezone: timezone.into(),
            day_start_minutes: 0,
            user_rules: Vec::new(),
            daily_rank_thresholds: None,
            freshness: FreshnessBands::default(),
        }
    }
}

/// The IANA zone the operating system says the user is in, or `UTC`.
///
/// Spec 12 makes the user's local zone the default. This used to be a hard-coded
/// `Asia/Taipei` in both entry points, which is right for exactly one place on Earth
/// and silently wrong everywhere else. A zone the user picked in settings still wins;
/// this is only the default.
pub fn system_timezone() -> String {
    jiff::tz::TimeZone::try_system()
        .ok()
        .and_then(|tz| tz.iana_name().map(|name| name.to_string()))
        .unwrap_or_else(|| "UTC".to_string())
}

/// Build the user's daily-rank table from the settings document's four minimums
/// (Uncommon, Rare, Epic, Legendary; Common is always one commit).
///
/// `None` for anything that is not a valid ascending table: an invalid table falls
/// back to the official one rather than to some guess, and the settings page shows
/// the same validation before it ever saves one.
pub fn thresholds_from_minimums(
    minimums: &[u32],
) -> Option<devchievements_core::daily_rank::DailyRankThresholds> {
    use devchievements_core::daily_rank::{DailyRank, DailyRankThresholds};
    let [uncommon, rare, epic, legendary] = minimums else {
        return None;
    };
    // Each rank must need strictly more than the one below it. The generic table
    // sorts by minimum, which would quietly accept "Rare at 4, Uncommon at 5" as a
    // reordering instead of the mistake it is.
    if !(1 < *uncommon && uncommon < rare && rare < epic && epic < legendary) {
        return None;
    }
    DailyRankThresholds::custom(vec![
        (1, DailyRank::Common),
        (*uncommon, DailyRank::Uncommon),
        (*rare, DailyRank::Rare),
        (*epic, DailyRank::Epic),
        (*legendary, DailyRank::Legendary),
    ])
    .ok()
}

/// Resolve the zone to use: the configured one if it is a real IANA zone, else the
/// system's.
pub fn effective_timezone(configured: Option<&str>) -> String {
    configured
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .filter(|name| {
            devchievements_core::TimezoneProvider::canonicalize(
                &devchievements_core::BundledTimezoneProvider::new(),
                name,
            )
            .is_some()
        })
        .map(str::to_string)
        .unwrap_or_else(system_timezone)
}

/// What one drain did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrainReport {
    /// Records read from the Spool.
    pub read: usize,
    /// Records ingested and counted.
    pub ingested: usize,
    /// Records rejected as duplicates.
    pub duplicates: usize,
    /// Merges, empty commits and rebase steps, which are no new commits (spec 8.1).
    pub not_counted: usize,
    /// Records refused by the identity gate.
    pub refused: usize,
    /// Records that failed validation or storage.
    ///
    /// Only a storage failure is worth another attempt; see [`Self::retry_needed`].
    pub failed: usize,
    /// Records skipped as damaged before ingestion.
    pub damaged: usize,
    /// Outbox notifications created.
    pub queued_notifications: usize,
    /// Spool files moved to consumed.
    pub files_consumed: usize,
    /// Spool files kept apart because some of their records can never be used.
    pub files_set_aside: usize,
    /// Whether a drain should be retried soon (a record failed for a non-fatal reason).
    pub retry_needed: bool,
}

/// The Companion.
#[derive(Debug)]
pub struct Companion {
    pool: SqlitePool,
    config: CompanionConfig,
    /// Where "now" comes from; see [`Companion::with_clock`].
    clock: fn() -> i64,
}

impl Companion {
    /// Open a Companion over an existing pool and configuration.
    pub fn new(pool: SqlitePool, config: CompanionConfig) -> Self {
        Companion {
            pool,
            config,
            clock: now_millis,
        }
    }

    /// Replace the system clock.
    ///
    /// Freshness and the time-of-day achievements both depend on when a commit
    /// happens, so a caller that needs a repeatable result has to pin the moment.
    pub fn with_clock(mut self, clock: fn() -> i64) -> Self {
        self.clock = clock;
        self
    }

    /// The pool, for diagnostics and for the UI layer.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// The configuration in force.
    pub fn config(&self) -> &CompanionConfig {
        &self.config
    }

    /// Swap in the user's current achievement rules.
    ///
    /// Rules are edited while the app runs, so the drain asks for them each time
    /// rather than taking a snapshot at startup: a rule the user just deleted must
    /// stop firing on the very next commit.
    pub fn replace_user_rules(
        &mut self,
        rules: Vec<devchievements_achievements::definition::UserAchievement>,
    ) {
        self.config.user_rules = rules;
    }

    /// Swap in the user's date and rank preferences (spec 12, 14.2).
    ///
    /// Read fresh before every drain for the same reason as the rules: a zone or a
    /// threshold the user changes must apply to the next commit, not after a restart.
    /// A change here affects NEW events only; `local_date` is frozen at ingestion
    /// (spec 12), and recomputing history is a separate, explicit action.
    pub fn apply_preferences(
        &mut self,
        timezone: String,
        day_start_minutes: u16,
        daily_rank_thresholds: Option<devchievements_core::daily_rank::DailyRankThresholds>,
    ) {
        self.config.timezone = timezone;
        self.config.day_start_minutes = day_start_minutes;
        self.config.daily_rank_thresholds = daily_rank_thresholds;
    }

    /// Swap in the user's freshness bands (spec 16.3). Applies to the next drain.
    pub fn set_freshness(&mut self, bands: FreshnessBands) {
        self.config.freshness = bands;
    }

    /// Drain the Spool once.
    ///
    /// # Why this is not a loop
    ///
    /// The caller owns cadence. A background thread and a test both call this the same
    /// way, which is what makes the crash tests meaningful: they can stop between any
    /// two calls.
    pub async fn drain_once(&self, identity: &Identity) -> Result<DrainReport, SpoolError> {
        let spool = Spool::open(&self.config.spool_dir)?;
        let files = spool.read_pending()?;

        let mut report = DrainReport {
            read: files.iter().map(|f| f.records.len()).sum(),
            damaged: files.iter().map(|f| f.damaged.len()).sum(),
            ..Default::default()
        };

        // Spec 7: nothing may be counted before the user has said who they are. The
        // records stay queued, because the same commits do count once that is done.
        if !identity.is_configured() {
            report.refused = report.read;
            return Ok(report);
        }

        for file in &files {
            let mut retry = false;
            let mut unusable = !file.damaged.is_empty();
            for record in &file.records {
                match self.ingest_record(record, identity).await {
                    Ok(IngestResult::Ingested { notifications }) => {
                        report.ingested += 1;
                        report.queued_notifications += notifications;
                    }
                    Ok(IngestResult::Duplicate) => report.duplicates += 1,
                    Ok(IngestResult::NotCounted) => report.not_counted += 1,
                    Ok(IngestResult::Refused) => report.refused += 1,
                    Err(error) => {
                        report.failed += 1;
                        let reason = match error {
                            RecordError::Unusable(reason) => {
                                unusable = true;
                                reason
                            }
                            RecordError::Storage(reason) => {
                                retry = true;
                                reason
                            }
                        };
                        // A discarded reason makes a failed record indistinguishable
                        // from a missing one. Keep the diagnostic available on demand.
                        if std::env::var_os("DEVCH_DRAIN_DEBUG").is_some() {
                            eprintln!("DRAIN RECORD FAILED: {reason}");
                        }
                    }
                }
            }

            if retry {
                // Not the record's fault: leave the file queued for the next drain.
                report.retry_needed = true;
            } else if unusable {
                // The rest of the file is in the database. Reading it again would not
                // change the outcome, and a queue that never empties ends up full.
                report.files_set_aside += usize::from(spool.set_aside(file)?);
            } else {
                report.files_consumed += usize::from(spool.consume(file)?);
            }
        }

        Ok(report)
    }

    /// Delete processed spool files that have been kept long enough (ADR-0007).
    pub fn prune_spool(&self) -> Result<usize, SpoolError> {
        Spool::open(&self.config.spool_dir)?.prune_consumed(CONSUMED_RETENTION)
    }

    async fn ingest_record(
        &self,
        record: &Record,
        identity: &Identity,
    ) -> Result<IngestResult, RecordError> {
        let payload: serde_json::Value = serde_json::from_str(&record.payload)
            .map_err(|e| RecordError::Unusable(format!("bad payload: {e}")))?;

        // Two record kinds arrive here: hook captures (the original path) and reports
        // forwarded by the browser extension through the Native Messaging host.
        // Both become events; neither is trusted beyond what its rule set accepts.
        let event = if payload.get("kind").and_then(|k| k.as_str()) == Some("browser_github") {
            self.event_from_browser_payload(&payload)
        } else {
            let record = HookRecord::parse(&payload)
                .ok_or_else(|| RecordError::Unusable("incomplete hook record".to_string()))?;
            let thresholds = self.rank_thresholds();
            let repository_id = devchievements_storage::repositories::resolve(
                &self.pool,
                record.remote_url,
                record.git_dir,
                (self.clock)(),
                &thresholds,
            )
            .await
            .map_err(|e| RecordError::Storage(e.to_string()))?;
            if !record.rewrites.is_empty() {
                let corrected = devchievements_storage::rewrites::record(
                    &self.pool,
                    &repository_id,
                    &record.rewrites,
                    (self.clock)(),
                    &thresholds,
                )
                .await
                .map_err(|e| RecordError::Storage(e.to_string()))?;
                if corrected > 0 {
                    println!("REWRITE corrected {corrected} commit(s) counted twice");
                }
            }
            let Some(occurred_ms) = record.counts_at else {
                return Ok(IngestResult::NotCounted);
            };
            self.commit_event(&record, repository_id, occurred_ms)
        };
        let Some(event) = event else {
            return Err(RecordError::Unusable(
                "payload did not describe a supported event".to_string(),
            ));
        };

        let occurred = event.occurred_at;
        let age = ((self.clock)() - occurred).max(0);
        // Spec 16.3: age decides presentation, not whether the event counts.
        let fresh = freshness_action_with(age, self.config.freshness);

        // Only a commit may be counted as a commit. Every event used to reach
        // `evaluate_commit`, whose only input is `CommitFacts`, so a merged pull
        // request incremented the commit counter and could unlock "First Commit" --
        // measured: one browser PR produced repository_commit_count = 1.
        //
        // Non-commit events are recorded with facts that explicitly do not count, so
        // the Engine leaves the statistics alone and the event is still stored.
        let facts = if event.event_type == EventType::CommitCreated {
            // Merges and empty commits do not get this far.
            ingest::commit_facts(1, false)
        } else {
            devchievements_core::CommitFacts {
                counts_as_commit: false,
                is_merge: false,
                is_empty: false,
            }
        };

        let clock = InjectedClock(self.clock);
        let tz = BundledTimezoneProvider::new();
        let mut ids = UuidishIds::new();
        let cfg = StaticConfig {
            thresholds: self.config.daily_rank_thresholds.clone(),
        };
        let ctx = InjectedContext {
            clock: &clock,
            timezone: &tz,
            ids: &mut ids,
            config: &cfg,
        };

        let _ = Engine; // the Engine is invoked inside ingest_commit

        // Spec 16.3: the age decides the policy, and the policy goes INTO storage, so
        // the band is enforced where the outbox row would be written. Suppressing only
        // the count here used to leave stale celebrations on screen while the drain
        // report claimed "queued=0".
        //
        // No arm is a wildcard on purpose: a new freshness band must be a compile
        // error, not a silent fall-through to "celebrate everything".
        let policy = match fresh {
            devchievements_notifications::FreshnessAction::FullNotification => {
                ingest::NotificationPolicy::Inform
            }
            devchievements_notifications::FreshnessAction::Digested => {
                ingest::NotificationPolicy::Digest
            }
            devchievements_notifications::FreshnessAction::Silent => {
                // Quiet, not Silent: the unlock source stays realtime (spec 13.4). The
                // event did happen to the user's account; we simply learned about it
                // late. Labelling it an import would be a lie in the gallery.
                ingest::NotificationPolicy::Quiet
            }
        };

        match ingest::ingest_event_with_policy(
            &self.pool,
            &event,
            &facts,
            (self.clock)(),
            identity,
            &ctx,
            policy,
            &self.config.user_rules,
        )
        .await
        {
            Ok(IngestOutcome::Ingested {
                queued_notifications,
            }) => Ok(IngestResult::Ingested {
                notifications: queued_notifications.len(),
            }),
            Ok(IngestOutcome::IngestedSilently) => Ok(IngestResult::Ingested { notifications: 0 }),
            Ok(IngestOutcome::Duplicate) => Ok(IngestResult::Duplicate),
            Ok(IngestOutcome::Rejected(reason)) => Err(RecordError::Unusable(reason)),
            Ok(IngestOutcome::Refused(_refusal)) => {
                // Spec 7 says refuse; it does not say "and forget it". A browser
                // report refused because the account is not linked is a setup step
                // the user can complete, so the report is parked and can be replayed.
                self.park_refused(&event, &payload, &record.payload).await;
                Ok(IngestResult::Refused)
            }
            Err(e) => Err(RecordError::Storage(e.to_string())),
        }
    }

    /// Park a browser report the identity gate refused.
    ///
    /// Only browser reports are parked. A local commit refused for its author is a
    /// different problem -- the repository's `user.email` is wrong -- and replaying
    /// it would only produce the same refusal until that is fixed anyway.
    async fn park_refused(
        &self,
        event: &devchievements_events::Event,
        payload: &serde_json::Value,
        raw: &str,
    ) {
        if payload.get("kind").and_then(|k| k.as_str()) != Some("browser_github") {
            return;
        }
        let Some(login) = payload
            .get("author_login")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        else {
            return;
        };

        // A parking failure must not turn a refusal into a storage failure: the
        // record is already excluded from statistics either way.
        let _ = devchievements_storage::refusals::park(
            &self.pool,
            event.event_id.as_str(),
            login,
            event.canonical_repository_id.as_str(),
            raw,
            (self.clock)(),
        )
        .await;
    }

    /// Build an event from a browser report.
    fn event_from_browser_payload(&self, payload: &serde_json::Value) -> Option<Event> {
        let report = devchievements_git_hooks::browser_event::parse(payload)?;
        let clock = InjectedClock(self.clock);
        let tz = BundledTimezoneProvider::new();
        let mut ids = UuidishIds::new();
        let cfg = StaticConfig { thresholds: None };
        let ctx = InjectedContext {
            clock: &clock,
            timezone: &tz,
            ids: &mut ids,
            config: &cfg,
        };
        let mut event = devchievements_git_hooks::browser_event::to_event(&report, &ctx)?;
        // Spec 12: every event's `local_date` uses the user's zone and day
        // boundary. The report itself carries only an instant, and dating it
        // in UTC put an evening merge in Taipei on the previous day -- which a
        // date-ranged user rule would then count in the wrong month.
        let boundary =
            devchievements_core::DayBoundary::from_minutes(self.config.day_start_minutes).ok()?;
        if let Some(date) =
            devchievements_core::local_date_at(event.occurred_at, &self.config.timezone, boundary)
        {
            event.local_date = LocalDate::new(date)?;
            event.timezone = self.config.timezone.clone();
            event.date_policy = self.config.day_start_minutes;
        }
        Some(event)
    }

    fn rank_thresholds(&self) -> devchievements_core::daily_rank::DailyRankThresholds {
        self.config
            .daily_rank_thresholds
            .clone()
            .unwrap_or_else(devchievements_core::daily_rank::DailyRankThresholds::official)
    }

    fn commit_event(
        &self,
        record: &HookRecord<'_>,
        repository_id: String,
        occurred_ms: i64,
    ) -> Option<Event> {
        let local_date = devchievements_core::local_date_at(
            occurred_ms,
            &self.config.timezone,
            devchievements_core::DayBoundary::from_minutes(self.config.day_start_minutes).ok()?,
        )?;
        Some(Event {
            event_id: EventId::new(record.event_id)?,
            event_type: EventType::CommitCreated,
            source: EventSource::LocalGitHook,
            source_confidence: SourceConfidence::VerifiedLocal,
            canonical_repository_id: CanonicalRepositoryId(repository_id),
            external_id: None,
            commit_sha: Some(record.commit_sha.to_string()),
            occurred_at: occurred_ms,
            observed_at: occurred_ms,
            received_at: (self.clock)(),
            local_date: LocalDate::new(local_date)?,
            timezone: self.config.timezone.clone(),
            date_policy: self.config.day_start_minutes,
            payload: serde_json::json!({ "author_email": record.author_email }).to_string(),
            schema_version: SchemaVersion(1),
        })
    }

    /// Unconsumed outbox rows, oldest first.
    pub async fn pending_notifications(
        &self,
    ) -> Result<Vec<crate::delivery::PendingNotification>, String> {
        crate::delivery::pending(&self.pool)
            .await
            .map_err(|e| e.to_string())
    }

    /// Current counters, for diagnostics and tests.
    pub async fn statistics(&self, repository_id: &str) -> Result<(u32, u32), String> {
        let total = projections::repository_commit_count(&self.pool, repository_id)
            .await
            .map_err(|e| e.to_string())?;
        let events = ingest::event_count(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        Ok((total, events as u32))
    }
}

/// What the helper wrote about one hook call, and what follows from it.
struct HookRecord<'a> {
    event_id: &'a str,
    commit_sha: &'a str,
    git_dir: &'a str,
    remote_url: Option<&'a str>,
    author_email: &'a str,
    /// Commits replaced by newer versions of themselves.
    rewrites: Vec<(String, String)>,
    /// When the commit happened, if it may count as a new one.
    counts_at: Option<i64>,
}

impl<'a> HookRecord<'a> {
    /// Records of older helpers lack the facts added later; they then count the way
    /// they did, except that `post-rewrite` and `post-merge` never announce a new
    /// commit of their own.
    fn parse(payload: &'a serde_json::Value) -> Option<Self> {
        let text = |name: &str| payload.get(name).and_then(|v| v.as_str());
        let flag = |name: &str| payload.get(name).and_then(|v| v.as_bool()) == Some(true);
        let hook = text("hook")?;
        let commit_sha = text("commit_sha")?;
        let occurred_ms = payload.get("occurred_ms")?.as_i64()?;
        let action = text("action").unwrap_or("");

        let mut rewrites: Vec<(String, String)> = payload
            .get("rewrites")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let amended = action == "commit (amend)";
        if hook == "post-commit" && amended {
            if let Some(previous) = text("previous_sha").filter(|old| *old != commit_sha) {
                rewrites.push((previous.to_string(), commit_sha.to_string()));
            }
        }

        let parents = payload
            .get("parents")
            .and_then(|v| v.as_array())
            .map_or(1, Vec::len);
        // While rebasing, only a commit the user makes themselves is new. The others
        // are existing commits being replayed; `post-rewrite` says which.
        let replayed = flag("rebasing") && action != "commit";
        let counts = hook == "post-commit" && parents < 2 && !flag("empty") && !replayed;

        Some(HookRecord {
            event_id: text("event_id")?,
            commit_sha,
            git_dir: text("repo_git_dir")?,
            remote_url: text("repo_remote_url"),
            author_email: text("author_email").unwrap_or(""),
            rewrites,
            counts_at: counts.then(|| {
                // An amended commit whose original was never seen, because the hook is
                // newer than it, belongs to the day it was written.
                if amended {
                    payload
                        .get("authored_ms")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(occurred_ms)
                } else {
                    occurred_ms
                }
            }),
        })
    }
}

enum IngestResult {
    Ingested {
        notifications: usize,
    },
    Duplicate,
    /// Understood, and not a commit to count: a merge, an empty commit, a rebase step.
    NotCounted,
    Refused,
}

/// Why a record was not ingested, split by what to do about it.
enum RecordError {
    /// The record itself is the problem, so every further attempt ends the same way.
    Unusable(String),
    /// The database could not take it now. The record is fine.
    Storage(String),
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// Minimal injected dependencies for the headless loop. Deterministic ids are not
// required here because event ids come from the Hook, not from the Engine.
#[derive(Debug)]
struct InjectedClock(fn() -> i64);
impl devchievements_core::ClockProvider for InjectedClock {
    fn now_unix_millis(&self) -> i64 {
        (self.0)()
    }
}

#[derive(Debug)]
struct UuidishIds(u64);
impl UuidishIds {
    fn new() -> Self {
        UuidishIds(0)
    }
}
impl devchievements_core::IdGenerator for UuidishIds {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("companion-{}", self.0)
    }
}

#[derive(Debug)]
struct StaticConfig {
    thresholds: Option<devchievements_core::daily_rank::DailyRankThresholds>,
}
impl devchievements_core::ConfigurationProvider for StaticConfig {
    fn config_version(&self) -> u64 {
        1
    }
    fn daily_rank_thresholds(&self) -> devchievements_core::daily_rank::DailyRankThresholds {
        self.thresholds
            .clone()
            .unwrap_or_else(devchievements_core::daily_rank::DailyRankThresholds::official)
    }
}

/// Serve the live IPC channel forever, on a background thread.
///
/// Each accepted record is appended to the Spool BEFORE the acknowledgement is sent,
/// so an ack always means "durable". Ingestion then happens through the ordinary
/// drain path, which keeps exactly one place responsible for ordering and
/// idempotency.
///
/// Returns an error only if the channel could not be bound. That is reported rather
/// than silently disabling the fast path: a Companion nobody can reach makes every
/// commit take the Spool fallback.
pub fn serve_ipc_blocking(
    user_discriminator: String,
    spool_dir: PathBuf,
    on_record: impl Fn() + Send + 'static,
) -> Result<(), String> {
    use devchievements_git_hooks::ipc::Server;

    let server = Server::bind(&user_discriminator).map_err(|e| e.to_string())?;
    let spool = Spool::open(&spool_dir).map_err(|e| e.to_string())?;

    std::thread::spawn(move || loop {
        let mut accepted = false;
        let served = server.serve_one(|payload| {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
                return false;
            };
            let Some(event_id) = value.get("event_id").and_then(|v| v.as_str()) else {
                return false;
            };
            match spool.append(event_id, payload) {
                Ok(()) => {
                    accepted = true;
                    true
                }
                Err(_) => false,
            }
        });

        if accepted {
            on_record();
        }
        if served.is_err() {
            // One bad connection must not stop the channel.
            continue;
        }
    });

    Ok(())
}

/// Whether a Spool directory exists yet.
pub fn spool_exists(dir: &Path) -> bool {
    dir.join("consumed").exists()
}
