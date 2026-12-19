-- The repository a **Linked worktree** Workspace last belonged to (ADR-0017,
-- update of 2026-12-19): its shared git folder, and the worktree's path
-- exactly as git recorded it. Used only to tell that git no longer lists the
-- worktree once its folder is gone; grouping stays derived from git.
ALTER TABLE workspaces ADD COLUMN worktree_common_dir TEXT;
ALTER TABLE workspaces ADD COLUMN worktree_git_path TEXT;
