# A cancel key starts a check instead of setting Idle

> Amended by ADR-0090: an Agent that has shown a **Program status** says itself when a Turn was cancelled, so a Cancel key starts no check there.

A bare Escape or Ctrl+C in an agent-mode pane used to set the pane Idle at once (one Escape for Claude, Gemini, Qwen and Vibe; two within 750 ms for the rest), and Ctrl+C did nothing. But Escape often only closes a menu or a suggestion list, and a hook-driven pane has no way back to Working until the next prompt, so the icon lied for the rest of the Turn. A status from hooks alone is not possible either: Claude Code, Codex, Gemini, Copilot and Qwen send no hook when the user cancels (only Kimi, Grok and OpenCode do). So a **Cancel key** now starts a **Cancel check**: three seconds with no output after the key turn the pane Idle; output that still arrives three seconds or more after the key means the Agent carried on (the redraw of a closing popup comes at once and does not count); any hook ends the check and wins. The per-Agent Escape press counts are gone.

Rust detects the key in the bytes the PTY receives (`StatusStore::input`), so keys sent through Agent control and on a remote Host count too, and the idle scan settles the check. The Window no longer predicts a cancel; the Idle reaches it from Rust 3–5 s after the Agent goes quiet.

## Consequences

An Agent that draws nothing at all while busy, and has no Title status, can still settle to Idle by mistake. Claude Code's and Codex's spinners keep drawing during tool runs, so this is accepted.
