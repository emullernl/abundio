---
status: accepted
---

# Worktree removal runs in the background, and Rust finishes it

Remove worktree used to cover the whole app with a progress modal until the folder was gone. The prune already ran on a worker thread, so only the modal kept the user waiting, sometimes for minutes on a folder with `node_modules`. We decided that a removal runs in the background. The Host (the core crate) keeps the set of **Removing worktrees** per Profile, tells every Window of the Profile about it, and finishes the job itself on success.

- **Folder first, git's record last.** libgit2's `Worktree::prune` with `working_tree(true)` deletes git's admin record (`.git/worktrees/<name>`) *before* the folder. In the background that matters: partway through, git no longer lists the worktree, the worktree sync takes that as an outside removal and deletes the Workspace, and a failure halfway leaves a half-deleted folder git no longer tracks. So we delete the folder ourselves and then prune with `working_tree(false)`. A failure at any point leaves git still listing the worktree, so the row comes back and Try again finishes the job. The worktree sync also skips a Removing worktree.
- **ADR-0017's order stays.** The terminals stay alive until the folder is gone, so a failed removal loses nothing. This is the same on every OS. On Windows, a folder that is a running shell's current folder cannot be deleted, so a removal there may fail with terminals open. The user can Close Workspace and Try again. We chose this over killing terminals first on Windows, which would turn every failure there into a lost session.
- **Rust tears down on success.** The Host deletes the Workspace record and kills the Workspace's PTYs, then tells the Profile's Windows, which only drop their own view state (stores, File windows). We rejected leaving this to the Window that started it: that Window may close meanwhile, and on a remote Host, where PTYs outlive the app, nothing would be left to stop the terminals.
- **Only the starting Window reports a failure.** It shows the error with Try again. Other Windows just see the row come back.
- **Quit asks first, and only for the local Host.** If a removal is running on the local Host, Quit first asks Wait / Quit anyway / Cancel, before the unsaved-edits and busy-work checks (ADR-0016, ADR-0034). On Wait, the app quits once the last removal ends, and then runs those checks. If a removal fails while the app waits, the quit is cancelled so the user sees why. Cmd+Q while waiting asks again. A removal on a remote Host runs on the server and finishes without the app, so it never holds up a quit.
- **After Quit anyway**, nothing is deleted on the next start. The folder may be half gone while git still lists it. The worktree sync's existing rules apply, and a Workspace whose folder is gone shows as a Missing folder (ADR-0053).

## Considered Options

- **Keep the modal, make it smaller.** Rejected: the user still cannot work in another Workspace.
- **The starting Window finishes the teardown** (as first planned). Rejected for the reasons above.
- **A per-Window removing state.** Rejected: another Window could open the worktree while its folder is being deleted, and the quit dialog (in Rust) could not see it.
