# An Agent's own status sequence drives the status icon

Mistral Vibe 3 announces its state on the terminal with an escape sequence, OSC 7501: `ESC ] 7501 ; state=working:app=vibe ESC \`. The states are `working`, `blocked`, `done`, `idle` and `error`. Until now Abundio guessed the state from Vibe's title plus one hook (ADR-0047), which could not tell a failed Turn from a cancelled one, and needed two waits: 1.5 s for the hook after the title changed, and the Cancel check (ADR-0069) after an Escape.

So Abundio reads the sequence itself, a **Program status**: working → Working, blocked → Waiting, done → Ready, idle → Idle, error → Error, each at once. It is read for every Agent in agent mode, built-in or custom, so another Agent that adopts the sequence needs no work here. A plain shell's is ignored.

Once a pane has shown a Program status, every guess about that Agent session stands down: its title, the wait for the hook, the output-volume heuristic, the idle backstop and the Cancel check. The **Title status** of ADR-0047 stays as the fallback for an older Vibe.

Vibe's hooks now mainly say which session the pane is in, for Session resume (ADR-0050): `session_start` as it opens, so a session is known before its first Turn ends and after `/clear`, and `session_end` when the user quits.

## Considered Options

- **Keep the title, and add a title rule for `Task failed`.** Rejected: the failure suffix appears only in a blurred terminal, and both waits stay.
- **Hooks only.** Rejected for the reasons in ADR-0047, which still hold: no hook for a sent prompt, an approval or a cancel. Vibe also awaits each one, so a hook per step slows every Turn.
- **Answer Vibe's `7501;?` query.** Rejected: Vibe announces its state without an answer, and an answer would be typed into whatever reads the pane by then.
- **Read it in the Window too, as a prediction.** Rejected: Rust is the authority (ADR-0063) and sees the bytes first. A second parser would be one more thing to hold equal.
- **Register the session hooks for every Vibe.** Rejected: they exist from 3.1.1. An older one shows a startup warning for each hook type it does not know, and up to 3.0.0 at least it drops a `post_agent` that has a `match`.

## Consequences

- Hook provisioning asks `vibe --version` (cached per binary path and modification time, as for OpenCode, ADR-0045). From 3.1.1 it writes `post_agent` with `match = "main"`, `session_start` and `session_end`. An older Vibe gets the single `post_agent` of ADR-0047. When the version cannot be read, the set already in the file stays, or that single one is written when there is none: one slow start must not take away hooks that work. Typing `vibe` checks every time, so an upgrade while Abundio runs is noticed. A container's own Vibe is asked, never the Host's.
- `post_agent` and `session_end` no longer move the icon once a Program status was seen: a hook travels another way than the terminal's bytes and may arrive after the next Turn began. `post_agent` still carries the session id, which is all a Vibe from 3.0.0 up to 3.1.1 offers.
- `session_start` never moves the icon either, and does not switch the pane to hook-driven. With Vibe's `experimental_enable_tab_status` off, there is neither a sequence nor a title sign, and the output heuristic must go on working.
- Vibe sends `done` again when its title changes. A repeated end is ignored, so it does not bring back a Ready or Error the user has already seen.
- The session hooks fire only for a main session. A rewound session names the one it came from as its parent, so for these two events `parent_session_id` does not mean a Subagent. When an Agent runs `vibe` inside its own pane, the inner one's hooks are ignored, or the pane would change hands: in another Agent's pane because it shows no Program status, in a Vibe's because they name another session than the one the pane's Vibe opened.
- Several Abundio installs on one computer (the app and a local Abundio server) share one set of entries in Vibe's `hooks.toml`, because Vibe drops and reports a duplicate name. Whichever writes last replaces the others', and any install's relay serves a pane of either. Turning hooks off removes only an install's own entries, so the hooks stay when another install wrote them last. An entry whose relay script is gone is written again.
- An Escape that only closes a menu in Vibe no longer risks showing Idle, since nothing is guessed from the key.
