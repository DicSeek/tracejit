//! Audit same-line inline links, images, and linked images with plain labels.
//! Destinations may be bare or angle-wrapped, with optional query and fragment.
//! Spaces may be backslash-escaped or percent-encoded. Decode UTF-8 once.
//! Skip reference links, titles, code labels, and bare parenthesized paths.
//! Skip blockquotes, indented lines, simple fences, and backtick spans.
//! An unmatched backtick run suppresses the rest of its paragraph.
//! Single-letter schemes, `file:` URLs, and slash-rooted paths are unsafe.

use std::sync::LazyLock;

use gix::{bstr::BStr, validate::path::component};
use regex::Regex;

use super::{CheckError, CheckError::Unavailable, CheckResult};
use crate::reader::{ReadError, ReadOnlyFs};

pub(super) const ID: &str = "docs.readme_links";
static SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]+$").unwrap());
static MARKDOWN: LazyLock<Regex> = LazyLock::new(|| {
    let fence = r"^ {0,3}(?:(?:[-+*]|[0-9]{1,9}[.)]) +)?(`{3,}|~{3,})(.*)$";
    let skip = r"^(?: {4}| *[\t>]).*$|\\[\\\[]";
    let dest = r"[ \t]*(?:<([^<>`]*)>|((?:\\[^\t`]|[^\s\\()<>`])*))[ \t]*";
    let label = r"[^\[\]`]*";
    let link = format!(r"\[(?:{label}|!\[{label}\]\({dest}\))\]\({dest}\)");
    Regex::new(&format!(r"{fence}|{skip}|(`+)|{link}")).unwrap()
});

pub(super) fn run(fs: &mut ReadOnlyFs) -> Result<CheckResult, CheckError> {
    let text = fs
        .read_untracked("README.md")
        .map_err(|_| Unavailable(ID, "Unable to read README.md.".into()))?;
    let mut result = CheckResult::new(ID);
    let (mut fence, mut code) = ("", 0);
    for (number, line) in (1..).zip(text.trim_start_matches('\u{feff}').lines()) {
        if line.trim().is_empty() {
            code = 0;
        }
        for token in MARKDOWN.captures_iter(line) {
            if let Some(marker) = token.get(1) {
                let marker = marker.as_str();
                if fence.is_empty() && (marker.starts_with('~') || !token[2].contains('`')) {
                    (fence, code) = (marker, 0);
                } else if line.trim_start().starts_with(fence) && token[2].trim().is_empty() {
                    fence = "";
                }
                break;
            }
            if !fence.is_empty() {
                break;
            }
            if let Some(ticks) = token.get(3) {
                code = match code {
                    0 => ticks.len(),
                    n if n == ticks.len() => 0,
                    n => n,
                };
            }
            if code != 0 {
                continue;
            }
            for target in token.iter().skip(4).flatten() {
                let unavailable = || Unavailable(ID, format!("README.md:{number}: unsafe link."));
                if !present(fs, target.as_str()).ok_or_else(unavailable)? {
                    result.fail(format!("README.md:{number}: missing link target."));
                }
            }
        }
    }
    Ok(result)
}

fn present(fs: &ReadOnlyFs, raw: &str) -> Option<bool> {
    let raw = raw.split(['#', '?']).next()?;
    if raw.is_empty()
        || raw.split_once(':').is_some_and(|(scheme, _)| {
            SCHEME.is_match(scheme) && !scheme.eq_ignore_ascii_case("file")
        })
    {
        return Some(true);
    }
    let escaped = (raw.len() <= 4096).then(|| raw.replace("\\ ", " "))?;
    let mut parts = escaped.split('%');
    let mut decoded = parts.next()?.as_bytes().to_vec();
    for part in parts {
        let (hex, rest) = part.split_at_checked(2)?;
        let byte = u8::from_str_radix(hex, 16).ok()?;
        if hex.starts_with('+') || byte == b'/' {
            return None;
        }
        decoded.push(byte);
        decoded.extend_from_slice(rest.as_bytes());
    }
    let decoded = String::from_utf8(decoded).ok()?;
    let directory = decoded.ends_with('/');
    let path = decoded.strip_suffix('/').unwrap_or(&decoded);
    if path
        .split('/')
        .any(|part| part != "." && component(BStr::new(part), None, Default::default()).is_err())
    {
        return None;
    }
    // Check every prefix, including the leaf for Windows reparse points.
    match fs.ensure_directory(path) {
        Ok(()) => Some(true),
        Err(ReadError::NotFound(prefix)) if directory || prefix != path => Some(false),
        Err(ReadError::NotFound(_)) => fs.exists(path).ok(),
        Err(_) => None,
    }
}

#[test]
fn readme_link_fixtures() {
    use crate::check::{check_workspace, tests::write_fixture};
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path();
    let write = |text: &str| write_fixture(root, "README.md", text);
    let check = || check_workspace(root, None, Some(&[ID.into()]));
    write_fixture(root, "docs/café notes.md", [0xff]);
    let readme = r#"[![badge](https://host/badge)](./docs/caf%C3%A9%20notes.md#section)
[escaped](docs/café\ notes.md) [angle](<docs/café notes.md>) [dir](docs/)
[anchor](#section) [email](mailto:name@host) [custom](example+app:item)
````sh
```
[fenced](missing)
````
- ~~~text
  [fenced](missing)
  ~~~
`` `[inline](missing)` `` and `another
[inline](missing)`
[reference]: missing
[titled](missing "title") [balanced](missing(x)) [`code label`](missing) \[escaped](missing)"#;
    write(readme);
    assert!(check().unwrap().passed());
    write("`[ignored](missing)` [broken](private-file.md#secret)");
    let missing = "README.md:1: missing link target.";
    assert_eq!(check().unwrap().results[0].diagnostics, [missing]);
    #[cfg(unix)]
    std::os::unix::fs::symlink("docs", root.join("alias")).unwrap();
    let paths = r"../file %2e%2e/file /file \\?\C:\file C:file AUX.txt %2Ffile %+1 %00";
    let aliases = ["alias", "alias/missing"]
        .into_iter()
        .filter(|_| cfg!(unix));
    for path in paths.split_whitespace().chain(aliases) {
        write(&format!("[link]({path})"));
        let unsafe_link = "README.md:1: unsafe link.";
        let report = check().unwrap();
        assert_eq!(report.checks_errored, 1);
        assert_eq!(report.results[0].id, ID);
        assert_eq!(report.results[0].diagnostics, [unsafe_link]);
    }
}
