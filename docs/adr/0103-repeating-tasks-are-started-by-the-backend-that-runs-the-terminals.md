---
status: accepted
---

# Repeating tasks are started by the backend that runs the terminals

Until now every Agent was started by a Window: it created the Tab, built the Agent's arguments and asked for the PTY. A **Repeating task** must also run on a **Host** with no Client connected. So the scheduler, the task's state and its history live in the core crate, and the backend starts each **Run** itself: the desktop app for a local Profile, the Abundio server for a remote one. There is one launch path, also when a Window is open. Windows only show the state and send changes.

Three parts are deliberate and may look surprising:

- **On a Host, a Workspace counts as open while it is on its Profile's restore list** (ADR-0052), not while a Client holds it (ADR-0097). That list means that the user has not closed it, so tasks go on after the app quits and after the Host restarts. Close Workspace stops them; a Profile switch does not. On the desktop a live Window must have the Workspace open, because its terminals end with that Window.
- **A Run that is late is skipped, never caught up.** After a night's sleep the computer would otherwise start many Agents at once.
- **A closed Workspace is never opened for a Run.** Opening one starts every Agent it remembers.

## Considered Options

- **Let a Window start each Run.** Much smaller, because that code exists. Rejected: on a Host, tasks would stop whenever the app is closed, which is where unattended work is most useful.
- **A Window when there is one, the backend otherwise.** Rejected: two launch paths would drift apart, and the one without a Window would be the least used and least tested.
- **Use the system's own scheduler** (cron, launchd, Task Scheduler). Rejected: it differs per system, and it knows nothing of panes, Agent status or an earlier Run that is still busy.
- **Count a Host's Workspace as open only while its terminals run.** Rejected: after a restart of the Host, every task would silently wait for someone to connect.

## Consequences

- What a launch needs to know about an Agent (its task arguments) must be known in Rust as well. Both languages read it from one list, `agents.json`.
- A PTY can be started with no Client. The rule that ends a PTY whose Client is gone does not apply to a Run on a Host.
- A Run is claimed in the database before it starts, so two Abundio processes on the same data never both start it.
- What the user must know about a Host's Runs is kept until an app connects.
