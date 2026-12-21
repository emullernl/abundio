---
title: Install Abundio
description: Download Abundio for macOS, Windows or Linux, open it for the first time, and keep it up to date.
sidebar:
  order: 1
---

Abundio is a free download from its GitHub Releases page. This page covers which file to get, what to expect the first time you open it, what else you may want installed, and how updates work.

## Download

Go to the [latest release](https://github.com/emullernl/abundio/releases/latest) and download the file for your system. Older versions and their release notes are on the [releases page](https://github.com/emullernl/abundio/releases).

| System | File | How to install |
| ------ | ---- | -------------- |
| macOS | `.dmg` | Open it and drag Abundio into your Applications folder. |
| Windows | `.msi` or `.exe` | Run the installer. |
| Linux | `.deb` or `.AppImage` | Install the `.deb` with `sudo dpkg -i abundio_*.deb`, or make the `.AppImage` runnable with `chmod +x` and start it. |

## Opening it for the first time

### macOS

Abundio is signed, but not notarised by Apple. (Notarising is Apple's check of an app before it is released.) So the first time you open it, macOS blocks it:

1. Try to open Abundio. macOS says it cannot check the app.
2. Open **System Settings ▸ Privacy & Security**.
3. Scroll down and click **Open Anyway** next to the message about Abundio.

On older versions of macOS, right-click the app in Finder and choose **Open** instead.

If you use [environment variables](../features/environment-variables.md), the Keychain asks for your password once, so Abundio can unlock its key. Choose **Always Allow**. It stays quiet after that until the next update, which asks once more.

### Windows

Abundio is not code-signed on Windows. If SmartScreen warns you, click **More info**, then **Run anyway**.

New terminals use Git Bash when it is installed, and `cmd.exe` otherwise. Git Bash (part of [Git for Windows](https://gitforwindows.org/)) gives Abundio more to work with, such as knowing when a command finishes. You can choose another shell in **Settings ▸ Terminal ▸ Default Shell**.

### Linux

Nothing special is needed. The app icon badge (the number of agents that need you) only shows on desktops that support launcher badges, such as Ubuntu and KDE.

## What else you need

Only a shell is required. Everything else turns on one feature, and the app works without it.

- **A shell** (required). On macOS and Linux, Abundio starts your login shell (`$SHELL`), or `zsh` if none is set. It starts it as a login, interactive shell, so your usual shell setup (such as `.zshrc`) is loaded.
- **AI coding agents** (optional). Install any of the [supported agents](../reference/supported-agents.md). Abundio finds the ones on your `PATH` by itself. You can also add your own in **Settings ▸ Agents**.
- **The GitHub CLI, `gh`** (optional). It powers the [pull requests](../features/pull-requests.md) list. Install it from [cli.github.com](https://cli.github.com/) and sign in with `gh auth login`.
- **Docker** (optional). Needed only to run a Workspace [in a container](../features/containers.md).

:::note
You do not need the `git` command. Abundio has git built in for its changes panel, diffs, branches and worktrees.
:::

## Updates

Abundio updates itself. It checks for a new version when it starts and from time to time after that. When one is found, a small prompt offers:

- **Install**: download the update in the background. It is installed the next time you quit Abundio, so your running terminals and agents are never interrupted.
- **Later**: ask again later.
- **Skip**: never offer this version again.

Once the update is downloaded you can also click **Restart now** to install it at once. Restarting closes every window and ends all running terminals and agents; editors with unsaved changes ask you to save first.

You can check by hand, see the release notes, or turn automatic checks off in **Settings ▸ Updates**. See [Settings](../reference/settings.md#updates).

### Beta versions

A beta is an early version of the next release, with a number like `2.3.0-beta.1`. To try betas, turn on **Get beta versions** in **Settings ▸ Updates**. Abundio then offers you the newest version, whether it is a beta or a normal release. Betas can have bugs.

To stop, turn the switch off. You keep the version you have until a newer normal release comes out. Abundio never goes back to an older version.

You can also download a beta yourself from the Releases page. The switch is then on by itself while you run that beta, unless you turned it off before.
