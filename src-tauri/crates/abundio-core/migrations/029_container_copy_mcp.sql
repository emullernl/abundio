-- **Shared MCP servers** (ADR-0075): whether the Host's MCP servers are
-- copied into a Container workspace's container each time it starts. On
-- unless switched off in Workspace settings ▸ Container.
ALTER TABLE workspace_containers ADD COLUMN copy_mcp INTEGER NOT NULL DEFAULT 1;
