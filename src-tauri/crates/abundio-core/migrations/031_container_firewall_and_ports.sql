-- The **Container firewall** (ADR-0077) and **Port forward** choices of a
-- Container workspace. `firewall`: its own rules as JSON; NULL uses the
-- Host's default. `ports`: the Port policy and each port's switch as JSON;
-- NULL forwards every port, as before.
ALTER TABLE workspace_containers ADD COLUMN firewall TEXT;
ALTER TABLE workspace_containers ADD COLUMN ports TEXT;
