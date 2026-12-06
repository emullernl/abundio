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

If `gh` is missing the section says **gh CLI not found**; if you are not signed in it says **gh not authenticated**.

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
- **Draft** for a draft PR,
- the review state: approved (a check mark) or changes requested,
- a coloured dot for CI: passed, failed or still running.

Click the open icon on a row to open the PR in your browser.

### Choose which PRs to show

Each list has a dropdown with three scopes:

| Scope | Shows PRs in |
| --- | --- |
| **Profile** (the default) | every GitHub repository the Active profile's Workspaces point at. |
| **Repo** | the Active workspace's repository only. |
| **All** | every repository on your GitHub account. |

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
- PRs are tracked with the `gh` on this computer. A Workspace on a [remote Host](remote-hosts.md) is not tracked: its section says so.
- The section only reads. Reviewing, commenting and merging happen on GitHub, or in a terminal with `gh`.
