# Every program Abundio starts in the background starts without a console window, enforced by a source scan

On Windows, a console program (`git.exe`, `ssh.exe`, `hostname.exe`, …) started from a GUI app gets its own visible console window unless it is started with the `CREATE_NO_WINDOW` creation flag. Abundio's Incoming check ran `git fetch` without it, so a black window flashed every time it ran. A few spawns already set the flag, each with its own `cfg(windows)` block.

So every process Abundio starts itself (not the shells in its PTYs, which ConPTY gives a pseudo console) goes through one helper, `shell_env::no_window(&mut Command)`. It sets the flag on Windows and does nothing on other platforms. It is applied to every production spawn, including ones that only run on macOS or Linux, so the rule has no exceptions to remember.

## Considered Options

- **A test that spawns a child on Windows and checks it has no console.** Rejected: it needs a helper binary, runs only on Windows CI, and says nothing about spawns that skip the helper. Rust's `Command` has no getter for creation flags, so a plain unit test cannot read the flag back either.
- **A constructor (`background("git")`) instead of a helper on an existing Command.** Rejected: a helper fits the builder chains already in the code, and the scan can check it just as well.

## Consequences

- `background_spawn_scan` (a test in the desktop crate) reads the production source of every crate, skips `#[cfg(test)]` modules, and fails when a `Command::new` is not followed by `no_window` within a few lines, unless the file and program are on its short allowlist with a reason. Each allowlist entry must match exactly one spawn, and each `no_window` covers only one.
- A new spawn either calls `no_window` or adds an allowlist entry that says why it needs a console.
- ssh to a Host hides its console only in Batch mode. An Interactive connect keeps it on Windows: there the askpass helper (a `sh` script) cannot run and Windows' own OpenSSH may ignore `SSH_ASKPASS_REQUIRE`, so ssh asks for a password or host key in its console window. It is on the allowlist for that reason.
- Opening an IDE stays out of scope and on the allowlist, although on Windows a `.cmd` launcher (VS Code's `code.cmd`) may still flash a window.
