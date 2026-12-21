-- **Container workspaces** (ADR-0071, docs/plans/container-workspaces.md):
-- one row per Workspace that was ever switched to run in a container.
-- Removed with its Workspace.
CREATE TABLE IF NOT EXISTS workspace_containers (
    workspace_id TEXT PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 0,
    -- 'project' (the project's dev container setup) or 'default' (the Default
    -- image); NULL until the first build.
    source TEXT,
    -- The container's name, once made.
    container TEXT,
    -- The image it was made from.
    image TEXT,
    -- Whether the skill copy was offered for this container.
    skills_offered INTEGER NOT NULL DEFAULT 0,
    -- The Container workspace whose Agent made this one (`worktree new`):
    -- that Agent may reach it (ADR-0072).
    made_by TEXT,
    updated_at INTEGER NOT NULL DEFAULT (unixepoch())
);
