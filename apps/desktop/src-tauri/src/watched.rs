//! Repositories the user installed the hooks in, and the commands to manage them.

use std::path::Path;

use devchievements_git_hooks::hooks::{
    self, HookSite, HooksScope, UninstallOutcome, MANAGED_HOOKS,
};
use serde::Serialize;

use crate::{default_data_dir, settings::Settings, settings_path};

/// What `install_hooks` did, or what it needs to know first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "status")]
pub enum InstallResult {
    /// Every hook is in place.
    Installed {
        /// The hook names.
        hooks: Vec<String>,
    },
    /// Nothing was written: other people or repositories run what is in this folder
    /// (spec 9.4), so the user decides.
    NeedsConfirmation {
        /// The hooks folder Git uses.
        folder: String,
    },
}

/// Whether the hooks of a repository are still in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum HookState {
    /// All of them.
    Installed,
    /// At least one is gone or was replaced, so some commits are not recorded.
    Incomplete,
    /// The folder is no longer a repository.
    Missing,
}

/// One row of the watched list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchedRepository {
    /// Folder as the user entered it.
    pub path: String,
    /// What was found there.
    pub state: HookState,
}

fn install_into(repo: &Path, helper: &Path, allow_shared: bool) -> Result<InstallResult, String> {
    let site = HookSite::for_repository(repo).map_err(|e| e.to_string())?;
    if site.scope == HooksScope::Shared && !allow_shared {
        return Ok(InstallResult::NeedsConfirmation {
            folder: site.hooks_dir.display().to_string(),
        });
    }
    for name in MANAGED_HOOKS {
        hooks::install(&site, name, helper).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(InstallResult::Installed {
        hooks: MANAGED_HOOKS.iter().map(|name| name.to_string()).collect(),
    })
}

fn state_of(repo: &Path) -> HookState {
    match HookSite::for_repository(repo) {
        Err(_) => HookState::Missing,
        Ok(site) if MANAGED_HOOKS.iter().all(|name| site.is_installed(name)) => {
            HookState::Installed
        }
        Ok(_) => HookState::Incomplete,
    }
}

/// Remove the hooks; returns the ones left because the user edited them.
fn remove_from(repo: &Path) -> Result<Vec<String>, String> {
    let site = HookSite::for_repository(repo).map_err(|e| e.to_string())?;
    let mut left = Vec::new();
    for name in MANAGED_HOOKS {
        let outcome = hooks::uninstall(&site, name).map_err(|e| format!("{name}: {e}"))?;
        if let UninstallOutcome::LeftModified { path } = outcome {
            left.push(path.display().to_string());
        }
    }
    Ok(left)
}

/// Install the managed hooks into one repository.
#[tauri::command(async)]
pub fn install_hooks(
    repo_path: String,
    allow_shared: Option<bool>,
) -> Result<InstallResult, String> {
    let repo_path = repo_path.trim().to_string();
    let data_dir = default_data_dir();
    // The helper refuses to create the data directory (spec 34.1), so it has to exist
    // before any commit can happen.
    std::fs::create_dir_all(data_dir.join("spool")).map_err(|e| e.to_string())?;
    // The hook runs from git, not from this app. A helper inside an installed
    // package cannot be executed that way (measured: access denied under
    // WindowsApps), so hooks always point at the copy in the data directory.
    let helper = crate::local_helper::ensure(&data_dir)?;

    let result = install_into(
        Path::new(&repo_path),
        &helper,
        allow_shared.unwrap_or(false),
    )?;
    if matches!(result, InstallResult::Installed { .. }) {
        let mut stored = Settings::edit(&settings_path())?;
        if !stored.watched_repositories.contains(&repo_path) {
            stored.watched_repositories.push(repo_path);
            stored.commit()?;
        }
    }
    Ok(result)
}

/// The repositories hooks were installed in, with what is there now.
#[tauri::command(async)]
pub fn watched_repositories() -> Vec<WatchedRepository> {
    Settings::load(&settings_path())
        .watched_repositories
        .into_iter()
        .map(|path| WatchedRepository {
            state: state_of(Path::new(&path)),
            path,
        })
        .collect()
}

/// Remove the hooks from one repository and stop listing it.
///
/// Recorded activity stays. A folder that is gone is only dropped from the list.
#[tauri::command(async)]
pub fn uninstall_hooks(repo_path: String) -> Result<Vec<String>, String> {
    let repo = Path::new(&repo_path);
    let left = if state_of(repo) == HookState::Missing {
        Vec::new()
    } else {
        remove_from(repo)?
    };
    if left.is_empty() {
        let mut stored = Settings::edit(&settings_path())?;
        stored
            .watched_repositories
            .retain(|path| path != &repo_path);
        stored.commit()?;
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .expect("git");
        assert!(status.success());
    }

    #[test]
    fn a_shared_folder_is_only_written_to_after_confirmation() {
        let dir = std::env::temp_dir().join(format!("devch-watched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "core.hooksPath", "hooks"]);
        let helper = dir.join("helper");

        let asked = install_into(&dir, &helper, false).expect("asks");
        assert!(matches!(asked, InstallResult::NeedsConfirmation { .. }));
        assert!(!dir.join("hooks").exists());
        assert_eq!(state_of(&dir), HookState::Incomplete);

        install_into(&dir, &helper, true).expect("installs");
        assert_eq!(state_of(&dir), HookState::Installed);

        std::fs::write(dir.join("hooks/post-merge"), "#!/bin/sh\n").expect("replaced");
        assert_eq!(state_of(&dir), HookState::Incomplete);
        assert_eq!(remove_from(&dir).expect("removes"), Vec::<String>::new());
        assert!(dir.join("hooks/post-merge").exists());
        assert!(!dir.join("hooks/post-commit").exists());

        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(state_of(&dir), HookState::Missing);
    }
}
