//! Only `pty_command.rs` makes and starts terminal commands: `portable-pty`
//! calls `getpwuid`, which is not thread-safe, and that module's lock keeps
//! two such calls apart. A call anywhere else would go around the lock, so
//! this test reads the production source of every crate (test items skipped).

use crate::background_spawn_scan::{all_sources, code_only, test_items};

const OWNER: &str = "crates/abundio-core/src/pty_command.rs";

const LOCKED: &[&str] = &[
    "CommandBuilder::new(",
    "CommandBuilder::from_argv(",
    "CommandBuilder::new_default_prog(",
    ".spawn_command(",
    // Reads the account database too; nothing needs it today.
    ".get_shell(",
];

/// The production lines of `text` that hold one of `LOCKED`, numbered.
fn calls(text: &str) -> Vec<(usize, String)> {
    let code = code_only(text);
    let tests = test_items(&code);
    let mut found: Vec<usize> = LOCKED
        .iter()
        .flat_map(|call| code.match_indices(call))
        .map(|(at, _)| at)
        .filter(|at| !tests.iter().any(|r| r.contains(at)))
        .collect();
    found.sort_unstable();
    found
        .into_iter()
        .map(|at| {
            let line = code[..at].matches('\n').count();
            (line + 1, text.lines().nth(line).unwrap_or_default().trim().to_string())
        })
        .collect()
}

#[test]
fn only_pty_command_makes_and_starts_terminal_commands() {
    let mut owner_calls = 0;
    let mut failures = Vec::new();
    for (file, text) in all_sources() {
        let found = calls(&text);
        if file == OWNER {
            owner_calls = found.len();
        } else {
            failures.extend(found.into_iter().map(|(line, src)| format!("{file}:{line}: {src}")));
        }
    }
    assert!(
        failures.is_empty(),
        "two of these at once can crash the process; use pty_command's functions instead:\n{}",
        failures.join("\n")
    );
    // A scan that finds nothing has stopped working, not succeeded.
    assert_eq!(owner_calls, 3, "calls found in {OWNER}");
}

#[test]
fn the_scan_finds_each_call_and_skips_comments_strings_and_tests() {
    let text = r#"
// CommandBuilder::new("comment")
fn a() { let s = "CommandBuilder::new("; }
fn b() { portable_pty::CommandBuilder::new("x"); }
fn c() { CommandBuilder::from_argv(v); }
fn d() { CommandBuilder::new_default_prog(); }
fn e() { pair.slave.spawn_command(cmd); }
fn f() { cmd.get_shell(); }
#[cfg(test)]
mod tests { fn t() { CommandBuilder::new("test"); } }
"#;
    let lines: Vec<usize> = calls(text).into_iter().map(|(line, _)| line).collect();
    assert_eq!(lines, vec![4, 5, 6, 7, 8]);
}
