---
title: Panes and tabs
description: Split a Workspace into panes, organise them in Tabs, and move between them with the mouse or keyboard.
sidebar:
  order: 2
---

Each Workspace shows its work in **Tabs**, and each Tab is split into **Panes**. A pane is one slot on screen: most often a terminal, but it can also show a file. Use Tabs to keep separate jobs apart (say, one Tab per feature) and panes to see several things at once (an agent, a dev server and its logs).

The shortcuts below are the defaults. You can change any of them in **Settings ▸ Keyboard**; the full list is in [Keyboard shortcuts](../reference/keyboard-shortcuts.md).

## Tabs

The tab bar runs along the top of the Workspace.

- **New tab**: click the **+** button in the tab bar, or press **Cmd+T** (macOS) / **Ctrl+T** (Windows/Linux). A picker asks whether the Tab starts a plain terminal or an agent.
- **Rename a Tab**: double-click its name.
- **Move a Tab**: drag it sideways to another place in the bar. A line shows where it will land. Let go away from the bar, or press **Escape**, to leave it where it was. When not all Tabs fit, hold the Tab near the left or right edge and the bar scrolls. You can also right-click a Tab and choose **Move Left** or **Move Right**.
- **Next / previous Tab**: **Cmd+Shift+]** / **Cmd+Shift+[** (macOS) or **Ctrl+PageDown** / **Ctrl+PageUp** (Windows/Linux).
- **Close a Tab**: click its close button, or press **Cmd+W** (macOS) / **Ctrl+W** (Windows/Linux). If an agent or a command is still running in it, Abundio asks first; if it holds a file with unsaved changes, it offers to save.

The order is kept when you restart Abundio and is the same in every window showing that Workspace. New Tabs open at the end. While a [Host](../features/remote-hosts.md) is not connected, its Tabs cannot be moved.

Each Tab shows a status icon for its agents, so you can see from the tab bar which Tab needs you. See [Agents and status icons](agents-and-status-icons.md).

## Splitting a pane

| To put a new pane | macOS | Windows/Linux |
| ----------------- | ----- | ------------- |
| To the right | **Cmd+Shift+V** | **Ctrl+Alt+V** |
| Below | **Cmd+Shift+H** | **Ctrl+Alt+H** |

You can also use the **Split Right** and **Split Down** buttons in the pane's title bar. Either way, a picker asks what the new pane runs: **New Terminal** or one of your agents. Choose with the mouse, the arrow keys and **Enter**, or the number keys.

You can split any pane again, as often as you like. Drag the line between two panes to resize them.

:::note
On some Linux desktops, `Ctrl+Alt` plus a letter is taken by the window manager. On some international keyboard layouts `Ctrl+Alt` acts as `AltGr` and types a character instead. If a split shortcut does nothing, that is usually why; choose another one in Settings ▸ Keyboard.
:::

## Moving between panes

The pane you are typing into is the **Focused pane**. The other panes in the Tab are drawn dimmed. Click a pane to focus it, or use the keyboard:

- **Focus the pane on that side**: **Cmd+Shift+Arrow** (macOS) / **Ctrl+Shift+Arrow** (Windows/Linux).
- **Next / previous pane**, in turn and wrapping around: **Ctrl+Cmd+]** / **Ctrl+Cmd+[** (macOS) or **Ctrl+Tab** / **Ctrl+Shift+Tab** (Windows/Linux).

To jump to a pane anywhere, in any Tab or Workspace, use the [Navigator](../features/navigator-and-command-palette.md).

## Moving a pane

Drag a pane by its title bar and drop it on the edge of another pane to place it there. To move it to another Tab, hold it over that Tab's name in the tab bar until the Tab opens, then drop it.

## Closing a pane

Click the **×** in the pane's title bar, or press **Cmd+Shift+W** (macOS) / **Ctrl+Shift+W** (Windows/Linux). Abundio asks before it closes the pane, since closing a terminal ends whatever runs in it, and says so when an agent is still working or a command is running there.

On a [Host](../features/remote-hosts.md#closing-a-workspace-on-a-host), closing a Tab or a pane ends its terminals there too, also ones this Window never showed. While the Host is not connected, panes and Tabs cannot be closed: the close buttons are greyed out and say **Not connected to <host>**.

## The pane title bar and menu

Each pane's title bar shows its title, its status icon and, for an agent, its **Agent handle** (its name, such as "Claude 2"). On the right are buttons to split, close and open the pane menu (**⋯**). The pane menu, also opened by right-clicking a terminal (unless the program in it uses the mouse, see below), offers:

- **Copy**, **Paste** and **Find** (search the terminal's text).
- **Clear Terminal** and **Reset Terminal**: remove the terminal's old text for good. See [Clearing a terminal](#clearing-a-terminal).
- **Agents**: start an agent in this pane.
- **Name Agent…** / **Rename Agent…** and **Add Prompt Action…**, in a pane running an agent. See [Prompt actions](../features/prompt-actions.md).
- **Forget Running Subagents**, while the pane's agent has [subagents](agents-and-status-icons.md#subagents).
- **Split Right**, **Split Down** and **Close Pane**.

## Working in a terminal

- **Copy and paste**: **Cmd+C** / **Cmd+V** on macOS; **Ctrl+Shift+C** / **Ctrl+Shift+V** on Windows and Linux (plain Ctrl+C still stops the running program).
- **Find in the terminal**: **Cmd+F** (macOS) / **Ctrl+F** (Windows/Linux).
- **Open a file from the output**: hold **Cmd** (macOS) / **Ctrl** (Windows/Linux) and click a file path printed in the terminal, such as a compiler error. It opens in the editor, at the line number when the path has one.
- **Text size**: **Cmd+=** / **Cmd+-** (macOS) or **Ctrl+=** / **Ctrl+-** (Windows/Linux).
- **Scrollback is kept.** When you restart Abundio, each terminal shows its earlier output again, except what you cleared.

### Clearing a terminal

Both items are in the pane's menu, and both are permanent: the text is gone from every window that shows the pane, from what Abundio saved to show again later, and from what other agents can read.

- **Clear Terminal** removes the old text and keeps the program running. The line your cursor is on stays. An agent, or another program that fills the whole pane, is asked to draw its screen again. An agent may then show its conversation again: Abundio does not touch that conversation, only the agent's own command (such as `/clear`) ends it.
- **Reset Terminal** also ends the program in the pane and starts a fresh terminal. Restarting a terminal does that too, but keeps the text.

**Ctrl+L** only empties the visible page; what you scrolled past stays.

On a [Host](../features/remote-hosts.md), both need the connection. While the Host is not connected they are greyed out and say **Not connected to <host>**.

### Images for an agent

To show an agent a screenshot or another image, copy it and paste with the normal paste shortcut (or **Paste** in the pane's menu), or drop one image file on the agent's pane. The agent gets the image itself, not a file path. A small thumbnail of each image appears at the bottom of the pane until the agent starts working on your prompt. Both can be turned off in **Settings ▸ Terminal** (see [Settings](../reference/settings.md)).

When the agent runs on a [remote Host](../features/remote-hosts.md) or in a [container](../features/containers.md), it cannot read your computer's clipboard or files. Abundio then copies the image there: **Sending image…** shows at the bottom of the pane, and once the image has arrived, its location is typed into the prompt where your cursor is. The prompt is not sent, so you can keep typing. This also happens when you press **Ctrl+V** in the agent, as many agents suggest for images. Large images are made smaller first; an image still larger than 25 MB is not sent. If the image cannot be sent, for example because the Host is not connected or the container is not running, the pane says why and nothing is typed. The copies are kept in a hidden folder outside your project and removed after about two weeks.

### Programs that use the mouse

Some programs, such as `vim`, `tmux` and many agents, take over the mouse. In those panes, clicks go to the program, and you select text by holding **Option** (macOS) or **Shift** (Windows/Linux) while you drag. A small mouse badge in the title bar shows this; click it to give the mouse back to Abundio for that pane. To stop all programs from taking the mouse, turn on **Settings ▸ Terminal ▸ Block mouse reporting**.

## File panes

A pane can also show a file: code in an editor, a Markdown file as a formatted page, an image or a PDF. Files open in panes from the file explorer, from search results, or from a path in the terminal. See [Files and the editor](../features/files-and-editor.md).
