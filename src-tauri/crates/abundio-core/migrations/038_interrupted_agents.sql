-- What an Abundio server needs to bring its Agents back after a restart
-- (ADR-0101).

-- The Agents at work, one row per pane, written as it changes. `told`: this
-- Agent was interrupted, and is never told to continue (again).
CREATE TABLE interrupted_agents (
    pane_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('working', 'waiting', 'told')),
    since INTEGER NOT NULL
);

-- The Orchestrators whose Agent runs now: one comes back only if it did.
CREATE TABLE running_orchestrators (
    pane_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE
);

-- Each start of the server, when it was last known to run, and its neat stop.
CREATE TABLE server_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at INTEGER NOT NULL,
    alive_at INTEGER NOT NULL,
    stopped_at INTEGER,
    after_crash INTEGER NOT NULL
);
