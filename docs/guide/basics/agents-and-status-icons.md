---
title: Agents and status icons
description: What each status icon means, how Abundio counts agents that need you, Agent handles, the Agents list, and what happens to agents when you restart.
sidebar:
  order: 3
---

Abundio keeps an eye on every terminal and every agent, and shows what each is doing with a **status icon**. This page explains the icons, the places they add up, and the tools for finding and naming your agents.

## Agent mode

A pane is in **agent mode** while an agent runs in it. Abundio notices this when it starts the agent for you, when you type a watched agent's command, or when the agent reports in through its status hooks. When the agent exits and you are back at the shell prompt, the pane is an ordinary terminal again.

Only **Watched** agents are recognised. You choose which agents are watched in **Settings ▸ Agents**. See [Your first Agent](../get-started/first-agent.md) for how to start one.

## Status icons

### For an agent

| Icon | State | Meaning |
| ---- | ----- | ------- |
| Amber spinning rings | **Working** | The agent is busy with your prompt. |
| Sky-blue question mark | **Waiting** | The agent is stopped until you answer, for example a permission question or a choice. |
| Purple check | **Ready** | The agent finished its work and you have not looked yet. |
| Red warning triangle | **Error** | The agent's work failed. |
| Green circle | **Idle** | Nothing is happening and there is nothing new to see. |

**Ready** and **Error** are like unread messages. They turn **Idle** when you click into the pane or type in it.

#### Subagents

Some agents hand parts of their work to **subagents**. While they run, a small white number at the upper-right corner of the agent's status icon (dark on a light theme) says how many there are (**9+** from ten). Hover over the icon for the exact count.

![The Agents list with a number beside the status icons of agents that run subagents](../images/subagents.png)

| Icon | Meaning |
| ---- | ------- |
| Amber rings with a steady number | The agent is working, and so are its subagents. |
| Amber rings with a pulsing number | The agent itself is done and waits for its subagents. It turns **Ready** when the last one finishes. |
| Any other icon with a number | The agent is in that state (waiting for you, for example) while its subagents go on. |

You see the number in the pane's title bar, in the Agents list, on the tiles of the [Fleet Console](../features/fleet-console.md) and in the [Orchestrator](../features/orchestrator.md) graph. Tabs, Workspaces, the [Navigator](../features/navigator-and-command-palette.md) and the Orchestrator button show the total of all their agents, and each Agents tile in the bar at the top shows the total for the agents in that state.

Claude Code, Codex, Copilot, Grok Build, Kimi Code, OpenCode and Qwen Code report their subagents. Gemini, Mistral Vibe, Antigravity and Lumo Code do not, so they never show a number. Older versions of Copilot count by name only, so several with the same name count as one.

If a number stays after the subagents are done, choose **Forget Running Subagents** in the pane menu (**⋯**) or in the agent's right-click menu in the Agents list. This only clears the number; it does not stop anything.

How Abundio knows that a subagent is done depends on the agent:

- **Claude Code, Grok Build, OpenCode 2 and Qwen Code** say themselves which subagents still run. The number follows that, however long they take.
- **Copilot** keeps a record of each session in its own folder. While subagents run, Abundio reads there which of them are done, also when one failed or you stopped it. The number follows that, however long they take. In a [container](../features/containers.md) Abundio cannot read that record, so Copilot follows the 2-hour rule below.
- **Codex and OpenCode 1** report when a subagent starts and stops. If a stop never arrives, Abundio stops counting the subagent after 2 hours without any sign that it still runs.
- **Kimi Code** reports starts and stops only, so there a subagent counts for at most 2 hours.

Older versions of Claude Code, Grok Build and Qwen Code that do not send a list follow the 2-hour rule too.

After an update of Abundio, Codex can ask you once to review its hooks. Abundio needs them to show the agent's status.

### For a plain terminal

A terminal without an agent has only three states:

| Icon | State | Meaning |
| ---- | ----- | ------- |
| Cyan chevrons `>>>`, gently pulsing | **Working** | A command is running. |
| Red warning triangle | **Error** | The last command failed. |
| Green circle | **Idle** | Waiting at the prompt. |

A terminal has no Ready state: when a command finishes well, its output is already the news.

### Where the states come from

For the built-in agents, Abundio adds small **status hooks** to each watched agent's own settings, so the agent itself reports when it starts working, waits for you and finishes. This is what makes **Waiting** possible. You can see exactly which file and which events for each agent in **Settings ▸ Agents** (expand the agent's row), and turn the hooks off with **Agent status hooks**.

Some agents also announce their state to the terminal itself, with a status sequence made for that (OSC 7501). Mistral Vibe 3 does (its tab status setting must be on, which it is by default). Abundio then shows exactly what the agent says, at once, including a failed or cancelled turn. This works for any watched agent that sends it, also one you add yourself, and needs no hooks.

Lumo Code announces less: that it works, that it waits for you, and that its turn is over. Its hooks tell Abundio whether the reply was finished. A finished reply shows as **Ready**. One that failed, or that you stopped, shows as **Idle**: Abundio cannot tell those two apart, so look at the pane. With the hooks off, the end of every turn shows as **Ready**.

Without either, Abundio guesses from how much output the terminal produces. That shows Working and Idle well, but cannot tell when an agent is waiting for you.

## Icons for a Tab and a Workspace

Status icons add up. Each Tab in the tab bar, and each Workspace in the left sidebar, shows the most urgent state among its agents, in this order: Error, Waiting, Ready, Working, Idle.

Agents and plain terminals are kept apart, so a busy shell never hides a waiting agent. When there are agents, the big icon is theirs, and a small icon in its corner appears only when a terminal is working or has failed. With no agents, the icon shows the terminals. A Workspace that is not open in this Window shows a grey moon.

The **Overview bar** at the top of the Window counts agents and terminals in each state across all your Opened workspaces.

## The attention count

The **attention count** is the number of panes that need you: agents that are **Waiting** or **Ready**, anything in **Error**, and agents that asked for your attention themselves. It counts across every Window. An agent that finishes a run of a [Repeating task](../features/repeating-tasks.md) does not count.

Abundio shows it on its app icon: in the Dock on macOS, on each Window's taskbar button on Windows, and in the launcher on Linux desktops that support it (such as Ubuntu and KDE). Turn this off in **Settings ▸ Agents ▸ Show attention count on app icon**.

[Notifications](../get-started/first-agent.md#notifications) tell you when an agent needs you while you are looking elsewhere.

## Agent handles

Every agent gets a short name, its **Agent handle**, such as "Claude 1" or "Codex 3". It is shown in the pane's title bar and in the Agents list. Other agents use it to talk to this one (see [Orchestrator](../features/orchestrator.md)).

- Abundio picks a handle when an agent starts: the agent's kind plus the lowest free number.
- Rename it with **Rename Agent…** in the pane menu (**⋯**) or by right-clicking the agent in the Agents list. "Reviewer" or "Frontend" are fine.
- A handle is unique within the Profile, ignoring upper and lower case and treating a space and a dash alike.
- The handle stays with the pane, also when Abundio restarts. It is cleared when the agent exits.

## The Agents list

The **Agents list** sits in the left sidebar, under your Workspaces. It has a row for every agent running in this Window's Opened workspaces. Each row shows the status icon, the agent's handle and, underneath, what the agent is doing (its own terminal title, or a progress line it set).

While another agent is driving an agent, for example reading its pane or prompting it, the driven agent's row shows a small badge with the other one's name, such as `← Claude 2`. It is the same badge as in the pane's title bar, so you can see which agents are talking to each other without opening their terminals. If the name is cut off, point at the row to read it in full. See [Orchestrator](../features/orchestrator.md#agent-control).

The [Orchestrator](../features/orchestrator.md) is always the first row, with the helpers it started below it. While it is not running its row is dimmed and not counted; click it to start the Orchestrator.

- **Click a row** to go to that agent: Abundio switches to its Workspace and Tab and focuses its pane.
- **Right-click a row** for the agent's menu: **Switch to**, **Open in Fleet Console**, **Rename Agent…**, **Copy handle**, **Forget Running Subagents** (only while the agent has [subagents](#subagents)), **Restart agent** (stops the agent and starts it again in its last conversation, after asking) and **Close pane**. The Orchestrator and its helpers have **Open Orchestrator View** instead of **Open in Fleet Console**, and the Orchestrator itself cannot be renamed. While the Orchestrator is not running, its dimmed row has a short menu: **Start Orchestrator** and **Open Orchestrator View**.
- The button in the list's header switches between **grouped by Workspace** (the default) and one flat list sorted by handle.
- Drag the line above the list to give it more or less room, or click its header to collapse it.

### Going from agent to agent

Press **Ctrl+Cmd+→** / **Ctrl+Cmd+←** (macOS) or **Ctrl+Shift+End** / **Ctrl+Shift+Home** (Windows/Linux) to go to the next or previous agent, in the order of the Agents list. This works even when the list is collapsed. An Orchestrator that is not running is skipped. In the [Fleet Console](../features/fleet-console.md) and the [Orchestrator](../features/orchestrator.md) view the same keys move between agents without leaving that view.

## When you restart Abundio

When a Workspace opens again, for example when you start Abundio, each agent it had comes back in the same pane. If Abundio knows the agent's last conversation in that pane, the agent **resumes** it instead of starting fresh. This also happens when a Workspace's terminals restart because its [environment variables](../features/environment-variables.md) changed.

- If that conversation no longer exists, the agent shows its own error and you start it again yourself.
- Agents you added yourself always start fresh, because they do not tell Abundio which conversation they are in.
- [New task](../features/new-task.md) never resumes: it always starts its agent fresh, with the new task.
- Turn resuming off in **Settings ▸ Agents ▸ Resume the last session when agents relaunch**. For agents on a [Host](../features/remote-hosts.md#host-settings), pick that Host in Settings first.

An agent you quit yourself, so that the pane is back at the shell prompt, is not started again.
