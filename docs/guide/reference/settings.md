---
title: Settings
description: Every section of the Settings window and what each option changes, plus the settings of a single Workspace.
sidebar:
  order: 3
---

Abundio's settings live in a window of their own. Open it with **Cmd+,** (macOS) / **Ctrl+,** (Windows/Linux), or from the menu: **Abundio ▸ Settings...** on macOS, **File ▸ Settings...** on Windows and Linux.

The sections are listed down the left side, in three groups: **Appearance** (Theme, Fonts), **Panes** (Terminal, Editor) and **Application** (Agents, Containers, Prompt actions, Tasks, Keyboard, Profiles, Hosts, GitHub, Updates). Changes apply at once, in every Window.

Settings that belong to one Workspace are not here: see [Workspace settings](#workspace-settings) at the end of this page.

:::note[Settings for a Host]
Once you have added a [Host](../features/remote-hosts.md), a **Host settings for** picker appears at the top. Choose **This computer** or a Host. With a Host chosen, Settings shows only what that Host keeps for itself: its **Agents**, **Containers**, **Profiles**, and its **Terminal** scrollback and default shell. They apply to every Profile on that Host. A Host that is not connected shows **Connect to edit**.
:::

## Theme

- **Dark** and **Light**: click a theme to use it. It changes the whole app, terminals included. There are twenty built-in themes, such as Abundio Dark, Dracula, Tokyo Night, Nord and Solarized Dark, and on the light side Abundio Light, Catppuccin Latte, Solarized Light and GitHub Light.
- **Transparency** ▸ **Reduce transparency**: shows solid backgrounds instead of the see-through effects, with any theme. While it is in effect, the soft accent-coloured glow behind the sidebars and the main area is gone, terminals paint the theme's plain background, and dialogs still dim the app behind them but no longer blur it. This is lighter on the graphics card, which helps on slower computers. Animations do not change. Three choices:
  - **System** (the default) follows your computer: **Reduce transparency** in macOS (System Settings ▸ Accessibility ▸ Display), or **Transparency effects** switched off in Windows (Settings ▸ Personalization ▸ Colors). Abundio follows a change while it runs: on macOS at once, on Windows as soon as you come back to an Abundio window. Linux has no such option, so there System means Off. The line under the choices says what your computer currently asks for.
  - **On** always shows solid backgrounds.
  - **Off** always shows the effects, even when your computer asks for less transparency.
- **Focus Sweep**: when a pane gains focus in a Tab with more than one pane, a short arc of colour runs once around its border, so you can see where focus went. With reduced motion turned on in your system settings, the border lights up and fades instead. On by default.

## Fonts

- **Interface Font Size** and **Interface Font**: the size and font of the app's menus, lists and buttons. The font list holds the fonts on your computer.
- **Terminal Font Size** and **Terminal Font**: the size and font of the terminals. The list holds Nerd Fonts (fonts with extra icons, which many command-line tools use). Open terminals change at once. The default is 14 points.

You can also change the terminal text size with **Cmd+=** / **Cmd+-** (macOS) or **Ctrl+=** / **Ctrl+-** (Windows/Linux).

## Terminal

- **Render terminals on the GPU**: draws terminals with your graphics card, for smoother scrolling and faster drawing of heavy output. When many panes are open at once, some of them are drawn without it automatically. On by default.
- **Block mouse reporting**: stops programs from taking over the mouse, so selecting by dragging and right-clicking keep working in every pane. While this is off (the default), programs such as `tmux`, `vim` and agents handle clicks themselves, and you select text with **Option**+drag (macOS) or **Shift**+drag (Windows/Linux). Either way, you can switch a single pane with the mouse badge in its title bar.
- **Scrollback Lines**: how many lines of earlier output each terminal keeps, from 500 to 100,000. The default is 50,000.
- **Drop images to agents as images**: when you drop an image file onto a running agent, Abundio pastes it as an image, so the agent sees the picture rather than its file path. Other files always insert their path. This also lets the normal paste shortcut send a copied image to an agent. For an agent on a [remote Host](../features/remote-hosts.md) or in a [container](../features/containers.md), the image is copied there and its location is typed into the prompt instead. On by default.
- **Show pasted image thumbnails**: agents show a pasted image only as a label such as `[Image #1]`. With this on, a small thumbnail appears at the bottom of the pane until you send the prompt. Click it to see it larger. On by default.
- **Show prompt actions under agent panes**: shows the strip of [Prompt actions](../features/prompt-actions.md) along the bottom of every agent pane. Turning it off only hides the strip; the command palette still reaches every action. On by default.
- **Default Shell**: the shell new terminals start. Panes already open keep theirs.
- **Show terminal activity meter**: shows a live meter of each terminal's output on top of the pane. Useful when an agent's status looks wrong. Off by default; you can also switch it from the command palette.

## Editor

- **Wrap long lines in the editor**: long lines continue on the next row instead of scrolling sideways, in files and diffs alike. You can also switch it from the editor itself. On by default.
- **Open markdown rendered**: Markdown files open as a formatted page, with a button to switch to their source text. When off, they open as text. Each pane remembers the view you last picked. On by default.

See [Files and the editor](../features/files-and-editor.md).

## Agents

- **Agent status hooks**: adds small hooks to each supported agent's own settings, so its status icon shows its real state, including **Waiting** when it needs your input. Each row below shows which file and which events; expand it to see them. When off, Abundio removes those entries and guesses status from terminal activity, which cannot tell when an agent is waiting for you. On by default.
- **Show attention count on app icon**: shows the number of agents and terminals that need you on the Dock or taskbar icon. See [the attention count](../basics/agents-and-status-icons.md#the-attention-count). On by default.
- **Resume the last session when agents relaunch**: when a Workspace opens, its terminals restart after an environment change, or a Host's server restarted ([After the server restarts](../features/remote-hosts.md#after-the-server-restarts)), each agent goes back into the conversation it last had in that pane. On by default. Each [Host](../features/remote-hosts.md#host-settings) has its own choice. See [When you restart Abundio](../basics/agents-and-status-icons.md#when-you-restart-abundio).
- **Bring agents back after the server restarts** (only with a Host chosen): the Host's agents start again by themselves after its Abundio server restarted, without an app connected. Those that were working continue where the agent supports it; the others get an attention flag. On by default. See [After the server restarts](../features/remote-hosts.md#after-the-server-restarts).
- **Let agents control panes**: lets agents use the `abundio` command to list, read and prompt other agents and panes, start new agents (also in a new git worktree), remove a git worktree with its folder, run commands, read and change the Workspace's notes, and get your attention. They can reach every Workspace of their own Profile, never another Profile. A badge on a pane, and on its row in the Agents list, shows when another agent is driving it. Any program running in a pane can do the same, so turn this off if you run code you do not trust. On by default. See [Orchestrator](../features/orchestrator.md).
- **Install the Abundio skill for agents**: teaches your watched agents the `abundio` command, as a skill they load when a task calls for it. The skill's folders are listed below the switch. On by default.

### Coding Agents

The list of agents Abundio knows. For each one:

- The switch makes it **Watched**: offered in the launch menus, recognised when you run it in a terminal, and given status hooks.
- **Detected** means its command was found on your computer.
- **Task-capable** means it can start with a prompt and stay open, so [New task](../features/new-task.md) can offer it.

An agent that an Abundio update adds to this list starts switched off, also when it is installed on your computer. To use it, turn on its switch here, use **Match to installed**, or type its command in a terminal and accept the offer to watch it.

Above the list:

- **Match to installed** switches each built-in agent on if it is installed and off if it is not, on this computer or on the Host you picked. Your own agents are left alone. Agents you answered **Never** for in a terminal may be offered again. If Abundio cannot read your shell's `PATH`, it changes nothing and says so.
- **Copy from…** copies agents you added yourself from another Host, or from this computer to a Host.

At the bottom, **Add Custom Agent** adds any other command-line agent: a **Name**, the **Command** that starts it, and optional **Task arguments**: how to pass it a starting prompt, with `{prompt}` standing for the prompt (for example `-i {prompt}`). An agent with task arguments is Task-capable. Custom agents get detection and activity-based status, but no status hooks. The full list of built-in agents is in [Supported agents](supported-agents.md).

## Containers

Settings for Workspaces that run [in a container](../features/containers.md):

- **Run all workspaces in one container**: one switch per Profile. On, every Workspace of that Profile that is not in a container moves into one Profile container, and new Workspaces go into it by default. Off, you choose whether to keep it as an ordinary shared container or take everything out and delete it. See [One container for everything](../features/containers.md#one-container-for-everything).
- **Docker context**: which Docker engine runs this computer's (or the chosen Host's) container Workspaces. It must run on the same machine, because the container uses the Workspace folder. **Automatic** (the default) picks a local engine once and keeps it, whatever `docker context use` says later.
- **Firewall**: what container Workspaces may reach on the internet. A Workspace can have its own in its Workspace settings. Changes reach running containers at once.
- **Always on**: a reminder of what never changes. A container reaches Abundio, but no other program on its machine or local network unless its firewall opens a port, and agents sign in once inside each container.

## Prompt actions

Your one-click prompts for agents. Each action has a **Button name**, the text it **Sends**, any values it **Asks for**, which agents it is **Offered for**, and whether to **Show in the pane's action bar**. The order sets the keyboard shortcuts: the first nine get **Cmd+1** to **Cmd+9** (macOS) / **Ctrl+Shift+1** to **Ctrl+Shift+9** (Windows/Linux). See [Prompt actions](../features/prompt-actions.md).

## Tasks

The two templates [New task](../features/new-task.md) uses to wrap what it sends an agent:

- **Task template** wraps a task you describe in your own words. `{{input}}` stands for your text.
- **Issue template** wraps a GitHub issue. `{{number}}`, `{{title}}` and `{{url}}` stand for the issue's number, title and link; the agent reads the issue itself.

Each shows an example of what the agent receives, and has a **Reset to default** button.

## Keyboard

Every shortcut, in two groups: **App** (Abundio's own actions, by category) and **Editor** (the code editor's actions). Search by name or by keys.

- Click a shortcut, then press the new keys. **Esc** cancels; **Backspace** removes the shortcut.
- If the keys are already used, Abundio says by what, and offers **Reassign**.
- Each changed shortcut has its own reset button; **Reset all** goes back to every default.

Keys typed into a terminal are not listed: they belong to the program running there. The defaults are in [Keyboard shortcuts](keyboard-shortcuts.md).

## Profiles

- **Reopen workspaces when a Profile opens**: when the app starts, when you switch Profile, or when you open a Profile in a new Window, the Workspaces it had open come back, and the one you were looking at is selected again. Each reopened Workspace starts its terminals and agents straight away. On by default.
- The list of Profiles: click a name to rename it, use the delete button to delete one (with all its Workspaces; the last Profile cannot be deleted), and add new ones at the bottom.
- **Orchestrator folder**: under each Profile, the folder its [Orchestrator](../features/orchestrator.md) works in. **Choose…** moves it to an empty folder of your choice, **Reset to default** moves it back, and **Show in Finder** opens it. If the Orchestrator is running, moving it restarts it in a new conversation.

See [Workspaces and Profiles](../basics/workspaces-and-profiles.md).

## Hosts

Machines that run Abundio's server, so their agents keep working while your computer sleeps. Abundio reaches them with your own `ssh` setup.

- **Add a Host**: enter an ssh destination (an alias from your ssh config, or `user@host`) and an optional name, then **Add and check**.
- **Check** shows what the Host needs, and offers to install the server there (in your home folder, no administrator rights needed).
- **Remove** takes a Host off the list, and can also uninstall the server from it.

Then open one of its Profiles with **File ▸ Open Remote Profile…**. See [Remote hosts](../features/remote-hosts.md).

## GitHub

- **Automatically check for pull requests**: checks GitHub for your review requests and open pull requests. When off, use the Refresh button in the Pull Requests panel. On by default.
- **Check Interval**: how often it checks while Abundio is in front, from 1 to 30 minutes (default 5). In the background it checks once an hour.
- **Check for incoming commits**: how often Abundio fetches each Opened workspace's upstream branch, so new commits show as **↓N** with a **Pull** button: **Off**, or every 5, 15, 30 (the default) or 60 minutes. It also checks when Abundio comes back to the front. With **Off** you can still check and pull by hand.

See [Pull requests](../features/pull-requests.md) and [Git changes and worktrees](../features/git-changes-and-worktrees.md).

## Updates

- **Version**: the version you have, marked **(beta)** if it is one, with **Check for updates**. When an update is found it offers **Install update**; once downloaded, **Restart now** installs it straight away (this ends all running terminals and agents).
- **Automatically check for updates**: checks at launch and from time to time. Updates download in the background and install the next time you quit, so running work is never interrupted. On by default.
- **Get beta versions**: also offers [beta versions](../get-started/install.md#beta-versions), which come out before the normal release and may have bugs. Turning it on or off checks for updates at once. If you turn it off while you run a beta, you keep that version until a newer normal release comes out. Off by default, unless you installed a beta yourself.
- **Notifications**: shown only if you skipped a version or chose Later; **Resume update prompts** brings the prompts back.
- **Release notes** for recent versions.

## Workspace settings

Each Workspace has its own settings dialog. Right-click the Workspace in the left sidebar and choose **Workspace settings…**. It has up to three tabs:

- **General**: the Workspace's **Name**, and, for the main folder of a git repository, the **Worktree setup commands**: commands run in each new worktree after **Add worktree**, one per line, before any agent starts. Each line runs on its own, so a failing line does not stop the rest; join lines with `&&` if they must stop on failure. See [Git changes and worktrees](../features/git-changes-and-worktrees.md).
- **Environment**: the Workspace's environment variables. See [Environment variables](../features/environment-variables.md).
- **Container**: whether the Workspace runs in a container, and that container's options, such as its own firewall. See [Containers](../features/containers.md).
