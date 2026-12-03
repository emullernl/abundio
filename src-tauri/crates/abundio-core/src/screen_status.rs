//! **Screen status** (ADR-0070): a status read from what an Agent draws on
//! its pane's screen, for what neither its hooks nor its title can say.
//!
//! Antigravity CLI (`agy`) fires no hook while an approval prompt ("Run this
//! command?", "Allow creation of this file?") waits, so during a Turn the
//! prompt on its Rust screen (`screen.rs`) turns the pane Waiting, and the
//! prompt going away turns it Working again. Only Rust has the screen, so
//! there is no TypeScript twin.
//!
//! The screen is read once its output has settled ([`SETTLE_MS`] after the
//! last read of output), not on every redraw: a TUI repaints in bursts, and a
//! frame read half-drawn could show no prompt. Output that never pauses (an
//! animation) is still read every [`MAX_UNREAD_MS`].

use std::sync::Arc;
use std::time::Duration;

use crate::event_sink::{Events, EventsExt};
use crate::status_machine::StatusConfig;
use crate::status_store::StatusStore;

/// Quiet time after the last output before the screen is read.
pub const SETTLE_MS: i64 = 200;

/// Longest a screen goes unread while its output never pauses.
pub const MAX_UNREAD_MS: i64 = 500;

/// How often settled screens are looked for.
const POLL: Duration = Duration::from_millis(100);

/// How many lines at the bottom of the screen a prompt is looked for in.
const PROMPT_LINES: usize = 24;

/// Reads a PTY's visible screen as text (`PtyManager::read_screen`), or
/// `None` when the PTY is gone.
pub type ScreenReader = Arc<dyn Fn(&str) -> Option<Vec<String>> + Send + Sync>;

/// Whether this Agent has a Screen status at all.
pub fn has_screen_status(agent: &str) -> bool {
    agent == "agy"
}

/// Whether the screen shows one of the Agent's prompts that wait for the
/// user. Antigravity's are matched by their shape, not their question, so
/// kinds not seen yet (MCP tools, the browser) are caught too: a line ending
/// in `?`, a numbered menu with the cursor on its first choice (`> 1. …`)
/// under it, and a last line starting `esc to cancel` (while it works, the
/// last line reads `? for shortcuts`). Seen on 1.5.23:
///
/// ```text
/// Run this command?
/// > 1. Yes, run command
///   2. Yes, and always allow in this conversation for commands that start with 'touch'
///   4. No, cancel
///
///   ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command
/// esc to cancel                                         accept-edits · Gemini 4 Hydrogen · high
/// ```
///
/// Its question tool (`ask_question`) draws the same shape; that one is
/// Waiting from its hook already.
pub fn prompt_shown(agent: &str, lines: &[String]) -> bool {
    if !has_screen_status(agent) {
        return false;
    }
    let end = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
    let lines = &lines[end.saturating_sub(PROMPT_LINES)..end];
    let Some((last, above)) = lines.split_last() else { return false };
    if !last.starts_with("esc to cancel") {
        return false;
    }
    // The cursor may be on any choice: the user moves it before answering.
    let Some(menu) = above.iter().rposition(|l| is_menu_cursor(l)) else {
        return false;
    };
    // The menu's first choice, then the question right above it.
    let Some(first) = above[..=menu].iter().rposition(|l| is_first_choice(l)) else {
        return false;
    };
    above[..first]
        .iter()
        .rev()
        .find(|l| !l.trim().is_empty())
        .is_some_and(|l| l.trim_end().ends_with('?'))
}

/// `N. ` at the start of `text`: a numbered choice.
fn numbered(text: &str) -> Option<&str> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    (digits > 0).then(|| &text[digits..]).and_then(|rest| rest.strip_prefix(". "))
}

/// A choice line with the menu's cursor on it: `> N. …`.
fn is_menu_cursor(line: &str) -> bool {
    line.trim_start().strip_prefix("> ").and_then(numbered).is_some()
}

/// The menu's first choice, the cursor on it or not: `> 1. …` or `  1. …`.
fn is_first_choice(line: &str) -> bool {
    let t = line.trim_start();
    t.strip_prefix("> ").unwrap_or(t).starts_with("1. ")
}

/// Read every settled screen of a Screen-status Agent into `status`, telling
/// each PTY's owning Window (if any) what changed.
pub fn listen(status: Arc<StatusStore>, read: ScreenReader, events: Events) {
    std::thread::spawn(move || {
        let config = StatusConfig::default();
        loop {
            std::thread::sleep(POLL);
            let now = crate::hook_apply::now_ms();
            for (pty, agent) in status.screens_settled(now, SETTLE_MS, MAX_UNREAD_MS) {
                let Some(lines) = read(&pty) else { continue };
                let shown = prompt_shown(&agent, &lines);
                if let Some(update) = status.screen_prompt(&pty, shown, crate::hook_apply::now_ms(), &config) {
                    for watcher in status.watchers(&pty) {
                        events.to_client(&watcher, "status-updates", vec![update.clone()]);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    const APPROVAL: &str = "\
> Run the shell command: touch made-by-agy.txt  (use your run command tool)

● Ran (touch made-by-agy.txt) (ctrl+o to expand)

Command
────────────────────────────────────────

Requesting permission for:
   touch made-by-agy.txt

Run this command?
> 1. Yes, run command
  2. Yes, and always allow in this conversation for commands that start with 'touch'
  3. Yes, and always allow for commands that start with 'touch' (Persist to settings.json)
  4. No, cancel

  ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command
esc to cancel                                                                    accept-edits · Gemini 4 Hydrogen · high
";

    const CREATE_FILE: &str = "\
Create file
────────────────────────────────────────

/tmp/outside/n
  1  +  hi
Reason: outside workspace

Allow creation of this file?
> 1. Yes, allow creation
  2. Yes, and always allow non-workspace access
  3. No, deny creation

  ↑/↓ Navigate · f full diff
esc to cancel                                                                    accept-edits · Gemini 4 Hydrogen · high


";

    const QUESTION: &str = "\
? Do you prefer tea or coffee?

Question
────────────────────────────────────────

Question 1/1: Do you prefer tea or coffee?

> 1. Tea
  2. Coffee
  3. Write-in...

  ↑/↓ Navigate · enter Select · esc Skip
esc to cancel                                                                    accept-edits · Gemini 4 Hydrogen · high
";

    const WORKING: &str = "\
> Run the shell command: sleep 25 (use your run command tool), then reply DONE.

○ Running (sleep 25) (ctrl+o to expand)

  Launched sleep	25 and waiting for it to finish.

────────────────────────────────────────
> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)
────────────────────────────────────────
  ● [11:12:39] sleep 25 running
────────────────────────────────────────
? for shortcuts                                                     auto · Gemini 4 Hydrogen · high · 1 task(s) · /tasks
";

    #[test]
    fn sees_antigravity_prompts_by_their_shape() {
        assert!(prompt_shown("agy", &screen(APPROVAL)));
        assert!(prompt_shown("agy", &screen(CREATE_FILE)));
        assert!(prompt_shown("agy", &screen(QUESTION)));
    }

    #[test]
    fn a_working_or_typing_screen_is_no_prompt() {
        assert!(!prompt_shown("agy", &screen(WORKING)));
        // The user typing a numbered question into the prompt box.
        let typing = "Why?\n> 1. do this?\n────\n? for shortcuts";
        assert!(!prompt_shown("agy", &screen(typing)));
        assert!(!prompt_shown("agy", &[]));
        assert!(!prompt_shown("agy", &screen("\n\n")));
    }

    #[test]
    fn needs_every_part_of_the_shape() {
        let no_question = APPROVAL.replace("Run this command?", "Run this command");
        let no_menu = APPROVAL.replace("> 1. Yes", "  1. Yes");
        // The question must be the line right above the menu.
        let far = APPROVAL.replace("Run this command?", "Run this command?\nRequesting more");
        let no_footer = APPROVAL.replace("esc to cancel", "? for shortcuts");
        for text in [no_question, no_menu, no_footer, far] {
            assert!(!prompt_shown("agy", &screen(&text)), "{text}");
        }
        // The question must sit above the menu, not below it.
        let below = "> 1. Yes\n  2. No\nReally?\nesc to cancel";
        assert!(!prompt_shown("agy", &screen(below)));
    }

    #[test]
    fn the_cursor_may_sit_on_any_choice() {
        let moved = APPROVAL
            .replace("> 1. Yes, run command", "  1. Yes, run command")
            .replace("  4. No, cancel", "> 4. No, cancel");
        assert!(prompt_shown("agy", &screen(&moved)));
        let moved = QUESTION.replace("> 1. Tea", "  1. Tea").replace("  2. Coffee", "> 2. Coffee");
        assert!(prompt_shown("agy", &screen(&moved)));
    }

    /// The approval at 45 columns (a narrow split or Fleet tile), seen on
    /// 1.5.23: the choices wrap and the footer drops its right part.
    const NARROW: &str = "\
Run this command?
> 1. Yes, run command
  2. Yes, and always allow in this
conversation for commands that start with
'touch'
  3. Yes, and always allow for commands that
start with 'touch' (Persist to
settings.json)
  4. No, cancel

  ↑/↓ Navigate · tab Amend · ctrl+g edit/expa
esc to cancel
";

    #[test]
    fn a_narrow_pane_still_shows_the_prompt() {
        assert!(prompt_shown("agy", &screen(NARROW)));
    }

    #[test]
    fn a_picker_under_an_old_question_is_no_prompt() {
        // The user's echoed prompt ends in `?`, then a picker opens mid-Turn.
        let picker = "> Why does the build fail?\n\nSelect model\n> 1. Gemini 4\n  2. Gemini 3\nesc to cancel";
        assert!(!prompt_shown("agy", &screen(picker)));
    }

    #[test]
    fn only_antigravity_has_a_screen_status() {
        assert!(has_screen_status("agy"));
        assert!(!prompt_shown("claude", &screen(APPROVAL)));
    }
}
