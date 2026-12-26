-- Which Agent made a Repeating task and which one last changed it, by its
-- handle at that moment. NULL: the user did.
ALTER TABLE repeating_tasks ADD COLUMN created_by TEXT;
ALTER TABLE repeating_tasks ADD COLUMN changed_by TEXT;
