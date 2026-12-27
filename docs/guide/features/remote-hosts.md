---
title: Remote hosts
description: Run your Workspaces and Agents on another machine over SSH, keep them running while your laptop is closed, and see them in Abundio like local ones.
sidebar:
  order: 12
---

A **Remote profile** is a Profile whose Workspaces, terminals and Agents live on another machine, its **Host**: a build server, a cloud machine, or a Mac under your desk. You reach it over SSH. Abundio shows its Workspaces like local ones, but everything runs on the Host.

Use it when:

- your Agents should keep working while your laptop is closed or offline,
- the code, or the power to build it, lives on another machine,
- you want to look in on the same Agents from more than one computer.

The program that runs on the Host is the **Abundio server**. It has no windows. It holds the Host's Profiles, Workspaces, terminals and Agents, and keeps them running whether or not an Abundio app is connected.

## What you need

- A Host running **Linux** (x86_64 or ARM64) or **macOS**. Windows Hosts are not supported yet.
- SSH access to it from this computer, so that `ssh <host>` works in a terminal. Abundio uses your own `ssh` with your keys, your `~/.ssh/config` and your jump hosts. It opens no port of its own and has no login of its own.
- No root (administrator) rights. The server installs into your home folder on the Host.
- `git` on the Host, for the git panel and worktrees.
- The same version of Abundio and of the server. Abundio brings its own copy of the server and installs it for you.

## Set up a Host

1. Open **Settings ▸ Hosts** and click **Add a Host**.
2. Enter the **ssh destination**: an alias from `~/.ssh/config`, or `user@host`. Optionally give it a name. Click **Add and check**.
3. Abundio connects and shows a checklist of what the Host needs. If ssh asks for a password, a passphrase, a second factor or whether to trust a new host key, Abundio shows the question in a dialog.
4. Fix the lines that need it. Usually that is **Install** (Abundio uploads the server to `~/.abundio-server` on the Host), then **Start**.

When everything is in order, the Host shows **Ready**.

### Keep the server running after a reboot

The server keeps running when you log out of the Host. To have it come back after the Host restarts, click **Set up as a service** in the checklist:

- **Linux**: it becomes a user service of `systemd`. This works only if your user may keep services running while logged out. If the checklist says so, run this once on the Host: `sudo loginctl enable-linger <user>`.
- **macOS**: it starts when you log in on the Mac.

On Linux, when the server runs as a service and Linux stops one program for using too much memory, the server and your other terminals keep running. A server you set up with an earlier version of Abundio gets this at its next update or restart from **Settings ▸ Hosts**.

:::note
Terminals on a Mac Host have the limits of an SSH login. For example, the Keychain may be locked, and some folders need **Allow full disk access for remote users** in System Settings ▸ General ▸ Sharing ▸ Remote Login. The checklist explains this.
:::

### After you change your login on the Host

Terminals and Agents on a Host have the login the server was started with. If your login on the Host changes later (you are added to a group such as `docker`, or you get another login shell, other limits or other variables in `/etc/environment`), a new SSH login has the change, but new terminals in Abundio do not.

Click **Check** for the Host in **Settings ▸ Hosts**. If the server still uses an old login, the checklist says so and names every difference, for example **Missing group: docker**. It offers one of these:

- **Restart with new login** starts the server again with your present login. The running panes end, as with every restart of the server, and Abundio asks first. If the server runs as a service on Linux, your background user session on the Host restarts too, which may stop other services of yours that run in it. This can take a minute; keep Abundio open until it is done, or the server stays stopped until you click **Start**. If ssh asks for a password, it asks again for each new login this needs, up to five times; cancelling one also leaves the server stopped.
- **Restart server** appears when only your login shell changed. An ordinary restart is enough then.

Sometimes Abundio cannot refresh the login itself. Nothing is stopped then, and the checklist says what to do:

- **You have another login open on the Host** (Linux): a terminal, a desktop, or a program left running, such as `tmux`. Close it or restart the Host, then click **Check** and restart again.
- **The Host does not let you restart your background session** (Linux): restart the Host, or run the command that the checklist shows, which needs administrator rights.
- **The server starts when you log in on the Mac**: log out and back in on the Mac, or restart it, then click **Check** again. Logging out ends the panes that run there.

Abundio looks at this only when you click **Check**.

## Open a Remote profile

1. Choose **File ▸ Open Remote Profile…**.
2. Pick the Host and click **Connect**.
3. Pick a Profile on that Host, or type a name and click **Create** to make a new one. If the Host has only one Profile, it opens straight away.

The Profile opens in a Window of its own. Its title and the top of its Workspace list name the Host, with a cloud icon. From here on it works like a local Profile: add Workspaces (the folder picker browses the Host's folders), open Tabs, start Agents, use the explorer, the editor and the git panel on the Host's files.

Remote Windows open again when you restart Abundio.

To rename, add or delete Profiles on a Host, open **Settings ▸ Profiles** and pick the Host at the top.

## Machine load on a Host

The Status bar at the bottom of a Remote profile's Window shows the CPU and memory load of the Host, marked with a small cloud icon. Hover the numbers, or focus them with Tab (Escape closes the popover then), to see one line for each machine the Window shows: the Host first, then this computer. Each line gives the machine's name, its CPU percentage and its memory as a percentage and as used / total.

While the Host is not connected, has not sent numbers yet, or has sent none for 5 seconds, its numbers show **—**, so you never read an old figure as current. The popover says why when it knows: **Not connected**, **Connecting…** or **Sign in needed**. The numbers come back by themselves after the Host reconnects.

## What happens when you disconnect

Closing the Window, quitting Abundio or losing the network does **not** stop anything on the Host. Agents keep working and their status keeps updating. When you open the Profile again, Abundio reattaches to the running terminals, and each pane shows the Agent that runs in it now. Agents that were quit, started or moved to a new conversation while you were away are remembered as they are now.

Agents can also start new work while no app is connected: see [Agents working while you are away](#agents-working-while-you-are-away). Closing a Workspace is different: see [Closing a Workspace on a Host](#closing-a-workspace-on-a-host).

If the connection drops while the Window is open:

- Its panes dim and stop taking keystrokes (what you type is dropped, not saved for later).
- A banner says **Reconnecting to <host>…** and tries again, waiting a little longer each time (up to 30 seconds). Click **Try now** to retry at once.
- If ssh needs you (a password, or a host key to trust), the banner says **Sign in needed**, with **Sign in**.
- Once connected again, the panes catch up on what they missed. If you have unsaved files, Abundio asks you to save them first and then **Reload**.
- Workspaces that were opened or closed on the Host meanwhile open or close here too.

### Agents working while you are away

With [Let agents control panes](../reference/settings.md#agents) on, an Agent on the Host can do everything the `abundio` command offers without an Abundio app: make a worktree and start another Agent in it, open Tabs and panes, add, close and remove Workspaces, and read and write the notes. A laptop that sleeps with its Window open does not hold it up.

When you are back:

- The Workspaces the Agent made are in the list and open, with their Agents running. You are not switched to them.
- A pane whose Agent asked for you (`abundio notify`) is marked, and one notification says how many Agents did. Looking at the pane clears the mark on all your computers.
- Its progress line shows what it is doing.

The one thing an Agent cannot do then is show you a file, since there is no screen to show it on. It is told so, and can leave you a message instead.

When an Agent closes a Workspace, it closes in every Abundio window, and its terminals stop. It cannot close or remove one while a connected window has unsaved text in it.

### Repeating tasks on a Host

A [Repeating task](repeating-tasks.md) of a Workspace on the Host runs there. The server starts its runs also when no Abundio app is connected, and goes on with them after it restarts. A run that was going on when the server stopped is **Interrupted**. Its Agent is [brought back](#after-the-server-restarts) like any other, but no longer counts as a run; the next run starts at its own time. Runs missed while the server was down are skipped.

An Agent on the Host can [make one for you](repeating-tasks.md#ask-an-agent-to-set-one-up) too, also with no app connected. Its times then follow the time zone of the computer that connected last, not that of the Host.

When you are back, the Tabs of the runs are there, the overview has the history, and Abundio tells you once about each task that failed, paused, ended or asked you something.

### Unsaved text of a Workspace that closed

If a Workspace is closed or removed on another computer or by an Agent while you have unsaved text in one of its files here, that text is not lost. Abundio shows **Unsaved text** with each file, and for each one you choose:

- **Save**: writes it to the file. If the file changed on disk meanwhile, Abundio asks before replacing it. If its folder no longer exists, you can only copy the text.
- **Copy**: puts the text on the clipboard.
- **Discard**, or **Discard all** for everything. Abundio asks once more.

**Decide later** closes the dialog and keeps the text for as long as this window is open; click the **unsaved** count in the Status bar to open it again. Quitting Abundio warns you while there is some left.

### After the server restarts

When the Abundio server on the Host stops (an update, a manual restart, a crash or a reboot of the Host), every terminal on it ends. The layouts are kept. Once the server runs again it brings the Agents back by itself, also when no Abundio app is connected:

- **Which Agents**: those in the Workspaces that were open, in every Tab, and the [Orchestrator](orchestrator.md) if it was running. An Agent you had quit, or whose Workspace you had closed, stays away. A few start at a time, so a Host with many Agents needs a moment.
- **Their conversation**: each Agent goes back into the conversation it was in, when **Resume the last session when agents relaunch** is on for that Host (Settings ▸ Agents) and the conversation is known. It starts with the options from that Host's Agent list; options you typed yourself on the command line are not kept.
- **An Agent that was working** is told, once, that the server restarted, to check what is already done, and to continue. Commands and subagents it had running were cut off, so it may repeat a step that finished just before the stop.
- **An Agent that was waiting for you** gets an attention flag, and its question is no longer on screen. An Agent that was working but could not be told to continue gets one too, for example because its conversation could not be reopened, resuming is off, or the server was away for a day or more. Claude Code, Codex, Qwen Code, Grok Build and Lumo Code can be told to continue, in a `zsh` or `bash` shell; the other Agents come back and wait for you.
- **A plain shell** opens afresh when you next look at it. Commands that ran in it are not started again.

The flag stays until you go to the pane or type in it.

The first Window you look at afterwards shows a small notice: when the Host restarted, how many Agents came back and continued, and which need you. Click one to go to it. The notice stays until you close it. When no Window has the focus, one desktop notification says the same.

If a Workspace's folder is missing or Docker is not running yet, the server keeps trying for 10 minutes while the other Agents start. After that, or when a container cannot be built, the notice says so, and the Agents start when you open the Workspace in an app. If the server crashes three times within 10 minutes, it starts no Agents until an app connects.

After a crash, a container that was still running is stopped first, because an old Agent may still be at work in it. Other programs in that container stop too.

To have the server itself come back after a reboot, [set it up as a service](#keep-the-server-running-after-a-reboot).

**To switch this off**, pick the Host in **Settings ▸ Agents** and turn off **Bring agents back after the server restarts**. Agents then start again only when an app shows the Profile, and none is told to continue. With several computers showing the Profile, each Agent always starts only once, and all of them show that one terminal.

## Closing a Workspace on a Host

**Close Workspace** on a Host's Workspace stops every terminal and agent of that Workspace on the Host, also those in Tabs you never looked at in this Window. If one of them is working or running a command, Abundio asks first. Closing a Tab or a pane stops its terminals the same way, and **Remove Workspace…** stops all of them.

When another Abundio window has the Workspace open too, on this computer or another one, closing it here stops nothing. It closes in this Window only, and a short notice says **Terminals keep running: <name> is also open in another Abundio window.** Abundio does not warn about busy agents then, since nothing stops; unsaved files are still asked about. The terminals stop when the last window that has the Workspace open closes it. Open it here again and its panes reattach to the running terminals; nothing starts a second time.

A window that is not connected does not count: it neither keeps a Workspace's terminals running nor stops them by going away. When it reconnects, a Workspace that was closed elsewhere meanwhile shows as closed, and nothing starts again until you open it.

While the Host is not connected (also while the banner says **Connected to <host> again**), you cannot close or remove its Workspaces, Tabs or panes: those menu items and buttons are greyed out and say **Not connected to <host>**. If a close fails on the way, the Workspace stays open and Abundio says why.

## Host settings

Some settings belong to the machine, not to you: the Agent list (which Agents are on, and your custom Agents), whether Abundio writes its hooks and skill into the Agents, whether Agent control is on, whether Agents resume their last session, the default shell, and terminal scrollback. These are **Host settings**. Every Profile on a Host shares them.

To edit them, open Settings and pick the Host in **Host settings for** at the top. Settings then shows only the sections that belong to the Host (Agents, Containers, Profiles and Terminal). Appearance, fonts, the keyboard shortcuts and Prompt actions stay with this computer.

When its server first starts, a Host switches on the built-in Agents installed there. An Agent you install on it later stays off, so it is missing from the launch menus. To switch it on, either:

- type its command in a terminal on that Host, and answer [the bar that appears](../get-started/first-agent.md#an-agent-you-have-not-set-up-yet); or
- open **Settings ▸ Agents** for that Host and click **Match to installed**, which switches every built-in Agent on or off to match what is installed there.

## Join a Remote profile into a local Window

You can also show a Remote profile inside a local Profile's Window, next to your local Workspaces. This is a **Joined profile**.

1. At the bottom of the Workspace list, click **+ Join remote profile…**.
2. Pick the Host and the Profile.

The Joined profile gets its own section in the Workspace list and the Agents list, below a divider, headed with the Host's name and a dot for its connection (green: online, amber: connecting, grey: offline). Its Agents, tiles in the [Fleet Console](fleet-console.md) and search results carry a small **☁ host** chip. While it is offline its rows are greyed out. When you add a Workspace, a **Location** field lets you choose this computer or the Host. The Status bar's load popover lists this computer's load first, then each joined Host's.

- Your local Agents, the [Orchestrator](orchestrator.md) included, can see and drive the joined Agents. The Host's Agents can never reach this computer.
- To stop showing it, open the **⋯** menu on its section and choose **Leave <Profile>**. This only hides it here: its Agents keep running on the Host.
- A Remote profile is shown in one place at a time on a computer: either in a Window of its own or joined into one Window.

## Several computers, one Host

Several computers (or Windows) can show the same Remote profile at once. They share its Workspaces, Tabs, layouts, notes and Agent status. Each Window keeps its own Active workspace and panels. A terminal takes the size of whichever computer last typed in it or resized it.

One Host can hold any number of Remote profiles.

## Differences from local Workspaces

- **Reveal in Finder** is not offered, since the files are not on this computer.
- The button that opens the Workspace in your own editor offers only editors that can open a folder over SSH: VS Code, VS Code Insiders, Cursor, Windsurf and Zed.
- Dropping a file from this computer onto a Host's Workspace does not open it. Dropping it on a terminal still types its path.
- A copied or dropped image for an agent on a Host is copied to the Host, and its location there is typed into the prompt. See [Images for an agent](../basics/panes-and-tabs.md#images-for-an-agent).
- The [Pull requests](pull-requests.md) section tracks a Host's repositories together with this computer's. This computer's GitHub account is used first; only for a repository it cannot see does Abundio use the account signed in on the Host, by itself (the Host needs no `gh` with one account). Those PRs are marked with the Host's name.

## Update or remove a Host

The app and the server must run the same version. After Abundio updates, a banner says the Host needs the new server: click **Open Settings**, then **Update** on that Host. The Window reconnects by itself. Updating ends the Host's running terminals (Abundio asks first); layouts are kept and Agents resume their sessions where they can.

To remove a Host, click **Remove** on its row in **Settings ▸ Hosts**:

- **Remove from list** only forgets it here. Nothing changes on the Host.
- **Uninstall from the Host too…** also stops the server and deletes `~/.abundio-server` there: every running terminal and Agent ends, and the Host's Profiles, Workspaces, layouts and notes are deleted. Your project folders are not touched.
