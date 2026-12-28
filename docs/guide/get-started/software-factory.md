---
title: Set up your software factory
description: Let Agents build your ready issues one after another, on a Host and in a Container, while you sleep, and wake up to pull requests.
sidebar:
  order: 4
---

A **software factory** is a way of working where you feed in work, Agents build it on their own, and pull requests come out for you to review. If you allow it, they can also merge what passes every check.

Abundio has the parts you need: a [Host](../features/remote-hosts.md) that keeps running while your computer sleeps, a [Container](../features/containers.md) that lets an Agent work without asking, and a [Repeating task](../features/repeating-tasks.md) that picks up the next piece of work as soon as the last one is done. This page shows one way to put them together.

## Run it on a Host

Put the factory on a Linux or Mac server you reach with ssh. See [Remote hosts](../features/remote-hosts.md).

- Its Agents keep working while your computer sleeps or is away from home.
- The Abundio server starts the runs of a Repeating task also when no computer is connected, and goes on with them after it restarts. See [Repeating tasks on a Host](../features/remote-hosts.md#repeating-tasks-on-a-host).
- When you connect again, the history of every run is there.

You can run a factory on your own computer too. It then only works while Abundio runs and the computer is awake.

## Run it in a Container

An Agent that asks for permission waits until you answer, also at night. A run then stands still until morning.

Run the Workspace in a [Container](../features/containers.md) instead. The Container sees only the Workspace folder, not the rest of your files, your SSH keys or your logins. That makes it safer to let the Agent run commands without asking. Use the [firewall](../features/containers.md#firewall) to choose which sites it may reach.

Use one container for the whole Profile: **Settings ▸ Containers ▸ Run all workspaces in one container**. See [One container for everything](../features/containers.md#one-container-for-everything). Agents then sign in once, and the worktrees a run makes join that same container. With a container per Workspace, each new worktree would get a fresh container where no Agent is signed in, and a helper started there would wait at a login prompt all night.

Whatever else you allow, allow at least the command every run ends with, `abundio task`. In Claude Code, for example, add this to `.claude/settings.json` in the project:

```json
{ "permissions": { "allow": ["Bash(abundio task:*)"] } }
```

### Before the first run

The container has none of your logins, so set these up once, in a terminal inside it:

- Sign in to the Agent. See [Sign in inside the container](../features/containers.md#sign-in-inside-the-container).
- Run `gh auth login`, then `gh auth setup-git`, so `gh` and `git push` work. Your SSH keys are not in the container.
- In **Allow list** firewall mode, tick **GitHub** under **Also allow**.
- Make the labels the task uses in the repository: `ready`, `in-progress` and `needs-attention`. Adding a label that does not exist fails.

Then start one run by hand, with `abundio task run "Build ready issues"` or **Run now** in the overview, and watch it get as far as the pull request before you leave it alone.

## Feed it work

The factory needs a place to find its next piece of work. The simplest is GitHub issues with a label, such as `ready`. An Agent can read them with the `gh` command, and [New task](../features/new-task.md) already knows a repository's issues. Any board the Agent can reach through an MCP server works too.

Put the label on an issue only when it is truly ready. A ready issue says:

- what to build, and what is out of scope
- how to test it, such as which page to open and which account to use
- when it is finished: a short list the Agent can check off

## Start the line

Make one **back-to-back** Repeating task in the Workspace: the next run starts when the last one ends, after a pause. In any terminal of the Workspace:

```bash
abundio task create "<the task below>" --back-to-back --pause 10m --name "Build ready issues"
```

You can also make it in [New task](../features/new-task.md): **Describe** the task, then under **Repeat** choose **Back-to-back**.

Here is an example task. Change it to fit your project.

```text
Build one ready issue, then stop.

1. Find the oldest open issue in this repository with the label "ready"
   (gh issue list --label ready). If there is none, run
   abundio task wait 1800 "no ready issues" and stop.
2. Swap its label "ready" for "in-progress", so no one else takes it.
3. Make a branch named after the issue in its own git worktree
   (abundio worktree new), and start a helper Agent in it with the
   abundio command. Prompt it with the steps below and wait for its
   answer. Close the worktree's Workspace once the pull request is open.
4. Build the whole issue, with tests.
5. Run the repository's tests, linter and build. Fix what you broke.
6. Review your own diff: first for bugs, then for security problems.
   Fix what you find.
7. If there is something to see in a browser, start the app locally
   and test every flow the issue describes.
8. Open a pull request that links the issue.
9. If you get stuck, or the issue is unclear: commit and push what you
   have, comment on the issue with the exact question, swap its label
   for "needs-attention", and run abundio task done "parked #<number>:
   <the question>". Use abundio task failed "<the reason>" only when
   something is broken that will stop the next run too, such as gh not
   being signed in or the tests not running at all.
10. Otherwise run abundio task done "<what you built, with the
    pull request link>".

Never ask me anything during the run. Decide small questions yourself
and write them in the pull request.
```

Do not use `abundio task done --last` here: new issues may arrive later, and `--last` ends the task. See [How a run ends](../features/repeating-tasks.md#how-a-run-ends) for what each command does.

## Rules that keep the line moving

### Settle questions up front

An Agent that builds alone cannot ask you anything. So settle the questions before an issue gets the `ready` label, not during the run. The few minutes you spend on a clear issue save a run that goes the wrong way.

### Stuck Agents park, they do not block

When an Agent cannot go on, it should leave a clear question on the issue, mark it, and end the run as done: parking an issue is a normal result, not a failure. The next run takes the next issue. In the morning you answer the questions, put the label back to `ready`, and the factory picks the issue up again.

Keep `abundio task failed` for a broken setup. After three failed runs in a row, Abundio pauses the task by itself, so a broken setup does not burn through your work, while hard issues never stop the line.

### Agents check their own work

Ask the Agent to run the tests, review its own diff and test in a browser before it opens a pull request. Then the pull requests you read in the morning are already checked once.

### One issue at a time

Each run builds one issue. Runs do not overlap: a back-to-back task waits for the last run to end. That keeps the runs easy to follow and the machine cool. For more speed, let a run start helper Agents in worktrees of their own.

## Watch the floor

You do not need to sit and watch. A run that goes well, or finds nothing to do, is silent. You are told when an Agent asks you something, a run fails, or a task pauses or ends by itself. See [When you are told](../features/repeating-tasks.md#when-you-are-told).

When you do look:

- The **Overview bar** at the top of the Window counts the Agents in each state. See [Agents and status icons](../basics/agents-and-status-icons.md).
- The **Repeating tasks** overview (**Cmd+Shift+R** on macOS, **Ctrl+Shift+R** on Windows/Linux) shows every run and the Agent's own summary of it.
- The [Fleet Console](../features/fleet-console.md) shows every Agent as a live terminal.
- The [Orchestrator](../features/orchestrator.md) answers questions such as "what got done last night?".
- The [Pull requests](../features/pull-requests.md) section lists your open pull requests, with their review and CI state.

## Tips

### Spread the work over the week

A factory that runs day and night can use up the limits of your Agent's plan before the week is over. Abundio does not watch those limits for you. Some ways to spread the work:

- a longer `--pause` between runs
- runs on an interval or at set times instead of back-to-back, such as `--every 3h` or `--at 02:00 --days weekdays`
- a small script that the task runs first, which says whether to go on or to wait. The task then runs `abundio task wait <seconds> "<reason>"` when it should wait.

### Let it merge, if you trust your checks

You can let the Agent merge a pull request itself, once every check passes and every review comment is answered. Do this only when your tests and reviews are good enough to trust without you. Never let it bypass branch protection or turn off a check to get a merge through.
