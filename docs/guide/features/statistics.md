---
title: Statistics
description: See how much your Agents worked, when, on what, and how many tokens they used, and narrow the figures to some Agents or some Workspaces.
sidebar:
  order: 14
---

The **Statistics overlay** shows what your Agents have done: how long they worked, how many lines they changed, how many tokens they used, when they were busy and in which Workspaces. It counts the **Turns** of one Profile: each prompt you give an Agent and the work it does until it is done.

![The Statistics overlay, filtered to Claude Code](../images/statistics.png)

## Open it

- Press **Cmd+Shift+S** (macOS) / **Ctrl+Shift+S** (Windows/Linux).
- Or click the chart button at the right of the Overview bar.

Close it with its **×** button or **Esc**. Your terminals keep running behind it.

## What it shows

- **Summary cards**: working time, lines changed, tokens, files touched, the number of Turns and their average length, how often an Agent was blocked waiting on you, errors, and the **Top agent**.
- **Activity**: a chart over the chosen period. Choose what it shows: **Working time**, **Turns**, **Lines** or **Tokens**.
- **By agent** and **By workspace**: how the work and the tokens split between your Agents and your Workspaces.
- **By model**: the tokens each model used and its share, largest first.
- **When you run agents**: on which weekdays and at what hours your Agents worked.
- **Turns**: every Turn in the period, 25 to a page, newest first. Click a column header to sort by it, and click it again to reverse the order. Turns whose lines or tokens could not be measured come last when you sort by **Lines**, **Tokens** or **Model**. **Model** shows the model that used the most tokens in a Turn, and how many other models it used (such as **+1**); point at it to see them all. Turns that were not measured show a dash. Point at a Turn's tokens to see the exact numbers. **Export CSV** saves all of them, not only the page you see, in the same order.

Pick **Week**, **Month**, **Year** or **All** at the top right, and step back and forward through periods with the arrows.

If you have joined a Profile on another computer (see [Remote hosts](./remote-hosts.md)), a menu next to the title switches between your own Profile and that one.

## Filter by Agent or Workspace

Two menus at the top left narrow every figure on the page:

- **All agents**: tick one or more Agents, for example to see only Claude Code, or all the Agents you pay for.
- **All workspaces**: tick one or more Workspaces, for example the worktrees of one project.

With nothing ticked, a menu means "all". When both menus have picks, a Turn must match both: Claude Code's work in one project only, say. The menus list what was active in the chosen period, plus anything you already picked. A Workspace you have deleted still appears, under its old name. Turns that belong to no Workspace are listed as **Unknown workspace**. When two Workspaces have the same name, their folder is shown next to them.

You can also click a row in **By agent** or **By workspace** to add it to the filter or take it out. Those two lists keep showing every item, with the ones you have not picked dimmed, so you can still add them and compare.

Each menu's button says what you are looking at: **All agents**, the name of the one you picked, or how many you picked (such as **3 agents**). While a filter is on, a **Clear filters** button appears next to them. The summary cards, the Activity chart, **By model**, the weekday-and-hour grid, the table and the CSV export all follow the filter. If nothing matches in the chosen period, the page says so and offers **Clear filters**.

The filter stays when you change the period. It is cleared when you close the overlay or switch Profile.

## Tokens

Models read and write text in small pieces called **tokens**. For each Turn, Abundio counts:

- **In**: new tokens the models read. This includes tokens the provider put in its cache (text it keeps so that it can be read again cheaply).
- **Out**: tokens the models wrote, including their thinking.
- **Cached**: tokens read again from that cache. An Agent sends the whole conversation with every step, so this number is often far larger than the others. It is shown apart and never counts towards shares, sorting or the chart.

Work that an Agent hands to its Subagents is included, under the model that did it. A cancelled Turn counts what it had used so far.

The numbers come from the files in which each Agent records its own sessions. Abundio keeps only the numbers and the names of the models, never any text. They appear a few seconds after a Turn ends, also while Statistics is open; for Grok Build it can take two minutes. Until then the Turn says **not measured**. If the Agent or a Subagent works on after that, the numbers go up a little later.

A Turn says **not measured** when Abundio could not read all of it. It never shows a part of the tokens, or 0. This is the case for:

- Turns from before Abundio counted tokens
- Gemini CLI, OpenCode before version 2, and Agents you added yourself
- an Agent that runs another Agent inside its own pane, or a Turn in which you changed to another session
- a Turn still running when you quit Abundio or close its window
- Lumo Code, when you cancel it while a Subagent is running, and Mistral Vibe, when it uses one of your own agent types as a Subagent
- an Agent whose new version records its sessions in a way Abundio does not know yet

Abundio cannot see what an Agent does not record, such as the small request that gives a session its title. So a total can be a little lower than the one your provider shows. Abundio does not show costs.

## How accurate it is

Apart from tokens, the figures are estimates. Abundio watches Agents from the outside, so times are approximate, and lines changed in a folder that is not a git repository cannot be counted. Use them to see trends, not exact totals.
