# A container runs a Workspace's processes, not the Workspace

A **Container workspace** keeps its folder, layouts, explorer, git panel, search, watcher, notes and File windows exactly where they were: on its Profile's **Host**. Only its processes move. The Host keeps owning every PTY, and each pane's PTY child is `docker exec -it … <container> <shell>` into one long-lived container per Workspace, which bind-mounts the Workspace folder (at the same absolute path on macOS and Linux, under `/workspace/<name>` on Windows). Abundio's helpers (shell integration wrappers, `abundio`, `abundio-env`, the hook relay, and the matching static `abundio-server` binary) are mounted read-only at `/opt/abundio`, and talk back to the Host's hook server through `ABUNDIO_HOOK_HOST`.

This refines ADR-0062. The Profile stays the boundary of "which machine": the container runs on the Workspace's own Host, through that Host's Docker (a local engine only, chosen by the Host's **Docker context** setting), so a remote Profile's Workspaces get their containers on the remote Host, run by `abundio-server` with the same core code. A container is *where processes run*, not *where the Workspace lives*.

## Considered Options

- **An Abundio server inside each container**, reusing the remote Hosts code. Rejected: it would make each such Workspace a remote one, move its explorer and git work into the container, and cut it off from the rest of its Profile, which ADR-0062 forbids for single Workspaces.
- **A container per pane.** Rejected: installs and sessions would not be shared between a Workspace's panes, and every pane would pay a container start.

## Consequences

- One container per Workspace, created on first open, started on open, stopped on close and quit, removed with the Workspace and on **Reset container** (which also removes its home volume). The home folder is a named volume, so installs there and Agent sessions survive restarts. An existing container is kept across an Abundio update; the UI only says a newer image is available.
- Panes never fall back to running on the Host: Docker missing or stopped refuses the spawn, as a **Missing folder** does (ADR-0053).
- A pane's running command is known from shell integration only; the `docker` process on the Host always has children.
- The default image holds tools only. Built-in Agents come in an **Agent layer** on top, also on a project's own dev container image, holding only the built-ins turned on in Settings.

## Update: pasted image cache in the container home

Images handed to a container Workspace's Agent are saved through the container file writer at `<container user's home>/.abundio/pasted-images/`, outside the mounted Workspace folders. That folder is on the container's home volume, is shared by every Workspace of a **Shared container** or **Profile container**, and disappears with **Reset container** along with the rest of the home. The Host keeps its own **Pasted image cache** under its versioned data root for non-container Workspaces and prunes it at Host startup and on save; a container prunes its copy best-effort on each successful save and never at Host startup.
