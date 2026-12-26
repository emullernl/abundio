-- A Run that had nothing to do and asked to wait (ABUNDIO-70). The allowed
-- words are in CHECK constraints, so the table is made anew.
CREATE TABLE repeating_task_runs_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL REFERENCES repeating_tasks(id) ON DELETE CASCADE,
    state TEXT NOT NULL
        CHECK (state IN ('running', 'good', 'nothingToDo', 'failed', 'stopped', 'interrupted', 'skipped')),
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    reason TEXT,
    -- The Agent's own summary, or the end of its screen.
    final_text TEXT,
    pane_id TEXT,
    pty_id TEXT,
    opened_tab INTEGER NOT NULL DEFAULT 0,
    -- The Run report, from when it came to the end of the Run.
    report TEXT CHECK (report IN ('done', 'last', 'failed', 'wait')),
    -- With `wait`: how long, in seconds from `ended_at`. After a report that
    -- came late it holds the delay too, so it is not what the Agent asked for.
    wait_seconds INTEGER,
    -- The process that started it: only that one follows it.
    process_id INTEGER NOT NULL,
    -- How many Runs in a row with nothing to do this line stands for, and when
    -- the first of them started (NULL: this one).
    times INTEGER NOT NULL DEFAULT 1,
    first_started_at INTEGER
);
INSERT INTO repeating_task_runs_new
    (id, task_id, state, started_at, ended_at, reason, final_text, pane_id, pty_id, opened_tab, report, process_id)
    SELECT id, task_id, state, started_at, ended_at, reason, final_text, pane_id, pty_id, opened_tab, report, process_id
    FROM repeating_task_runs;
DROP TABLE repeating_task_runs;
ALTER TABLE repeating_task_runs_new RENAME TO repeating_task_runs;
CREATE INDEX idx_repeating_task_runs_task ON repeating_task_runs(task_id, id);
-- At most one Run of a task at a time, whoever starts it.
CREATE UNIQUE INDEX idx_repeating_task_runs_one ON repeating_task_runs(task_id) WHERE state = 'running';
