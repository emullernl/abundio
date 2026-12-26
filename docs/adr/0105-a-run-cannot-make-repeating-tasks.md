---
status: accepted
---

# A Run cannot make Repeating tasks

An Agent may make and manage **Repeating tasks** with the `abundio` command. As with the rest of **Agent control** (ADR-0054), nothing asks the user first: a task made this way is active at once, and the overview names the Agent that made it.

There is one limit. While a **Run** is going on, its Agent may change or pause only the task it is a Run of. It cannot make, resume, start, stop or delete any task. The same holds for the helpers it started, and for theirs, recorded as each pane is started. Nobody may be watching a Run, and it comes back again and again: a badly worded task that made a new task each time would multiply until the computer or the user's usage limit gave out. An Agent the user is talking to makes a task once, and says so.

## Considered Options

- **Make every task paused until the user resumes it.** Safe, but it adds a step to each task the user has just asked for, and no other Agent control call asks for approval. Rejected.
- **No limit during a Run.** Simplest, but unattended work could multiply itself. Rejected.
- **No changes at all during a Run.** Rejected: an Agent that finds there is little to do should be able to make its own task run less often, or pause it.
- **Keep the limit for as long as the Agent's conversation lasts.** Closes a gap, but a user who opens the Tab of a failed Run and asks for another task would be refused. Rejected.

## Consequences

- A Run may change everything about its own task, also in ways that make it cost more: more often, without its limits, with another text, or in another Agent. There is still only one task with one Run at a time, and the overview names the Agent that changed it.
- A helper that is still working after the Run has ended is no longer limited. This gap is accepted.
- A helper that a Run on this computer starts on a joined **Host** is not limited there: that Host does not know of the Run. The Run's own calls to a Host are. This gap is accepted too.
- An Agent that a Run prompts but did not start is not limited either: it is not known to act for the Run.
- The limit is a guard against accidents, not a security boundary: any process in a pane can already start Agents.
