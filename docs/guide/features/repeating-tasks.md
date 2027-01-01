---
title: Repeating tasks
description: Let an Agent do the same task again and again, on an interval, at set times or back-to-back, and see how every run went.
sidebar:
  order: 3.5
---

A **Repeating task** is a task that Abundio starts for you over and over: every two hours, each weekday morning, or again as soon as the last one is done. Each time it starts is a **run**: an Agent gets your task in a fresh session, does the work, and tells Abundio how it went.

![The Repeating tasks overview](../images/repeating-tasks.png)

## Make one

1. Open [New task](new-task.md) (**Cmd+Shift+T** / **Ctrl+Shift+T**) and **Describe** the task. A GitHub issue cannot repeat. Pick the Workspace it runs in at the top of the dialog; once the task is saved, its Workspace cannot be changed.
2. Under **Repeat**, choose when it runs:
   - **On an interval**: every so many minutes, hours or days, counted from one start to the next. At least 1 minute, at most 4 weeks. The first run starts right away.
   - **At set times**: on the weekdays you pick, at one time of day. The time is in the time zone of the computer you made the task on, also when it runs on a Host elsewhere.
   - **Back-to-back**: the next run starts when the last one ends, after a pause if you fill one in. The first run starts right away.
3. Give it a **Name** if you like, in the field under the text; it can have at most 200 characters. Left empty, the name is made from the first words of the task, and the field shows what it will be. The name is what you see in the overview, in notifications and on the Tab of each run.
4. For a task on an interval or back-to-back, turn on **Working hours** if it should start only at certain times. See [Working hours](#working-hours).
5. Set limits if you want them:
   - **Stop after (runs)**: the task ends after this many runs. Runs with [nothing to do](#when-there-is-nothing-to-do) do not count.
   - **Longest run (minutes)**: a run that takes longer is ended and counts as failed.
   - **Ends**: **Never**, or **On a date**. A date starts at one week from today, at the end of the day; change it as you like. Without a time the task ends at the end of that day.
6. Under **Where**, choose where each run happens:
   - **New tab**: each run gets a Tab of its own, in the background. Under **Agent**, pick which kind of Agent it starts.
   - **Existing agent**: pick one of the Agents running in the Workspace. Each run replaces the session in its pane with a fresh one of the same kind, and waits while that Agent is busy or you are typing there. If only one Agent can be used, it is already picked. An Agent that cannot be used is greyed out and says why.
7. Click **Save and repeat**. The overview opens with your task in it, and a closed Workspace is opened.

A run never takes your keyboard focus and never switches your view.

:::caution[Permission prompts hold a run up]
An Agent that asks for permission waits until you answer, also at night. Before you leave a task alone, allow what it needs in the Agent's own settings. Allow at least the command every run ends with, `abundio task`. In Claude Code, for example, add this to `.claude/settings.json` in the project:

```json
{ "permissions": { "allow": ["Bash(abundio task:*)"] } }
```
:::

## Working hours

A task on an interval or back-to-back runs day and night, unless you give it **Working hours**: the weekdays, and a **From** and a **to** time, such as weekdays from 09:00 to 18:00. Abundio then starts runs only within them. Without working hours nothing changes.

- **When the hours begin**, a run starts right away, and the task goes on from there. Every 2 hours means 09:00, 11:00, 13:00 and so on.
- **When the hours end**, a run that is still going may finish. Only new runs wait.
- **Outside the hours** the task waits quietly. The overview shows the next run at the next opening, and nothing is listed as skipped.
- **Past midnight**: when the end is earlier than the start, as in 22:00 to 06:00, the hours go on until the next morning. They belong to the day they start on, so Friday 22:00 to 06:00 ends on Saturday morning.
- **If the computer was asleep or Abundio was closed** when the hours began, the first run starts as soon as it can, as long as the hours have not ended.
- **Run now** always starts a run, also outside the hours.

The times are in the time zone of the computer you made the task on, also when it runs on a Host elsewhere. A change of the hours counts at once: if it is now within the new hours and a run is due, it starts. A task at set times has no working hours.

## Ask an agent to set one up

You can also ask an Agent you are working with, in your own words: "check the open pull requests every weekday at nine" or "pause the dependency task". It uses the `abundio` command, which it knows from the Abundio skill. The task is active at once: you are not asked to approve it. The Agent should tell you when the task runs, when it ends and where the runs happen.

The overview shows which Agent made a task and which one changed it last, such as **Made by Claude 2 · changed by Codex 1**. When you edit the task yourself, the "changed by" part goes away.

This needs [agent control](orchestrator.md#agent-control) to be on. You can use the same commands yourself in any terminal of Abundio:

| Command | What it does |
| --- | --- |
| `abundio task list` | Lists the tasks of this Workspace; with `--all`, of the whole Profile. |
| `abundio task show <task>` | Shows one task and its last 10 runs; `--runs <n>` for up to 50. |
| `abundio task create "<text>" <schedule>` | Makes a task. It opens the Workspace if that was closed. |
| `abundio task update <task> …` | Changes only what you give. `--prompt "<text>"` replaces the text. |
| `abundio task pause <task>` | Pauses it; a run that is going on finishes first. |
| `abundio task resume <task>` | Lets it go on. |
| `abundio task run <task>` | Starts a run now. |
| `abundio task stop <task>` | Ends the run that is going on. |
| `abundio task delete <task>` | Removes the task and its past runs. |

`<task>` is the task's name or its id. Add `--workspace <name>` for a task in another Workspace.

These options go with `create` and `update`:

| Option | What it means |
| --- | --- |
| `--every 30m` | On an interval, in minutes (`m`), hours (`h`) or days (`d`). |
| `--at 09:00 --days weekdays` | At a set time: `daily` (when you leave out `--days`), `weekdays`, `weekends`, or a list such as `mon,wed`. |
| `--back-to-back --pause 10m` | Again as soon as the last run ended, or after the pause. |
| `--hours "weekdays 09:00-18:00"` | [Working hours](#working-hours), with `--every` or `--back-to-back`. The days are as for `--days`; without them, every day. |
| `--time-zone Europe/Amsterdam` | The time zone of `--at`, `--hours` and `--ends`. Without it, that of your own computer. |
| `--max-runs 10` | Ends after this many runs. |
| `--ends 2027-01-31` | Ends on this date, at the end of the day; `"2027-01-31 18:00"` for a time. |
| `--time-limit 1h` | The longest a run may take. |
| `--kind codex` | Which kind of Agent each run starts, in a new Tab. |
| `--agent "Claude 2"` | Use this existing Agent. Each run replaces its conversation. |
| `--name "Check the build"` | The name in the overview. |

With `update` you can also take something away: `--no-hours`, `--no-max-runs`, `--no-end`, `--no-time-limit`, and `--new-tab` instead of an existing Agent.

**During a run**, the Agent and the helpers it started can look at your tasks, but change or pause only the task they are working on. They cannot make new tasks, or start, stop, resume or delete any. This way a task that nobody is watching cannot multiply.

## How a run ends

Abundio adds a short instruction to your task: the Agent must report the end of the run with one of these commands.

| Command | What it means |
| --- | --- |
| `abundio task done "<summary>"` | The run went well. |
| `abundio task done --last "<summary>"` | The run went well and nothing is left to do, so the task ends. |
| `abundio task wait <seconds> "<reason>"` | There was nothing to do now, but there may be later. Only in a back-to-back task: the next run waits this long. |
| `abundio task failed "<reason>"` | The Agent could not do it. |

They work only in the pane of a run. **Show prompt** in the dialog shows your task without this instruction.

A run ends in one of these ways:

- **Good**: the Agent reported that it is done. The Tab made for the run closes, unless you typed in it.
- **Nothing to do**: the Agent found no work and asked to wait. Its Tab closes as after a good run.
- **Failed**: the Agent said so, stopped with an error, took longer than the limit, or [went quiet without a report](#when-the-agent-waits-for-something). The Tab stays open so you can look. If the Agent still reports **done** later, the run becomes good; if it reports **wait**, it becomes nothing to do. A task that has paused or ended by then stays so until you resume it.
- **Stopped**: you stopped it, interrupted the Agent, or closed its pane.
- **Interrupted**: Abundio stopped during the run.
- **Skipped**: the run could not start on time, because the previous one was still going, the Workspace was closed or its container was not ready, or Abundio was not running. A skipped run is never made up for later; only the first run of the [working hours](#working-hours) may start late.

After three failed runs in a row the task pauses itself. It also pauses when its Agent is switched off or the pane it uses is closed.

### When the Agent waits for something

An Agent may stop typing while its work goes on: a long build runs in the background, or another Agent works for it. When it goes quiet without a report, what Abundio does depends on what it can know:

| Situation | What happens |
| --- | --- |
| It waits for another Agent or pane with `abundio agent wait`, `abundio agent prompt --wait` or `abundio pane watch` | The run goes on and the Agent is not reminded. This works for every Agent. |
| Claude Code, Qwen Code or Grok Build says that something still runs in the background, or that it will wake itself up later | The Agent gets a reminder every 30 minutes. The run goes on as long as it answers, and fails when it does not answer within 2 minutes. |
| Claude Code or Grok Build says that nothing is running | The Agent gets one reminder after 2 minutes. The run fails after 2 more quiet minutes, also when the Agent answered without reporting. |
| Any other Agent, and Qwen Code when it lists nothing | The Agent gets a reminder after 2 minutes. If it does not answer within 2 minutes, the run fails. If it answers, the run goes on, with a reminder every 30 minutes. |

In the last case Abundio cannot tell whether the Agent is waiting or is asking you something. So, once per run, it marks the pane with "Still going, but it has not said why it waits" and sends you a notification. Have a look: if the Agent asked a question, answer it. The mark goes away when you look at the pane or when the run ends; a failed run replaces it with its own mark.

If you typed something in the pane that may not be sent yet, Abundio does not send a reminder, because that would send your text too. The run then fails after the same time, unless the Agent's background work is known to be running.

:::note[A waiting run has no end of its own]
A run whose Agent keeps answering can go on forever, and a back-to-back task waits for it. Fill in **Longest run** if you want a hard limit. It counts the time the Agent waits for its own work, but not the time it waits for your answer.
:::

### When there is nothing to do

In a **back-to-back** task the Agent can say that it found no work, and how long to wait before the next run: from 1 second to 4 weeks. This saves the tokens of starting an Agent again and again for nothing. You can say in the task how long it should wait, for example "if there are no open issues, wait half an hour"; otherwise the Agent is advised to wait 5 minutes or more.

- The next run starts after that time, or after the task's own pause if that is longer. If that is outside the task's [working hours](#working-hours), it starts when they begin again. **Run now**, or **Pause** and then **Resume**, starts one without waiting.
- Several such runs in a row are one line in the list of runs, with how many there were, since when, and the latest reason.
- They do not count towards **Stop after (runs)**, and they start the count of failed runs in a row again.

:::caution[A task that never finds work does not stop by itself]
Because these runs do not count, **Stop after (runs)** does not end a task that never finds work. Set an end date if it should not go on forever, and a pause if you want a minimum time between runs.
:::

## The overview

Open it with **Cmd+Shift+R** (macOS) / **Ctrl+Shift+R** (Windows/Linux), the button with two arrows at the right of the Overview bar, or **Repeating Tasks** in the Command palette. Close it with **Esc**.

It lists every repeating task of the Profile's Workspaces, also those on [Hosts](remote-hosts.md) you have joined. For each task you see when the next run starts, how many runs there were and how the last one ended. Click **Runs** to see the last 50 runs, and click a run to read the Agent's own summary, or the end of its screen if it left none.

### Filter and sort

The controls at the top of the overview help when you have many tasks:

- **All workspaces**: tick one or more Workspaces to see only their tasks, also those on Hosts. The menu lists only Workspaces that have repeating tasks. A git worktree is a Workspace of its own here. **Clear filter** shows everything again. The filter is also cleared when you close the overview, and when you save a new task that it would hide.
- **Sort by**: **Name** (the default), **Last run**, **Next run**, **Status** or **Workspace**. By status, tasks that wait for you come first. The button beside it reverses the order. Tasks that have never run, or have no next run, stay at the end. Your choice is kept, also after a restart.

The tasks of each Host stay in their own section, sorted in the same way.

### What you can do with a task

With the buttons on a task you can:

- **Go to agent**: jump to the pane of the current or last run, while it exists.
- **Run now**: start a run at once, also of a paused task.
- **Stop run**: end the run that is going on. Its pane stays.
- **Pause** and **Resume**: a run that is going on finishes first when you pause.
- **Edit**: change anything about the task except its Workspace. The change counts from the next run. A name you or an Agent chose stays when you change the text; empty the **Name** field to get one made from the text again. A Tab that is already open keeps its name.
- **Delete**: remove the task and its past runs. A run that is going on continues as an ordinary Agent.

A task that has reached its number of runs or its end date can be resumed only after you raise that limit.

## When you are told

A run that goes well, or finds nothing to do, is silent: no notification, and no number on the app icon. You are told when:

- an Agent asks you something during a run (the task then says **Waiting for you**)
- a run fails
- a run goes on, but Abundio [cannot tell what its Agent waits for](#when-the-agent-waits-for-something)
- a task pauses itself
- a task ends by itself

## When tasks run

A task runs where its Workspace's terminals run, and only while that Workspace is open:

- **On this computer**, Abundio must be running and the computer awake.
- **On a Host**, the Abundio server starts the runs, also when no computer is connected and after the server restarts. What you should know is kept until you connect again. See [Remote hosts](remote-hosts.md#repeating-tasks-on-a-host).

The Agent must be able to take a task when it starts, and the terminal's shell must be zsh or bash, as for [New task](new-task.md#which-agents-can-take-a-task).
