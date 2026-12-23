-- Repeating tasks (ADR-0103): a Task Abundio keeps and runs again and again.
CREATE TABLE repeating_tasks (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    -- The user's own words, for editing, and the prompt made of them with the
    -- Task template, for running: a Host does not have the template.
    input TEXT NOT NULL,
    prompt TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    -- The existing Agent's pane; NULL: a new Tab for each Run.
    target_pane_id TEXT,
    -- `repeating_schedule::Schedule` as JSON.
    schedule TEXT NOT NULL,
    max_runs INTEGER,
    ends_at INTEGER,
    time_limit_minutes INTEGER,
    state TEXT NOT NULL CHECK (state IN ('active', 'paused', 'ended')),
    -- Why it paused or ended by itself.
    state_reason TEXT,
    -- When it is due, in Unix milliseconds like every time here.
    next_at INTEGER,
    runs_started INTEGER NOT NULL DEFAULT 0,
    -- Failures before this no longer count: it was resumed.
    failures_from INTEGER NOT NULL DEFAULT 0,
    -- What the user must still be told, until a Client takes it.
    notice TEXT,
    notice_pane_id TEXT,
    -- The Run it is about.
    notice_run_id INTEGER,
    -- The pane whose Agent asks something, with no Client there to show it.
    question_pane_id TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_repeating_tasks_workspace ON repeating_tasks(workspace_id);

-- Its Runs, and the times one was skipped.
CREATE TABLE repeating_task_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES repeating_tasks(id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK (state IN ('running', 'good', 'failed', 'stopped', 'interrupted', 'skipped')),
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    reason TEXT,
    -- The Agent's own summary, or the end of its screen.
    final_text TEXT,
    pane_id TEXT,
    pty_id TEXT,
    opened_tab INTEGER NOT NULL DEFAULT 0,
    -- The Run report, from when it came to the end of the Run.
    report TEXT CHECK (report IN ('done', 'last', 'failed')),
    -- The process that started it: only that one follows it.
    process_id INTEGER NOT NULL
);
CREATE INDEX idx_repeating_task_runs_task ON repeating_task_runs(task_id, id);
-- At most one Run of a task at a time, whoever starts it.
CREATE UNIQUE INDEX idx_repeating_task_runs_one ON repeating_task_runs(task_id) WHERE state = 'running';
