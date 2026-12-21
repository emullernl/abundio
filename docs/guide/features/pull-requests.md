---
title: Pull requests
description: See the GitHub pull requests waiting for your review and your own open pull requests, with their review and CI state.
sidebar:
  order: 9
---

The **Pull Requests** section shows your GitHub pull requests (PRs) without leaving Abundio: the ones waiting for your review, and the ones you opened. For each PR you see its review state and whether its CI checks (the automatic tests GitHub runs) passed.

## What you need

Abundio talks to GitHub through the GitHub command-line tool, `gh`. It has no GitHub login of its own.

1. Install `gh` from [cli.github.com](https://cli.github.com).
2. Sign in once in a terminal: `gh auth login`.

If `gh` is missing the section says **gh CLI not found**; if you are not signed in it says **gh not authenticated**. Those messages appear only when there is no list to show: a [remote Host](remote-hosts.md) can still bring in its own PRs when `gh` is missing on this computer.

## Where to find it

The Pull Requests section sits at the bottom of the right sidebar, below **Commits**, whatever tab of the sidebar is open. Show the right sidebar with **Cmd+Shift+G** (macOS) / **Ctrl+Shift+G** (Windows/Linux). Click the section's header to fold it, and drag the line above it to give it more room.

The Overview bar at the top of the Window also counts **Review requested** and **My open PRs** for the Active profile.

## The two lists

The section has two lists, one above the other. Drag the line between them to resize them.

- **Review Requested**: open PRs where someone asked for your review.
- **My Open PRs**: open PRs you wrote.

Each row shows:

- the PR number and title,
- the author and the repository,
- a cloud label with a **Host**'s name for a PR found with that Host's GitHub account (hover it to see the account name),
- **Draft** for a draft PR,
- the review state: approved (a check mark) or changes requested,
- a coloured dot for CI: passed, failed or still running.

Click the open icon on a row to open the PR in your browser.

### PRs on a remote Host

Repositories of Workspaces on a [remote Host](remote-hosts.md) — in a Remote profile's Window or in a **Joined profile** — are tracked together with this computer's, in **Profile**, **Repo** and the Overview bar counts.

- This computer's GitHub account is always used first.
- Only for a repository on a Host that this computer's account cannot see does Abundio ask the account signed in on that Host, by itself — no setting, and the Host needs no `gh` when the accounts are the same.
- A PR found that way is a **Host-account PR**. It is marked with the Host's name and otherwise behaves like any other PR: it counts, notifies, can be unread, and opening it marks it read in the Host's account. In **All**, only the Host-account PRs of repositories your Window's Workspaces use are shown.
- When no account can see a repository, **Repo** says so (and how to fix it: sign in to `gh` on this computer or on the Host); **Profile** notes how many of its main repositories are not visible, with their names on hover.
- While a Host is not connected, its last known PRs stay, with a note that they may be out of date. They are refreshed when it reconnects.

### Choose which PRs to show

Each list has a dropdown with three scopes:

| Scope | Shows PRs in |
| --- | --- |
| **Profile** (the default) | every GitHub repository the Active profile's Workspaces point at, on this computer and on Hosts. |
| **Repo** | the Active workspace's repository only. |
| **All** | every repository on this computer's GitHub account, plus the Host-account PRs of this Window's repositories. |

Each list remembers its own choice. The counts in the Overview bar always use **Profile**.

## Unread PRs

A dot before a PR's title, and a bold title, mean there is **unread activity** on it in your GitHub notifications: a new comment, a review, a push and so on. GitHub keeps track of this, not Abundio, so the dot clears when you open the PR on github.com, mark it read in your GitHub inbox, or open it from Abundio. Opening a PR from Abundio marks it read on GitHub too.

## Checking for changes

Abundio checks GitHub for you:

- every few minutes while Abundio has focus (5 minutes unless you change it),
- once an hour while it is in the background.

All Windows share one check. Click **Refresh** in the section to check now.

While Abundio is in the background, it shows a desktop notification when:

- someone asks for your review,
- one of your PRs is approved or gets changes requested,
- one of your PRs' CI passes or fails.

Change this in **Settings ▸ GitHub ▸ Pull Requests**: turn **Automatically check for pull requests** off, or set the interval (1 to 30 minutes). With checking off, the section says **Pull request polling is off**, and **Refresh** still works.

## Limits

- Only open PRs are listed.
- A Host's account is asked only for PRs in its repositories that this computer's account cannot see. PRs Agents open with the Host's account in a repository your own account can see do not appear under **My Open PRs**.
- Opening a Host-account PR uses this computer's browser; if it is signed in to another account, GitHub may say the page does not exist.
- The section only reads. Reviewing, commenting and merging happen on GitHub, or in a terminal with `gh`.
