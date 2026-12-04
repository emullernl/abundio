-- **Container workspaces** (ABIO-16): whether the user's own Agent skills
-- are copied into the container each time it starts. On unless switched off
-- in Workspace settings ▸ Container; replaces the one-time offer
-- (`skills_offered`, no longer read).
ALTER TABLE workspace_containers ADD COLUMN copy_skills INTEGER NOT NULL DEFAULT 1;
