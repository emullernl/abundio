# Agents may add and remove Workspaces

Agent control (ADR-0054) gets `workspace add <folder>` and `workspace remove <workspace>`, so an Agent or a script can set up and tear down Workspaces of its own Profile (ADR-0055). Both work from Agent panes and plain shells, and nobody is asked to confirm. So what the app would ask about is refused instead: `remove` always refuses unsaved edits and refuses busy work (Working or Waiting Agents, running commands) unless `--force`. That makes it stricter than the sidebar's Remove, which asks once and does not check busy work. Like the app's Remove it never deletes a file or folder; a main folder's linked worktree Workspaces go with it, found by asking git, not from the sidebar's grouping, so the answer does not depend on what a Window has loaded. `add` follows New Workspace's rules (snap to the git project's top folder, list its other worktrees closed) but opens the Workspace in the background: the user is never switched to it.

Rust checks before any Window sees the call: the folder is resolved against the caller's cwd and must exist; it must not be used by another Workspace of the Profile or be an Orchestrator folder; and the new Workspace's name must not already name one in the Profile (`name_taken`), so `--workspace <name>` stays unambiguous. Only the new Workspace's own name is checked: the repository's other worktrees it lists are named after their folders, as in the app.

## Considered Options

- **Ask the user to confirm a remove.** Rejected: Agent control never asks (ADR-0054); a script cannot be blocked on a dialog.
- **Let `--force` also override unsaved edits.** Rejected: nobody could answer Save or Don't Save for the Agent, as for `workspace close`.
- **Allow duplicate names, as the app does.** Rejected: an Agent targets Workspaces by name.

## Consequences

- A pane in a **Container workspace** may not `add` (the new Workspace would be outside its reach, ADR-0072) and may `remove` only when every Workspace it would remove is within its reach.
- Removing a Container workspace also removes its container and home volume, as the app's Remove does; the reply lists them under `containersRemoved`.
- An outside caller (ADR-0065) has no cwd and no Workspace of its own: `add` needs an absolute path on the Host, and `remove` and `close` do not apply the own-Workspace refusal to the Profile's first Workspace that stands in for it.
