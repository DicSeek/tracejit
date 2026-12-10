use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, is_separator};

use cap_std::fs::{Dir, Metadata};
use cap_std::fs_utf8::Dir as Utf8Dir;
use globset::{Glob, GlobSet, GlobSetBuilder};
use sha2::{Digest, Sha256};
use tracejit_core::EnvFingerprint;

pub(crate) const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DIRECTORY_DEPTH: usize = 32;
pub(crate) const DIRECTORY_GLOB_PREFIX: &str = "dirs:";

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("file not found: {0}")]
    NotFound(String),
    #[error("path escapes the workspace or traverses a symbolic link: {0}")]
    UnsafePath(String),
    #[error("invalid workspace member pattern {pattern:?}: {source}")]
    InvalidGlob {
        pattern: String,
        #[source]
        source: glob::PatternError,
    },
    #[error("file is larger than the {1}-byte read limit: {0}")]
    TooLarge(String, u64),
    #[error("unable to read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

pub struct ReadOnlyFs {
    directory: Utf8Dir,
    read_set: BTreeMap<String, String>,
    bytes_read: u64,
}

impl ReadOnlyFs {
    pub fn open(root: &Path) -> Result<Self, ReadError> {
        let directory = Dir::open_ambient_dir(root, cap_std::ambient_authority())
            .map(Utf8Dir::from_cap_std)
            .map_err(|source| ReadError::Io {
                path: root.display().to_string(),
                source,
            })?;
        Ok(Self {
            directory,
            read_set: BTreeMap::new(),
            bytes_read: 0,
        })
    }

    pub fn read(&mut self, path: &str) -> Result<String, ReadError> {
        self.read_with_limit(path, MAX_FILE_BYTES, true)
    }

    pub(crate) fn read_untracked(&mut self, path: &str) -> Result<String, ReadError> {
        self.read_with_limit(path, MAX_FILE_BYTES, false)
    }

    pub(crate) fn read_with_limit(
        &mut self,
        path: &str,
        limit: u64,
        record: bool,
    ) -> Result<String, ReadError> {
        let limit = limit.min(MAX_FILE_BYTES);
        self.check_file(path, limit)?;
        let mut contents = String::new();
        self.directory
            .open(path)
            .map_err(|source| map_io(path, source))?
            .take(limit.saturating_add(1))
            .read_to_string(&mut contents)
            .map_err(|source| map_io(path, source))?;
        if contents.len() as u64 > limit {
            return Err(ReadError::TooLarge(path.into(), limit));
        }
        if record {
            self.bytes_read += contents.len() as u64;
            self.read_set
                .insert(path.into(), sha256(contents.as_bytes()));
        }
        Ok(contents)
    }

    /// Read a tracked file without recording its contents or digest. The budget
    /// accounts for bytes consumed even if the read fails or the file grows.
    pub(crate) fn read_tracked_bytes(
        &self,
        path: &str,
        remaining: &mut u64,
    ) -> Result<Vec<u8>, ReadError> {
        if path.matches(is_separator).count() > MAX_DIRECTORY_DEPTH {
            return Err(ReadError::UnsafePath(path.into()));
        }
        let limit = MAX_FILE_BYTES.min(*remaining);
        self.check_file(path, limit)?;
        let file = self
            .directory
            .open(path)
            .map_err(|source| map_io(path, source))?;
        let metadata = file.metadata().map_err(|source| map_io(path, source))?;
        check_read_metadata(path, limit, &metadata)?;
        let mut contents = Vec::with_capacity(metadata.len() as usize + 1);
        let mut file = file.take(limit + 1);
        let read = file.read_to_end(&mut contents);
        *remaining = remaining.saturating_sub(limit + 1 - file.limit());
        read.map_err(|source| map_io(path, source))?;
        if contents.len() as u64 > limit {
            return Err(ReadError::TooLarge(path.into(), limit));
        }
        Ok(contents)
    }

    fn check_file(&self, path: &str, limit: u64) -> Result<(), ReadError> {
        check_read_metadata(path, limit, &self.path_metadata(path)?)
    }

    fn path_metadata(&self, path: &str) -> Result<Metadata, ReadError> {
        reject_path(path)?;
        // symlink_metadata checks the final component. Check the ancestors first.
        if let Some((parent, _)) = path.rsplit_once(is_separator) {
            self.ensure_directory(parent)?;
        }
        self.directory
            .symlink_metadata(path)
            .map_err(|source| map_io(path, source))
    }

    pub fn exists(&self, path: &str) -> Result<bool, ReadError> {
        match self.path_metadata(path) {
            Ok(metadata) if is_link(&metadata) => Err(ReadError::UnsafePath(path.into())),
            Ok(_) => Ok(true),
            Err(ReadError::NotFound(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn ensure_directory(&self, path: &str) -> Result<(), ReadError> {
        reject_path(path)?;
        // Check each prefix so a member reached by a literal path or dependency
        // has the same symlink boundary as a member reached by a glob.
        for end in path
            .match_indices(is_separator)
            .map(|(end, _)| end)
            .chain(std::iter::once(path.len()))
        {
            let prefix = &path[..end];
            if !self.is_directory(prefix)? {
                return Err(ReadError::NotFound(prefix.into()));
            }
        }
        Ok(())
    }

    fn is_directory(&self, path: &str) -> Result<bool, ReadError> {
        match self.directory.symlink_metadata(path) {
            Ok(metadata) if is_link(&metadata) => Err(ReadError::UnsafePath(path.into())),
            Ok(metadata) => Ok(metadata.is_dir()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(map_io(path, source)),
        }
    }

    pub(crate) fn glob_directories(
        &mut self,
        pattern: &str,
        record: bool,
    ) -> Result<BTreeSet<String>, ReadError> {
        reject_path(pattern)?;
        let mut components = pattern
            .split('/')
            .map(glob::Pattern::new)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|source| ReadError::InvalidGlob {
                pattern: pattern.into(),
                source,
            })?;
        components.dedup_by(|left, right| left.as_str() == "**" && right.as_str() == "**");
        let mut paths = BTreeSet::new();
        let mut visited = BTreeSet::new();
        self.match_directories(".", &components, 0, &mut visited, &mut paths)?;
        if record {
            self.record_glob(&[format!("{DIRECTORY_GLOB_PREFIX}{pattern}")], &paths);
        }
        Ok(paths)
    }

    fn match_directories(
        &self,
        prefix: &str,
        components: &[glob::Pattern],
        depth: usize,
        visited: &mut BTreeSet<(String, usize)>,
        paths: &mut BTreeSet<String>,
    ) -> Result<(), ReadError> {
        if depth > MAX_DIRECTORY_DEPTH {
            return Err(ReadError::UnsafePath(format!(
                "directory nesting exceeds {MAX_DIRECTORY_DEPTH} at {prefix}"
            )));
        }
        if !visited.insert((prefix.into(), components.len())) {
            return Ok(());
        }
        let Some((component, rest)) = components.split_first() else {
            paths.insert(prefix.into());
            return Ok(());
        };
        if !has_glob_metacharacters(component.as_str()) {
            let path = child_path(prefix, component.as_str());
            if self.is_directory(&path)? {
                self.match_directories(&path, rest, depth + 1, visited, paths)?;
            }
            return Ok(());
        }

        let recursive = component.as_str() == "**";
        if recursive && !rest.is_empty() {
            self.match_directories(prefix, rest, depth, visited, paths)?;
        }
        let entries = self
            .directory
            .read_dir(prefix)
            .map_err(|source| map_io(prefix, source))?;
        for entry in entries {
            let entry = entry.map_err(|source| map_io(prefix, source))?;
            let name = entry.file_name().map_err(|source| map_io(prefix, source))?;
            if !recursive && !component.matches(&name) {
                continue;
            }
            let path = child_path(prefix, &name);
            let file_type = entry.file_type().map_err(|source| map_io(&path, source))?;
            if file_type.is_symlink() {
                return Err(ReadError::UnsafePath(path));
            }
            if file_type.is_dir() {
                if recursive && rest.is_empty() {
                    paths.insert(path.clone());
                }
                self.match_directories(
                    &path,
                    if recursive { components } else { rest },
                    depth + 1,
                    visited,
                    paths,
                )?;
            }
        }
        Ok(())
    }

    pub fn glob(&mut self, patterns: &[String]) -> Result<BTreeSet<String>, ReadError> {
        self.glob_impl(patterns, true)
    }

    pub fn glob_untracked(&mut self, patterns: &[String]) -> Result<BTreeSet<String>, ReadError> {
        self.glob_impl(patterns, false)
    }

    fn glob_impl(
        &mut self,
        patterns: &[String],
        record: bool,
    ) -> Result<BTreeSet<String>, ReadError> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            builder.add(Glob::new(pattern).map_err(|_| ReadError::UnsafePath(pattern.clone()))?);
        }
        let matcher = builder
            .build()
            .map_err(|_| ReadError::UnsafePath(patterns.join(",")))?;
        let mut paths = BTreeSet::new();
        self.walk(".", &matcher, 0, &mut paths)?;
        if record {
            self.record_glob(patterns, &paths);
        }
        Ok(paths)
    }

    fn walk(
        &self,
        prefix: &str,
        matcher: &GlobSet,
        depth: usize,
        paths: &mut BTreeSet<String>,
    ) -> Result<(), ReadError> {
        if depth > MAX_DIRECTORY_DEPTH {
            return Err(ReadError::UnsafePath(format!(
                "directory nesting exceeds {MAX_DIRECTORY_DEPTH} at {prefix}"
            )));
        }
        if prefix != "." {
            let metadata = self
                .directory
                .symlink_metadata(prefix)
                .map_err(|source| map_io(prefix, source))?;
            if metadata.file_type().is_symlink() {
                return Err(ReadError::UnsafePath(prefix.into()));
            }
        }
        let entries = self
            .directory
            .read_dir(prefix)
            .map_err(|source| map_io(prefix, source))?;
        for entry in entries {
            let entry = entry.map_err(|source| map_io(prefix, source))?;
            let name = entry.file_name().map_err(|source| map_io(prefix, source))?;
            if name == ".git" || name == "target" || name == "node_modules" {
                continue;
            }
            let path = if prefix == "." {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let file_type = entry.file_type().map_err(|source| map_io(&path, source))?;
            if file_type.is_symlink() {
                if matcher.is_match(&path) {
                    return Err(ReadError::UnsafePath(path));
                }
                continue;
            }
            if file_type.is_dir() {
                self.walk(&path, matcher, depth + 1, paths)?;
            } else if file_type.is_file() && matcher.is_match(&path) {
                paths.insert(path);
            }
        }
        Ok(())
    }

    fn record_glob(&mut self, patterns: &[String], paths: &BTreeSet<String>) {
        let text = paths.iter().cloned().collect::<Vec<_>>().join("\n");
        for pattern in patterns {
            self.read_set
                .insert(format!("glob:{pattern}"), sha256(text.as_bytes()));
        }
    }

    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    pub fn read_set(&self) -> &BTreeMap<String, String> {
        &self.read_set
    }

    pub fn fingerprint(
        &self,
        git_head: Option<String>,
        worktree_digest: Option<String>,
    ) -> EnvFingerprint {
        EnvFingerprint {
            git_head,
            worktree_digest,
            read_set: self.read_set.clone(),
            glob_digests: self
                .read_set
                .iter()
                .filter(|(path, _)| path.starts_with("glob:"))
                .map(|(path, digest)| (path.trim_start_matches("glob:").into(), digest.clone()))
                .collect(),
        }
    }
}

pub(crate) fn has_glob_metacharacters(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}

fn child_path(parent: &str, name: &str) -> String {
    if parent == "." {
        name.into()
    } else {
        format!("{parent}/{name}")
    }
}

fn reject_path(path: &str) -> Result<(), ReadError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.contains([':', '\0'])
        || path
            .split(['/', '\\'])
            .any(|part| part == ".." || part.is_empty())
    {
        return Err(ReadError::UnsafePath(path.into()));
    }
    Ok(())
}

fn check_read_metadata(path: &str, limit: u64, metadata: &Metadata) -> Result<(), ReadError> {
    if is_link(metadata) {
        return Err(ReadError::UnsafePath(path.into()));
    }
    if !metadata.is_file() {
        return Err(ReadError::NotFound(path.into()));
    }
    if metadata.len() > limit {
        return Err(ReadError::TooLarge(path.into(), limit));
    }
    Ok(())
}

fn is_link(metadata: &Metadata) -> bool {
    let is_link = metadata.file_type().is_symlink();
    #[cfg(windows)]
    let is_link = {
        use cap_std::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        is_link || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    is_link
}

fn map_io(path: &str, source: std::io::Error) -> ReadError {
    if source.kind() == std::io::ErrorKind::NotFound {
        ReadError::NotFound(path.into())
    } else {
        ReadError::Io {
            path: path.into(),
            source,
        }
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn digest_rows<'a>(rows: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut hasher = Sha256::new();
    for (path, digest) in rows {
        hasher.update(path.len().to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update(digest.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod path_properties;

#[cfg(test)]
mod tests {
    use super::{MAX_FILE_BYTES, ReadError, ReadOnlyFs};
    use std::fs;

    #[test]
    fn read_with_limit_rejects_oversized_files_without_recording_them() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("large.txt"), b"12345").unwrap();
        let mut reader = ReadOnlyFs::open(root.path()).unwrap();

        let result = reader.read_with_limit("large.txt", 4, true);

        assert!(matches!(result, Err(ReadError::TooLarge(path, 4)) if path == "large.txt"));
        assert_eq!(reader.bytes_read(), 0);
        assert!(reader.read_set().is_empty());
    }

    #[test]
    fn read_with_limit_accepts_files_at_the_limit() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("small.txt"), b"1234").unwrap();
        let mut reader = ReadOnlyFs::open(root.path()).unwrap();

        assert_eq!(
            reader.read_with_limit("small.txt", 4, true).unwrap(),
            "1234"
        );
        assert_eq!(reader.bytes_read(), 4);
        assert!(reader.read_set().contains_key("small.txt"));
    }

    #[test]
    fn read_with_limit_cannot_raise_the_global_read_limit() {
        let root = tempfile::tempdir().unwrap();
        fs::File::create(root.path().join("large.txt"))
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        let mut reader = ReadOnlyFs::open(root.path()).unwrap();

        let result = reader.read_with_limit("large.txt", u64::MAX, true);

        assert!(
            matches!(result, Err(ReadError::TooLarge(path, MAX_FILE_BYTES)) if path == "large.txt")
        );
        assert_eq!(reader.bytes_read(), 0);
        assert!(reader.read_set().is_empty());
    }
}
