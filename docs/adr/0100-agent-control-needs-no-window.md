---
status: accepted
---

# Agent control needs no Window

ADR-0063 decided that Rust carries out Agent control, because Agents on a Host must keep working while no app is attached. The calls that start or end a terminal, and those that touch notes, flags and Workspaces, were left in the Window. An unattended Agent could therefore read and prompt others, but not make a worktree or start a helper. A sleeping laptop was worse than none: its connection still looked alive, so calls waited for it and timed out.

Now the backend carries out every call itself, for local and Remote profiles, and does so even when a Window is attached. The one exception is `file open`, which needs a screen. It goes to any attached Client that shows the Profile and is refused with `no_app` when none answers.

Three parts are deliberate and may look surprising:

- **An Agent acts for the Profile, not for a Window.** A Workspace it opens is Opened in every attached Client, and one it closes is closed in all of them, unlike a close by the user (ADR-0097).
- **A Client that does not answer never blocks a call.** Closing or removing a Workspace asks the attached Clients about unsaved text and waits 3 seconds. Text in a Client that was away is offered there when it returns.
- **Session resume is a Host setting.** The Host now relaunches Agents by itself, so it cannot depend on a choice stored on one computer.

## Considered Options

- **Send the call to another attached Window, and explain the error when there is none.** Much smaller, but unattended work, the main use of a Remote profile, would still fail.
- **Use a Window when one is attached, the backend otherwise.** Rejected: two implementations to keep equal, and a sleeping laptop looks attached.
- **Refuse to close a Workspace while a Client may hold unsaved text.** Rejected: one sleeping laptop would block clean-up all night.
- **A limit on Agents started while nobody is attached.** Rejected: it would stop planned work, and the same Agents may do this while the user is there.

## Consequences

- What starting an Agent needs to know (its Task and resume arguments, its Handle prefix) is data that Rust and TypeScript both read.
- `pane watch` uses Rust's regular expressions, which have no lookaround or backreferences.
- Notes have a revision, so an outdated save is refused instead of replacing newer text.
- After a server restart, Agents still come back only once a Client attaches (ADR-0096).
