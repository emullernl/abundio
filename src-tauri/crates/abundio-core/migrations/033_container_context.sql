-- **Container's context** (ADR-0085): the Docker context a container was
-- made on (NULL: none recorded yet; the next one is made on the context in
-- use). Containers from before are looked for once (`docker_context_unknown`):
-- on the context in use, then on the other local ones.
ALTER TABLE workspace_containers ADD COLUMN docker_context TEXT;
ALTER TABLE workspace_containers ADD COLUMN docker_context_unknown INTEGER NOT NULL DEFAULT 0;
UPDATE workspace_containers SET docker_context_unknown = 1
 WHERE shares_with IS NULL AND (enabled = 1 OR container IS NOT NULL);
