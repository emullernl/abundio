---
title: Navigator and Command palette
description: Jump to any Workspace, Tab, pane or Agent with the Navigator, run actions from the Command palette, and open files by name with quick open.
sidebar:
  order: 5
---

Abundio has three pop-up lists for getting around with the keyboard:

- The **Navigator** goes anywhere in the Window: a Workspace, a Tab, a pane or an Agent.
- The **Command palette** runs actions: switch Workspace, start an Agent, toggle a view, change the theme, send a Prompt action.
- **Quick open** opens a file of the Active workspace by name.

The sidebar's **Agents list** is a fourth way to reach an Agent, with the mouse or a shortcut.

## Navigator

![The Navigator](../images/navigator.png)

Open it with **Cmd+J** (macOS) / **Ctrl+Shift+J** (Windows/Linux), or from the menu bar with **Go ▸ Navigator…**.

The Navigator shows a tree of this Window: each **Workspace**, its **Tabs**, and the **panes** in each Tab (Agents, terminals and files). Open File windows (files you opened in a separate window) are listed under their Workspace. It opens with everything expanded and the focused pane selected.

- **Type** to filter by name and title. Matches keep their Workspace and Tab around them so you can see where they are.
- **Up** / **Down** move the selection. **Left** / **Right** collapse and expand a row while the search box is empty.
- **Enter** goes there and closes the Navigator. A Workspace becomes active (and opens, if it was closed), a Tab becomes active, a pane gets focus, and a File window comes to the front.
- **Opened** / **All workspaces**: by default only Opened workspaces are listed. Switch to **All workspaces** (or press **Tab**) to see every Workspace in the Profile. A Workspace that is not open shows no Tabs, since nothing runs in it.
- **Status filter**: the chips **Waiting**, **Working**, **Ready**, **Idle** and **Error** narrow the tree to Agents in those states and hide everything else. Pick one or more; none picked shows all. From the keyboard, **Cmd+1** to **Cmd+5** (macOS) / **Ctrl+1** to **Ctrl+5** (Windows/Linux) toggle them in that order, and **Cmd+0** / **Ctrl+0** clears them.

The keys are listed at the foot of the Navigator. It always opens fresh: Opened workspaces, no filter, empty search. It covers this Window only.

:::tip
"Show me every Agent waiting for me": open the Navigator and press **Cmd+1** (macOS) / **Ctrl+1** (Windows/Linux).
:::

## Command palette

Open it with **Cmd+K** (macOS) / **Ctrl+K** (Windows/Linux). Type to search, use the arrow keys, and press **Enter** to run the selected entry. Entries show their shortcut where they have one.

It holds, among others:

- **Workspaces**: switch to any Workspace.
- **Actions**: New Workspace, New Task…, Add Worktree…, Open Navigator, Toggle Fleet Console, Toggle Orchestrator, next and previous Agent or Workspace, split and close panes, Open Settings, and more.
- **Agents**: launch any Agent switched on in Settings into the focused pane, when that pane is a plain terminal.
- **Prompt Actions**: the [Prompt actions](prompt-actions.md) for the focused pane, when it runs an Agent. They are sent to that pane.
- **Profiles**: switch Profile or manage Profiles.
- **Git**: check for new commits upstream, and pull.
- **Themes**: switch the colour theme.

Which entries appear depends on where you are; for example, Fleet Console actions only show while the Fleet Console is open.

## Quick open a file

Press **Cmd+P** (macOS) / **Ctrl+P** (Windows/Linux) and type part of a file name or path. The list matches loosely (the letters you type in order, not necessarily side by side) and shows up to 200 files. Press **Enter** to open the file in the Active workspace. See [Files and editor](files-and-editor.md).

In the [Orchestrator view](orchestrator.md), quick open searches the files of every Workspace in the Profile and opens the file in a tab of the view.

## Agents list and Switch to

The **Agents list** sits in the left sidebar below the Workspace list. It has one row for every Agent running in the Window's Opened workspaces, showing its status icon, its Agent handle (its name, like "Claude 2") and what it is doing. The [Orchestrator](orchestrator.md) and its helpers come first; while the Orchestrator is not running its row is dimmed, and a click starts it.

- **Click a row** to **Switch to** that Agent: its Workspace becomes active, its Tab active and its pane focused.
- **Right-click a row** for the Agent menu: Switch To, Open in Fleet Console, rename, Copy Handle, Forget Running Subagents (only while the Agent has [subagents](../basics/agents-and-status-icons.md#subagents)), Restart Agent…, Close Pane. For the Orchestrator and its helpers, Open Orchestrator View takes the place of Open in Fleet Console.
- The button in the list's header switches between **grouped** by Workspace and one **flat** list sorted by handle.

To step through Agents from the keyboard, in the order of the Agents list, press **Ctrl+Cmd+→** / **Ctrl+Cmd+←** (macOS) / **Ctrl+Shift+End** / **Ctrl+Shift+Home** (Windows/Linux). This works even when the Agents list is collapsed, and skips an Orchestrator that is not running. In the [Fleet Console](fleet-console.md) the same keys move between tiles, and in the [Orchestrator view](orchestrator.md) they move the Peek.

See [Agents and status icons](../basics/agents-and-status-icons.md) for what each status means.

All shortcuts on this page are defaults and can be changed in **Settings ▸ Keyboard**. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md).
