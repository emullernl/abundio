# A Profile may run all its Workspaces in one Profile container

Turning containers on Workspace by Workspace, then joining each to the same Shared container, was the most common wish and the most tedious. Now a per-Profile switch, **Run all Workspaces in one container** (Settings ▸ Containers, per Host), moves every Workspace of the Profile that is not in a container into one **Profile container** and makes it the default for new Workspaces. It is a **Shared container** (ADR-0084) that belongs to the Profile: it is kept with no members, always uses the **Default image**, and is removed only by turning the switch off with removal or with its Profile. This refines ADR-0084, which rejected shared containers that live apart from any Workspace: there is exactly one per Profile, with nothing to name or list.

## Considered Options

- **The Profile as a real Container owner.** Rejected: every container state, hook token, mount plan and hand-over is keyed by an owner Workspace; reworking that is a large, risky change. A member stays the owner inside, hidden from the user; the Profile's own record holds the switch and the container key.
- **A hidden holder Workspace that owns it.** Rejected: a fake folder, and every list, picker and sweep would have to leave it out, as they do the Orchestrator workspace.
- **Keeping the stopped container when empty.** Rejected: the next member's different mounts force a re-create anyway. Its home folder, network, context and settings are kept, parked on the Profile's record, and the next Workspace to join takes them back.

## Consequences

- Switching on moves Workspaces whose container was switched off earlier too; their old container and home are deleted, and the confirmation says so. Workspaces with their own or another shared container stay as they are; a Workspace whose folder is missing is left out and listed.
- A new Workspace (New Workspace, Agent control, a worktree of a member) joins without a restart and waits for **Restart the shared container**; a move through **Run in** restarts at once after its confirmation. A worktree follows its parent: a Workspace taken out of the Profile container keeps its worktrees out.
- Switching off asks: keep it as an ordinary Shared container (nothing restarts; an empty one is deleted), or take every member out and delete it with its home.
- The orphan sweep keeps any container whose key is a Profile container's.

## Update: the Profile container's pasted image cache

A **Profile container** keeps its home folder with no members, so its **Pasted image cache** at `<container user's home>/.abundio/pasted-images/` is kept too and is shared by every Workspace moved into it. It is removed with the home when the switch is turned off with removal, with the Profile, or by **Reset container**.
