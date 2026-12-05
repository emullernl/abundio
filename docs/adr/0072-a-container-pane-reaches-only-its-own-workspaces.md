# A container pane reaches only its own Workspaces, with its own hook token

Code inside a container is untrusted: that is why it is in a container. So a container gets its own hook token, accepted by the hook server only for that Workspace's PTYs (status events and `/env/*`); the shared hook token (ADR-0024) never enters a container. Agent control (ADR-0054, ADR-0055) narrows the reach of a token issued to a container pane to its own Workspace plus the Container workspaces it made itself with `abundio worktree new`; naming any other Workspace is refused (`container_scope`). `notify` and `progress` stay allowed. Calls from ordinary panes and the Orchestrator into container panes are unchanged.

## Considered Options

- **The shared token, as today.** Rejected: a container that learns another pane's id could fake its status or read its Workspace's on-demand Bundles.
- **No reach into worktrees it made.** Rejected: it breaks the Abundio skill's "start a helper in a new worktree" flow, and every Workspace involved is fenced anyway.
