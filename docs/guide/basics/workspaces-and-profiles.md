---
title: Workspaces and Profiles
description: How Workspaces hold your projects, which ones are open, and how Profiles and Windows keep separate bodies of work apart.
sidebar:
  order: 1
---

Abundio organises your work in three levels. A **Profile** holds a set of **Workspaces**. Each Workspace is one project folder with its own Tabs, panes, terminals and agents. Each **Window** shows one Profile at a time.

## Workspaces

A Workspace is bound to one folder. It remembers its Tabs, its pane layout, which agents ran where, its [notes](../features/notes.md) and its [environment variables](../features/environment-variables.md). The folder itself is never changed by adding or removing a Workspace.

Within one Profile, each folder can be only one Workspace. A folder inside another Workspace's folder, such as one package of a larger repository, counts as a different folder and is fine.

To add one, see [Your first Workspace](../get-started/first-workspace.md).

### Opened and Active

Two words describe a Workspace's state in a Window:

- An **Opened workspace** is running: its terminals and agents are alive, even while you look at something else. A Workspace becomes Opened when you first click it. In the left sidebar, a Workspace that is not Opened has a dimmer name.
- The **Active workspace** is the one you are looking at. There is one per Window, and its row in the left sidebar is highlighted.

So you can have many Workspaces Opened, with agents working in all of them, and switch between them freely. Nothing stops when you switch away.

When the list is long, click the filter button in the **Workspaces** header, **Show only opened workspaces**, to hide the ones that are not Opened. The Active workspace always stays in the list, and so does a repository's main folder, dimmed, while one of its worktrees is Opened. The line under the Profile's name then says how many are Opened out of all, such as "3 of 12 workspaces"; a dimmed main folder is not counted. Click the button again to show them all. Each Window remembers its own choice.

When a Workspace opens, every agent it remembers starts again in the same pane, in every Tab, including Tabs you have not looked at yet. A plain terminal in a Tab you have not looked at yet waits until you first show that Tab.

### Switching between Workspaces

- Click a Workspace in the left sidebar.
- Press **Ctrl+Cmd+↓** / **Ctrl+Cmd+↑** (macOS) or **Ctrl+Shift+PageDown** / **Ctrl+Shift+PageUp** (Windows/Linux) to go to the next or previous Opened workspace. This only visits Opened workspaces; it never opens a new one.
- Use the [Navigator](../features/navigator-and-command-palette.md) to jump to any Workspace, Tab or pane by name.

### Closing, renaming and removing

Right-click a Workspace in the left sidebar:

- **Close Workspace** stops its terminals and agents. The Workspace stays in the list and remembers its layout; open it again and its agents come back. If an agent is working or a command is running, Abundio asks first. A Workspace on a [Host](../features/remote-hosts.md#closing-a-workspace-on-a-host) that another Abundio window also has open keeps its terminals running; they stop when the last window closes it. While its Host is not connected, it cannot be closed or removed.
- **Rename Workspace** changes the name shown in Abundio. The folder keeps its name.
- **Workspace settings…** opens a dialog with the name, the [environment variables](../features/environment-variables.md), the [container](../features/containers.md) options and, for a git repository's main folder, the **Worktree setup commands** (commands run in every new worktree you add; see [Git changes and worktrees](../features/git-changes-and-worktrees.md)).
- **Remove Workspace…** takes it off the list. No files or folders are deleted, but its Tabs, layout, notes and environment variables in Abundio are lost.

Git worktrees of the same repository are grouped together in the sidebar, with the main folder first. See [Git changes and worktrees](../features/git-changes-and-worktrees.md).

### When a folder is missing

If a Workspace's folder is gone, for example on a drive that is not plugged in, its row shows a warning mark. Selecting it shows a "Folder not found" panel instead of its panes, and nothing starts there. When the folder comes back, the Workspace opens again by itself.

## Profiles

A Profile is a separate set of Workspaces, such as "Work" and "Personal". Each Workspace belongs to exactly one Profile and cannot be moved to another.

Profiles keep things apart, but not everything. Your theme, fonts and most settings are shared by all Profiles.

You manage Profiles in **Settings ▸ Profiles**: add one, click a name to rename it, or delete one. Deleting a Profile removes all its Workspaces from Abundio. There must always be at least one Profile.

### Profiles and Windows

Each Window shows one Profile, and a Profile on this computer can be open in only one Window at a time. Use the **File** menu:

- **New Window with Profile** opens a Profile in a new Window. Choose **New Untitled Profile...** at the bottom to make a new Profile and open it.
- **Switch Profile** shows another Profile in the current Window. This closes the Opened workspaces of the Profile you leave (Abundio asks first). They are remembered, and come back when you switch back.

The status bar at the bottom of the Window shows which Profile it is showing.

### Coming back where you left off

When a Profile opens, at app start, after **Switch Profile** or in a new Window, the Workspaces that were Opened come back, and the one you were looking at is Active again. This works after a crash too. Each reopened Workspace starts its terminals and agents straight away. Turn this off in **Settings ▸ Profiles ▸ Reopen workspaces when a Profile opens**.

Windows also come back where they were, with the Profile each one showed.

### Profiles on another machine

A Profile can also live on another machine, a **Host**, so its agents keep working while your computer sleeps. You can open such a Profile in a Window of its own, or join it into a local Profile so its Workspaces appear in their own section of the sidebar. See [Remote hosts](../features/remote-hosts.md).
