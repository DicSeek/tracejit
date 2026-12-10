//! Inspect literal shell commands separated by newlines, `;`, `&` or `|`.
//! Words may have single or double quotes and `#` starts a comment at a word boundary.
//! Runs with expansions, escapes, redirections or multiline quotes are outside this subset.
//! Cargo must appear directly, with an optional `+toolchain` and supported global options.

use super::CheckResult;
use crate::ci::Workflow;

pub(super) const ID: &str = "ci.locked_flag";

pub(super) fn run<'a>(
    workflows: impl Iterator<Item = &'a Workflow>,
    required: bool,
) -> CheckResult {
    let mut result = CheckResult::new(ID);
    if required {
        for workflow in workflows {
            for job in &workflow.jobs {
                for step in &job.steps {
                    if step.run.as_deref().is_some_and(has_unlocked_command) {
                        result.fail(format!(
                            "{}: job {:?}, step {} must use --locked for Cargo build, test, and clippy commands.",
                            workflow.path, job.id, step.number,
                        ));
                    }
                }
            }
        }
    }
    result
}

fn has_unlocked_command(script: &str) -> bool {
    if script.contains("${{") {
        return false;
    }
    let mut chars = script.chars().chain(std::iter::once('\n')).peekable();
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut unlocked = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\'' | '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next() {
                        Some(c) if c == ch => break,
                        Some('\r' | '\n') | None => return false,
                        Some('$' | '`' | '\\') if ch == '"' => return false,
                        Some(c) => word.push(c),
                    }
                }
            }
            '#' if word.is_none() => while chars.next_if(|&c| c != '\n').is_some() {},
            ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' => {
                words.extend(word.take());
                if matches!(ch, '\n' | ';' | '&' | '|') {
                    unlocked |= cargo_is_unlocked(&words);
                    words.clear();
                }
            }
            '\\' | '$' | '`' | '(' | ')' | '{' | '}' | '<' | '>' => return false,
            c if c.is_control() => return false,
            c => word.get_or_insert_default().push(c),
        }
    }
    unlocked
}

fn cargo_is_unlocked(words: &[String]) -> bool {
    let [cargo, rest @ ..] = words else {
        return false;
    };
    if cargo != "cargo" {
        return false;
    }
    let mut args = rest.iter().map(String::as_str).peekable();
    args.next_if(|word| {
        word.strip_prefix('+').is_some_and(|toolchain| {
            !toolchain.is_empty()
                && toolchain
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        })
    });
    let mut targeted = false;
    let mut locked = false;
    while let Some(arg) = args.next() {
        match arg {
            "--" => break,
            "--locked" => locked = true,
            "-v" | "-vv" | "-q" | "--verbose" | "--quiet" | "--offline" | "--frozen" => {}
            "build" | "test" | "clippy" => targeted = true,
            "-C" | "-Z" | "--color" | "--config" => {
                args.next_if(|&value| value != "--");
            }
            _ if arg.starts_with("--color=") || arg.starts_with("--config=") => {}
            "-p" | "--package" | "--exclude" | "-j" | "--jobs" | "-F" | "--features"
            | "--manifest-path" | "--target" | "--target-dir" | "--artifact-dir" | "--out-dir"
            | "--message-format" | "--profile" | "--bin" | "--example" | "--test" | "--bench"
                if targeted =>
            {
                args.next_if(|&value| value != "--");
            }
            _ if targeted => {}
            _ => return false,
        }
    }
    targeted && !locked
}
