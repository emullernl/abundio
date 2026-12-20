---
title: Your first Workspace
description: Add a project folder as a Workspace, open it, and find your way around the Abundio window.
sidebar:
  order: 2
---

A **Workspace** is one project folder in Abundio. Everything you do for that project lives in its Workspace: its terminals, its agents, its open files and its git information. This page shows how to add your first one and what you see once it is open.

## Create a Workspace

1. Open the **Create a workspace** dialog. Click the **+** (**New Workspace**) button at the top of the left sidebar, or press **Cmd+Shift+N** (macOS) / **Ctrl+Shift+N** (Windows/Linux).
2. Choose the project folder in the folder picker (see below).
3. Check the **Name**. It is the folder's name unless you type another.
4. Under **Launch with**, choose what the first terminal starts: **Terminal** for a plain shell, or one of your agents. The command it will run is shown underneath.
5. Click **Create** or press **Enter**.

The new Workspace opens straight away, with one Tab and one pane running what you chose.

The dialog also has a **Run in container** switch. Turn it on to run the Workspace's terminals and agents in a Docker container that sees only this folder. See [Containers](../features/containers.md).

:::tip
If you have joined a Profile from another machine, the dialog also asks for a **Location**: this computer, or that machine. See [Remote hosts](../features/remote-hosts.md).
:::

## Choosing the folder

Abundio has its own folder picker, the same on every system:

- **Click** a folder to pick it. **Double-click** it to go inside.
- With nothing highlighted, the folder you are looking at is the pick.
- Use the buttons at the top to go **up one folder**, go to your **home folder**, or type a path in the path box.
- **New folder** makes a folder inside the one you are looking at.
- **Recent** lists the folders that held your last few new Workspaces, so the next project nearby is one click away. The picker also starts in the newest of them.
- On Windows, the drives are listed too.
- **Show hidden** shows folders whose names start with a dot.

A folder that already belongs to a Workspace is marked with that Workspace's name. Each folder can only be one Workspace in a Profile; if you pick one that is taken, the dialog says so and offers to **Open** the Workspace that has it.

## Around the window

![The Abundio window with a Workspace open](../images/workspace.png)

- **Left sidebar.** Your Workspaces, with the **Agents list** underneath. Click a Workspace to open it and show it. Its row shows its status icons and, for a git repository, its branch and whether it has changes. Right-click a row for more, such as **Close Workspace**, **Rename Workspace** and **Workspace settings…**. The button at the top collapses the sidebar to a thin strip of icons.
- **Overview bar** (across the top). Counts of your open Workspaces, your agents and terminals by state, and your pull requests. Its buttons on the right open the [Orchestrator](../features/orchestrator.md) and the [Fleet Console](../features/fleet-console.md).
- **Tab bar.** The Tabs of the Workspace you are looking at, with buttons for **New tab** and [New task](../features/new-task.md).
- **Panes.** The terminals (and files) of the current Tab. See [Panes and tabs](../basics/panes-and-tabs.md).
- **Right sidebar.** Tools for the current Workspace: [git changes](../features/git-changes-and-worktrees.md), the file explorer, [search](../features/search.md) and [notes](../features/notes.md), with commits and [pull requests](../features/pull-requests.md) underneath.
- **Status bar** (along the bottom). The current Workspace's name, folder, branch and Tab, the CPU and memory load of the machine the current Profile lives on — this computer, or its Host for a [Remote profile](../features/remote-hosts.md) (marked with a cloud icon) — and the current Profile. Hover the load, or focus it with Tab, to see the load of every machine the Window shows.

## Add more Workspaces

Add one Workspace for each project. Each one keeps its own terminals running while you look at another, so you can switch freely between them. To learn how opening, closing and switching work, read [Workspaces and Profiles](../basics/workspaces-and-profiles.md).

Next: [start your first agent](first-agent.md).
