---
title: Containers
description: Run a Workspace's terminals and Agents inside a Docker container that sees only the Workspace folder, with a firewall you control and ports forwarded to your computer.
sidebar:
  order: 13
---

A **Container workspace** runs its terminals and Agents inside a Docker container (a sealed-off Linux system on your machine). The container sees only the Workspace folder, its own home folder and Abundio. It cannot read the rest of your files, your SSH keys or your logins.

Use it when you want to give an Agent more freedom, for example to run commands without asking, while keeping it away from everything else on your computer.

Only the terminals move into the container. The explorer, the editor, the git panel, search and notes keep working on the folder from outside, as for any Workspace.

## What you need

Docker, installed and running on the Workspace's Host: Docker Desktop, Colima or OrbStack all work. If Docker is missing or stopped, Abundio says so beside the switch below, and the Workspace's terminals do not start until it runs.

## One container for everything

To put every Workspace of a Profile in a container in one step, open **Settings ▸ Containers** and turn on **Run all workspaces in one container** for that Profile. You can also do it while making a Workspace: in the New Workspace dialog, turn on **Run in container** and click **Turn on…** in the line below it. Each Profile on this computer (or on the Host you picked at the top of Settings) has its own switch, with how many Workspaces are in its container and whether it runs.

Before anything changes, Abundio lists the Workspaces that move and the terminals and Agents that restart. Then every Workspace of that Profile that is not in a container yet moves into one **Profile container**:

- Agents sign in once, inside it, and every Workspace uses those logins. Tools you install and services you start in one Workspace are there for the others.
- Its Agents start a fresh conversation, as on any move into a container. A Workspace that had a container of its own that was switched off loses that old container and its home folder; the list says so.
- Workspaces that already have their own container, or share one, stay as they are. A Workspace whose folder is missing, or whose path cannot be mounted in a container, is left out and listed.
- The Profile container always uses Abundio's **Default image**, with the Agents you turned on and the Host's default firewall. A project's own dev container setup is not used there; give such a project a container of its own.

New Workspaces of that Profile go into the Profile container by default; the New Workspace dialog lets you pick a container of its own, another Workspace's container, or no container instead. A worktree's Workspace follows the Workspace it was made from. If the Profile container is running when a new Workspace joins, nothing restarts: the new Workspace shows **Restart the shared container**, and you press it when it suits you. Agents in the container resume their conversations after that restart.

Any Workspace can leave through **Workspace settings ▸ Container ▸ Run in** (pick **A container of its own**) and come back the same way: the **Profile container** is the first entry there. The Profile container belongs to the Profile, so it is kept, with its sign-ins and installs, even when no Workspace is in it. **Reset container**, from any of its Workspaces, empties it as for any shared container.

**Turning the switch off** asks what to do with it:

- **Keep it as a shared container**: its Workspaces stay in it and nothing restarts. It is no longer the default for new Workspaces, and from its next rebuild it is built like any shared container, from its first Workspace's dev container setup if that has one. An empty one is deleted.
- **Take every workspace out and delete it**: their terminals restart outside containers and Agents start fresh; the container and its home folder, with its sign-ins, are deleted.

Deleting a Profile deletes its Profile container too.

## Turn it on

**For a new Workspace:** in the New Workspace dialog, turn on **Run in container**.

**For an existing Workspace:**

1. Right-click it in the left sidebar and choose **Workspace settings…**.
2. Open the **Container** tab and turn on **Run in container**.
3. Click **Done**. The switch takes effect only then.

If terminals are running, Abundio asks before it restarts them inside the container. Agents start a fresh conversation there, because their sessions do not cross into or out of a container. Turning the switch off works the same way, in the other direction.

## The first start

The first time, Abundio builds the container's image, which can take a few minutes. Meanwhile the Workspace shows **Preparing container…** in place of its panes, with **Show log** to follow the build. Terminals open by themselves once the container runs. A terminal never falls back to running outside the container.

Which image is used:

- If the project has a **dev container** setup (`.devcontainer/devcontainer.json` or `.devcontainer.json`) that names an image or a Dockerfile, Abundio uses it, including its forwarded ports, environment variables and post-create command. Setups based on Docker Compose, and dev container "Features", are not supported yet; such a project gets the Default image.
- Otherwise it uses Abundio's **Default image**: Debian with common tools (git, zsh, bash, ripgrep, fd, jq, gh, Python 3, Node and build tools).

On top of the image, Abundio installs the built-in Agents you turned on in **Settings ▸ Agents**, at their newest release. Click **View the Dockerfiles** in the build panel, or **View** in the Container tab, to see exactly how the container is built.

OpenCode is installed as OpenCode 2. A container made earlier with OpenCode 1 keeps it until you click **Update Agents** or **Reset container** in the Container tab. After moving to OpenCode 2, an earlier OpenCode 1 session may not resume.

A container icon after the Workspace's name and in each pane's title bar marks a Container workspace. Hover it for the container's name, its state and its forwarded ports.

If the container cannot start, the panel says why, with **Retry**. Abundio stops a Workspace's container when you close the Workspace, and starts it again when you open it.

## Sign in inside the container

Your Agents' logins on your computer are never copied into a container, and logins made inside are never copied out. Sign in to each Agent once inside the container, as you would on a new machine. The login is kept in the container's home folder until you reset the container.

Lumo Code signs in through the browser, which a container does not have. Run `lumo login --no-browser` in the container's terminal and open the address it prints on your computer.

## The Container tab

With the container on, **Workspace settings ▸ Container** shows:

- **State**, the container's name, where its image comes from, and its Dockerfiles.
- **Agents**: each Agent's version while the container runs. **Update Agents** installs their newest releases in the running container and keeps their status icons working, without a restart. An Agent that is already open keeps its old version until you start it again.
- **Firewall** and **Ports** (see below).
- **Copy my skills into the container** (on by default): each time the container starts, your Agent skills are copied in, so updates reach it. These are the skills in `~/.agents/skills` and in Claude Code's and Lumo Code's own skills folders.
- **Copy my MCP servers into the container** (on by default): each time it starts, your Agents' MCP servers are copied in, with the keys in their settings, so code in the container can read those keys. Servers that cannot run in the container are left out, with the reason shown. A server you signed in to in the browser needs signing in again inside. A Lumo Code server whose key is in your computer's keychain is left out: add it again inside.
- **Copy now** copies skills and MCP servers at once.
- **Reset container** removes the container and its home folder: anything installed there, Agent sessions, logins and copied skills. **Your project folder is never touched.** The container is built again the next time the Workspace opens, on the Docker context in use. When a newer image is available, the tab says so; reset to use it.

## Network: what the container can reach

Every container has a **network fence**, which you cannot turn off: the container can reach the internet and Abundio, but no other program on your computer or your local network. If the fence cannot be set, the container does not start.

### Firewall

The **Container firewall** decides which internet sites the container may reach. It has three modes:

| Mode | The container reaches |
| --- | --- |
| **Open** (the default) | any site. |
| **Block list** | every site except the ones you list. A program can get around this, so use Allow list to keep a container in. |
| **Allow list** | only the sites you list, the Agents' own sites, and the groups you tick under **Also allow**: GitHub, npm, PyPI, crates.io, Debian and Ubuntu packages, Docker Hub. |

An Agent's own sites are allowed only while that Agent is turned on in **Settings ▸ Agents**. Mistral Vibe also brings the sites it is installed and updated from: GitHub, astral.sh and PyPI. GitHub Copilot brings GitHub.

A rule is a domain, which also covers its subdomains (`github.com`), a single name with `=` in front (`=api.example.com`), or an address range (`140.82.112.0/20`).

Each Host has default firewall rules, set in **Settings ▸ Containers ▸ Firewall**. A Workspace uses them while **Use this computer's default** is on in its Container tab. Turn that off to give the Workspace rules of its own.

While the container runs in Block list or Allow list mode, **Recently blocked** lists the sites it was refused. With the Workspace's own rules, click **Allow** next to a site to let it through.

Changes apply to a running container at once, and cut connections that are no longer allowed. Only you can change the firewall; an Agent inside the container cannot.

:::tip
In Allow list mode, a project's own image is also built behind the firewall. Tick the groups the build needs, such as Docker Hub, npm or Debian and Ubuntu packages.
:::

### Reach a program on your computer

To let the container reach one program on your computer or local network, such as a database, add it under **This computer and local network** in the firewall: `host:5432` for port 5432 on your computer, or `192.168.1.20:6379` for another machine. Click **Open**.

## Ports

When a program inside the container starts listening on a port, for example a dev server on port 5173, Abundio makes it reachable at `localhost` on your computer, under the same number if it is free, and shows a short notice: **Forwarded localhost:5173 → container port 5173**.

Under **Ports** in the Container tab:

- **New ports** sets what happens with a port Abundio has not seen before: **Forward automatically** (the default), **Ask me**, or **Never**.
- Each port has a switch. Switching a port off also closes its open connections.

The choice is the Workspace's, so it is the same on every computer that shows it.

## Share one container

Several Workspaces of the same Profile can run in one container, for example a project's worktrees or a few related repositories. They then share the container's tools, Agent logins, running services and home folder, while each keeps its own folder, panes and Agents.

**To join:** in **Workspace settings ▸ Container**, turn on **Run in container**; **Run in** appears right under it. It lists each container this Workspace can run in, with its name and the Workspaces already in it; a long list scrolls, and from seven containers on a box above it filters them by name. Pick another Container workspace's container. This works for a Workspace that is not in a container yet too. In the New Workspace dialog, the same choice appears below **Run in container**. Nothing changes until you press **Done** (or **Save**); **Cancel** or Esc drops the choice. Abundio then asks first, and lists what changes:

- The joining Workspace's own container and its home folder are deleted, with anything installed there and its Agent sessions.
- The shared container uses the firewall and port forwards it already has. The dialog says so when they differ from the joining Workspace's own.
- If the container is running, it is made again so it can see the new folder. The terminals of every Workspace in it restart. Their Agents resume their sessions; the joining Workspace's Agents start fresh.

**Restarted terminals start clean:** a terminal that restarts because its Workspace moved into or out of a container, or because a shared container is made again, drops the status icon, attention flag and progress line its old Agent left. While a shared container is being made again, its other Workspaces' terminals show no error.

**What is shared:** the firewall, port forwards, the copy switches and **Reset container** apply to every Workspace in the container, from any of their settings. A Workspace's own dev container setup is not used while it shares; the tab says so. The container stops only when the last of its Workspaces closes, in every window, or when the windows showing them are gone.

**Which is which:** the container icon of Workspaces that share a container takes the same colour, and its tooltip lists the others.

**Worktrees:** when a container is shared, the default worktree folder of each Workspace in it (`<repo>.worktrees`, beside the repository) is already visible inside it, so a worktree made there joins at once. A worktree made elsewhere joins too, but waits with **Restart the shared container** until you restart it, which restarts every Workspace's terminals. An Agent's `worktree new` only uses the default folder.

**What joining exposes:** anything running in a shared container can read and change every folder it sees. That is the folder of every Workspace in it, and the whole default worktree folder, including worktrees that are not in the container. Files git ignores, such as `.env` files with secrets, are no exception. Share a container only between Workspaces you would trust with each other's files.

**To leave:** set **Run in** to a container of its own. Only the leaving Workspace's terminals restart, in a new container with the same firewall and ports; its Agents start fresh. The others keep running. Removing a Workspace from a shared container never restarts the others.

## Docker context

By default, **Docker context** is **Automatic**: Abundio picks a Docker engine on this computer (`docker`'s current context if it is local, else `default`, else the first local one) and keeps using it. Switching contexts with `docker context use` outside Abundio does not move your containers to another engine. If the one it picked is removed, it picks again.

To choose an engine yourself, pick it in **Settings ▸ Containers ▸ Docker context**. It must run on the Workspace's Host itself, because the container mounts the Workspace folder: engines on other machines are listed but cannot be picked.

**A container stays on the context it was made on.** The setting only decides where new containers are made, so changing it never starts your existing containers over. Settings says which containers stay on another context, and so do the **Docker** row in **Workspace settings ▸ Container**, the container icon's tooltip and the **Run in** list. To move a container to the context in use, **Reset container**: it is then made again there, empty.

If a container's context is removed, or its engine isn't running, the Workspace doesn't start its container elsewhere: the Container panel says which context it needs, with **Retry** and **Reset container**.

## Things to know

- **Worktrees.** A worktree of a Container workspace (see [Git changes and worktrees](git-changes-and-worktrees.md)) is a Container workspace too. It gets its own container with the same firewall and port choices, or joins its repository's container if that one is shared (see [Share one container](#share-one-container)).
- **On a remote Host**, the container runs on that Host, using its Docker. Its ports are still forwarded to `localhost` on your own computer. See [Remote hosts](remote-hosts.md).
- **Git from outside.** Abundio does not run git commands such as fetch or pull on a folder that a container has used, because code in the container could have changed git's settings there. Incoming commits are not checked for such a Workspace, and **Pull** says to fetch and pull in a terminal instead. The git panel still shows changes and commits.
- **Agent control.** An Agent in a container can use the `abundio` command only on the Workspaces in its container and the Container workspaces they made. It cannot reach your other Workspaces, or change its firewall or ports.
- **MCP servers** of a shared container are copied for the folder of the Workspace that made it only.
- **Paths.** On macOS and Linux the folder has the same path inside the container. On a Windows computer it is at `/workspace/<name>`.
- The [Orchestrator](orchestrator.md) never runs in a container.
- **Images.** A copied or dropped image for an agent in a container is copied into the container (a hidden folder in its home folder), and its location there is typed into the prompt. **Reset container** removes those copies. See [Images for an agent](../basics/panes-and-tabs.md#images-for-an-agent).
