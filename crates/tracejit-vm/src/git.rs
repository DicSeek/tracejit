use std::fs::{self, Metadata};
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};

use gix::index::{
    State, decode,
    entry::{Flags, Mode, Stage},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::reader::sha256;

const MAX_INDEX_BYTES: usize = 16 * 1024 * 1024;
const MAX_INDEX_ALLOCATION_BYTES: usize = 32 * 1024 * 1024;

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

/// Read the supplied root's index. No `.git` at the root means an exported workspace.
pub(crate) fn worktree_index(root: &Path) -> Result<Option<State>, String> {
    let dot_git = root.join(".git");
    let metadata = match fs::symlink_metadata(&dot_git) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Unable to inspect the workspace Git entry.".into()),
    };
    let repo = open_verified_worktree(root, dot_git, &metadata, gix::open::Options::isolated())
        .map_err(|_| "Unable to verify the workspace Git worktree root.")?;
    // Use the private index of this worktree, including for linked worktrees.
    // Repository configuration can redirect `Repository::index_path()`.
    let path = repo.git_dir().join("index");
    let hash = repo.object_hash();
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return if repo.head().is_ok_and(|head| head.is_unborn()) {
                Ok(Some(State::new(hash)))
            } else {
                Err("The Git worktree index is missing.".into())
            };
        }
        Err(_) => return Err("Unable to inspect the Git worktree index.".into()),
    };
    reject_git_link(&path, &metadata)?;
    if !metadata.is_file() {
        return Err("The Git worktree index must be a regular file.".into());
    }
    let size_error = || format!("The Git worktree index exceeds {MAX_INDEX_BYTES} bytes.");
    if metadata.len() > MAX_INDEX_BYTES as u64 {
        return Err(size_error());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    fs::File::open(path)
        .and_then(|file| {
            file.take(MAX_INDEX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|_| "Unable to read the Git worktree index.")?;
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(size_error());
    }
    let invalid = || "The Git worktree index is invalid.".to_owned();
    let hash_offset = bytes
        .len()
        .checked_sub(hash.len_in_bytes())
        .ok_or_else(invalid)?;
    let (data, checksum) = bytes.split_at(hash_offset);
    // Git permits a zero trailer for an index written with index.skipHash.
    if checksum.iter().any(|&byte| byte != 0) {
        let mut hasher = gix::hash::hasher(hash);
        hasher.update(data);
        if hasher.try_finalize().map_err(|_| invalid())?.as_slice() != checksum {
            return Err(invalid());
        }
    }
    let (index, _) = State::from_bytes(
        &bytes,
        State::new(hash).timestamp(),
        hash,
        decode::Options {
            thread_limit: Some(1),
            alloc_limit_bytes: Some(MAX_INDEX_ALLOCATION_BYTES),
            ..Default::default()
        },
    )
    .map_err(|_| invalid())?;
    // A split index would require following a reference to an additional file.
    if index.link().is_some() {
        return Err("Split Git indexes are unsupported by the tracked file checks.".into());
    }
    index.verify_entries().map_err(|_| invalid())?;
    Ok(Some(index))
}

pub(crate) fn tracks_regular_file(index: &State, path: &str) -> bool {
    index
        .entry_by_path_and_stage(gix::bstr::BStr::new(path), Stage::Unconflicted)
        .is_some_and(|entry| {
            matches!(entry.mode, Mode::FILE | Mode::FILE_EXECUTABLE)
                && !entry.flags.contains(Flags::INTENT_TO_ADD)
        })
}

/// Verify the root of a checkout without running Git status.
pub fn hook_worktree_root(root: &Path) -> Result<PathBuf, String> {
    open_hook_worktree(root, gix::open::Options::isolated()).map(|(root, _)| root)
}

/// Locate the shared Git hooks directory for this checkout, if Git uses it.
pub fn pre_push_hooks_dir(root: &Path) -> Result<PathBuf, String> {
    // The explicit checkout determines the metadata to manage. Gix reads
    // GIT_CONFIG_COUNT, but cannot resolve these repository or -c overrides.
    for key in ["GIT_DIR", "GIT_COMMON_DIR", "GIT_CONFIG_PARAMETERS"] {
        if std::env::var_os(key).is_some_and(|value| !value.is_empty()) {
            return Err(format!("Hook management does not support {key}."));
        }
    }
    let mut permissions = gix::open::Permissions::default();
    permissions.config.git_binary = true;
    let options = gix::open::Options::default()
        .permissions(permissions)
        .strict_config(true)
        .bail_if_untrusted(true);
    let (root, repo) = open_hook_worktree(root, options)?;
    let git_dir = resolve_hook_dir(&root, repo.git_dir(), false)?;
    let common_dir_file = git_dir.join("commondir");
    match fs::symlink_metadata(&common_dir_file) {
        Ok(metadata) => reject_git_link(&common_dir_file, &metadata)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Unable to inspect Git commondir: {error}")),
    }
    let common_dir = resolve_hook_dir(&root, repo.common_dir(), false)?;
    let hooks = resolve_hook_dir(&common_dir, Path::new("hooks"), true)?;
    if let Some(path) = repo.config_snapshot().plumbing().path("core.hooksPath") {
        let unsupported =
            "Unsupported core.hooksPath; it must resolve to the common Git hooks directory.";
        // The optional-path prefix is a Gix convention, whereas Git treats it
        // as literal text for core.hooksPath.
        if path.is_empty() || path.is_optional {
            return Err(unsupported.into());
        }
        let configured = path
            .interpolate(gix::config::path::interpolate::Context {
                git_install_dir: repo.install_dir().ok().as_deref(),
                home_dir: gix::path::env::home_dir().as_deref(),
                ..Default::default()
            })
            .map_err(|_| unsupported)?;
        let resolved = resolve_hook_dir(&root, &configured, true)
            .map_err(|error| format!("{unsupported} {error}"))?;
        if resolved != hooks {
            return Err(unsupported.into());
        }
    }
    Ok(hooks)
}

fn open_hook_worktree(
    root: &Path,
    options: gix::open::Options,
) -> Result<(PathBuf, gix::Repository), String> {
    let root = root
        .canonicalize()
        .map_err(|error| format!("Unable to resolve workspace root: {error}"))?;
    let dot_git = root.join(".git");
    let metadata = fs::symlink_metadata(&dot_git)
        .map_err(|error| format!("The workspace must be a Git worktree root: {error}"))?;
    let repository = open_verified_worktree(&root, dot_git, &metadata, options)?;
    Ok((root, repository))
}

fn open_verified_worktree(
    root: &Path,
    dot_git: PathBuf,
    metadata: &Metadata,
    options: gix::open::Options,
) -> Result<gix::Repository, String> {
    reject_git_link(&dot_git, metadata)?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err("The workspace must have a regular Git worktree entry.".into());
    }
    let repository = gix::open_opts(dot_git, options)
        .map_err(|error| format!("Unable to open Git worktree: {error}"))?;
    verify_workdir(root, &repository)?;
    Ok(repository)
}

fn resolve_hook_dir(base: &Path, path: &Path, allow_missing_leaf: bool) -> Result<PathBuf, String> {
    let mut resolved = if path.is_absolute() {
        PathBuf::new()
    } else {
        if path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))) {
            return Err("Ambiguous Git directory path.".into());
        }
        base.to_path_buf()
    };
    // Check every directory before interpreting '..' or descending. In
    // particular, PathBuf::join on a Windows verbatim base can collapse '..'.
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match fs::symlink_metadata(&resolved) {
                    Ok(metadata) => {
                        reject_git_link(&resolved, &metadata)?;
                        if !metadata.is_dir() {
                            return Err(format!("{} is not a directory.", resolved.display()));
                        }
                    }
                    Err(error)
                        if allow_missing_leaf
                            && error.kind() == ErrorKind::NotFound
                            && components.peek().is_none() =>
                    {
                        resolved.pop();
                        return fs::canonicalize(&resolved)
                            .map(|parent| parent.join(name))
                            .map_err(|error| format!("Unable to resolve Git directory: {error}"));
                    }
                    Err(error) => return Err(format!("Unable to inspect Git directory: {error}")),
                }
            }
            prefix_or_root => resolved.push(prefix_or_root.as_os_str()),
        }
    }
    resolved
        .canonicalize()
        .map_err(|error| format!("Unable to resolve Git directory: {error}"))
}

fn reject_git_link(path: &Path, metadata: &Metadata) -> Result<(), String> {
    let is_link = metadata.is_symlink();
    #[cfg(windows)]
    let is_link = {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        is_link || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    if is_link {
        return Err(format!("Refusing symbolic link at {}.", path.display()));
    }
    Ok(())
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
