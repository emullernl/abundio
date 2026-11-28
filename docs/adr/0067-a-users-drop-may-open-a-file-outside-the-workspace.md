---
status: accepted
---

# A user's drop may open a file outside the Workspace folder

A **File open drop** lets the user drag a file from Finder, the desktop or another app into a Workspace to open it. People drop files from Downloads or another repository, so we let a drop open any local file as an **Outside file**, edited, watched and restored like one inside the folder. Every other way in stays inside: an Agent's `abundio file open` (ADR-0058), **File windows** (ADR-0046) and the Orchestrator tabs an Agent opens are still checked by Rust against the Workspace folder.

The difference is who chose the file. An Agent's request can come from text the Agent read, so it must not be able to put `~/.ssh` on screen; a drop is the user's own hand on a file they already see in their file manager.

- **The Orchestrator view** gets its own command for a dropped file, which takes any absolute path. The checked command used for Agents is unchanged, so the drop cannot widen it.
- **Where it is enforced.** Agents never reach these commands: `/control` has no route to them. The window code decides what is a drop, and Rust refuses the drop-only Orchestrator command from a **File window** (it renders file content and must not keep an arbitrary path in the Profile's tabs).
- **Outside files are watched one by one**: a non-recursive watch on the file's folder, filtered to that file. Watching the whole folder recursively could mean watching a home folder.
- **Remote Profiles and joined Hosts open nothing** from a drop: the dropped file is on this computer, the Workspace's files on another.

## Considered Options

- **Only files inside the Workspace folder.** Rejected: the most common drop source (Downloads) would be refused.
- **Copy the file into the Workspace folder.** Rejected: it changes the user's project as a side effect of looking at a file.
