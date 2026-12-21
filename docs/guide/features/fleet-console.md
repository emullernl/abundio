---
title: Fleet Console
description: See every running Agent in the Window as a grid of live terminals, answer the ones that need you, and start new ones.
sidebar:
  order: 1
---

The Fleet Console shows every Agent running in the Window's Opened workspaces at once, as a grid of live terminals. Use it when you run many Agents and want to see at a glance which ones are working, which are done and which are waiting for you.

![The Fleet Console](../images/fleet-console.png)

## Open and close it

- Press **Cmd+Shift+A** (macOS) / **Ctrl+Shift+A** (Windows/Linux).
- Or click the Fleet Console button on the right of the Overview bar (the strip of counts at the top of the Window).

Press the same shortcut or click the button again to go back. The Fleet Console replaces everything between the Overview bar and the Status bar, both sidebars included. Each Window remembers which view it was in, so a Window you left in the Fleet Console opens in it again next time.

## Tiles

Each Agent is one **Fleet tile**. A tile is not a copy or a picture: it is the Agent's real terminal, borrowed from its pane while the Fleet Console is open. You can type into it, answer a prompt, copy and paste, and use its Action bar of [Prompt actions](prompt-actions.md).

- The tile's title bar shows the status icon, the Agent, its Workspace, its git branch (useful to tell worktrees apart) and its Tab.
- A coloured edge shows the Agent's status, so the ones that need you stand out. See [Agents and status icons](../basics/agents-and-status-icons.md).
- Tiles are in a fixed order: Workspaces in the order of the sidebar, then Tabs, then panes. One Workspace's Agents sit together.
- When an Agent exits, its tile leaves the grid.
- Closing a tile (the **×** in its title bar) closes the real pane, after the usual confirmation.

The terminal is resized to fit the tile, so each Agent redraws its screen when you open or leave the Fleet Console.

## Grid size and zoom

The toolbar at the top of the Fleet Console has:

- **Grid size**: pick columns × rows from a small grid, or **Auto**, which picks the number of columns from the number of Agents and the shape of the area. The row count sets how tall each tile is, not how many rows exist: more Agents add more rows and the grid scrolls, so no Agent is ever hidden. Drag the lines between tiles to resize columns and rows.
- **Tile zoom**: the text size inside the tiles, from 50% to 100% (default 75%). A smaller zoom fits more text into a tile. Use the slider, or **Cmd+=** / **Cmd+-** (macOS) / **Ctrl+=** / **Ctrl+-** (Windows/Linux) while the Fleet Console is open. **Cmd+0** (macOS) / **Ctrl+0** (Windows/Linux) resets it to 75%.

Outside the Fleet Console, those keys change the normal font size instead.

## Spotlight

Spotlight gives one tile most of the space, at full text size, with the other tiles in a narrow column on the right (the Filmstrip).

- Press **Cmd+Shift+Enter** (macOS) / **Ctrl+Shift+Enter** (Windows/Linux) on the focused tile, click the tile's spotlight button, or double-click its title bar.
- Do the same again to go back to the grid.
- **Ctrl+Cmd+]** / **Ctrl+Cmd+[** (macOS) / **Ctrl+Tab** / **Ctrl+Shift+Tab** (Windows/Linux) move the spotlight to the next or previous Agent.
- Clicking a tile in the Filmstrip only focuses it, so you can answer a waiting Agent there without moving the spotlight.

Esc never ends Spotlight: Esc belongs to the Agents.

## Moving around

- Click a tile to focus it. **Cmd+Shift+Arrow** (macOS) / **Ctrl+Shift+Arrow** (Windows/Linux) moves to the tile on that side.
- **Ctrl+Cmd+]** / **Ctrl+Cmd+[** (macOS) / **Ctrl+Tab** / **Ctrl+Shift+Tab** (Windows/Linux) move to the next or previous tile.
- Pane shortcuts such as close pane, copy, paste, find and the Prompt action numbers act on the focused tile.
- Layout shortcuts (split, new or close Tab, sidebar toggles, switching Workspaces) do nothing while the Fleet Console is open.
- Clicking a desktop notification while the Fleet Console is open focuses that Agent's tile.

### Switch to an Agent's Workspace

Click **Switch to this agent in its workspace** in a tile's title bar to leave the Fleet Console and go to that Agent's pane: its Workspace and Tab become active and the pane gets focus. This is the only thing in the Fleet Console that changes what the normal Workspace view shows. When you come back, the Fleet Console is as you left it: the same focused tile, Spotlight and scroll position.

## Open and close Workspaces

The **open** button in the toolbar (it shows how many Workspaces are open, for example `3/7 open`) lists your Workspaces:

- Opening one adds its Agents to the grid. It opens in the background, so the Workspace view behind the Fleet Console does not change. The Agents it remembers start again in their tiles.
- Closing one removes its Agents, with the same confirmation as closing a Workspace from the sidebar.

## Add an Agent

The **Add agent** button sits in the first empty cell of the grid, at the end of the Filmstrip, and in the toolbar. It offers:

- **New agent**: pick a Workspace (any Workspace in the Profile; one that is not open opens in the background) and an Agent. The Agent starts in a new Tab of that Workspace. In a git Workspace you can instead create a new worktree for it.
- **New task**: start an Agent with a first prompt. See [New task](new-task.md). The toolbar also has its own **New task** button.
- **Relaunch from a dormant workspace**: a dormant workspace is one that is not open but remembers Agents. Relaunching opens it in the background and starts every Agent it had again, in the same panes. This choice is only there when such a Workspace exists; the toolbar shows how many there are (for example `2 dormant`), and clicking that count opens this choice directly.

You can also open the Fleet Console on one Agent: right-click it in the Agents list of the sidebar and choose **Open in Fleet Console**.

:::tip
Agents can also start other Agents themselves, with the `abundio` command (Agent control). New helpers show up as tiles like any other Agent. See [Orchestrator](orchestrator.md) for an Agent whose whole job is to watch and talk to the others.
:::

All shortcuts above are defaults and can be changed in **Settings ▸ Keyboard**. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md).
