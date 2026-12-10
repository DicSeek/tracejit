use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::reader::sha256;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitState {
    pub is_git_worktree: bool,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub dirty: Option<bool>,
    pub tracked_change_digest: Option<String>,
    pub diagnostic: Option<String>,
}

pub fn inspect(root: &Path) -> Result<GitState, String> {
    let repository = match gix::discover(root) {
        Ok(repository) => repository,
        Err(_) => {
            return Ok(GitState {
                is_git_worktree: false,
                head: None,
                branch: None,
                dirty: None,
                tracked_change_digest: None,
                diagnostic: Some("No containing Git worktree was found.".into()),
            });
        }
    };
    verify_workdir(root, &repository)?;
    let head = repository
        .head()
        .map_err(|error| format!("Unable to read Git HEAD: {error}"))?;
    let branch = head.referent_name().map(|name| name.shorten().to_string());
    let head_id = match repository.head_id() {
        Ok(id) => Some(id.to_string()),
        Err(error) => {
            let unborn =
                std::fs::read_to_string(repository.path().join("HEAD")).is_ok_and(|contents| {
                    contents.trim()
                        == format!(
                            "ref: {}",
                            head.referent_name()
                                .map(|name| name.as_bstr().to_string())
                                .unwrap_or_default()
                        )
                });
            if unborn {
                None
            } else {
                return Err(format!("Unable to resolve Git HEAD: {error}"));
            }
        }
    };
    let changes = worktree_changes(&repository)?;
    let dirty = !changes.is_empty();
    let mut status_paths = Vec::new();
    let mut tracked_paths = Vec::new();
    for item in changes {
        let path = match item {
            gix::status::Item::IndexWorktree(gix::status::index_worktree::Item::Modification {
                rela_path,
                ..
            }) => format!("modified:{}", rela_path),
            gix::status::Item::IndexWorktree(
                gix::status::index_worktree::Item::DirectoryContents { entry, .. },
            ) => format!("untracked:{}:{:?}", entry.rela_path, entry.status),
            gix::status::Item::IndexWorktree(gix::status::index_worktree::Item::Rewrite {
                dirwalk_entry,
                ..
            }) => format!("rewrite:{}", dirwalk_entry.rela_path),
            gix::status::Item::TreeIndex(change) => format!("index:{change:?}"),
        };
        if !path.starts_with("untracked:") {
            tracked_paths.push(path.clone());
        }
        status_paths.push(path);
    }
    status_paths.sort();
    tracked_paths.sort();
    let tracked_change_digest = Some(sha256(
        format!(
            "{}:{}",
            head_id.as_deref().unwrap_or("unborn"),
            tracked_paths.join("\n")
        )
        .as_bytes(),
    ));
    Ok(GitState {
        is_git_worktree: true,
        head: head_id,
        branch,
        dirty: Some(dirty),
        tracked_change_digest,
        diagnostic: None,
    })
}

/// Check the root Git worktree for changes using isolated, read-only status.
pub fn clean_worktree(root: &Path) -> Result<bool, String> {
    // Git status can run configured clean filters, including within submodules.
    let repository = gix::open_opts(root, gix::open::Options::isolated())
        .map_err(|error| format!("Unable to open Git worktree: {error}"))?;
    verify_workdir(root, &repository)?;
    let config = repository.config_snapshot();
    if config.plumbing().sections_by_name("filter").is_some() {
        return Err(
            "Git worktree status with repository-configured filters is unsupported.".into(),
        );
    }
    if repository
        .submodules()
        .map_err(|error| format!("Unable to inspect Git submodules: {error}"))?
        .is_some_and(|mut submodules| submodules.next().is_some())
    {
        return Err("Git worktree status with submodules is unsupported.".into());
    }
    Ok(worktree_changes(&repository)?.is_empty())
}

fn verify_workdir(root: &Path, repository: &gix::Repository) -> Result<(), String> {
    let canonical_root = std::fs::canonicalize(root).ok();
    let canonical_workdir = repository
        .workdir()
        .and_then(|dir| std::fs::canonicalize(dir).ok());
    if canonical_workdir.is_none() || canonical_workdir != canonical_root {
        return Err("The workspace root must be the root of its Git worktree; discovered a parent or nested Git repository.".into());
    }
    Ok(())
}

fn worktree_changes(repository: &gix::Repository) -> Result<Vec<gix::status::Item>, String> {
    repository
        .status(gix::progress::Discard)
        .map_err(|error| format!("Unable to configure Git status: {error}"))?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .into_iter(Vec::new())
        .map_err(|error| format!("Unable to inspect Git worktree: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("Unable to read Git worktree status: {error}"))
}

pub fn summary(state: &GitState) -> Value {
    json!({
        "is_git_worktree": state.is_git_worktree,
        "head": state.head,
        "branch": state.branch,
        "dirty": state.dirty,
        "tracked_change_digest": state.tracked_change_digest,
        "diagnostic": state.diagnostic,
    })
}
