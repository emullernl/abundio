-- **Profile containers** (ADR-0086): a Profile whose switch **Run all
-- Workspaces in one container** is on has one row here (no row: off). The
-- Profile container is an ordinary Shared container, owned inside by one of
-- its members, whose Docker names come from `docker_key`. While no Workspace
-- is in it (`parked`), the settings its owner's record would hold wait here
-- for the next Workspace to join, with its home folder and network.
CREATE TABLE IF NOT EXISTS profile_containers (
    profile_id TEXT PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
    docker_key TEXT NOT NULL,
    parked INTEGER NOT NULL DEFAULT 1,
    copy_skills INTEGER NOT NULL DEFAULT 1,
    copy_mcp INTEGER NOT NULL DEFAULT 1,
    firewall TEXT,
    ports TEXT,
    docker_context TEXT,
    docker_context_unknown INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
