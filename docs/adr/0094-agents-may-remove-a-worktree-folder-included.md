# Agents may remove a worktree, folder included

Agents could make a worktree (`worktree new`, ADR-0056) but not clean one up. `workspace remove` never deletes a file or folder (ADR-0079), so they ran `git worktree remove` themselves and left a dead Workspace behind. Agent control now has `worktree remove <name> [--force]`. It deletes the Linked worktree's folder and its Workspace and keeps the branch. It is the first Agent control call that deletes files.

Nobody is asked to confirm, as everywhere in Agent control (ADR-0054). So what could lose work is refused instead. Without `--force` it refuses uncommitted changes, commits that no branch or tag reaches, a git state that cannot be read or is halfway through a rebase or merge, submodules (their commits go with the worktree), another worktree inside the folder, and busy work. With or without `--force` it refuses a folder another Workspace uses (of any Profile), unsaved edits, the caller's own Workspace, a main folder, anything that is not a Linked worktree, and a locked worktree. Commits on a branch never block it, because the branch stays.

The deletion is the Host's background removal (ADR-0068), so every Window shows "Removing…" and the Host finishes the job. The call waits for the end, up to 30 minutes. Interrupting it ends the wait, not the deletion. A failure is told to the caller only.

## Considered Options

- **Let `workspace remove` delete the folder too.** Rejected: that it never deletes a file is a promise users and Agents rely on.
- **Leave it to `git worktree remove`.** Rejected: it knows nothing of busy Agents or unsaved edits in that Workspace.
- **Only worktrees an Agent made.** Rejected: Abundio does not record who made a worktree, and one made with plain git could never be included. The skill tells Agents to remove only worktrees they made or the user named.
- **Refuse uncommitted changes even with `--force`.** Rejected: an Agent would get stuck on stray files, and plain git allows it anyway.

## Consequences

- Reach is that of `workspace remove`: the caller's Profile, and for a pane in a Container workspace only what it can reach (ADR-0072). It works from plain shells too.
- Files git ignores, such as `.env`, go with the folder without a warning, as with the app's Remove worktree.
- A container can write git's records and the worktrees folder it has mounted, so neither may decide what the Host deletes. Only the Workspace's own folder is deleted, and one reached through a link inside a folder a container can write is refused, also with `--force` and from the sidebar.
