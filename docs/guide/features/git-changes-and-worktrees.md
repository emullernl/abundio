---
title: Git changes and worktrees
description: See what changed in a Workspace, read diffs and commits, pull new commits, and work on several branches at once with git worktrees.
sidebar:
  order: 8
---

When a Workspace's folder is a git repository, Abundio shows what changed in it, the recent commits, and whether someone pushed new commits to your branch. It also lets you add and remove **git worktrees**: extra folders of the same repository, each with its own branch checked out. Each worktree is a Workspace of its own, so different Agents can work on different branches side by side.

Abundio reads git, but it changes very little. It never stages, commits, pushes or discards for you. The only git changes it makes are a fast-forward **Pull**, **Resolve & stage** on a merge conflict, and adding or removing worktrees. Everything else you do in a terminal, or ask an Agent to do.

![The git changes panel](../images/git-changes.png)

## Open the git panel

The git panel is the **Git changes** tab of the right sidebar.

- Press **Cmd+Shift+G** (macOS) / **Ctrl+Shift+G** (Windows/Linux) to show or hide it.
- Or click the Git changes icon at the top of the right sidebar.

The panel always shows the Active workspace. Below the tab are two sections that stay in place whatever tab is open: **Commits** and **Pull Requests** (see [Pull requests](pull-requests.md)). Click a section's header to fold it, and drag the line above it to resize it.

## Changed files

The top of the panel shows:

- The **base branch** the Workspace is compared against (for example `main`). Click it to pick another branch, or **Auto-detect** to let Abundio choose. This only changes what the panel compares against; it does not switch your branch.
- The number of changed files and the lines added and removed.
- A button to switch between a tree of folders and a flat list. The choice is the same for every Window.
- **Refresh**. The panel also updates by itself when files change.
- The branch you are on.

Changed files are grouped into sections:

| Section | What it lists |
| --- | --- |
| **Conflicted** | Files with merge conflicts. Only shown during a conflict. |
| **Against main** (your base branch) | What your branch has committed since it left the base branch. |
| **Staged** | Changes added with `git add`, not yet committed. |
| **Unstaged** | Edited files you have not staged. |
| **Untracked** | New files git does not know yet. |

A file can be in more than one section, for example when it is committed on the branch and edited again.

Click a file to open its **diff** (the old and new text side by side) in a pane. Right-click a file for more: **Open Diff**, **Open File**, **Open Diff in Separate Window**, **Open File in Separate Window**, **Reveal in Finder** (Explorer on Windows, the file manager on Linux), **Copy Relative Path** and **Copy Path**. This menu never changes anything in git.

When a merge, rebase, cherry-pick or revert is in progress, a line at the top says so and names the command that finishes it, such as `git rebase --continue`.

### Merge conflicts

Clicking a file in **Conflicted** opens the file itself, ready to edit, with a toolbar above it. The toolbar lets you jump between conflicts, accept all of the current or all of the incoming side, and open a **merge view** that shows the two sides (and, if you like, their common ancestor) above the file. When no conflict markers are left, **Resolve & stage** saves the file and stages it. Finishing the merge or rebase stays with you, in a terminal.

## Commits

The **Commits** section lists the Active workspace's recent history, newest first (up to 200 commits).

- A divider named after the base branch splits the list. Above it are the commits your branch adds; below it is history the base branch also has. The header says how many commits you are ahead, such as "3 ahead of main".
- Each row shows the subject, the author's initials and how long ago it was made.
- Click a commit to see the files it changed. Click a file to open a read-only diff of what that commit did to it.
- Right-click a commit for **Copy Hash** and **Open on GitHub**.

### Incoming and outgoing commits

When your branch tracks a branch on a remote (its **Upstream**, such as `origin/feature-x`), the top of the Commits section shows:

- **↓N incoming**: commits on the Upstream you do not have yet, for example ones a teammate pushed. They are listed above your own commits.
- **↑N outgoing**: your commits the Upstream does not have yet, that is, what a push would send.
- **Up to date with origin/…** when there is nothing either way.
- **Diverged** when there are both. Abundio cannot fix that for you: rebase or merge in a terminal.

The **⟳** button checks now. The same ↓N appears on the Workspace's row in the left sidebar and in the Status bar.

To check, Abundio fetches from the remote with your own git setup, without ever asking for a password. By default it checks every 30 minutes while the Window has focus, when the Window comes back into focus, and every 2 hours in the background. Change this in **Settings ▸ GitHub ▸ Incoming Commits** (Off, or every 5, 15, 30 or 60 minutes). With Off you can still check and pull by hand.

### Pull

Click **Pull** (or the ↓N chip) to bring your branch up to date. Abundio fetches first, then moves your branch forward to include the incoming commits.

A Pull is always a **fast-forward**: it never merges, rebases or stashes. It is refused, with the reason, when:

- the branch has **diverged**,
- a merge or rebase is in progress,
- the branch has no Upstream, or you are not on a branch,
- an incoming commit changes a file you have uncommitted edits in. Commit, stash or discard those first. Uncommitted edits to other files are kept.

If an Agent is working in the Workspace, Abundio asks before it pulls, because pulling changes files under the Agent.

## Worktrees

A **worktree** is a second (or third…) folder of the same repository, with a different branch checked out. With worktrees, two Agents can work on two branches at the same time without getting in each other's way.

In Abundio, each worktree is its own Workspace. The Workspaces of one repository are grouped together in the left sidebar as a **Worktree set**: the **Primary worktree** (the repository's main folder) first, then its **Linked worktrees**. The group appears as soon as two worktrees of one repository are Workspaces. Worktrees made outside Abundio (for example with `git worktree add`) show up in the sidebar by themselves.

### Add a worktree

1. Right-click the main repository's Workspace in the left sidebar and choose **Add worktree…**, or press **Cmd+Shift+B** (macOS) / **Ctrl+Shift+B** (Windows/Linux).
2. Type a **Branch** name. If a local branch with that name exists, it is checked out. If it exists only on `origin`, a local branch is made from it. Otherwise a new branch is made from the main folder's current commit.
3. Check the **Folder**. By default it is `../<repo>.worktrees/<branch>`, next to your repository. The folder must not exist yet.
4. Under **Launch with**, pick **New Terminal** or an Agent to start in the new worktree.
5. Click **Create worktree**.

The new worktree opens as a new Workspace.

It starts out comparing against the same [base branch](#changed-files) as the main repository's Workspace: if that one compares against `develop`, so does the new worktree, and if it is on **Auto-detect**, so is the new one. This also goes for worktrees made outside Abundio, by an Agent, or added with **New Workspace** (in a [Joined profile](remote-hosts.md), a folder added with **New Workspace** starts on **Auto-detect**). The base branch is copied once, when the worktree is added. You can change it for each worktree afterwards, and changing it for the main repository leaves the existing worktrees as they are.

:::tip
Worktrees do not copy files git ignores, such as `node_modules` or `.env`. In **Workspace settings** of the main repository (right-click its row ▸ **Workspace settings…**), fill in **Worktree setup commands**, one command per line, for example `pnpm install`. Abundio types them into the first terminal of every worktree you add in the app, before the Agent you chose starts. Each line runs on its own, so a failing line does not stop the rest; join lines with `&&` if it should.
:::

A [New task](new-task.md) can also start an Agent in a new worktree.

### Fold a Worktree set

Right-click the Primary worktree and choose **Fold worktrees** to hide its Linked worktrees. The Primary's row then shows the combined status of the hidden ones and how many there are, so an Agent that needs you never disappears. A small ring marks uncommitted changes in a hidden worktree. Choose **Unfold worktrees** to show them again.

### Remove a worktree

Right-click a Linked worktree and choose **Remove worktree…**.

- This **deletes the worktree's folder from disk**. The branch is kept.
- If the folder has uncommitted changes, the confirmation says they will be lost.
- The removal runs in the background. The row shows "Removing…" and you cannot open the Workspace meanwhile. Its terminals and Agents keep running until the folder is gone.
- If the removal fails, the Workspace comes back and Abundio tells you why, with **Try again**.

Agents can remove a worktree too, with `abundio worktree remove <name>`, when [Let agents control panes](../reference/settings.md#agents) is on. You see the same "Removing…" on its row. If you are in that Workspace, you are taken to the repository's main one, as when you remove it yourself. Abundio refuses when that could lose work: uncommitted changes, commits that no branch or tag holds, submodules, another worktree inside the folder, or an Agent or command still busy there. An Agent can override those with `--force`, and is told to do so only when you ask. It can never remove a worktree with unsaved edits in Abundio, its own worktree, a folder another Workspace uses, or a repository's main folder.

A worktree removed outside Abundio, for example with `git worktree remove`, leaves the sidebar by itself, with its notes, layout and environment variables. This also works for one removed while Abundio was closed or a Host was disconnected. If a folder is only missing, for example because a drive is unplugged, its Workspace stays.

A Linked worktree has no **Remove Workspace…** item, because that would leave the folder on disk only for it to be found again.

## Sidebar hints

Each git Workspace's row in the left sidebar shows:

- the branch it is on,
- a size figure such as `4F +120 -30` (4 files, 120 lines added, 30 removed): how big the branch is against its base, uncommitted work included (Opened workspaces only),
- a coloured bar down the right edge when it has **uncommitted changes**,
- **↓N** when there are incoming commits.
