# Lumo's status comes from its progress sequence and one hook

Lumo Code has no hook for an approval prompt, a cancel or a failed reply, and it does not send OSC 7501 (ADR-0090). It does tell the terminal how far it is, with the progress sequence many terminals draw as a bar: OSC 9;4 (`ESC ] 9 ; 4 ; <state> ST`). Lumo sends `3` while a Turn runs, `4` while it waits for an approval or an answer, and `0` when the Turn is over. It sends it in every terminal, with no setting to turn on.

So Abundio reads that as a **Progress status**: busy → Working, paused → Waiting, at once. The `0` does not say how the Turn ended. Lumo's `turn_end` hook does: Lumo runs it only for a finished reply, and waits for it before it sends the `0`. With it the end is Ready. Without it, Abundio waits 1.5 s for a late hook, and then shows Idle: the reply was cancelled or it failed.

`turn_end` by itself does not show Ready. With a message queued, Lumo goes from one reply to the next with no `0` between them, and each reply would flash Ready and send a notification.

The sequence is read only in agent mode and only for Lumo. Build tools, package managers and other Agents draw progress bars with it, and theirs do not mean that a Turn runs.

## Considered Options

- **Set `HC_TERMINAL_ID` in the pane.** Lumo then reports its state to the terminal in more detail, over another sequence, made for another product's terminal. Rejected: it claims that Abundio is that terminal. Every other program in the pane sees the variable too, and the meaning of the report is not ours to rely on.
- **Hooks only.** Rejected: `user_prompt` and `turn_end` cannot show an approval, a question, a cancel or a failure, so a cancelled Turn would stay Working. Tool hooks would say more, but Lumo waits for each one, which slows every step.
- **The title.** Lumo animates a star before its title while it works, and holds it still for everything else. Rejected: it says less than the progress sequence. Abundio drops the star where it shows the title, or every list of panes would change twice a second.
- **Read the failure from the screen** (as ADR-0070 does for Antigravity's prompts), to show Error. Rejected: the text of an error is not a fixed shape, and a wrong Error is worse than Idle.
- **Show Idle at the end of every Turn when no hook is heard.** Rejected: with hooks off or broken, a finished reply would never be noticed. Ready for a Turn the user cancelled is the smaller mistake.

## Consequences

- A failed reply shows as Idle, not Error. The guide says so.
- Once a pane has shown a Progress status, the output heuristic, the idle backstop and the Cancel check stand down, as for a Program status. With `LUMO_NO_PROGRESS` set there is none: the pane stays on the output heuristic and `turn_end` moves nothing. If Lumo one day sends OSC 7501, that takes over.
- "No hook heard" is per agent session: any hook of the pane's own Lumo counts, and `session_start` comes as it opens.
- When an Agent runs `lumo` in its own pane, the inner one's hooks arrive with that pane's id. In another built-in Agent's pane all Lumo hooks are ignored. A custom Agent may wrap Lumo: its pane becomes a Lumo pane at the first `user_prompt` that comes while the pane itself shows a busy progress, which an inner `lumo -p` never does. In a Lumo pane, a session that starts while the pane's own is open and at work is an inner run, and is ignored until it ends. One that starts while no Turn runs is the pane's next Lumo, after one whose `session_end` was lost. With no Progress status (`LUMO_NO_PROGRESS`) the pane's own hooks tell whether its Turn is at work: from its `user_prompt` to its `turn_end`. The pane's own `session_end` forgets every inner run, also one whose end was lost. An unknown session id that was never announced with a start is the pane's own Lumo after a fork or a rewind, which starts no session. If the pane's Lumo was opened before its hooks were installed, the first session Abundio hears of is taken as the pane's.
- The user's own `turn_end` hook can send Lumo back to work in the same Turn, with no sign to us. A question or a Cancel key after that makes the end Idle again. A reply that then fails by itself still shows as Ready. A time limit on the hook would be worse: Lumo runs hooks one after the other, so a slow one of the user's would turn finished replies into Idle.
- The relay sends only the session id of a Lumo hook. `session_end` carries the whole conversation, which Abundio has no use for and must not keep or log.
- Lumo reads an exit code of 2 from a `user_prompt` hook as "block this prompt", and `sh` exits with 2 when the script is missing. So the hook command always ends with 0 on macOS and Linux: a hook left behind after Abundio is gone blocks nothing.
- Lumo's `hooks.json` may be a list, or an object keyed by event in the spelling of Cursor or Claude Code. Abundio's entries go into the layout the file has.
- Lumo reads skills only in its own folder, so the Abundio skill gets a second link there, beside Claude Code's.
