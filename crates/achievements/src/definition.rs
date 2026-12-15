//! User-defined achievements from JSON (spec 22, Phase 4a).
//!
//! # What a user achievement may and may not do
//!
//! Spec 22 allows a condition tree over a fixed metric set, with hard complexity
//! limits. What it forbids, and what this module therefore refuses:
//!
//! - referencing another rule (cycles would be possible, and the spec forbids it);
//! - reusing a built-in achievement's id (a user rule must never shadow a fixed one,
//!   because the built-ins must keep their exact official-profile semantics);
//! - exceeding the depth, condition-count or step budgets.
//!
//! # Why this is a separate module from the rule engine
//!
//! The engine evaluates a tree it is given. Deciding whether a *submitted document*
//! may become an achievement is a different job: it involves identity, limits, and
//! refusing things quietly. Keeping them apart means a bug in validation cannot
//! change how an existing achievement evaluates.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use serde::{Deserialize, Serialize};

use crate::builder::{ComplexityLimits, RuleError, RuleExpr, UserStatistics};
use crate::{Rarity, StatisticsSnapshot};

/// The longest name a user achievement may have.
pub const MAX_NAME_LEN: usize = 60;
/// The longest description a user achievement may have.
pub const MAX_DESCRIPTION_LEN: usize = 240;
/// How many user achievements may exist at once.
pub const MAX_USER_ACHIEVEMENTS: usize = 200;
/// How many repositories one rule may be limited to.
pub const MAX_SCOPE_REPOSITORIES: usize = 50;
/// The longest asset file name a rule may reference.
pub const MAX_ASSET_NAME_LEN: usize = 128;

/// Which events a user rule counts (spec 22: time range and repository).
///
/// An empty scope counts everything, which is what every rule written before this
/// existed meant. A scope narrows the statistics the rule sees; it never changes what
/// a built-in sees (spec 13.3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleScope {
    /// Canonical repository ids; empty means every repository.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<String>,
    /// First local date counted, inclusive (`YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_date: Option<String>,
    /// Last local date counted, inclusive (`YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_date: Option<String>,
}

impl RuleScope {
    /// Whether the scope counts everything.
    pub fn is_unscoped(&self) -> bool {
        self.repositories.is_empty() && self.from_date.is_none() && self.to_date.is_none()
    }

    /// Whether an event in `repository` on `local_date` is counted.
    ///
    /// Dates are compared as `YYYY-MM-DD` strings, which order like the dates they
    /// name; `local_date` is the frozen one from ingestion (spec 12).
    pub fn contains(&self, repository: &str, local_date: &str) -> bool {
        let repository_ok =
            self.repositories.is_empty() || self.repositories.iter().any(|r| r == repository);
        let from_ok = self
            .from_date
            .as_deref()
            .is_none_or(|from| local_date >= from);
        let to_ok = self.to_date.as_deref().is_none_or(|to| local_date <= to);
        repository_ok && from_ok && to_ok
    }
}

fn default_rarity() -> Rarity {
    Rarity::Common
}

/// Whether a string is a real `YYYY-MM-DD` calendar date shape.
///
/// Month and day ranges are checked; the exact length of February is not, because a
/// range bound of "02-30" still orders correctly and rejecting it would only annoy.
fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> { text.get(range)?.parse().ok() };
    matches!(
        (digits(0..4), digits(5..7), digits(8..10)),
        (Some(_), Some(m), Some(d)) if (1..=12).contains(&m) && (1..=31).contains(&d)
    )
}

/// Whether a string is a bare file name in the assets folder.
fn is_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_ASSET_NAME_LEN
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && !name.chars().any(char::is_control)
}

/// Why a submitted definition was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefinitionError {
    /// The document is not valid JSON or does not match the shape.
    Invalid(String),
    /// The id is empty, too long, or not a slug.
    BadId(String),
    /// The id collides with a built-in achievement.
    ShadowsBuiltin(String),
    /// The name or description is empty or too long.
    BadText(String),
    /// The rule breaks a complexity limit.
    TooComplex(String),
    /// The id is already used by another user achievement.
    DuplicateId(String),
}

impl std::fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DefinitionError::Invalid(m) => write!(f, "invalid definition: {m}"),
            DefinitionError::BadId(m) => write!(f, "invalid id: {m}"),
            DefinitionError::ShadowsBuiltin(id) => {
                write!(
                    f,
                    "`{id}` is a built-in achievement and cannot be redefined"
                )
            }
            DefinitionError::BadText(m) => write!(f, "invalid text: {m}"),
            DefinitionError::TooComplex(m) => write!(f, "rule too complex: {m}"),
            DefinitionError::DuplicateId(id) => write!(f, "`{id}` is already defined"),
        }
    }
}

impl std::error::Error for DefinitionError {}

/// A submitted achievement definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AchievementDefinition {
    /// Stable id; slug-shaped.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Description shown on the card.
    pub description: String,
    /// The condition tree.
    pub rule: RuleExpr,
    /// Rarity, for styling, merge order and the default sound (spec 22).
    #[serde(default = "default_rarity")]
    pub rarity: Rarity,
    /// Hidden until unlocked (spec 13.5).
    #[serde(default)]
    pub hidden: bool,
    /// Whether it may fire more than once (spec 22).
    #[serde(default)]
    pub repeatable: bool,
    /// A sound from the assets folder played for this achievement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    /// An image from the assets folder shown for this achievement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Which events the rule counts.
    #[serde(default, skip_serializing_if = "RuleScope::is_unscoped")]
    pub scope: RuleScope,
}

/// A validated user achievement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAchievement {
    /// Stable id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Description.
    pub description: String,
    /// The condition tree.
    pub rule: RuleExpr,
    /// Rule version, incremented by the caller when a rule changes meaning.
    pub version: u32,
    /// Rarity.
    #[serde(default = "default_rarity")]
    pub rarity: Rarity,
    /// Hidden until unlocked.
    #[serde(default)]
    pub hidden: bool,
    /// Whether it may fire more than once.
    #[serde(default)]
    pub repeatable: bool,
    /// Asset file name of its sound, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    /// Asset file name of its image, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Which events it counts.
    #[serde(default, skip_serializing_if = "RuleScope::is_unscoped")]
    pub scope: RuleScope,
}

/// What one event means for one user rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judgement {
    /// Nothing to record.
    Nothing,
    /// A permanent achievement unlocked for the first time.
    Unlock,
    /// A repeatable achievement fired for this event.
    Trigger,
    /// The step budget ran out; spec 22 treats the rule as invalid, not as unmet.
    Exhausted,
}

/// Map the official statistics onto the metrics a user rule reads.
///
/// `active_days` is not part of the official snapshot (no built-in reads it); the
/// caller that has it fills it in.
pub fn user_statistics_from(statistics: &StatisticsSnapshot) -> UserStatistics {
    UserStatistics {
        commits: statistics.commit_count,
        pull_requests_merged: statistics.pull_request_merged_count,
        releases: statistics.release_count,
        streak_days: statistics.longest_streak_days,
        issues_opened: statistics.issue_opened_count,
        repositories_created: statistics.repository_created_count,
        stars_given: statistics.star_given_count,
        daily_commits: statistics.daily_commit_count,
        active_days: 0,
        repositories: statistics.repositories_with_commits,
    }
}

impl UserAchievement {
    /// Evaluate this achievement against the official statistics.
    ///
    /// Spec 22 lets a user rule read commits, merged pull requests, releases and the
    /// longest streak; nothing else. The mapping lives here rather than at the call
    /// site so a new metric cannot be silently fed a different number in the Engine
    /// than in the editor's preview.
    ///
    /// A rule that runs out of its step budget reports `exhausted`; spec 22 requires it
    /// to be treated as invalid and disabled, never as "not satisfied yet".
    pub fn evaluate(&self, statistics: &StatisticsSnapshot) -> crate::builder::Evaluation {
        self.evaluate_user(&user_statistics_from(statistics))
    }

    /// Evaluate against statistics already narrowed to this rule's scope.
    pub fn evaluate_user(&self, statistics: &UserStatistics) -> crate::builder::Evaluation {
        self.rule.evaluate(
            statistics,
            crate::builder::ComplexityLimits::default().max_steps,
        )
    }

    /// Decide what one event means for this rule, given its statistics just before
    /// and just after the event.
    ///
    /// # Why a repeatable rule looks at "before"
    ///
    /// "Fire on every event that satisfies the rule" would make "5 commits in a day"
    /// fire on the 5th, 6th and 7th commit of the same day. A repeatable rule fires
    /// when the event makes it TRUE: the 5th commit of each day, once. A permanent rule
    /// needs no such care -- it is skipped once unlocked (spec 13.1).
    pub fn judge(
        &self,
        before: &UserStatistics,
        after: &UserStatistics,
        already_unlocked: bool,
    ) -> Judgement {
        if !self.repeatable && already_unlocked {
            return Judgement::Nothing;
        }
        let now = self.evaluate_user(after);
        if now.exhausted {
            return Judgement::Exhausted;
        }
        if !now.satisfied {
            return Judgement::Nothing;
        }
        if !self.repeatable {
            return Judgement::Unlock;
        }
        let earlier = self.evaluate_user(before);
        if earlier.exhausted {
            return Judgement::Exhausted;
        }
        if earlier.satisfied {
            Judgement::Nothing
        } else {
            Judgement::Trigger
        }
    }
}

/// Which user achievements became satisfied for the first time.
///
/// Already-unlocked ids are skipped before evaluation, not filtered afterwards: spec
/// 22 (like spec 13.1 for built-ins) says an unlock is permanent, and an expensive
/// rule that has already fired should not cost its budget on every commit.
pub fn newly_satisfied(
    achievements: &[UserAchievement],
    statistics: &StatisticsSnapshot,
    existing_unlocks: &[String],
) -> Vec<String> {
    achievements
        .iter()
        .filter(|a| !a.repeatable)
        .filter(|a| !existing_unlocks.iter().any(|id| id == &a.id))
        .filter(|a| {
            let outcome = a.evaluate(statistics);
            if outcome.exhausted {
                // Visible rather than silent: the user is told the rule stopped working.
                eprintln!(
                    "user achievement {} exceeded its step budget and was skipped",
                    a.id
                );
            }
            outcome.satisfied && !outcome.exhausted
        })
        .map(|a| a.id.clone())
        .collect()
}

/// Whether an id is a slug: lowercase alphanumerics and dashes, starting with a letter.
fn is_slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Validate a submitted definition against the built-in catalogue and existing users.
///
/// `existing` is the set of user ids already stored. Passing it here (rather than
/// checking later) means a duplicate is refused before anything is written.
pub fn validate(
    definition: &AchievementDefinition,
    existing: &[String],
    limits: ComplexityLimits,
) -> Result<UserAchievement, DefinitionError> {
    if !is_slug(&definition.id) {
        return Err(DefinitionError::BadId(definition.id.clone()));
    }

    // A user rule must never shadow a built-in: those have fixed, versioned
    // semantics (spec 13.3) and redefining one would silently change an outcome the
    // user may already have unlocked.
    if crate::builtin_achievements()
        .iter()
        .chain(crate::builtin_repeatable_achievements().iter())
        .any(|a| a.achievement_id == definition.id)
    {
        return Err(DefinitionError::ShadowsBuiltin(definition.id.clone()));
    }

    if existing.iter().any(|id| id == &definition.id) {
        return Err(DefinitionError::DuplicateId(definition.id.clone()));
    }

    // The cap was declared but never applied; every commit judges every rule, so an
    // unbounded list is an unbounded cost per commit.
    if existing.len() >= MAX_USER_ACHIEVEMENTS {
        return Err(DefinitionError::Invalid(format!(
            "at most {MAX_USER_ACHIEVEMENTS} achievements of your own can exist at once"
        )));
    }

    let name = definition.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
        return Err(DefinitionError::BadText(format!(
            "name must be 1-{MAX_NAME_LEN} characters"
        )));
    }
    let description = definition.description.trim();
    if description.chars().count() > MAX_DESCRIPTION_LEN {
        return Err(DefinitionError::BadText(format!(
            "description must be at most {MAX_DESCRIPTION_LEN} characters"
        )));
    }

    definition
        .rule
        .validate(limits)
        .map_err(|e: RuleError| DefinitionError::TooComplex(e.to_string()))?;

    validate_presentation(definition)?;
    let scope = validate_scope(&definition.scope)?;

    Ok(UserAchievement {
        id: definition.id.clone(),
        name: name.to_string(),
        description: description.to_string(),
        rule: definition.rule.clone(),
        version: 1,
        rarity: definition.rarity,
        hidden: definition.hidden,
        repeatable: definition.repeatable,
        sound: definition.sound.clone(),
        image: definition.image.clone(),
        scope,
    })
}

/// Rarity, visibility, repetition and assets (spec 22).
fn validate_presentation(definition: &AchievementDefinition) -> Result<(), DefinitionError> {
    // A hidden achievement is revealed by its one unlock. A repeatable one has no
    // single unlock to reveal it, so the combination would stay "???" forever while
    // firing again and again.
    if definition.hidden && definition.repeatable {
        return Err(DefinitionError::Invalid(
            "a repeatable achievement cannot be hidden".to_string(),
        ));
    }
    for (label, asset) in [("sound", &definition.sound), ("image", &definition.image)] {
        if let Some(name) = asset {
            if !is_asset_name(name) {
                return Err(DefinitionError::BadText(format!(
                    "{label} must be the plain name of an imported file"
                )));
            }
        }
    }
    Ok(())
}

/// The time range and repositories (spec 22). Returns the scope as it is stored:
/// trimmed, deduplicated, with empty bounds dropped.
fn validate_scope(scope: &RuleScope) -> Result<RuleScope, DefinitionError> {
    let bound = |value: &Option<String>| -> Result<Option<String>, DefinitionError> {
        match value.as_deref().map(str::trim) {
            None | Some("") => Ok(None),
            Some(date) if is_date(date) => Ok(Some(date.to_string())),
            Some(date) => Err(DefinitionError::Invalid(format!(
                "`{date}` is not a YYYY-MM-DD date"
            ))),
        }
    };
    let from_date = bound(&scope.from_date)?;
    let to_date = bound(&scope.to_date)?;
    if let (Some(from), Some(to)) = (&from_date, &to_date) {
        if from > to {
            return Err(DefinitionError::Invalid(format!(
                "the range starts on {from}, after it ends on {to}"
            )));
        }
    }

    let mut repositories: Vec<String> = Vec::new();
    for repository in &scope.repositories {
        let repository = repository.trim();
        if repository.is_empty()
            || repository.chars().count() > 512
            || repository.chars().any(char::is_control)
        {
            return Err(DefinitionError::Invalid(
                "a repository in the scope is empty or malformed".to_string(),
            ));
        }
        if !repositories.iter().any(|r| r == repository) {
            repositories.push(repository.to_string());
        }
    }
    if repositories.len() > MAX_SCOPE_REPOSITORIES {
        return Err(DefinitionError::Invalid(format!(
            "a rule may name at most {MAX_SCOPE_REPOSITORIES} repositories"
        )));
    }

    Ok(RuleScope {
        repositories,
        from_date,
        to_date,
    })
}

/// Parse and validate a JSON definition in one step.
pub fn from_json(
    json: &str,
    existing: &[String],
    limits: ComplexityLimits,
) -> Result<UserAchievement, DefinitionError> {
    let definition: AchievementDefinition =
        serde_json::from_str(json).map_err(|e| DefinitionError::Invalid(e.to_string()))?;
    validate(&definition, existing, limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition(id: &str) -> AchievementDefinition {
        AchievementDefinition {
            id: id.to_string(),
            name: "My Achievement".to_string(),
            description: "Do the thing".to_string(),
            rule: RuleExpr::Condition(crate::builder::Condition {
                metric: crate::builder::UserMetric::Commits,
                at_least: 10,
            }),
            rarity: Rarity::Common,
            hidden: false,
            repeatable: false,
            sound: None,
            image: None,
            scope: RuleScope::default(),
        }
    }

    #[test]
    fn a_simple_definition_is_accepted() {
        let result = validate(
            &definition("do-ten-commits"),
            &[],
            ComplexityLimits::default(),
        );
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn a_user_rule_cannot_shadow_a_builtin() {
        // Spec 13.3: built-ins keep fixed semantics; redefining one would change an
        // outcome the user may already have unlocked.
        let result = validate(
            &definition("first_commit"),
            &[],
            ComplexityLimits::default(),
        );
        assert!(matches!(result, Err(DefinitionError::ShadowsBuiltin(_))));
    }

    #[test]
    fn a_user_rule_cannot_shadow_a_repeatable_builtin() {
        // The repeatable catalogue is also reserved: a user rule with the same id
        // would make the gallery show two different things under one name.
        let result = validate(
            &definition("commit_complete"),
            &[],
            ComplexityLimits::default(),
        );
        assert!(matches!(result, Err(DefinitionError::ShadowsBuiltin(_))));
    }

    #[test]
    fn an_empty_id_is_refused() {
        assert!(matches!(
            validate(&definition(""), &[], ComplexityLimits::default()),
            Err(DefinitionError::BadId(_))
        ));
    }

    #[test]
    fn an_id_is_a_slug_not_free_text() {
        for bad in [
            "Has Spaces",
            "UPPER",
            "-leading-dash",
            "1-starts-with-digit",
        ] {
            assert!(
                matches!(
                    validate(&definition(bad), &[], ComplexityLimits::default()),
                    Err(DefinitionError::BadId(_))
                ),
                "{bad} should be refused"
            );
        }
    }

    #[test]
    fn a_duplicate_user_id_is_refused() {
        let existing = vec!["do-ten-commits".to_string()];
        let result = validate(
            &definition("do-ten-commits"),
            &existing,
            ComplexityLimits::default(),
        );
        assert!(matches!(result, Err(DefinitionError::DuplicateId(_))));
    }

    #[test]
    fn an_empty_name_is_refused() {
        let mut d = definition("x");
        d.name = "   ".to_string();
        assert!(matches!(
            validate(&d, &[], ComplexityLimits::default()),
            Err(DefinitionError::BadText(_))
        ));
    }

    #[test]
    fn an_overlong_name_is_refused() {
        let mut d = definition("x");
        d.name = "a".repeat(MAX_NAME_LEN + 1);
        assert!(matches!(
            validate(&d, &[], ComplexityLimits::default()),
            Err(DefinitionError::BadText(_))
        ));
    }

    #[test]
    fn name_and_description_are_trimmed_not_rejected_for_padding() {
        let mut d = definition("x");
        d.name = "  Spaces  ".to_string();
        let user = validate(&d, &[], ComplexityLimits::default()).expect("valid");
        assert_eq!(user.name, "Spaces");
    }

    #[test]
    fn a_too_deep_rule_is_refused() {
        let mut rule = RuleExpr::Condition(crate::builder::Condition {
            metric: crate::builder::UserMetric::Commits,
            at_least: 1,
        });
        for _ in 0..12 {
            rule = RuleExpr::All {
                children: vec![rule],
            };
        }
        let mut d = definition("deep");
        d.rule = rule;
        assert!(matches!(
            validate(&d, &[], ComplexityLimits::default()),
            Err(DefinitionError::TooComplex(_))
        ));
    }

    #[test]
    fn json_round_trip_produces_the_same_definition() {
        let d = definition("json-rule");
        let json = serde_json::to_string(&d).expect("serialise");
        let back = from_json(&json, &[], ComplexityLimits::default()).expect("parse");
        assert_eq!(back.id, "json-rule");
    }

    #[test]
    fn malformed_json_is_reported_as_invalid() {
        assert!(matches!(
            from_json("not json", &[], ComplexityLimits::default()),
            Err(DefinitionError::Invalid(_))
        ));
    }

    #[test]
    fn a_json_rule_that_names_an_unknown_metric_is_refused() {
        let json = r#"{
            "id": "bad-metric",
            "name": "Bad",
            "description": "",
            "rule": { "op": "condition", "Condition": { "metric": "moon_phase", "at_least": 1 } }
        }"#;
        assert!(from_json(json, &[], ComplexityLimits::default()).is_err());
    }

    #[test]
    fn the_wire_shape_is_flat_for_a_condition() {
        // Pinned because the JSON shape is what a user types. Getting it wrong in
        // the docs or in a fixture is a silent trap.
        let d = definition("shape");
        let json = serde_json::to_string(&d).expect("serialise");
        println!("WIRE {json}");
        assert!(json.contains("\"op\""), "{json}");
    }

    #[test]
    fn a_user_rule_unlocks_when_its_statistic_is_reached() {
        let achievement = validate(&definition("ten-commits"), &[], ComplexityLimits::default())
            .expect("valid rule");
        let below = crate::StatisticsSnapshot {
            commit_count: 9,
            ..Default::default()
        };
        let reached = crate::StatisticsSnapshot {
            commit_count: 10,
            ..Default::default()
        };
        assert!(newly_satisfied(std::slice::from_ref(&achievement), &below, &[]).is_empty());
        assert_eq!(
            newly_satisfied(std::slice::from_ref(&achievement), &reached, &[]),
            vec!["ten-commits".to_string()]
        );
    }

    #[test]
    fn an_already_unlocked_user_rule_is_never_returned_again() {
        let achievement = validate(&definition("ten-commits"), &[], ComplexityLimits::default())
            .expect("valid rule");
        let reached = crate::StatisticsSnapshot {
            commit_count: 100,
            ..Default::default()
        };
        let already = vec!["ten-commits".to_string()];
        assert!(newly_satisfied(&[achievement], &reached, &already).is_empty());
    }

    #[test]
    fn every_metric_a_user_rule_can_read_reaches_its_statistic() {
        use crate::builder::{Condition, UserMetric};
        use RuleExpr::Condition as Leaf;
        let cases = [
            (
                UserMetric::Commits,
                &crate::StatisticsSnapshot {
                    commit_count: 5,
                    ..Default::default()
                },
            ),
            (
                UserMetric::PullRequestsMerged,
                &crate::StatisticsSnapshot {
                    pull_request_merged_count: 5,
                    ..Default::default()
                },
            ),
            (
                UserMetric::Releases,
                &crate::StatisticsSnapshot {
                    release_count: 5,
                    ..Default::default()
                },
            ),
            (
                UserMetric::StreakDays,
                &crate::StatisticsSnapshot {
                    longest_streak_days: 5,
                    ..Default::default()
                },
            ),
        ];
        for (metric, statistics) in cases {
            let achievement = UserAchievement {
                id: "metric-check".to_string(),
                name: "Metric".to_string(),
                description: String::new(),
                rule: Leaf(Condition {
                    metric,
                    at_least: 5,
                }),
                version: 1,
                rarity: Rarity::Common,
                hidden: false,
                repeatable: false,
                sound: None,
                image: None,
                scope: RuleScope::default(),
            };
            assert!(
                achievement.evaluate(statistics).satisfied,
                "{metric:?} did not reach its statistic"
            );
        }
    }

    #[test]
    fn a_document_written_before_rarity_existed_still_loads() {
        // Settings files already hold rules without the newer fields.
        let json = r#"{"id":"old","name":"Old","description":"","rule":{"op":"condition","metric":"commits","at_least":3},"version":1}"#;
        let user: UserAchievement = serde_json::from_str(json).expect("legacy shape");
        assert_eq!(user.rarity, Rarity::Common);
        assert!(!user.hidden && !user.repeatable);
        assert!(user.scope.is_unscoped());
    }

    #[test]
    fn a_hidden_repeatable_is_refused() {
        let mut d = definition("both");
        d.hidden = true;
        d.repeatable = true;
        assert!(matches!(
            validate(&d, &[], ComplexityLimits::default()),
            Err(DefinitionError::Invalid(_))
        ));
    }

    #[test]
    fn a_reversed_or_malformed_range_is_refused() {
        let mut d = definition("range");
        d.scope.from_date = Some("2026-12-31".to_string());
        d.scope.to_date = Some("2026-01-01".to_string());
        assert!(validate(&d, &[], ComplexityLimits::default()).is_err());
        d.scope.from_date = Some("2026-13-01".to_string());
        d.scope.to_date = None;
        assert!(validate(&d, &[], ComplexityLimits::default()).is_err());
    }

    #[test]
    fn an_asset_must_be_a_plain_file_name() {
        let mut d = definition("asset");
        d.sound = Some("../../secret.wav".to_string());
        assert!(matches!(
            validate(&d, &[], ComplexityLimits::default()),
            Err(DefinitionError::BadText(_))
        ));
        d.sound = Some("fanfare.wav".to_string());
        d.image = Some("badge.png".to_string());
        let user = validate(&d, &[], ComplexityLimits::default()).expect("valid");
        assert_eq!(user.sound.as_deref(), Some("fanfare.wav"));
    }

    #[test]
    fn the_scope_is_stored_trimmed_and_deduplicated() {
        let mut d = definition("scoped");
        d.scope = RuleScope {
            repositories: vec![" github:o/a ".to_string(), "github:o/a".to_string()],
            from_date: Some(" ".to_string()),
            to_date: Some("2026-12-31".to_string()),
        };
        let user = validate(&d, &[], ComplexityLimits::default()).expect("valid");
        assert_eq!(user.scope.repositories, vec!["github:o/a".to_string()]);
        assert_eq!(user.scope.from_date, None);
        assert!(user.scope.contains("github:o/a", "2026-12-31"));
        assert!(!user.scope.contains("github:o/a", "2027-01-01"));
        assert!(!user.scope.contains("github:o/b", "2026-06-01"));
    }

    fn user(
        repeatable: bool,
        metric: crate::builder::UserMetric,
        at_least: u32,
    ) -> UserAchievement {
        let mut d = definition("judged");
        d.repeatable = repeatable;
        d.rule = RuleExpr::Condition(crate::builder::Condition { metric, at_least });
        validate(&d, &[], ComplexityLimits::default()).expect("valid")
    }

    #[test]
    fn a_repeatable_fires_on_the_event_that_makes_it_true() {
        use crate::builder::UserMetric::DailyCommits;
        let rule = user(true, DailyCommits, 5);
        let day = |n| UserStatistics {
            daily_commits: n,
            ..Default::default()
        };
        assert_eq!(rule.judge(&day(3), &day(4), false), Judgement::Nothing);
        assert_eq!(rule.judge(&day(4), &day(5), false), Judgement::Trigger);
        assert_eq!(rule.judge(&day(5), &day(6), true), Judgement::Nothing);
        // A new day starts below the line again.
        assert_eq!(rule.judge(&day(4), &day(5), true), Judgement::Trigger);
    }

    #[test]
    fn a_permanent_rule_unlocks_once() {
        use crate::builder::UserMetric::Commits;
        let rule = user(false, Commits, 2);
        let n = |c| UserStatistics {
            commits: c,
            ..Default::default()
        };
        assert_eq!(rule.judge(&n(1), &n(2), false), Judgement::Unlock);
        assert_eq!(rule.judge(&n(2), &n(3), true), Judgement::Nothing);
    }

    #[test]
    fn newly_satisfied_leaves_repeatables_to_their_own_path() {
        use crate::builder::UserMetric::Commits;
        let rule = user(true, Commits, 1);
        let s = crate::StatisticsSnapshot {
            commit_count: 3,
            ..Default::default()
        };
        assert!(newly_satisfied(&[rule], &s, &[]).is_empty());
    }

    #[test]
    fn the_number_of_user_achievements_is_capped() {
        let existing: Vec<String> = (0..MAX_USER_ACHIEVEMENTS)
            .map(|i| format!("r{i}"))
            .collect();
        assert!(matches!(
            validate(
                &definition("one-more"),
                &existing,
                ComplexityLimits::default()
            ),
            Err(DefinitionError::Invalid(_))
        ));
        assert!(validate(
            &definition("one-more"),
            &existing[1..],
            ComplexityLimits::default()
        )
        .is_ok());
    }
}
