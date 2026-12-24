---
title: New task
description: Start an Agent with a task as its first prompt, from your own words or a GitHub issue, in a new Tab, a new worktree or an Agent that is already running.
sidebar:
  order: 3
---

**New task** starts an Agent and hands it a job in one step. You describe what you want done, or pick a GitHub issue, choose where the Agent should work, and Abundio starts the Agent with that task as its first prompt.

![The New task dialog](../images/new-task.png)

## Open it

- Press **Cmd+Shift+T** (macOS) / **Ctrl+Shift+T** (Windows/Linux).
- Click the button beside the **+** in the Tab bar.
- Choose **New Task…** in the Command palette.
- Use **New task…** on a Workspace's menu in the sidebar.
- In the [Fleet Console](fleet-console.md), use the toolbar's **New task** button or **Add agent ▸ New task**.

The dialog starts on the Workspace whose menu you used, else on the Active workspace (in the Fleet Console, the focused tile's Workspace). Wherever you opened it, you can pick another Workspace at the top; what you typed stays. A Workspace whose folder is missing is listed but cannot be picked, and a closed one is opened when you start.

## 1. Say what needs doing

Choose a source:

- **Describe**: type the task in your own words.
- **GitHub issue**: pick one of the repository's open issues. You can search them by number or title; issues assigned to you are marked. Only the issue's number, title and link are sent; the Agent reads the issue itself.

  This is offered only in a git Workspace with a GitHub remote, and it uses the GitHub CLI (`gh`) on your computer, signed in to an account that can see the repository. If that is missing, the dialog says why, and a described task still works.

You can add an optional note. It is added after the task.

Click **Show prompt** to see exactly what the Agent will receive.

Under **Repeat**, a described task can also run again and again: on an interval, at set times or back-to-back. It then runs in new Tabs or in an existing Agent, not in a new worktree. See [Repeating tasks](repeating-tasks.md).

## 2. Choose where it runs

Under **Where**, pick one of three destinations:

- **New worktree** (the default): creates a new git worktree, a second checkout of the repository on a fresh branch in its own folder, and starts the Agent there. The dialog fills in a branch and folder, which you can change. For an issue the branch is `issue-<number>-<title>`, starting with `fix/` for issues labelled `bug` and `feat/` for issues labelled `enhancement`. The repository's worktree setup commands run first. If one fails, the Agent is not started and the pane stays a plain shell with the error. See [Git changes and worktrees](git-changes-and-worktrees.md).
- **New tab**: starts the Agent in a new Tab of the Workspace, alongside what is already open.
- **Restart agent**: replaces an Agent that is already running in the Workspace with a fresh one that gets the task. It picks the focused pane if it runs an Agent, else the only Agent pane; if there are several, you choose. If that Agent is busy (Working or Waiting), the button reads **Interrupt and restart** so you know.

Abundio remembers the destination you last picked. If it does not fit a Workspace (no Agent to restart, or not a git repository), the dialog uses **New tab** for that time only.

The new Tab is named after the task, for example `#123 Fix login redirect`.

## 3. Pick the Agent and start

The Agent defaults to the one already running in that Workspace. Change it under **Agent** if you like. Then click the start button, or press **Cmd+Enter** (macOS) / **Ctrl+Enter** (Windows/Linux).

## Which Agents can take a task

Only Agents that can take a first prompt on their command line and still stay open for more are offered. Most built-in Agents can. Kimi Code cannot, because it runs one prompt and exits. A custom Agent can, once you fill in its task argument in **Settings ▸ Agents** (for example `-i {prompt}`). See [Supported agents](../reference/supported-agents.md).

Starting a task also needs zsh or bash as the terminal's shell.

## Good to know

- A task that does not repeat is sent once. If the Agent is relaunched later (for example when the app starts again), the task is not sent again. When Abundio can resume the Agent's conversation, the task is already part of it.
- The task is passed to the Agent directly when it starts, not typed into the terminal.
- New task never offers a plain terminal; for that, open a new Tab or split a pane.

## Templates

**Settings ▸ Tasks** holds two templates that wrap your task before it is sent:

- **Task template**, for a task you describe. `{{input}}` stands for your text. By default it is just `{{input}}`.
- **Issue template**, for a GitHub issue. `{{number}}`, `{{title}}` and `{{url}}` stand for the issue. By default it asks the Agent to start work on the issue and to ask you before closing it.

Each has a **Reset to default** button.

Agents can also start helpers with a task of their own, through the `abundio` command (Agent control), for example `abundio agent start` or `abundio worktree new`.

The shortcut above is a default; change it in **Settings ▸ Keyboard**. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md).
