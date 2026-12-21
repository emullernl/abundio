# Containers stay on the Docker context they were made on

A Host's **Docker context** setting used to decide, at every Docker call, which engine a container lived on. Changing it from A to B, or `docker`'s current context changing under an unset setting, quietly made every container again, empty, on B, and left A's copies unused. Now each container records the context it was made on and stays there: the setting (or the **Automatic context**) only decides where a new container is made. A container moves only through **Reset container**, which empties it anyway. This refines ADR-0071's one Host-wide Docker context.

## Considered Options

- **Keep one context per Host and warn on a switch.** Rejected: every switch would still start every container over; the warning only makes the loss visible.
- **Ask on each switch whether to move the containers.** Rejected: two models to support, and a move cannot keep the home folder without copying a volume across engines.
- **A context per Workspace.** Rejected for now: one Host-wide choice for new containers, with each container showing where it runs, covers the cases we know; a Shared container would also need its members to agree.
- **Fall back to the context in use when a container's own is gone or stopped.** Rejected: that is the silent empty restart this decision removes. The Container panel says which context is missing, with Retry and Reset container.

## Consequences

- The context is recorded when the container or its home folder is first made, and kept while it is stopped, while the Workspace is switched out of its container, and across a Shared container's hand-over. It is cleared only when Abundio removes the container (Reset container, leaving a Shared container, deleting the Workspace); the next one is made on the context in use.
- Containers from before this change are looked for once: on the context in use, then on the other local ones. Each is recorded where it is found, else on the context in use. Copies left on other contexts by earlier switches are not cleaned up.
- A Workspace joining a Shared container runs on that container's context; one leaving gets a new container on the context in use.
- Settings ▸ Containers says which containers stay on another context; Workspace settings, the container icon's tooltip and the **Run in** list name each container's context.
