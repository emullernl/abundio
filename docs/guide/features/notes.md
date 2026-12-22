---
title: Notes
description: Keep one note per Workspace, with text and checklists, that you and your Agents can both read and add to.
sidebar:
  order: 6
---

Every Workspace has one **Note**: a simple notepad for to-dos, decisions and reminders about that project. It lives in the right sidebar, it saves itself, and the Agents in that Workspace can read it and add to it too.

## Open it

- Press **Cmd+Shift+K** (macOS) / **Ctrl+Shift+K** (Windows/Linux).
- Or open the right sidebar and click its **Notes** tab.

The Note shown is always the Active workspace's. Switch Workspace and the Note switches with it.

## Write

Just start typing where it says *Write a note…*. The toolbar above the Note has:

- **Bold** (**Cmd+B** on macOS / **Ctrl+B** on Windows/Linux)
- **Italic** (**Cmd+I** on macOS / **Ctrl+I** on Windows/Linux)
- **Strikethrough**
- **Bullet list**
- **Checklist**: items with a box you can tick. Checklist items can be nested.

That is all on purpose: it is a notepad, not a document editor. There are no headings, numbered lists, code blocks or links.

The Note is saved as you type (and when you click away). There is no save button and nothing to lose when you close the app.

## Agents and the Note

Agents running in an Abundio pane can use the Note through the `abundio` command (this is called **Agent control**):

- `abundio notes read` shows them the Note.
- `abundio notes append "…"` adds text, bullets or checklist items to the end, signed with the Agent's name. This is useful for a short handoff or a decision another Agent, or you, will need later.
- `abundio notes edit` changes one piece of text, for example to tick off a checklist item.
- `abundio notes write` replaces the whole Note.

Agents are told to change only their own lines unless you ask them to change yours. When an Agent changes the Note while it is open in front of you, the change appears straight away, and **Cmd+Z** (macOS) / **Ctrl+Z** (Windows/Linux) undoes it in one step.

On a [Host](remote-hosts.md), Agents can change the Note while no app is connected, and other computers can too. Nothing is overwritten: if you typed something here that was not saved yet, for example because the connection was gone, your text is added below the newer Note under **Unsaved notes from** with the date and time.

An Agent can reach the Notes of the other Workspaces in its Profile too, when it names them. The [Orchestrator](orchestrator.md) reads Notes to answer your questions.

To stop Agents from using the `abundio` command at all, turn off **Let agents control panes** in **Settings ▸ Agents**.

:::tip
Ask an Agent to "add what you decided to the Workspace notes" at the end of a task. The next Agent you start there can read it.
:::

The shortcut above is a default; change it in **Settings ▸ Keyboard**. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md).
