---
title: Prompt actions
description: Save prompts you send often as buttons under each Agent pane, with optional fields to fill in, and send them with one click or a shortcut.
sidebar:
  order: 4
---

A **Prompt action** is a saved prompt you can send to a running Agent with one click. "Review the changes", "Run the tests and fix what fails", `/compact`: anything you type again and again. A Prompt action can ask you for a few values first, such as a file or a level of detail, and fill them into the text.

## The Action bar

Every pane running an Agent has an **Action bar**: a strip of buttons along its bottom edge, one per Prompt action offered for that Agent.

- **Click** a button to send its prompt. The prompt is pasted into the Agent and submitted, as if you had typed it and pressed Enter.
- **Option+click** (macOS) / **Alt+click** (Windows/Linux) pastes the prompt without submitting it, so you can add to it first.
- **Hover** a button to see its full name and a preview of the text it will send.
- A name ending in `…` means the action will ask you for values before it sends anything.
- The first nine buttons carry a number. **Cmd+1** to **Cmd+9** (macOS) / **Ctrl+Shift+1** to **Ctrl+Shift+9** (Windows/Linux) send the button with that number in the focused pane. The number belongs to the button's place in the bar, not to the action, so the same action can have a different number in another Agent's pane.
- Right-click a button to **edit** it, hide it from the bar, or **delete** it (deleting asks first).

While an Agent is **Waiting** for your answer to a question or permission prompt, its buttons are greyed out. Sending a prompt then would answer a question you have not read. While it is **Working**, you can still send: the Agent queues it.

If you have not made any Prompt actions yet, the bar shows **Add a prompt action** instead.

Prompt actions also work in [Fleet Console](fleet-console.md) tiles and in the Orchestrator's Peek.

## Create a Prompt action

There are two places to make one:

- **From a pane**: click the **+** at the end of the Action bar (or **Add a prompt action** in an empty bar), or choose **Add Prompt Action…** from the pane's **⋯** menu. Give it a **Button name** and the text it **Sends**, then **Add action**.
- **In Settings ▸ Prompt actions**: here you can also reorder actions, which changes their numbers in the bar.

Each action has:

- **Button name**: what the button says.
- **Sends**: the prompt itself. It can be several lines.
- **Offered for**: which Agents get the button. **All agents** (including Agents you add later), or **Only the agents I pick…**. An action made from a pane starts out offered only for that pane's Agent, since commands like `/review` differ between Agents.
- **Show in the pane's action bar**: turn this off to keep a rarely used action out of the bar. It is still in the Command palette.

In a pane, actions offered for that Agent alone come first, then those offered for all Agents, each in the order set in Settings.

## Fields to fill in

Put a word in double braces in the text, like `{{file}}`, and the action asks for it before sending. Each such word is a **parameter**. The same word used twice is asked once.

For each parameter you choose a type:

- **text**: a line of text (Shift+Enter adds a line).
- **number**: checked before sending.
- **choice**: one of a fixed list you write, such as `low, medium, high`.
- **toggle**: on or off. You write the wording to insert for each state, rather than "true" or "false".
- **attachment**: one or more files, picked with a file picker or pasted from the clipboard (including a copied image). The file's path goes into the prompt. For an agent on a [remote Host](remote-hosts.md) or in a [container](containers.md), **Paste from clipboard** and **Choose file…** copy the image there and attach its location there (the button reads **Sending image…** meanwhile); only images can be attached that way, not copied or chosen files of other kinds. The image's thumbnail appears at the bottom of the pane once the action is sent.

A parameter can have a default value. Parameters are required unless you untick **Required** (a toggle is never required). An optional parameter left empty drops out of the prompt, together with the space around it.

When you send such an action, a small dialog asks for the values. **Enter** sends; **Option+Enter** (macOS) / **Alt+Enter** (Windows/Linux) pastes without submitting.

## From the Command palette

The [Command palette](navigator-and-command-palette.md) (**Cmd+K** on macOS / **Ctrl+K** on Windows/Linux) lists the Prompt actions of the focused pane under **Prompt Actions**, including the ones hidden from the bar. It shows them only when the focused pane runs an Agent.

## Settings

- **Settings ▸ Prompt actions**: create, edit, reorder and delete actions.
- **Settings ▸ Terminal ▸ Show prompt actions under agent panes**: hide the Action bar everywhere. Nothing is deleted, and the Command palette still reaches every action.
- **Settings ▸ Keyboard**: change the shortcuts for the nine numbers. See [Keyboard shortcuts](../reference/keyboard-shortcuts.md).

:::note
The [Orchestrator](orchestrator.md)'s pane has its own Prompt actions (its suggested questions) and does not show the ones for coding Agents. In the **Offered for** list, these are **Only the Orchestrator**.
:::

:::tip
Prompt actions are a lasting button for a prompt you send often. For a one-off job that starts a new Agent, use [New task](new-task.md) instead.
:::
