//! Every process Abundio starts itself goes through `shell_env::no_window`
//! (ADR-0088): on Windows a console program started from a GUI app
//! otherwise flashes a console window. Rust's `Command` cannot report its
//! creation flags, so this test reads the source instead: in the production
//! code of every crate (test items skipped), each `Command::new` must be
//! passed through `no_window` within a few lines, or be on `ALLOWED` with a
//! reason.

use std::ops::Range;
use std::path::{Path, PathBuf};

/// Spawns that may keep a console window, with why. Matched by file
/// (relative to `src-tauri`) and a piece of the line that spawns.
const ALLOWED: &[(&str, &str, &str)] = &[
    ("src/dev_environments.rs", "Command::new(bin)", "starts an IDE; out of scope (ABUNDIO-33), though a `.cmd` launcher may flash"),
    (
        "crates/abundio-core/src/host_router.rs",
        "Command::new(\"ssh\")",
        "an Interactive connect on Windows asks in ssh's console; Batch mode hides it",
    ),
    ("src/commands.rs", "Command::new(\"open\")", "Reveal in Finder: macOS, a GUI program"),
    ("src/commands.rs", "Command::new(\"explorer\")", "Reveal in Explorer: a GUI program"),
    ("src/commands.rs", "Command::new(\"xdg-open\")", "Reveal in the file manager: a GUI program"),
];

/// How many lines after `Command::new` the `no_window` may come.
const REACH: usize = 3;

/// `text` with every comment, string and char literal blanked out (newlines
/// kept), so braces, attributes and `Command::new` are only ever code.
pub(super) fn code_only(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, r: Range<usize>| {
        for c in &mut out[r] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        let rest = &b[i..];
        if rest.starts_with(b"//") {
            let end = rest.iter().position(|&c| c == b'\n').map_or(b.len(), |p| i + p);
            blank(&mut out, i..end);
            i = end;
        } else if rest.starts_with(b"/*") {
            // Block comments nest in Rust.
            let (mut depth, mut j) = (0usize, i);
            while j < b.len() {
                if b[j..].starts_with(b"/*") {
                    depth += 1;
                    j += 2;
                } else if b[j..].starts_with(b"*/") {
                    depth -= 1;
                    j += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            blank(&mut out, i..j);
            i = j;
        } else if let Some(end) = raw_string_end(b, i) {
            blank(&mut out, i..end);
            i = end;
        } else if b[i] == b'"' || (rest.starts_with(b"b\"") && !ident_before(b, i)) {
            let mut j = if b[i] == b'"' { i + 1 } else { i + 2 };
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            blank(&mut out, i..(j + 1).min(b.len()));
            i = j + 1;
        } else if b[i] == b'\'' {
            // A char literal ('x', '\n', '\u{..}', '{'); otherwise a lifetime.
            let end = if rest.get(1) == Some(&b'\\') {
                rest.iter().skip(3).position(|&c| c == b'\'').map(|p| i + 3 + p + 1)
            } else {
                // One UTF-8 character, then the closing quote.
                let ch = text[i + 1..].chars().next();
                ch.and_then(|c| {
                    let after = i + 1 + c.len_utf8();
                    (b.get(after) == Some(&b'\'')).then_some(after + 1)
                })
            };
            match end {
                Some(end) => {
                    blank(&mut out, i..end);
                    i = end;
                }
                None => i += 1,
            }
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).expect("only ASCII bytes were replaced")
}

fn ident_before(b: &[u8], i: usize) -> bool {
    i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')
}

/// Where a raw string (`r"…"`, `r#"…"#`, `br#"…"#`) starting at `i` ends.
fn raw_string_end(b: &[u8], i: usize) -> Option<usize> {
    if ident_before(b, i) {
        return None;
    }
    let mut j = i;
    if b.get(j) == Some(&b'b') {
        j += 1;
    }
    if b.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let hashes = b[j..].iter().take_while(|&&c| c == b'#').count();
    j += hashes;
    if b.get(j) != Some(&b'"') {
        return None;
    }
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat(b'#').take(hashes));
    let found = b[j + 1..].windows(close.len()).position(|w| w == close.as_slice())?;
    Some(j + 1 + found + close.len())
}

/// Byte ranges of the items a `#[cfg(test)]` (or `cfg(all(test, …))`)
/// attribute applies to, in code-only text.
pub(super) fn test_items(code: &str) -> Vec<Range<usize>> {
    let b = code.as_bytes();
    let mut ranges = Vec::new();
    for marker in ["#[cfg(test)]", "#[cfg(all(test"] {
        let mut from = 0;
        while let Some(p) = code[from..].find(marker) {
            let start = from + p;
            let mut i = start;
            // Skip this and any further attributes.
            loop {
                while i < b.len() && b[i].is_ascii_whitespace() {
                    i += 1;
                }
                if b[i..].starts_with(b"#[") {
                    let mut depth = 0;
                    while i < b.len() {
                        match b[i] {
                            b'[' => depth += 1,
                            b']' => {
                                depth -= 1;
                                if depth == 0 {
                                    i += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            // The item ends at `;` before any brace, at its matching `}`, or
            // at the `}` of the block around it. A field, variant or argument
            // also ends at `,`; an item (`fn f<A, B>()`) never does.
            let ends_at_comma = !is_item(&code[i..]);
            let (mut depth, mut parens) = (0usize, 0usize);
            while i < b.len() {
                match b[i] {
                    b';' if depth == 0 => break,
                    b',' if ends_at_comma && depth == 0 && parens == 0 => break,
                    b'(' | b'[' => parens += 1,
                    b')' | b']' => parens = parens.saturating_sub(1),
                    b'{' => depth += 1,
                    b'}' => {
                        if depth <= 1 {
                            break;
                        }
                        depth -= 1;
                    }
                    _ => {}
                }
                i += 1;
            }
            ranges.push(start..(i + 1).min(b.len()));
            from = start + marker.len();
        }
    }
    ranges
}

/// Whether the code after an attribute starts an item (`fn`, `mod`, …)
/// rather than a field, variant, argument or statement.
fn is_item(code: &str) -> bool {
    let mut rest = code.trim_start();
    // Visibility and qualifiers come before the keyword.
    loop {
        if let Some(r) = rest.strip_prefix("pub") {
            rest = r.trim_start();
            if rest.starts_with('(') {
                rest = rest.split_once(')').map_or("", |(_, r)| r).trim_start();
            }
            continue;
        }
        match ["async ", "unsafe ", "extern ", "const fn "]
            .iter()
            .find_map(|q| rest.strip_prefix(q))
        {
            Some(r) if !r.starts_with('{') => rest = r.trim_start(),
            _ => break,
        }
    }
    let word: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    matches!(
        word.as_str(),
        "fn" | "mod" | "impl" | "use" | "struct" | "enum" | "trait" | "type" | "const" | "static" | "macro_rules"
    )
}

/// What `scan` found in one file.
struct Scan {
    /// Production `Command::new` calls.
    seen: usize,
    /// Those not passed through `no_window` nor allowed: `(line number, line)`.
    bad: Vec<(usize, String)>,
    /// For each allowed piece, how many spawns it excused.
    allowed: Vec<usize>,
}

/// Scan one file. A spawn whose line holds one of `allowed` is excused
/// before any `no_window` is looked for, so it never takes another
/// spawn's. Each `no_window(` covers one spawn: first the spawn's own (on
/// its line, or naming the variable it is bound to), then the nearest free
/// one within `REACH` lines.
fn scan(text: &str, allowed: &[&str]) -> Scan {
    let code = code_only(text);
    let tests = test_items(&code);
    let lines: Vec<&str> = code.lines().collect();
    let originals: Vec<&str> = text.lines().collect();
    let mut result = Scan { seen: 0, bad: Vec::new(), allowed: vec![0; allowed.len()] };

    let mut spawns = Vec::new();
    let mut offset = 0;
    for (n, line) in lines.iter().enumerate() {
        let mut from = 0;
        while let Some(p) = line[from..].find("Command::new") {
            let at = offset + from + p;
            from += p + "Command::new".len();
            if tests.iter().any(|r| r.contains(&at)) {
                continue;
            }
            result.seen += 1;
            match allowed.iter().position(|piece| originals[n].contains(piece)) {
                Some(k) => result.allowed[k] += 1,
                None => spawns.push(n),
            }
        }
        offset += line.len() + 1;
    }

    let reach = |n: usize| n..(n + 1 + REACH).min(lines.len());
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let take = |k: usize, needle: &str, taken: &mut Vec<(usize, usize)>| -> bool {
        for (col, _) in lines[k].match_indices(needle) {
            if !taken.contains(&(k, col)) {
                taken.push((k, col));
                return true;
            }
        }
        false
    };
    // First pass: each spawn's own `no_window`.
    let mut open = Vec::new();
    for &n in &spawns {
        let own_line = take(n, "no_window(", &mut taken);
        let own_var = !own_line
            && bound_variable(lines[n])
                .is_some_and(|v| reach(n).any(|k| take(k, &format!("no_window(&mut {v})"), &mut taken)));
        if !own_line && !own_var {
            open.push(n);
        }
    }
    // Second pass: the nearest one still free.
    for n in open {
        if !reach(n).any(|k| take(k, "no_window(", &mut taken)) {
            result.bad.push((n + 1, originals[n].trim().to_string()));
        }
    }
    result
}

/// `x` in `let mut x = …Command::new(…)`.
fn bound_variable(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("let mut ")?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
    Some(&rest[..end]).filter(|v| !v.is_empty())
}

pub(super) fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The production source of every crate: `(path from src-tauri, text)`.
pub(super) fn all_sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    for krate in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        let src = krate.path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    files
        .into_iter()
        .map(|file| {
            let rel = file.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            (rel, std::fs::read_to_string(&file).unwrap())
        })
        .collect()
}

#[test]
fn every_background_spawn_hides_its_console_window() {
    let mut seen = 0;
    let mut failures = Vec::new();
    let mut allowed_used = vec![0; ALLOWED.len()];
    for (rel, text) in all_sources() {
        let mine: Vec<usize> = (0..ALLOWED.len()).filter(|&k| ALLOWED[k].0 == rel).collect();
        let pieces: Vec<&str> = mine.iter().map(|&k| ALLOWED[k].1).collect();
        let found = scan(&text, &pieces);
        seen += found.seen;
        for (j, &k) in mine.iter().enumerate() {
            allowed_used[k] += found.allowed[j];
        }
        for (line, src) in found.bad {
            failures.push(format!("{rel}:{line}: {src}"));
        }
    }
    assert!(
        failures.is_empty(),
        "these spawns would flash a console window on Windows; pass them through \
         crate::shell_env::no_window, or add them to ALLOWED with a reason (ADR-0088):\n{}",
        failures.join("\n")
    );
    // A scan that finds nothing has stopped working, not succeeded.
    assert!(seen >= 20, "only {seen} spawns found");
    // An entry excuses one spawn, never a later one that happens to match.
    for (k, used) in allowed_used.iter().enumerate() {
        assert_eq!(*used, 1, "ALLOWED entry must match exactly one spawn: {:?}", ALLOWED[k]);
    }
}

#[test]
fn the_scan_skips_comments_strings_and_test_items() {
    let text = r####"
// Command::new("in a comment")
/* Command::new("block") /* nested */ Command::new("x") */
fn a() { let s = "Command::new(\"in a string\")"; let r = r#"Command::new("raw") { "#; }
fn b() { let c = '{'; let q = '\''; let l: &'static str = ""; }
#[cfg(test)]
mod tests {
    fn t() { Command::new("in a test"); }
}
#[cfg(test)]
fn helper() { Command::new("test helper"); }
#[cfg(test)]
fn generic<A, B>(a: A, b: B) -> Vec<(A, B)> { Command::new("generic test helper"); vec![] }
fn allowed() {
    let mut c = Command::new("allowed");

    hide(&mut c);
}
fn prod() {
    Command::new("visible");
}
fn hidden() {
    let mut c = Command::new("git");
    crate::shell_env::no_window(&mut c);
}
fn shared() {
    let a = Command::new("first");
    let mut b = Command::new("second");
    no_window(&mut b);
}
"####;
    let found = scan(text, &["Command::new(\"allowed\")"]);
    assert_eq!(found.seen, 5);
    assert_eq!(found.allowed, vec![1]);
    let names: Vec<&str> = found.bad.iter().map(|(_, l)| l.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names[0].contains("visible"), "{names:?}");
    // One `no_window` covers one spawn, and the failure names the spawn
    // without one, not the one whose variable it hides.
    assert!(names[1].contains("first"), "{names:?}");
}
