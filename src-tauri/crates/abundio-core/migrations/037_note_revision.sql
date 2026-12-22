-- Every save of a Workspace's note counts up its revision (ADR-0100). A save
-- names the revision it started from, and one from an older revision is
-- refused, so two writers never overwrite each other unseen.
ALTER TABLE notes ADD COLUMN revision INTEGER NOT NULL DEFAULT 1;
