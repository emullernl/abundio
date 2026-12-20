---
title: Your first Agent
description: Start an AI coding agent in a pane, read its status icon, and get notified when it needs you.
sidebar:
  order: 3
---

An **Agent** is an AI coding command-line tool, such as Claude Code, Codex or Gemini CLI, running in one of your panes. Abundio does not replace the agent: you talk to it in its terminal exactly as you would anywhere else. What Abundio adds is that it knows the agent is there, shows what it is doing, and tells you when it needs you.

## Before you start

Install at least one [supported agent](../reference/supported-agents.md) and make sure its command works in your terminal. On its first start, Abundio looks for the agents on your `PATH` and **watches** the ones it finds. A **Watched** agent is offered in Abundio's menus and recognised when you run it.

To see or change which agents are watched, open **Settings ▸ Agents**. The **Detected** badge there means the agent's command was found on your computer. See [Settings](../reference/settings.md#agents).

## Start an Agent

Pick whichever way suits you:

- **In a new Workspace.** In the **Create a workspace** dialog, choose the agent under **Launch with**. See [Your first Workspace](first-workspace.md).
- **In a new Tab.** Click **New tab** in the tab bar or press **Cmd+T** (macOS) / **Ctrl+T** (Windows/Linux). The **Start a new session** picker opens. Choose the agent with the mouse, the arrow keys and **Enter**, or its number key.
- **In a new pane.** Split the current pane (see [Panes and tabs](../basics/panes-and-tabs.md)). The same picker asks what the new pane should run.
- **In the pane you are in.** Open the pane menu with the **⋯** button in the pane's title bar, then choose **Agents** and the agent.
- **By typing it.** Type the agent's command, such as `claude` or `codex`, in any terminal and press Enter.

Abundio starts an agent by typing its command into the pane's shell for you, so the pane is an ordinary terminal underneath. When the agent exits, you are back at the shell prompt.

:::tip
To hand an agent a task straight away, or work on a GitHub issue, use [New task](../features/new-task.md) instead.
:::

## Read its status icon

Once a pane runs an agent, its title bar shows a **status icon**, and the agent gets a row in the **Agents list** in the left sidebar. The icon tells you, without reading the terminal, what the agent is doing:

| Icon | State | Meaning |
| ---- | ----- | ------- |
| Amber spinning rings | **Working** | The agent is busy with your prompt. |
| Sky-blue question mark | **Waiting** | The agent is stuck until you answer, for example a permission question. |
| Purple check | **Ready** | The agent finished. It turns Idle once you look at the pane or type in it. |
| Red warning triangle | **Error** | Something failed. |
| Green circle | **Idle** | Nothing is happening and there is nothing new to see. |

[Agents and status icons](../basics/agents-and-status-icons.md) explains the icons in full, including the ones for plain terminals.

For built-in agents, these states come from the agent itself: Abundio adds small **status hooks** to each watched agent's own settings, so the agent reports when it starts, waits and finishes. You can turn this off in **Settings ▸ Agents ▸ Agent status hooks**; Abundio then guesses from the terminal's activity, and cannot tell when an agent is waiting for you.

## An agent you have not set up yet

If you type a built-in agent that Abundio does not watch yet, for example one you installed later, a bar appears under the pane's title bar: "Abundio found … Turn on status tracking for it?" Choose:

- **Enable and restart (new session)**: watch it, and restart it in this pane now so its status shows at once. The restarted agent starts a new conversation.
- **Enable (next start)**: watch it from now on. Its status shows from the agent's next start.
- **Not now**: ask again after Abundio restarts. In a pane on a Host: after the server there restarts.
- **Never**: stop asking about this agent.

(With status hooks turned off, the same bar asks whether to **Add** the agent instead.)

The bar also appears in panes on a [remote Host](../features/remote-hosts.md#host-settings). Your answer then counts for that Host only.

## Notifications

Abundio sends a desktop notification when an agent needs you:

- **Waiting**: when you cannot see the agent's pane, because Abundio is in the background or the pane is in another Tab or Workspace.
- **Ready** and **Error**: when Abundio has been in the background for a few seconds. A failed command in a plain terminal notifies the same way.

Click a notification to go straight to that pane. Your system must allow notifications from Abundio.

The number of agents that need you is also shown on Abundio's app icon (the Dock on macOS, the taskbar on Windows). See [Agents and status icons](../basics/agents-and-status-icons.md#the-attention-count).

## Next steps

- Run several agents at once and see them all in the [Fleet Console](../features/fleet-console.md).
- Give your agents one-click prompts with [Prompt actions](../features/prompt-actions.md).
- Learn how [panes and tabs](../basics/panes-and-tabs.md) work.
