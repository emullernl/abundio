# Workspaces may share one container

ADR-0071 gave each **Container workspace** a container of its own, so every Workspace and worktree meant new sign-ins, new installs and a new build, and a service in one could not be used by another. Now several Container workspaces of one Profile may run in one **Shared container**: every member's folder is mounted, each pane starts in its own Workspace's folder, and the container's home, firewall, Port forwards and copy switches are one set for all. One member is the **Container owner**; the others' records point at it. This refines ADR-0071 (one container per Workspace) and ADR-0072 (a container pane reaches every Workspace of its container, and the Container workspaces it made, nothing else).

## Considered Options

- **Named shared containers that live apart from any Workspace.** Rejected for now: a new thing to list, create and delete, when an existing Workspace's container already holds what users want to share.
- **Per-pane folder isolation inside the shared container.** Rejected: one Linux user in one container cannot be kept out of another mounted folder, and the members chose to share.
- **Renaming Docker things when ownership passes on.** Rejected: Docker cannot rename a volume or network. Every Docker name comes from a stored **container key** (the first owner's id), which the next owner takes over; the orphan sweep keeps any container whose key a record still uses.

## Consequences

- Mounts cannot change on a running container. To keep restarts rare, each member's default worktree folder (`<repo>.worktrees/`) is mounted up front, so a worktree there joins with no restart. A join, or a user-made worktree elsewhere, re-creates the container after a confirm that lists the members and running Agents that restart. An Agent's `worktree new` elsewhere is refused, so an Agent never restarts its own container.
- A leaving or deleted member drops out at the container's next re-create; only the leaver's panes restart (into its fresh container). Until then its folder stays visible inside.
- On a join, the owner's firewall wins; the confirm says so when they differ.
- The Host counts the open members; the container starts with the first and stops with the last.
- The owner's dev container setup decides the image; a member's own setup is not used while it shares. On a hand-over the running image is kept until the next build.

## Update: the shared pasted image cache

Members of a **Shared container** share its home folder, so they also share one **Pasted image cache** at `<container user's home>/.abundio/pasted-images/`. An image handed to any member's Agent is saved once there by content hash and its path is visible to every member; **Reset container**, which resets for every member, removes that cache with the home.
