---
status: accepted (extends the Turn boundary of ADR-0018)
---

# A Turn extends over background Subagent tails

Agents can spawn **Subagents** (GLOSSARY.md) — Claude Code, Copilot, Codex and Qwen
emit subagent start/stop hooks; OpenCode runs child sessions with a `parentID`.
Background Subagents can **outlive the turn-finished hook**: Claude Code's `Stop`
fires when the main agent's turn ends, while `SubagentStop` for a background
subagent arrives asynchronously later. ADR-0018 defined the Turn as
prompt-submitted → turn-finished hook, and the status machine flipped the pane to
**Ready** on `Stop` — so a pane read "done" (and its Turn finalized) while
delegated work was still running. No agent's turn-finished payload carries a
"pending background work" flag, so Abundio must track Subagent lifecycles itself.

**Decision:** delegated work is the Turn's work. The status machine holds the pane
in **Working** while its Subagent set is non-empty — the turn-finished hook with
live Subagents defers Ready ("stop held") until the last `SubagentStop` drains the
set — and because Turn telemetry finalizes on the `→ Ready` transition
(ADR-0018), the Turn's duration and Working time naturally include the subagent
tail. No telemetry plumbing changes.

## Why not a display-only hold

The alternative was to keep the Turn boundary at the `Stop` hook and hold only the
icon. That requires decoupling `agentTurnTracker` from the `→ Ready` transition
(finalize on the hook `cause` even when the state stays Working) and creates a
state that cannot exist today: a Working pane with no open Turn. It also records a
duration the user would dispute — the Statistics overlay would say the Turn took
40 s while the pane visibly worked for six minutes. Working time that includes
delegated work is the truthful number.

## Consequences

- **A new prompt always cuts the extension short.** Turns never overlap; a
  Subagent surviving into the next Turn accrues its remaining time to the *new*
  Turn (accepted imprecision — no per-Turn subagent bookkeeping).
- **The 30 s idle backstop is suppressed while the Subagent set is non-empty.**
  Background Subagents produce no pane output, so output-quietness proves nothing;
  the backstop would silently defeat the hold. It resumes unchanged once the set
  is empty (still covering a dropped main `Stop`).
- **A lost `SubagentStop` must not wedge the pane.** The relay is fire-and-forget
  (`curl -m 2`); entries older than 30 minutes (`SUBAGENT_STALE_MS`; 2 hours while a
  Stop is held, see the amendment) are pruned by
  the periodic Tick, and session end / PTY exit / ESC-cancel / the next prompt
  clear the set instantly. Trade-off: a lost stop can show a stale amber spinner
  for up to 2 hours on an untouched pane; a shorter window would falsely flip
  long-running legitimate Subagents (deep research/review routinely run 10–20 min)
  to Ready — lying "done" is worse than lying "busy", since the user's next
  interaction clears the latter.
- **Ready — and its desktop notification — now means "everything finished",**
  including delegated work. That is the point.
- **A failed turn never resurrects.** `StopFailure` → Error clears the hold flag;
  Subagent stops afterwards only drain the set, never flip Error to Ready.
  Acknowledging that Error (click/keystroke) drops the **set** too, mirroring the
  ESC-cancel path: a failed Turn has no tail worth tracking, and an orphaned set
  would otherwise hold the *next* Turn's Stop as Working until `SUBAGENT_STALE_MS`
  (2h). A **mid-turn** failure is the exception — the Turn continues, so it keeps
  both the set and the hold. See ADR-0026.
- **Coverage is per-agent best-effort:** Copilot's built-in `general-purpose`
  agent emits no subagent hooks (its background tasks keep the old behavior), and
  Copilot identifies subagents by `agentName` only, so concurrent same-named
  subagents may release the hold early. Gemini's subagents are synchronous tool
  calls — no tail exists, nothing to hold.

## Amendment (2026-09-28): OpenCode child sessions

- **OpenCode 1.x: exclusion over all events, not a three-event allow-list.** Once a
  child session is in the live set, *every* event from it is either its stop
  (`session.idle` / `session.error` / `session.deleted`) or ignored. It is never a
  Pane transition. The allow-list only covered idle/error/deleted, so a child's
  `permission.replied` (and, with the 1.x vocabulary fix, its `session.status`)
  drove the pane. The check excludes known children rather than recognising the
  pane's own session, because a resumed session may never emit the
  `session.created` that would reveal the pane's own id.
- **OpenCode 2.x: the plugin classifies, and child asks count.** The 2.x TUI plugin
  knows which session is on screen and tags each event `self` or `child`
  (ADR-0045). A child's `session.execution.*` opens and closes its hold. As an
  exception to "a Subagent signal or nothing", a child's `permission.asked` or
  `form.created` puts the pane in **Waiting**, because the user must answer it
  either way. The replies resume the pane.

## Amendment (2026-12-12): the Subagent count, the stale prune, and forgetting

Until now a held pane looked exactly like a Working one, and nothing said how many
Subagents ran (ABUNDIO-37). Still no new state and no change to notifications, the
Attention count or Turn telemetry, but:

- **A number on the status icon.** The **Subagent count** sits at the icon's
  upper-right corner in white (the text colour on a light theme), from 1 up, `9+` from ten, in whatever
  state the pane is. Always the upper one: the lower one belongs to the Status badge
  on a Tab or Workspace (ADR-0033), and one place everywhere is easier to learn. It replaces this ADR's plan of "no new glyph". Orbiting dots,
  one per Subagent, were considered and dropped: a number reads faster and needs one
  rule instead of two.
- **It rolls up.** A Tab, a Workspace, the Navigator and the Orchestrator badge show
  the sum over their Agents. An Overview bar tile shows the sum over the Agents in
  its state.
- **A held pane looks held.** The number pulses. The ring keeps turning and stays
  amber: work is still going on, and it is never taken for Ready. A ring standing
  still was tried and dropped.
- **Two limits for a lost stop.** The prune runs in every state, since the count is on
  screen in Waiting and Error too. It drops a Subagent 30 minutes after it started
  (`SUBAGENT_STALE_MS`), or 2 hours while the pane's Stop is held for its Subagents
  (`SUBAGENT_HELD_STALE_MS`): there the prune turns the pane Ready, and a Subagent that
  simply runs long must not make it look done. Trade-off: after a lost stop a held pane
  can show Working for 2 hours, which Forget running subagents ends. The limits are age
  since the start, not inactivity; only a repeated start of the same Subagent restarts
  its clock.
- **Forget running subagents** (the pane menu and the Agent menu) empties the set at
  once. It settles the pane as a real last stop would.
- **The next prompt does not clear the set**, whatever the consequences above say: it
  clears only the hold, so survivors still hold the next Stop. And **only** a new
  prompt clears the hold. A Working that does not start a Turn (an answer to a
  Subagent's permission prompt) keeps it, or the pane would spin as if the Agent were
  back at work and reach Ready only through the 30 s idle backstop.
- **Accepted: OpenCode 1.x.** It tells a child session's events apart by the child
  being in the set. A child that was pruned or forgotten while it still ran has its
  events read as the pane's own, so the pane can turn Ready or Error early.

## Amendment (2026-12-13): the Agent's own list decides, and silence replaces age

A limit on age was wrong in both directions: a Subagent that simply ran long was
dropped, and one whose stop was lost held its pane for hours (ABUNDIO-38). Each Agent
was run live, or against a fake model, to see what it really sends. What this ADR says
at the top is no longer true: four Agents do say which Subagents still run.

- **The Agent's own list is the authority** for Claude Code, Qwen Code and Grok Build
  (the background work in `Stop`) and OpenCode 2.x (Abundio's plugin reads it from the
  TUI and sends it on every change, then once a minute). Those Subagents have **no time
  limit**. The list in `Stop` replaces the set. The one in `SubagentStop` only removes:
  it still holds the Subagent that is stopping, and a list that arrives late must not
  bring back one that finished. And it removes only those an earlier list named:
  Claude Code lists background work only, so a Subagent it runs in the foreground is
  in no list. The same goes for a `Stop` list while a workflow runs, whose Subagents
  it does not name.
- **A missing or unreadable list means unknown, never none.** Nothing is dropped. The
  limit below applies only when a Turn ends without a list and this session never sent
  one. There are no version checks: what the Agent sends decides.
- **A list may miss a Subagent that has only just started, once.** Grok sends an empty
  list about a second after it started one. A Subagent younger than 10 seconds that no
  list has named is spared the first time, and is then under the limit until a list
  names it or leaves it out again.
- **Elsewhere one limit: 2 hours without a sign of life** (`SUBAGENT_SILENCE_MS`). It
  replaces the two limits on age. Any message from a Subagent's own session restarts
  its clock. For Codex that took a hook on every tool call, so the relay passes on only
  a Subagent's, at most one a minute for each, without making the Agent wait. Codex asks
  the user once to review the new hooks. Kimi Code gives no sign of life, so there it is
  2 hours after the start.
- **Copilot** Subagents are counted by `agentId` (by name on versions without it). Its
  hooks say nothing of one that failed or that the user stopped, but the session file it
  names in `subagentStart` (`events.jsonl`) does. While Subagents run, Abundio reads what
  was added to that file every 2 seconds (`copilot_log.rs`): an end there drops the
  Subagent, and one that still runs has no time limit. A hook on every tool call was
  built first and dropped: Copilot waits for its hooks, and on Windows each one starts
  PowerShell. The file is not an official interface, so it never adds a Subagent, and
  without it the 2 hours apply.
- **Copilot in a container** keeps the hook on every tool call, since its file cannot be
  read from outside, and the relay there is the shell one. There a failed Subagent is
  known only from what Copilot tells its main Agent, by a name the hooks do not carry, so
  the one whose last message was an error is dropped, if exactly one fits.
- **Codex** sends no stop for a Subagent that is closed or that failed. A closed one is
  read from the tool call that closed it; a failed one waits for the limit. One that is
  given more work after it stopped sends no new start, so its prompt counts as one.
- **Kimi Code** Subagents are followed by the `tool_call_id` of the call that started
  them, since its Subagent hooks carry no id and skip failures. Its `StopFailure` and
  `Interrupt` do not say whose they are, so they are ignored while Subagents run.
- **A start can come after the end of the Turn** (seen with Codex and Copilot, whose
  hooks overtake each other). On a Ready pane it counts as Held for Subagents, so the
  last stop turns the pane Ready again. Before, it stayed on Working until the 30 s idle
  backstop.
- **Accepted: no limit also means no way out but the next list.** If the user stops a
  listed background Subagent by hand and the Agent starts no new Turn, the pane stays
  on Working until the next prompt or **Forget running subagents**.
- **A Subagent's own messages never move the pane**, except a permission request and
  its answer. Before, the end of a Grok Subagent's session reset the whole pane and
  its session id could replace the pane's own.

When in doubt the pane stays busy: a false Ready is the worse mistake, and **Forget
running subagents** ends a false Working. A sign that the count is unsure was
considered and left out.
