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
fn code_only(text: &str) -> String {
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
fn test_items(code: &str) -> Vec<Range<usize>> {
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
            // The item ends at `;` (or a field's `,`) before any brace, at
            // its matching `}`, or at the `}` of the block around it.
            let (mut depth, mut parens) = (0usize, 0usize);
            while i < b.len() {
                match b[i] {
                    b';' if depth == 0 => break,
                    b',' if depth == 0 && parens == 0 => break,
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

/// Production `Command::new` calls not passed through `no_window`, as
/// `(line number, line)`.
fn unhidden_spawns(text: &str) -> (usize, Vec<(usize, String)>) {
    let code = code_only(text);
    let tests = test_items(&code);
    let lines: Vec<&str> = code.lines().collect();
    let originals: Vec<&str> = text.lines().collect();
    let mut seen = 0;
    let mut bad = Vec::new();
    let mut offset = 0;
    // Each `no_window(` covers one spawn: (line, column) of those taken.
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let mut from = 0;
        while let Some(p) = line[from..].find("Command::new") {
            let at = offset + from + p;
            from += p + "Command::new".len();
            if tests.iter().any(|r| r.contains(&at)) {
                continue;
            }
            seen += 1;
            let mut hidden = false;
            'search: for (k, l) in lines.iter().enumerate().take((n + 1 + REACH).min(lines.len())).skip(n) {
                for (col, _) in l.match_indices("no_window(") {
                    if !taken.contains(&(k, col)) {
                        taken.push((k, col));
                        hidden = true;
                        break 'search;
                    }
                }
            }
            if !hidden {
                bad.push((n + 1, originals[n].trim().to_string()));
            }
        }
        offset += line.len() + 1;
    }
    (seen, bad)
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_background_spawn_hides_its_console_window() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    for krate in std::fs::read_dir(root.join("crates")).unwrap().flatten() {
        let src = krate.path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    let mut seen = 0;
    let mut failures = Vec::new();
    let mut allowed_used = vec![0; ALLOWED.len()];
    for file in files {
        let rel = file.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&file).unwrap();
        let (n, bad) = unhidden_spawns(&text);
        seen += n;
        for (line, src) in bad {
            match ALLOWED.iter().position(|(f, piece, _)| *f == rel && src.contains(piece)) {
                Some(k) => allowed_used[k] += 1,
                None => failures.push(format!("{rel}:{line}: {src}")),
            }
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
    let (seen, bad) = unhidden_spawns(text);
    assert_eq!(seen, 4);
    let names: Vec<&str> = bad.iter().map(|(_, l)| l.as_str()).collect();
    assert_eq!(bad.len(), 2, "{names:?}");
    assert!(names[0].contains("visible"), "{names:?}");
    // One `no_window` covers one spawn: the first takes it, the second has none.
    assert!(names[1].contains("second"), "{names:?}");
}
