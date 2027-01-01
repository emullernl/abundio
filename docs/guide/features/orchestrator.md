---
title: Orchestrator
description: One Agent per Profile that you can ask what every other Agent is doing, who needs you, or to pass a message along.
sidebar:
  order: 2
---

The **Orchestrator** is one Agent per Profile whose job is to keep track of your other Agents for you. You ask it in plain words: "What is everyone doing?", "Who needs me?", "Tell Claude 2 to run the tests again". It looks at the other Agents and answers. It is meant to be usable even if you have never worked with coding Agents before.

Its view, the **Orchestrator view**, also shows every open Workspace's Agents as a live chart, lets you look into any Agent's terminal without leaving the view, and opens files of any Workspace side by side.

![The Orchestrator view](../images/orchestrator.png)

## Open the Orchestrator view

- Press **Cmd+Shift+O** (macOS) / **Ctrl+Shift+O** (Windows/Linux).
- Or click the Orchestrator button on the right of the Overview bar, or use the menu bar's **Go ▸ Orchestrator**.

Press the shortcut again to go back to where you were. Each Window remembers which view it was in.

The first time, you choose which Agent is your Orchestrator (for example Claude Code or Codex). Only Agents switched on in **Settings ▸ Agents** are offered. To pick another one later, click the **Change…** button at the top right of the view (it shows the current Agent's name); the current one is stopped.

Opening the view starts the Orchestrator if it is not running. If its Agent exits, the view asks which Agent to start again; the same Agent picks up its conversation where it left off.

## Use it next to your Workspaces

You do not need the Orchestrator view to talk to the Orchestrator. It is always the first row of the [Agents list](../basics/agents-and-status-icons.md#the-agents-list) in the left sidebar, with the helpers it started below it.

- **Click its row** to show its terminal like any other Agent's, with both sidebars in place. The right sidebar then shows the Orchestrator's own folder, with its [instructions](#your-own-instructions).
- **When it is not running, the row is dimmed.** Click it to start the Orchestrator there; it continues its last conversation where it can. If you never chose an Agent for it, or it cannot start, the Orchestrator view opens instead. Right-click the row for **Start Orchestrator** (the same as a click) and **Open Orchestrator View**; if you never chose an Agent, only the second is there.
- **When its Agent exits**, you stay where you are, so you can read its last output. The row goes dimmed; click it to start the same Agent again.
- **Right-click its row** and choose **Open Orchestrator View** to go to the chart. Closing the view brings you back to the Orchestrator's terminal, which keeps running all the while.

Click one of your Workspaces to go back to it. Abundio always reopens on your own Workspace, never on the Orchestrator.

On a [Host](remote-hosts.md#after-the-server-restarts), an Orchestrator that was running also comes back by itself after the Abundio server there restarted, without the view being open. If it was busy, it continues its work.

## Ask it things

The Orchestrator runs in a pane at the bottom of the view. Type to it like any Agent. Its Action bar comes with three suggested questions, which you can edit or delete like any [Prompt action](prompt-actions.md):

- **What is everyone doing?**
- **Who needs me?**
- **Summarise today**

The Orchestrator can see every Agent in the Profile. Looking (listing Agents, reading their output, reading notes) it does freely. Before it does anything that changes something, such as prompting another Agent, sending it keys, or starting, restarting or closing an Agent, pane or Workspace, it says in one sentence what it is about to do and waits for your yes.

It may start helper Agents of its own. They run in the Orchestrator's own Workspace and show in a small group below it in the chart.

### Your own instructions

The Orchestrator's folder holds a file named `my-instructions.md`. Write anything there you want it to know or always do. Abundio never changes this file. The other instruction files in that folder are rewritten by Abundio every time the Orchestrator starts, so do not edit those.

To find the folder, go to **Settings ▸ Profiles**: the **Orchestrator folder** row shows where it is and has a button to show it in your file manager. You can also **Choose…** another folder there (it must be empty, or already be an Orchestrator folder). Moving it copies `my-instructions.md` across, and a running Orchestrator restarts there with a new conversation.

## The chart

The first tab at the top, **Agents**, is a chart of the Profile's Agents, read from left to right:

- The Orchestrator on the left.
- To its right, one box per Opened workspace, in sidebar order, with that Workspace's Agents in a row inside it, each shown by its Agent handle (its name, like "Claude 2") and status icon.
- While one Agent is talking to another through the `abundio` command, a light flows along the line between them.

A Workspace that is not open is not drawn. To open one in the background, click **Open workspace…** just below the Orchestrator in the chart, or the button in the tab strip that shows how many Workspaces are open (for example `3/7 open`). Its Agents join the chart.

What you can do in the chart:

- **Click an Agent** to Peek at it (see below).
- **Double-click an Agent** to leave the view and go to its pane in its Workspace.
- **Right-click an Agent** for its menu: Peek, **Ask the Orchestrator about it** (sends "What is … doing right now, and does it need me?"), rename, restart or close it, and more.
- **Right-click a Workspace box** to open one of its files, start a new Agent or [New task](new-task.md) there, or close the Workspace.

The arrow button at the right end of the tab strip hides or shows the chart area, giving the Orchestrator's pane more room.

## Peek at an Agent

A **Peek** shows one Agent's live terminal to the right of the chart, without leaving the view. It is the Agent's real terminal, not a copy: you can type into it and answer its prompts.

- Peeking at another Agent replaces the current Peek. Close it with the **Close the Peek** button in its title bar.
- **Cmd+Shift+Enter** (macOS) / **Ctrl+Shift+Enter** (Windows/Linux) while peeking goes to that Agent's pane in its Workspace.
- **Ctrl+Cmd+→** / **Ctrl+Cmd+←** (macOS) / **Ctrl+Shift+End** / **Ctrl+Shift+Home** (Windows/Linux) step the Peek through the Agents in chart order. The stop before the first Agent is the Orchestrator itself, which closes the Peek.
- While the Peek has focus, pane shortcuts (Prompt action numbers, find, copy, paste) act on it, and Close pane closes the Peek, never the Agent.
- Drag the Peek's left edge to make it wider or narrower.

Beside the Peek's terminal is a read-only file tree of that Agent's Workspace. Show or hide it with the **Show the files** / **Hide the files** button in the Peek's title bar. Opening a file there opens it in a tab of the view.

## Files in the view

Files open as extra tabs in the top area, next to **Agents**. These tabs can hold files of any Workspace of the Profile side by side, and a Peek stays beside the selected one, so you can read a file and watch an Agent at the same time.

When you talk to the Orchestrator in the Workspace view and ask it to show you a file, the Orchestrator view opens with that file.

Open a file by:

- **Cmd+P** (macOS) / **Ctrl+P** (Windows/Linux): in the Orchestrator view this searches the files of every Workspace.
- **Open file…** on a Workspace box's right-click menu (searches only that Workspace).
- The Peek's file tree.
- Asking the Orchestrator to show you a file.

Drag a file tab sideways to put it in another place, or right-click it and choose **Move Left** or **Move Right**. The order is kept when you restart Abundio. **Agents** always stays first. If the same Profile is open in another window, that window shows the new order after a reload. If you move a file tab there before that, its order is the one that is kept.

## The Orchestrator badge

When the Orchestrator or one of its helpers is Working, Waiting, Ready or in Error, a small status icon appears on the Orchestrator button in the Overview bar, so you notice from any view. Opening the view while one of them is Waiting or Ready puts the keyboard focus in that pane, so you can answer at once.

The Orchestrator and its helpers are listed in the Agents list, but their Workspace never appears in the sidebar's Workspace list, the [Navigator](navigator-and-command-palette.md) or the [Fleet Console](fleet-console.md).

## Agent control

The Orchestrator works through the `abundio` command, which any Agent in an Abundio pane can use (this is called **Agent control**). With it an Agent can list and read other panes, prompt another Agent and wait for its answer, start helpers, read and add to [Notes](notes.md), and open a file for you. It only reaches the Workspaces of its own Profile. A small badge such as `← Claude 2` on a pane's title bar, and on its row in the [Agents list](../basics/agents-and-status-icons.md#the-agents-list), shows when another Agent is acting on it and which one.

You can turn this off in **Settings ▸ Agents** with **Let agents control panes**. The Orchestrator needs it to do its job.

Shortcuts above are defaults; change them in **Settings ▸ Keyboard**. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md).
