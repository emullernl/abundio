-- Folders a container has had mounted writable (ADR-0072): their `.git` may
-- hold config or hooks that container wrote, so the Host never runs the `git`
-- command line in them. Recorded when the mount is made and never derived
-- again from files a container can write, and kept after the Workspace and
-- its container are gone, since what the container wrote stays.
CREATE TABLE container_writable_dirs (
    path TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    added_at INTEGER NOT NULL DEFAULT (unixepoch())
);
