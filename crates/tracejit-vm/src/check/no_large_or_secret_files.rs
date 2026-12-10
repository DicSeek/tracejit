use std::sync::LazyLock;

use gix::bstr::BStr;
use gix::index::{
    State,
    entry::{Flags, Mode, Stage},
};
use regex::bytes::Regex;

use super::CheckResult;
use crate::reader::{MAX_FILE_BYTES, ReadError, ReadOnlyFs};

pub(super) const ID: &str = "git.no_large_or_secret_files";

// Scan in index path order, with one bounded read at a time and at most one
// diagnostic per path. A budget or diagnostic cutoff always fails the check.
const MAX_SCAN_BYTES: u64 = 256 * 1024 * 1024;
const MAX_PATH_BYTES: usize = 4096;
const MAX_DIAGNOSTICS: usize = 100;

static PRIVATE_KEY_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"-----BEGIN ",
        r"(?:(?:ENCRYPTED |RSA |DSA |EC |OPENSSH )?PRIVATE KEY|PGP PRIVATE KEY BLOCK)-----",
    ))
    .expect("static private key header pattern")
});

pub(super) fn run(fs: &ReadOnlyFs, index: Option<&State>) -> CheckResult {
    let mut result = CheckResult::new(ID);
    let Some(index) = index else {
        return result;
    };
    let mut remaining = MAX_SCAN_BYTES;
    for entries in index
        .entries()
        .chunk_by(|a, b| a.path(index) == b.path(index))
    {
        // Gitlinks are inert. Intent-to-add entries have no staged file.
        let Some(entry) = entries.iter().find(|entry| {
            entry.mode != Mode::COMMIT && !entry.flags.contains(Flags::INTENT_TO_ADD)
        }) else {
            continue;
        };
        if result.diagnostics.len() == MAX_DIAGNOSTICS {
            result.fail(format!(
                "Stopped after {MAX_DIAGNOSTICS} tracked file violations."
            ));
            break;
        }
        let path = entry.path(index);
        if path.len() > MAX_PATH_BYTES {
            result.fail(format!("A tracked path exceeds {MAX_PATH_BYTES} bytes."));
            continue;
        }
        let reason = if entry.stage() != Stage::Unconflicted || entries.len() != 1 {
            Some("unmerged Git index entry")
        } else {
            match entry.mode {
                Mode::FILE | Mode::FILE_EXECUTABLE => file_violation(fs, path, &mut remaining),
                Mode::SYMLINK => Some("tracked symbolic link is unsafe"),
                Mode::DIR => Some("sparse Git index directory cannot be inspected"),
                _ => Some("unsupported Git index entry mode"),
            }
        };
        if let Some(reason) = reason {
            result.fail(format!("{path:?}: {reason}."));
        }
    }
    result
}

fn file_violation(fs: &ReadOnlyFs, path: &BStr, remaining: &mut u64) -> Option<&'static str> {
    let Ok(path) = std::str::from_utf8(path) else {
        return Some("tracked path is not valid UTF-8");
    };
    // Git's component checks cover .git and its filesystem aliases as well as
    // absolute, relative and device paths.
    if path.split('/').any(|component| {
        gix::validate::path::component(BStr::new(component), None, Default::default()).is_err()
    }) {
        return Some("unsafe tracked path");
    }
    if path
        .rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(".env"))
    {
        // A .env.example filename is allowed and its bytes still get scanned.
        return Some("tracked .env file");
    }
    match fs.read_tracked_bytes(path, remaining) {
        Ok(bytes) => PRIVATE_KEY_HEADER
            .is_match(&bytes)
            .then_some("private key header"),
        Err(ReadError::TooLarge(_, MAX_FILE_BYTES)) => Some("file exceeds the 4 MiB limit"),
        Err(ReadError::TooLarge(..)) => Some("file exceeds the remaining 256 MiB scan budget"),
        Err(ReadError::NotFound(_)) => Some("tracked file is missing or nonregular"),
        Err(ReadError::UnsafePath(_)) => Some("unsafe tracked path or symbolic link"),
        Err(_) => Some("unable to read tracked file"),
    }
}
