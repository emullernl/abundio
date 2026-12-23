---
title: Environment variables
description: Keep a Workspace's API keys and other settings in encrypted Environment Bundles, put one in every terminal, and hand the others to a single command.
sidebar:
  order: 11
---

Many projects need **environment variables**: named values such as `DATABASE_URL` or `OPENAI_API_KEY` that programs read when they start. Instead of keeping them in a plain `.env` file, you can store them in Abundio, encrypted, per Workspace.

Variables are grouped in **Environment Bundles**: named sets such as `default`, `staging` or `production`. A Workspace can have several.

- At most one Bundle is the **Injected bundle**. Its variables are set in every new terminal of the Workspace, so every shell and Agent sees them.
- The others are **On-demand bundles**. They never enter a terminal by themselves. You hand one to a single command with the `abundio-env` helper. This is the place for keys that not every terminal, or every Agent, should see.
- A Workspace may also have no Injected bundle at all.

## Where to find them

Right-click a Workspace in the left sidebar, choose **Workspace settings…**, and open the **Environment** tab.

When a Workspace has an Injected bundle, the Status bar at the bottom of the Window shows its name in a green pill. Hover it to see how many variables it holds.

## Add variables

1. Pick a Bundle in the row of Bundle names. A Workspace's first variable makes a Bundle called `default` for you.
2. Type a **NAME** and a **value**, then click **Add variable**.

Or click **Import…** to read the variables from a `.env` file, or to paste its text. For a Workspace on a remote Host, see [Import and export on a remote Host](#import-and-export-on-a-remote-host).

In the list, each variable shows its name and its size. Values stay hidden. For most values the first four characters are shown (`sk-l••••••••`), so you can spot a key pasted into the wrong Bundle. Click a variable (**Show and edit value**) to see and change its value. Only one value is shown at a time.

An empty value is allowed: the variable then exists, set to nothing.

## Manage Bundles

- **New bundle**: the **+** button at the end of the Bundle names.
- **Rename**: click the selected Bundle's name again.
- **Inject**: makes the selected Bundle the Injected bundle. Click **Injected** to turn it off again; the Workspace then has no Injected bundle and new terminals start with a plain environment.
- **Export**: writes the Bundle's variables to a `.env` file that only your user can read. The file holds the values in plain text: do not commit it, and delete it when you are done.
- **Delete**: removes the Bundle and its variables.

## Import and export on a remote Host

When the Workspace is on a [remote Host](remote-hosts.md), a `.env` file can be on your own computer or on the Host. Both dialogs ask which, and name the Host on the button:

- **Export** offers **Save on this computer…** and **Save on \<Host\>…**.
- **Import** offers **Choose on this computer…** and **Choose on \<Host\>…**. Pasting the text works too.

**On this computer** uses your system's normal file dialog. **On the Host** opens Abundio's own file picker, in the Workspace folder:

- Double-click a folder to open it, or type a path in the box at the top and press `Enter`. `~` is your home folder on the Host.
- Hidden files, such as `.env`, are shown. Turn off **Show hidden** to hide them.
- To import, click the file, then **Choose**.
- To export, open a folder or make a new one, change the **File name** if you like (it starts as the Bundle's name with `.env`), then click **Save**. Abundio asks before it replaces a file.

After an export, the dialog says where the file is and on which machine. If the Host is not connected, the dialog says so and nothing is written.

## Changes and running terminals

A terminal gets its environment when it starts. A change to the Injected bundle therefore reaches only terminals opened afterwards. To apply it to terminals already running, click **Apply to N running terminals…** below the list. Abundio lists the terminals it will restart, and marks the ones that are busy, before you confirm.

The Injected bundle has a size limit, because the system limits how big a program's environment may be. When a Bundle is over it, a note says so, and some variables are left out when a terminal starts. Move the large ones to an On-demand bundle.

Abundio makes sure the Workspace's value wins: if your `.zshrc` or `.bashrc` also exports a variable of the same name, the Bundle's value is the one your terminal ends up with.

## Use an On-demand bundle

Inside any terminal of the Workspace, use `abundio-env`:

| Command | What it does |
| --- | --- |
| `abundio-env run <bundle> -- <command>` | Runs one command with the Bundle's variables. |
| `abundio-env print <bundle>` | Writes the Bundle as `KEY="value"` lines. |
| `abundio-env list` | Lists the Bundles this terminal can see. |

For example:

```sh
abundio-env run production -- pnpm dev
abundio-env run production -- docker compose up
abundio-env run production -- $SHELL   # a shell with everything loaded
```

The values reach only that command. They are never written to disk and do not show up in the list of running processes.

The **Using them** view, next to **Variables** in the Environment tab, lists these commands with your Bundle's name filled in, ready to copy.

:::caution
`abundio-env print` refuses to print straight into a terminal, because Abundio saves terminal scrollback to disk. Piping it (`cat <(abundio-env print production)`) or redirecting it to a file gets past that on purpose. A file written that way holds your values in plain text: delete it when you are done.
:::

:::note
`docker compose --env-file <(…)` does not work: Compose needs a real file and silently reads blank values. Use `abundio-env run <bundle> -- docker compose …` instead.
:::

`abundio-env` works only inside an Abundio terminal. It always reads the Bundles of the Workspace the terminal belongs to.

## Worktrees

A [worktree](git-changes-and-worktrees.md) of a repository sees the variables of its main repository's Workspace, Bundle by Bundle. They are not copies: change a value in the main Workspace and every worktree gets it. Such variables are marked **Inherited from the main worktree**. Saving one in the worktree makes a value of its own for that worktree only, and leaves the main Workspace alone.

## How the values are kept safe

- Values are encrypted on disk. The key that seals them lives in your system's credential store: the Keychain on macOS, Credential Manager on Windows, and the Secret Service (for example GNOME Keyring) on Linux. There is one key per user per computer.
- Variable names are not secret: they are stored as plain text.
- On macOS, the Keychain may ask whether Abundio may use its key. Choose **Always Allow**. After an update it may ask once more.
- If the credential store cannot be read (for example, it is locked), the Environment tab says so, with **Retry**. Terminals still open, just without these variables.
- On a [remote Host](remote-hosts.md), the Host keeps its key in a file only its user can read, because over SSH a credential store is usually not available.
