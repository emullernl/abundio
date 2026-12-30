---
status: accepted
---

# The Orchestrator is listed with the Agents and can be shown in the Workspace view

ADR-0057 kept the **Orchestrator workspace** out of everything but the **Orchestrator view**, so its status showed elsewhere only as one combined badge. A user working in the **Workspace view** could not see what the **Orchestrator** or a helper was doing, or which one waited, and had to leave that view to answer.

We decided that the Orchestrator is always the first row of the **Agents list**, its running helpers below it, and that clicking a row shows its pane in the Workspace view like any other Agent's. While it is not running the row stays, dimmed, and clicking it starts the Orchestrator there. The Orchestrator workspace can therefore be the **Active workspace** with the Orchestrator view closed.

What ADR-0057 wanted to prevent still holds: the Orchestrator workspace is in no Workspace list, picker or **Workspace cycle**, so it does not look like one of the user's Workspaces and cannot be closed or deleted by accident. It also stays out of the **Fleet Console**, and a Profile never reopens on it.

## Considered Options

- **Clicking the row opens the Orchestrator view.** Simpler, because the Orchestrator would keep one place on screen. Rejected: the point is to talk to it without leaving the Workspace view and its sidebars.
- **Show the row only while it runs**, as for every other Agent. Rejected: the row is then missing exactly when the user wants to start the Orchestrator, and moves the list when it comes and goes.
- **Ask which Agent to start after an exit**, as the Orchestrator view does. Rejected in the Workspace view: it would cover the output the user is reading.

## Consequences

- "The Orchestrator workspace is Active" no longer means "the Orchestrator view is open". Code that needs the view must ask for the view.
- Actions on the Active workspace that make no sense for the Orchestrator folder (worktrees, Pull, container settings) must leave it out themselves; the hidden sidebars no longer do that for them.
- The Orchestrator can be started from two places, through one start routine, so it never starts twice.
