//! What is counted after real Git commands, through the real hooks, helper and database.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use devchievements_companion_core::{Companion, CompanionConfig};
use devchievements_core::daily_rank::DailyRankThresholds;
use devchievements_events::{EmailOrigin, Identity};
use devchievements_git_hooks::gitread::Repository;
use devchievements_git_hooks::hooks::{install, HookSite, MANAGED_HOOKS};
use devchievements_storage::history_scan::{import_repository, ImportOptions};
use devchievements_storage::{ingest, repositories};

struct World {
    root: PathBuf,
    repo: PathBuf,
    pool: sqlx::SqlitePool,
}

impl World {
    async fn new(name: &str) -> World {
        let root = std::env::temp_dir().join(format!("devch-count-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let repo = root.join("Repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(root.join("devchievements")).unwrap();
        let pool = devchievements_storage::open(&root.join("companion.db"))
            .await
            .unwrap();
        ingest::migrate(&pool).await.unwrap();
        let world = World { root, repo, pool };
        world.git(&["init", "-q", "-b", "main"]);
        world
    }

    fn hooked(self) -> World {
        let site = HookSite::for_repository(&self.repo).unwrap();
        let helper = Path::new(env!("CARGO_BIN_EXE_devch-helper"));
        for name in MANAGED_HOOKS {
            install(&site, name, helper).unwrap();
        }
        self
    }

    fn try_git(&self, args: &[&str], editor: &str) -> bool {
        Command::new("git")
            .args(["-c", "user.name=Me", "-c", "user.email=me@example.com"])
            .args(["-c", "core.autocrlf=false", "-c", "core.editor=true"])
            .args(args)
            .current_dir(&self.repo)
            .env("LOCALAPPDATA", &self.root)
            .env("GIT_SEQUENCE_EDITOR", editor)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.root)
            .output()
            .unwrap()
            .status
            .success()
    }

    fn git(&self, args: &[&str]) {
        assert!(self.try_git(args, "true"), "{args:?}");
    }

    /// A commit changing one file of its own, unless told which.
    fn commit(&self, name: &str) {
        self.write(name, name);
        self.git(&["commit", "-q", "-m", name]);
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.repo.join(file), text).unwrap();
        self.git(&["add", "."]);
    }

    fn companion(&self) -> Companion {
        Companion::new(
            self.pool.clone(),
            CompanionConfig::new(self.root.join("devchievements/spool"), "UTC"),
        )
    }

    /// Process what the hooks wrote and return the number of counted commits.
    async fn counted(&self) -> u32 {
        let report = self.companion().drain_once(&me()).await.unwrap();
        assert_eq!(report.failed, 0);
        self.total().await
    }

    async fn total(&self) -> u32 {
        let live = devchievements_storage::projections::global_commit_total(&self.pool)
            .await
            .unwrap();
        // A rebuild must not change what live counting arrived at.
        devchievements_storage::projections::rebuild_from_events(
            &self.pool,
            0,
            &DailyRankThresholds::official(),
        )
        .await
        .unwrap();
        let rebuilt = devchievements_storage::projections::global_commit_total(&self.pool)
            .await
            .unwrap();
        assert_eq!(live, rebuilt, "live counting and a rebuild disagree");
        live
    }

    async fn import(&self) -> u32 {
        let repo = Repository::discover(&self.repo).unwrap();
        let id = repositories::resolve(
            &self.pool,
            repo.remote_url().as_deref(),
            &repo.location(),
            0,
            &DailyRankThresholds::official(),
        )
        .await
        .unwrap();
        let clock = Clock;
        let tz = devchievements_core::BundledTimezoneProvider::new();
        let mut ids = Ids;
        let ctx = devchievements_core::InjectedContext {
            clock: &clock,
            timezone: &tz,
            ids: &mut ids,
            config: &Config,
        };
        import_repository(
            &self.pool,
            &id,
            &self.repo,
            &me(),
            &ImportOptions::default(),
            &AtomicBool::new(false),
            &ctx,
        )
        .await
        .unwrap();
        self.total().await
    }

    async fn repositories(&self) -> Vec<String> {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT DISTINCT canonical_repository_id FROM events ORDER BY 1")
                .fetch_all(&self.pool)
                .await
                .unwrap();
        rows.into_iter().map(|(id,)| id).collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).ok();
    }
}

fn me() -> Identity {
    let mut identity = Identity::default();
    identity.add_email("me@example.com", EmailOrigin::UserConfigured);
    identity
}

#[derive(Debug)]
struct Clock;
impl devchievements_core::ClockProvider for Clock {
    fn now_unix_millis(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }
}
#[derive(Debug)]
struct Ids;
impl devchievements_core::IdGenerator for Ids {
    fn next_id(&mut self) -> String {
        "unused".to_string()
    }
}
#[derive(Debug)]
struct Config;
impl devchievements_core::ConfigurationProvider for Config {
    fn config_version(&self) -> u64 {
        1
    }
    fn daily_rank_thresholds(&self) -> DailyRankThresholds {
        DailyRankThresholds::official()
    }
}

#[tokio::test]
async fn amending_does_not_count_again_even_after_an_import() {
    let world = World::new("amend").await.hooked();
    world.commit("a");
    for n in 0..5 {
        world.git(&["commit", "-q", "--amend", "-m", &format!("a{n}")]);
    }
    // Together, as after the app was closed, and then one at a time.
    assert_eq!(world.counted().await, 1);
    world.git(&["commit", "-q", "--amend", "-m", "again"]);
    assert_eq!(world.counted().await, 1);
    assert_eq!(world.import().await, 1);
}

#[tokio::test]
async fn rebased_commits_are_counted_once_whatever_the_rebase_did() {
    for (name, todo) in [
        ("pick", "true"),
        ("reword", "sed -i 2s/pick/reword/"),
        ("squash", "sed -i 2s/pick/squash/"),
        ("drop", "sed -i 2s/pick/drop/"),
    ] {
        let world = World::new(&format!("rebase-{name}")).await.hooked();
        world.commit("base");
        world.git(&["checkout", "-q", "-b", "topic"]);
        world.commit("t1");
        world.commit("t2");
        world.commit("t3");
        world.git(&["checkout", "-q", "main"]);
        world.commit("m1");
        world.git(&["checkout", "-q", "topic"]);
        assert_eq!(world.counted().await, 5);
        assert!(world.try_git(&["rebase", "-i", "main"], todo), "{name}");
        assert_eq!(world.counted().await, 5, "{name}");
        assert_eq!(world.import().await, 5, "{name}, then import");
    }
}

#[tokio::test]
async fn a_rebase_with_a_conflict_and_a_new_commit_counts_only_the_new_one() {
    for by_hand in [false, true] {
        let world = World::new(&format!("conflict-{by_hand}")).await.hooked();
        world.commit("base");
        world.git(&["checkout", "-q", "-b", "topic"]);
        world.write("same", "topic");
        world.git(&["commit", "-q", "-m", "topic"]);
        world.git(&["checkout", "-q", "main"]);
        world.write("same", "main");
        world.git(&["commit", "-q", "-m", "main"]);
        world.git(&["checkout", "-q", "topic"]);
        assert_eq!(world.counted().await, 3);

        assert!(!world.try_git(&["rebase", "main"], "true"), "must conflict");
        world.write("same", "both");
        if by_hand {
            world.git(&["commit", "-q", "-m", "resolved"]);
        }
        world.git(&["rebase", "--continue"]);
        assert_eq!(world.counted().await, 3, "by hand: {by_hand}");

        world.commit("after");
        assert_eq!(world.counted().await, 4);
        assert_eq!(world.import().await, 4);
    }
}

#[tokio::test]
async fn records_give_the_same_total_in_any_order() {
    let world = World::new("order").await.hooked();
    world.commit("a");
    world.git(&["commit", "-q", "--amend", "-m", "a2"]);
    world.git(&["commit", "-q", "--amend", "-m", "a3"]);
    world.commit("b");

    let spool = world.root.join("devchievements/spool");
    let files: Vec<PathBuf> = std::fs::read_dir(&spool)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(files.len(), 6);
    let held = world.root.join("held");
    std::fs::create_dir_all(&held).unwrap();
    for file in &files {
        std::fs::rename(file, held.join(file.file_name().unwrap())).unwrap();
    }
    // A fixed shuffle per round, one record at a time.
    for round in 1..=12usize {
        let fresh = World::new(&format!("order-{round}")).await;
        let target = fresh.root.join("devchievements/spool");
        std::fs::create_dir_all(&target).unwrap();
        let mut left = files.clone();
        while !left.is_empty() {
            let file = left.remove((round * 7 + left.len() * round) % left.len());
            let name = file.file_name().unwrap();
            std::fs::copy(held.join(name), target.join(name)).unwrap();
            fresh.counted().await;
        }
        assert_eq!(fresh.total().await, 2, "round {round}");
    }
}

#[tokio::test]
async fn merges_and_empty_commits_do_not_count_and_imports_agree() {
    let world = World::new("merge").await.hooked();
    world.commit("base");
    world.git(&["commit", "-q", "--allow-empty", "-m", "empty"]);
    world.git(&["checkout", "-q", "-b", "side"]);
    world.write("same", "side");
    world.git(&["commit", "-q", "-m", "side"]);
    world.git(&["checkout", "-q", "main"]);
    world.write("same", "main");
    world.git(&["commit", "-q", "-m", "main"]);
    // A conflict merge is finished with an ordinary `git commit`.
    assert!(!world.try_git(&["merge", "side"], "true"));
    world.write("same", "both");
    world.git(&["commit", "-q", "--no-edit"]);
    world.git(&["checkout", "-q", "-b", "other", "side"]);
    world.commit("o");
    world.git(&["checkout", "-q", "main"]);
    world.git(&["merge", "-q", "--no-ff", "other"]);
    assert_eq!(world.counted().await, 4);
    assert_eq!(world.import().await, 4);
}

#[tokio::test]
async fn a_rebase_undone_and_done_again_counts_once() {
    let world = World::new("redo").await.hooked();
    world.commit("base");
    world.git(&["checkout", "-q", "-b", "topic"]);
    world.commit("t1");
    world.commit("t2");
    world.git(&["checkout", "-q", "main"]);
    world.commit("m1");
    world.git(&["checkout", "-q", "topic"]);
    world.git(&["rebase", "-q", "main"]);
    world.git(&["reset", "-q", "--hard", "ORIG_HEAD"]);
    world.git(&["checkout", "-q", "main"]);
    world.commit("m2");
    world.git(&["checkout", "-q", "topic"]);
    world.git(&["rebase", "-q", "main"]);
    assert_eq!(world.counted().await, 5);
    assert_eq!(world.import().await, 5);
}

#[tokio::test]
async fn cherry_picks_and_reverts_count() {
    let world = World::new("pick").await.hooked();
    world.commit("base");
    world.git(&["checkout", "-q", "-b", "side"]);
    world.commit("s");
    world.git(&["checkout", "-q", "main"]);
    world.commit("m");
    world.git(&["cherry-pick", "side"]);
    world.git(&["revert", "--no-edit", "HEAD"]);
    assert_eq!(world.counted().await, 5);
}

#[tokio::test]
async fn pulling_a_commit_by_fast_forward_leaves_it_for_the_import() {
    let world = World::new("forward").await.hooked();
    world.commit("base");
    world.git(&["checkout", "-q", "-b", "side"]);
    world.commit("s");
    assert_eq!(world.counted().await, 2);

    // The same merge on a machine that never saw the commit.
    let other = World::new("forward-other").await;
    let origin = world.repo.to_str().unwrap();
    other.git(&["fetch", "-q", origin, "main", "side"]);
    other.git(&["reset", "-q", "--hard", "FETCH_HEAD"]);
    let other = other.hooked();
    other.git(&["fetch", "-q", origin, "side"]);
    other.git(&["merge", "-q", "FETCH_HEAD"]);
    assert_eq!(other.counted().await, 0);
    assert_eq!(other.import().await, 2);
}

#[tokio::test]
async fn amending_a_commit_older_than_the_hook_counts_it_on_its_own_day() {
    let world = World::new("older").await;
    world.write("a", "a");
    world.git(&["commit", "-q", "-m", "a", "--date=2020-05-06T12:00:00Z"]);
    let world = world.hooked();
    world.git(&["commit", "-q", "--amend", "-m", "a2"]);
    assert_eq!(world.counted().await, 1);
    let day: (String,) = sqlx::query_as("SELECT local_date FROM events")
        .fetch_one(&world.pool)
        .await
        .unwrap();
    assert_eq!(day.0, "2020-05-06");
    let shown: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM outbox")
        .fetch_one(&world.pool)
        .await
        .unwrap();
    assert_eq!(shown.0, 0);
    assert_eq!(world.import().await, 1);
}

#[tokio::test]
async fn a_remote_added_later_does_not_split_the_repository() {
    let world = World::new("remote").await.hooked();
    world.commit("a");
    world.commit("b");
    assert_eq!(world.counted().await, 2);
    assert_eq!(world.import().await, 2, "import uses the same id");
    assert_eq!(world.repositories().await.len(), 1);

    // Also rows an older build wrote: the hook and the import each in their own way.
    let repo = world.repo.to_string_lossy().to_string();
    for (sha, id) in [("1", format!("{repo}/.git")), ("2", repo)] {
        sqlx::query(
            "INSERT INTO events SELECT 'old-' || ?1, event_type, source, source_confidence,
                'local:' || ?2, external_id, substr(?1 || commit_sha, 1, 40), occurred_at,
                observed_at, received_at, local_date, timezone, date_policy, payload,
                schema_version, ingest_batch FROM events LIMIT 1",
        )
        .bind(sha)
        .bind(id)
        .execute(&world.pool)
        .await
        .unwrap();
    }
    assert_eq!(world.total_after_rebuild().await, 4);

    world.git(&[
        "remote",
        "add",
        "origin",
        "https://me:s3cret@github.com/Me/Demo.git",
    ]);
    world.commit("c");
    assert_eq!(world.counted().await, 5);
    assert_eq!(world.repositories().await, ["github:me/demo"]);
    assert_eq!(world.import().await, 5);

    let mut stored = Vec::new();
    for file in ["companion.db", "companion.db-wal"] {
        stored.extend(std::fs::read(world.root.join(file)).unwrap_or_default());
    }
    for entry in walk(&world.root.join("devchievements")) {
        stored.extend(std::fs::read(entry).unwrap());
    }
    assert!(!stored.windows(6).any(|w| w == b"s3cret"), "token stored");
}

impl World {
    async fn total_after_rebuild(&self) -> u32 {
        devchievements_storage::projections::rebuild_from_events(
            &self.pool,
            0,
            &DailyRankThresholds::official(),
        )
        .await
        .unwrap();
        self.total().await
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .flat_map(|path| {
            if path.is_dir() {
                walk(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}
