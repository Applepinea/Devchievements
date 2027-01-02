//! Installed hooks, run by a real `git commit`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use devchievements_git_hooks::hooks::{
    install, uninstall, HookSite, HooksScope, InstallOutcome, MANAGED_HOOKS,
};

struct Repo {
    root: PathBuf,
    dir: PathBuf,
}

impl Repo {
    /// The folder name has everything a shell could trip over.
    fn new(name: &str) -> Repo {
        let root = std::env::temp_dir().join(format!("devch-rg-{name}-{}", std::process::id()));
        fs::remove_dir_all(&root).ok();
        let dir = root.join("it's a $HOME `repo` 仓库");
        fs::create_dir_all(&dir).unwrap();
        let repo = Repo { root, dir };
        repo.git(&["init", "-q"]);
        // Logs which hook ran and what arrived on stdin for post-rewrite.
        script(
            &repo.helper(),
            "#!/bin/sh\necho \"helper $2\" >> \"$LOG\"\n[ \"$2\" = post-rewrite ] && sed 's/^/helper-in /' >> \"$LOG\"\nexit 0\n",
        );
        repo
    }
    fn helper(&self) -> PathBuf {
        self.dir.join(".git/devch-helper")
    }
    fn git_in(&self, dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(["-c", "protocol.file.allow=always"])
            .args(args)
            .current_dir(dir)
            .env("LOG", self.root.join("log"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }
    fn git(&self, args: &[&str]) {
        self.git_in(&self.dir, args);
    }
    fn commit(&self) {
        self.git(&["commit", "-q", "--allow-empty", "-m", "x"]);
    }
    /// Lines logged since the last call.
    fn log(&self) -> Vec<String> {
        let path = self.root.join("log");
        let text = fs::read_to_string(&path).unwrap_or_default();
        fs::remove_file(path).ok();
        text.lines().map(str::to_string).collect()
    }
    fn install_all(&self, site: &HookSite) -> Vec<InstallOutcome> {
        MANAGED_HOOKS
            .iter()
            .map(|name| install(site, name, &self.helper()).unwrap())
            .collect()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).ok();
    }
}

fn script(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_users_hook_still_runs_and_keeps_its_name() {
    let repo = Repo::new("chain");
    let hook = repo.dir.join(".git/hooks/post-commit");
    script(
        &hook,
        "#!/bin/sh\necho \"user $(basename \"$0\")\" >> \"$LOG\"\nexit 3\n",
    );
    let site = HookSite::for_repository(&repo.dir).unwrap();
    assert_eq!(site.scope, HooksScope::Repository);
    repo.install_all(&site);
    repo.commit();
    assert_eq!(repo.log(), ["helper post-commit", "user post-commit"]);

    for name in MANAGED_HOOKS {
        uninstall(&site, name).unwrap();
    }
    repo.commit();
    assert_eq!(repo.log(), ["user post-commit"]);
}

#[test]
fn a_disabled_user_hook_stays_disabled() {
    let repo = Repo::new("disabled");
    let hook = repo.dir.join(".git/hooks/post-commit");
    script(&hook, "#!/bin/sh\necho user >> \"$LOG\"\n");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o644)).unwrap();
    repo.install_all(&HookSite::for_repository(&repo.dir).unwrap());
    repo.commit();
    assert_eq!(repo.log(), ["helper post-commit"]);
}

#[test]
fn both_post_rewrite_hooks_receive_the_pairs() {
    let repo = Repo::new("rewrite");
    for (name, interpreter) in [
        ("sourced", "#!/bin/sh"),
        ("executed", "#!/usr/bin/env bash"),
    ] {
        let hook = repo.dir.join(".git/hooks/post-rewrite");
        fs::remove_file(&hook).ok();
        script(
            &hook,
            &format!("{interpreter}\nsed 's/^/user-in /' >> \"$LOG\"\n"),
        );
        repo.commit();
        repo.install_all(&HookSite::for_repository(&repo.dir).unwrap());
        repo.log();
        repo.git(&["commit", "-q", "--amend", "--allow-empty", "-m", name]);
        let log = repo.log();
        let pairs = |who: &str| -> Vec<String> {
            log.iter()
                .filter_map(|l| l.strip_prefix(who).map(str::to_string))
                .collect()
        };
        assert_eq!(pairs("helper-in ").len(), 1, "{name}: {log:?}");
        assert_eq!(pairs("helper-in "), pairs("user-in "), "{name}");
    }
}

#[test]
fn husky_keeps_working_and_is_not_a_shared_folder() {
    let repo = Repo::new("husky");
    let husky = repo.dir.join(".husky");
    // The layout Husky 9 generates.
    script(
        &husky.join("_/h"),
        "#!/usr/bin/env sh\nn=$(basename \"$0\")\ns=$(dirname \"$(dirname \"$0\")\")/$n\n[ ! -f \"$s\" ] && exit 0\nsh -e \"$s\" \"$@\"\nexit $?\n",
    );
    for name in MANAGED_HOOKS {
        script(
            &husky.join("_").join(name),
            "#!/usr/bin/env sh\n. \"$(dirname \"$0\")/h\"",
        );
    }
    fs::write(husky.join("_/.gitignore"), "*").unwrap();
    fs::write(husky.join("post-commit"), "echo husky >> \"$LOG\"\n").unwrap();
    repo.git(&["config", "core.hooksPath", ".husky/_"]);

    // From a subfolder, as a user might pick it.
    let site = HookSite::for_repository(&husky).unwrap();
    assert_eq!(site.scope, HooksScope::IgnoredFolder);
    repo.install_all(&site);
    repo.commit();
    assert_eq!(repo.log(), ["helper post-commit", "husky"]);
}

#[test]
fn committed_and_outside_hook_folders_are_reported_as_shared() {
    let repo = Repo::new("shared");
    fs::create_dir_all(repo.dir.join("githooks")).unwrap();
    for path in ["githooks", repo.root.join("global").to_str().unwrap()] {
        repo.git(&["config", "core.hooksPath", path]);
        let site = HookSite::for_repository(&repo.dir).unwrap();
        assert_eq!(site.scope, HooksScope::Shared, "{path}");
    }
}

#[test]
fn worktrees_and_submodules_are_supported() {
    let repo = Repo::new("worktree");
    repo.commit();
    let linked = repo.root.join("linked");
    repo.git(&["worktree", "add", "-q", linked.to_str().unwrap()]);
    repo.install_all(&HookSite::for_repository(&linked).unwrap());
    repo.git_in(&linked, &["commit", "-q", "--allow-empty", "-m", "x"]);
    assert_eq!(repo.log(), ["helper post-commit"]);

    let outer = Repo::new("outer");
    outer.git(&["submodule", "add", "-q", repo.dir.to_str().unwrap(), "sub"]);
    let sub = outer.dir.join("sub");
    outer.install_all(&HookSite::for_repository(&sub).unwrap());
    outer.git_in(&sub, &["commit", "-q", "--allow-empty", "-m", "x"]);
    assert_eq!(outer.log(), ["helper post-commit"]);
}

#[test]
fn a_folder_without_a_repository_is_an_error() {
    assert!(HookSite::for_repository(Path::new("/")).is_err());
}
