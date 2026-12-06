-- **Shared containers** (ADR-0084): a member's record points at the
-- **Container owner** whose container it runs in (`shares_with`, NULL: its
-- own container), and every Docker name of a container comes from its
-- `docker_key` (NULL: the record's own Workspace id), which survives a
-- hand-over to another owner. Existing rows all own their container.
ALTER TABLE workspace_containers ADD COLUMN shares_with TEXT;
ALTER TABLE workspace_containers ADD COLUMN docker_key TEXT;
