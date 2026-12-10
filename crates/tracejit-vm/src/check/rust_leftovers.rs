//! Scan Rust macro tokens and local `cfg(test)` scopes without resolving modules.

use super::{CheckError, CheckResult, ReadOnlyFs};
use cap_std::{ambient_authority, fs::Dir, fs_utf8::Dir as Utf8Dir};
use regex::Regex;
use std::{collections::BTreeSet, fmt, path::Path, sync::LazyLock};

pub(super) const ID: &str = "rust.leftovers";
const EXCLUDED: &str =
    ".git benches build dist examples fixtures generated node_modules out target tests vendor";
const CFG_TEST: [&str; 6] = ["[", "cfg", "(", "test", ")", "]"];
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = concat!(
        r#"^(\p{Pattern_White_Space}+|//[^\n]*|/\*)|^[bc]?r(#*)""#,
        r#"|^[bc]?"(?:[^"\\]|\\(?s:.))*"?|^b?'(?:[^'\\]|\\(?:x..|u\{[0-9a-fA-F_]+\}|.))'"#,
        r"|^'?(?:r#)?\p{XID_Continue}+|^->|^(?s:.)",
    );
    Regex::new(pattern).unwrap()
});
static BLOCK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\*|\*/").unwrap());

pub(super) fn run(root: &Path, fs: &ReadOnlyFs) -> Result<CheckResult, CheckError> {
    let dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(unavailable)?;
    let dir = Utf8Dir::from_cap_std(dir);
    let mut pending = vec![(String::new(), 32usize)];
    let (mut paths, mut entries) = (BTreeSet::new(), 16_384usize);
    let over_limit = || unavailable("Rust source selection limit exceeded");
    while let Some((prefix, depth)) = pending.pop() {
        let parent = prefix.strip_suffix('/').unwrap_or(".");
        fs.ensure_directory(parent).map_err(unavailable)?;
        for entry in dir.read_dir(parent).map_err(unavailable)? {
            entries = entries.checked_sub(1).ok_or_else(over_limit)?;
            let entry = entry.map_err(unavailable)?;
            let name = entry.file_name().map_err(unavailable)?;
            let is_dir = entry.file_type().map_err(unavailable)?.is_dir();
            let mut excluded = EXCLUDED.split(' ');
            if is_dir && !excluded.any(|skip| name.eq_ignore_ascii_case(skip)) {
                let depth = depth.checked_sub(1).ok_or_else(over_limit)?;
                pending.push((format!("{prefix}{name}/"), depth));
            } else if !is_dir && name.ends_with(".rs") {
                paths.insert(format!("{prefix}{name}"));
            }
        }
    }
    let mut result = CheckResult::new(ID);
    let mut budget = 64 * 1024 * 1024;
    for path in paths {
        let bytes = fs.read_tracked_bytes(&path, &mut budget);
        let invalid_utf8 = |_| unavailable(format!("{path}: invalid UTF-8"));
        let source = String::from_utf8(bytes.map_err(unavailable)?).map_err(invalid_utf8)?;
        scan(&source, &path, &mut result);
    }
    Ok(result)
}

fn unavailable(error: impl fmt::Display) -> CheckError {
    CheckError::Unavailable(ID, error.to_string())
}

fn tokens(mut text: &str) -> impl Iterator<Item = (&str, usize)> {
    let mut line = 1;
    std::iter::from_fn(move || {
        let capture = TOKEN.captures(text)?;
        let token = capture.get(0)?.as_str();
        let tail = &text[token.len()..];
        let rest = if token == "/*" {
            let mut depth = 1;
            let end = BLOCK.find_iter(tail).find(|part| {
                depth += if part.as_str() == "/*" { 1 } else { -1 };
                depth == 0
            });
            end.map_or("", |part| &tail[part.end()..])
        } else if let Some(hashes) = capture.get(2) {
            let close = format!("\"{}", hashes.as_str());
            tail.split_once(&close).map_or("", |(_, rest)| rest)
        } else {
            tail
        };
        let start = line;
        line += text[..text.len() - rest.len()].matches('\n').count();
        text = rest;
        Some(capture.get(1).is_none().then_some((token, start)))
    })
    .flatten()
}

fn scan(source: &str, path: &str, result: &mut CheckResult) {
    let mut tokens = tokens(source).peekable();
    while result.diagnostics.len() < 256
        && let Some((token, line)) = tokens.next()
    {
        let mut eat = |expected| tokens.next_if(|&(part, _)| part == expected).is_some();
        let name = token.trim_start_matches("r#");
        let inner = token == "#" && eat("!");
        if token == "#" && CFG_TEST.into_iter().all(&mut eat) {
            skip_test_item(&mut tokens, inner);
        } else if matches!(name, "dbg" | "todo" | "unimplemented")
            && eat("!")
            && matches!(tokens.peek(), Some(("(" | "[" | "{", _)))
        {
            result.fail(format!("{path}:{line}"));
        }
    }
}

fn skip_test_item<'a>(tokens: &mut impl Iterator<Item = (&'a str, usize)>, inner: bool) {
    let (mut depth, mut angles, mut assigned, mut bounds) = (0, 0usize, false, false);
    for (token, _) in tokens {
        match token {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ if depth != 0 => continue,
            "<" if !assigned => angles += 1,
            ">" => angles = angles.saturating_sub(1),
            "=" if angles == 0 => assigned = true,
            "where" => bounds = true,
            _ => {}
        }
        let item_end = token == ";" || token == "}" && !assigned || token == "," && !bounds;
        if depth < 0 || depth == 0 && angles == 0 && !inner && item_end {
            break;
        }
    }
}

#[test]
fn reports_only_production_locations() {
    use super::{check_workspace, tests::write_fixture};
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let deep = "d/".repeat(33);
    for folder in ["tests", "target", "BUILD", "generated"] {
        write_fixture(root, &format!("{folder}/{deep}skip.rs"), "todo!()");
    }
    let source = r###"/* /* todo!() */ unimplemented!() */
const TEXT: &str = "escaped \" dbg!()"; // dbg!()
const RAW: &[u8] = br##" "# dbg!()
todo!()"##;
#[cfg(/* trivia */ test)] #[allow(dead_code)] mod hidden { fn f() { dbg!(); } }
#[cfg(test)] const VALUE: () = { todo!() };
mod hidden_too { #![cfg(test)] fn f() { unimplemented!(); } }
fn f(dbg: u8) { if dbg != (0) { let _ = '"'; std::dbg /* gap */ ![1]; } }
#[cfg(not(test))] fn g() { todo!(); unimplemented!(); }
"###;
    write_fixture(root, "src/lib.rs", source);
    let expected = ["src/lib.rs:8", "src/lib.rs:9", "src/lib.rs:9"];
    let report = check_workspace(root, None, Some(&[ID.into()])).unwrap();
    assert_eq!(report.results[0].diagnostics, expected);
}
