---
title: Statistics
description: See how much your Agents worked, when, and on what, and narrow the figures to some Agents or some Workspaces.
sidebar:
  order: 14
---

The **Statistics overlay** shows what your Agents have done: how long they worked, how many lines they changed, when they were busy and in which Workspaces. It counts the **Turns** of one Profile: each prompt you give an Agent and the work it does until it is done.

![The Statistics overlay, filtered to Claude Code](../images/statistics.png)

## Open it

- Press **Cmd+Shift+S** (macOS) / **Ctrl+Shift+S** (Windows/Linux).
- Or click the chart button at the right of the Overview bar.

Close it with its **×** button or **Esc**. Your terminals keep running behind it.

## What it shows

- **Summary cards**: working time, lines changed, files touched, the number of Turns and their average length, how often an Agent was blocked waiting on you, errors, and the **Top agent**.
- **Activity**: a chart of work over the chosen period.
- **By agent** and **By workspace**: how the work splits between your Agents and your Workspaces.
- **When you run agents**: on which weekdays and at what hours your Agents worked.
- **Turns**: every Turn in the period, 25 to a page, newest first. Click a column header to sort by it, and click it again to reverse the order. Turns whose changed lines could not be measured come last when you sort by **Lines**. **Export CSV** saves all of them, not only the page you see, in the same order.

Pick **Week**, **Month**, **Year** or **All** at the top right, and step back and forward through periods with the arrows.

If you have joined a Profile on another computer (see [Remote hosts](./remote-hosts.md)), a menu next to the title switches between your own Profile and that one.

## Filter by Agent or Workspace

Two menus at the top left narrow every figure on the page:

- **All agents**: tick one or more Agents, for example to see only Claude Code, or all the Agents you pay for.
- **All workspaces**: tick one or more Workspaces, for example the worktrees of one project.

With nothing ticked, a menu means "all". When both menus have picks, a Turn must match both: Claude Code's work in one project only, say. The menus list what was active in the chosen period, plus anything you already picked. A Workspace you have deleted still appears, under its old name. Turns that belong to no Workspace are listed as **Unknown workspace**. When two Workspaces have the same name, their folder is shown next to them.

You can also click a row in **By agent** or **By workspace** to add it to the filter or take it out. Those two lists keep showing every item, with the ones you have not picked dimmed, so you can still add them and compare.

Each menu's button says what you are looking at: **All agents**, the name of the one you picked, or how many you picked (such as **3 agents**). While a filter is on, a **Clear filters** button appears next to them. The summary cards, the Activity chart, the weekday-and-hour grid, the table and the CSV export all follow the filter. If nothing matches in the chosen period, the page says so and offers **Clear filters**.

The filter stays when you change the period. It is cleared when you close the overlay or switch Profile.

## How accurate it is

The figures are estimates. Abundio watches Agents from the outside, so times are approximate, and lines changed in a folder that is not a git repository cannot be counted. Use them to see trends, not exact totals.
