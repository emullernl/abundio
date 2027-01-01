//! **Repeating tasks** and their **Runs** in the database (ADR-0103): what
//! is kept, and every rule that must hold in one step, such as claiming a due
//! Run so that two Abundio processes on the same data never both start it.
//! Nothing here starts or watches a terminal (`repeating_runs.rs`).

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::error::AbundioError;
use crate::repeating_schedule::Schedule;
use crate::workspace_store::WorkspaceStore;

/// Runs and skipped times kept per task.
pub const RUNS_KEPT: i64 = 50;
/// The final text kept of a Run, in characters.
pub const TEXT_MAX: usize = 8000;
/// Failed Runs in a row that pause a task.
pub const FAILURES_TO_PAUSE: usize = 3;

pub const NAME_MAX: usize = 200;
const PROMPT_MAX: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskState {
    Active,
    Paused,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunState {
    Running,
    Good,
    /// The Agent found no work and asked to wait (`Report::Wait`).
    NothingToDo,
    Failed,
    Stopped,
    Interrupted,
    Skipped,
}

/// A **Run report**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Report {
    Done,
    /// Done, and nothing is left: the task ends.
    Last,
    Failed,
    /// There was nothing to do: the next Run waits this long. Only in a
    /// back-to-back task.
    Wait { seconds: u32 },
}

impl Report {
    /// The word it is stored as; a wait's length has a column of its own.
    fn stored(self) -> (&'static str, Option<u32>) {
        match self {
            Report::Done => ("done", None),
            Report::Last => ("last", None),
            Report::Failed => ("failed", None),
            Report::Wait { seconds } => ("wait", Some(seconds)),
        }
    }

    fn of(stored: &str, wait_seconds: Option<u32>) -> Option<Self> {
        match stored {
            "done" => Some(Report::Done),
            "last" => Some(Report::Last),
            "failed" => Some(Report::Failed),
            "wait" => Some(Report::Wait { seconds: wait_seconds? }),
            _ => None,
        }
    }

    /// How a Run that said this, with `text`, ends, and the reason it shows.
    pub fn outcome(self, text: Option<&str>) -> (RunState, Option<String>) {
        match self {
            Report::Failed => (RunState::Failed, text.map(first_line)),
            Report::Wait { .. } => (RunState::NothingToDo, text.map(first_line)),
            Report::Done | Report::Last => (RunState::Good, None),
        }
    }
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().chars().take(200).collect()
}

/// The word a state is stored and sent as.
fn word<T: Serialize>(v: T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn from_word<T: serde::de::DeserializeOwned>(col: usize, text: String) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(text))
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(e)))
}

/// A task as the user makes or edits it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInput {
    /// Said beside it in a call, since that decides which backend gets it.
    #[serde(default)]
    pub workspace_id: String,
    pub name: String,
    /// The user's own words.
    pub input: String,
    /// What the Agent gets, made of `input` with the Task template.
    pub prompt: String,
    pub agent_id: String,
    /// The existing Agent's pane; `None`: a new Tab for each Run.
    pub target_pane_id: Option<String>,
    pub schedule: Schedule,
    pub max_runs: Option<u32>,
    pub ends_at: Option<i64>,
    pub time_limit_minutes: Option<u32>,
}

impl TaskInput {
    /// Why it cannot be saved.
    pub fn check(&self, now: i64) -> Result<(), String> {
        self.schedule.check()?;
        if self.name.trim().is_empty() || self.input.trim().is_empty() || self.prompt.trim().is_empty() {
            return Err("describe the task".into());
        }
        if self.name.chars().count() > NAME_MAX || self.name.chars().any(char::is_control) {
            return Err(format!("the name is one line of at most {NAME_MAX} characters"));
        }
        if self.input.len() > PROMPT_MAX || self.prompt.len() > PROMPT_MAX {
            return Err("the task is too long".into());
        }
        if self.agent_id.is_empty() {
            return Err("choose an agent".into());
        }
        if self.max_runs == Some(0) {
            return Err("the maximum number of runs is at least 1".into());
        }
        if self.time_limit_minutes == Some(0) {
            return Err("the time limit is at least 1 minute".into());
        }
        if self.ends_at.is_some_and(|at| at <= now) {
            return Err("the end is in the past".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    #[serde(flatten)]
    pub input: TaskInput,
    pub state: TaskState,
    pub state_reason: Option<String>,
    pub next_at: Option<i64>,
    pub runs_started: u32,
    pub created_at: i64,
    /// The Agent that made it, by its handle then; `None`: the user.
    pub created_by: Option<String>,
    /// The Agent that changed it last; `None`: nobody, or the user did.
    pub changed_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: i64,
    pub task_id: String,
    pub state: RunState,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub reason: Option<String>,
    pub final_text: Option<String>,
    pub pane_id: Option<String>,
    /// How many Runs in a row with nothing to do this line stands for; 1 for
    /// any other.
    pub times: u32,
    /// When the first of them started.
    pub first_started_at: i64,
    #[serde(skip)]
    pub pty_id: Option<String>,
    #[serde(skip)]
    pub opened_tab: bool,
    #[serde(skip)]
    pub report: Option<Report>,
    #[serde(skip)]
    pub process_id: u32,
}

/// What the user must be told of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub task_id: String,
    pub workspace_id: String,
    /// The pane to go to, when there is one.
    pub pane_id: Option<String>,
    pub text: String,
}

const TASK_COLUMNS: &str = "t.id, t.workspace_id, t.name, t.input, t.prompt, t.agent_id, t.target_pane_id, t.schedule, \
     t.max_runs, t.ends_at, t.time_limit_minutes, t.state, t.state_reason, t.next_at, t.runs_started, t.created_at, \
     t.created_by, t.changed_by";

fn task_of(r: &Row<'_>) -> rusqlite::Result<Task> {
    let schedule: String = r.get(7)?;
    let schedule = serde_json::from_str(&schedule)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(7, rusqlite::types::Type::Text, Box::new(e)))?;
    Ok(Task {
        id: r.get(0)?,
        input: TaskInput {
            workspace_id: r.get(1)?,
            name: r.get(2)?,
            input: r.get(3)?,
            prompt: r.get(4)?,
            agent_id: r.get(5)?,
            target_pane_id: r.get(6)?,
            schedule,
            max_runs: r.get(8)?,
            ends_at: r.get(9)?,
            time_limit_minutes: r.get(10)?,
        },
        state: from_word(11, r.get(11)?)?,
        state_reason: r.get(12)?,
        next_at: r.get(13)?,
        runs_started: r.get(14)?,
        created_at: r.get(15)?,
        created_by: r.get(16)?,
        changed_by: r.get(17)?,
    })
}

const RUN_COLUMNS: &str = "id, task_id, state, started_at, ended_at, reason, final_text, pane_id, pty_id, opened_tab, \
     report, process_id, wait_seconds, times, COALESCE(first_started_at, started_at)";

fn run_of(r: &Row<'_>) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get(0)?,
        task_id: r.get(1)?,
        state: from_word(2, r.get(2)?)?,
        started_at: r.get(3)?,
        ended_at: r.get(4)?,
        reason: r.get(5)?,
        final_text: r.get(6)?,
        pane_id: r.get(7)?,
        pty_id: r.get(8)?,
        opened_tab: r.get(9)?,
        report: match r.get::<_, Option<String>>(10)? {
            Some(word) => Report::of(&word, r.get(12)?),
            None => None,
        },
        process_id: r.get(11)?,
        times: r.get(13)?,
        first_started_at: r.get(14)?,
    })
}

fn get_task(conn: &Connection, id: &str) -> rusqlite::Result<Option<Task>> {
    conn.query_row(&format!("SELECT {TASK_COLUMNS} FROM repeating_tasks t WHERE id = ?1"), [id], task_of).optional()
}

fn get_run(conn: &Connection, id: i64) -> rusqlite::Result<Option<Run>> {
    conn.query_row(&format!("SELECT {RUN_COLUMNS} FROM repeating_task_runs WHERE id = ?1"), [id], run_of).optional()
}

fn runs_where(conn: &Connection, rest: &str, p: impl rusqlite::Params) -> rusqlite::Result<Vec<Run>> {
    let mut stmt = conn.prepare(&format!("SELECT {RUN_COLUMNS} FROM repeating_task_runs WHERE {rest}"))?;
    let rows = stmt.query_map(p, run_of)?;
    rows.collect()
}

/// `text` as kept: its end when it is too long, for that is where an Agent
/// says how it went.
fn kept_text(text: &str) -> Option<String> {
    let text = text.trim();
    let over = text.chars().count().saturating_sub(TEXT_MAX);
    let kept: String = text.chars().skip(over).collect();
    (!kept.is_empty()).then_some(kept)
}

/// Failed Runs in a row since the last one that went well (good, or nothing to
/// do), or since it was resumed.
/// Stopped, interrupted and skipped ones say nothing.
fn failures(conn: &Connection, task_id: &str) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT r.state FROM repeating_task_runs r JOIN repeating_tasks t ON t.id = r.task_id
         WHERE r.task_id = ?1 AND r.state IN ('good', 'nothingToDo', 'failed') AND r.started_at >= t.failures_from
         ORDER BY r.id DESC",
    )?;
    let states = stmt.query_map([task_id], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(states.iter().take_while(|s| *s == "failed").count())
}

/// Whether a line for `reason` is there already, with no Run since.
fn already_skipped(conn: &Connection, task_id: &str, reason: &str, except: i64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM repeating_task_runs
             WHERE task_id = ?1 AND state = 'skipped' AND reason = ?2 AND id != ?3
               AND id > (SELECT COALESCE(MAX(id), 0) FROM repeating_task_runs
                         WHERE task_id = ?1 AND state != 'skipped' AND id != ?3))",
        params![task_id, reason, except],
        |r| r.get(0),
    )
}

fn prune(conn: &Connection, task_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM repeating_task_runs WHERE task_id = ?1 AND state != 'running' AND id NOT IN
             (SELECT id FROM repeating_task_runs WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2)",
        params![task_id, RUNS_KEPT],
    )?;
    Ok(())
}

/// When the next Run comes after one that ended at `end`, if its end decides
/// that: the task's own pause, or the wait its Agent asked for if longer.
fn next_after(schedule: &Schedule, end: i64, state: RunState, report: Option<Report>) -> Option<i64> {
    let paused = schedule.after_end(end)?;
    match report {
        Some(Report::Wait { seconds }) if state == RunState::NothingToDo => {
            schedule.allowed_from(paused.max(end + i64::from(seconds) * 1000))
        }
        _ => Some(paused),
    }
}

/// Whether the user resumed the task after `run` ended: they asked for a Run
/// without waiting, so no wait of that one holds any more.
fn resumed_since(conn: &Connection, run: &Run) -> rusqlite::Result<bool> {
    let resumed: i64 =
        conn.query_row("SELECT failures_from FROM repeating_tasks WHERE id = ?1", [&run.task_id], |r| r.get(0))?;
    Ok(run.ended_at.is_some_and(|end| end <= resumed))
}

/// Take a Run that had nothing to do off the number the limit counts.
fn uncount(conn: &Connection, task_id: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE repeating_tasks SET runs_started = MAX(runs_started - 1, 0) WHERE id = ?1", [task_id])?;
    Ok(())
}

/// Let `run`, which had nothing to do, take over the line before it when that
/// had nothing to do either. The newest stays: an app knows a silent Run by
/// its id and pane.
fn merge_with_previous(conn: &Connection, run: &Run) -> rusqlite::Result<()> {
    let before = runs_where(conn, "task_id = ?1 AND id < ?2 ORDER BY id DESC LIMIT 1", params![run.task_id, run.id])?.pop();
    let Some(before) = before.filter(|b| b.state == RunState::NothingToDo) else { return Ok(()) };
    conn.execute("DELETE FROM repeating_task_runs WHERE id = ?1", [before.id])?;
    conn.execute(
        "UPDATE repeating_task_runs SET times = ?2, first_started_at = ?3 WHERE id = ?1",
        params![run.id, before.times + 1, before.first_started_at],
    )?;
    Ok(())
}

fn set_state(conn: &Connection, id: &str, state: TaskState, reason: Option<&str>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE repeating_tasks SET state = ?2, state_reason = ?3, next_at = CASE ?2 WHEN 'active' THEN next_at END
         WHERE id = ?1",
        params![id, word(state), reason],
    )?;
    Ok(())
}

fn set_notice(conn: &Connection, id: &str, text: Option<&str>, run: Option<&Run>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE repeating_tasks SET notice = ?2, notice_pane_id = ?3, notice_run_id = ?4 WHERE id = ?1",
        params![id, text, run.and_then(|r| r.pane_id.as_deref()), run.map(|r| r.id)],
    )?;
    Ok(())
}

fn set_question(conn: &Connection, id: &str, pane: Option<&str>) -> rusqlite::Result<()> {
    conn.execute("UPDATE repeating_tasks SET question_pane_id = ?2 WHERE id = ?1", params![id, pane])?;
    Ok(())
}

/// Starts the reason of a task that an Agent paused, not the task itself.
const PAUSED_BY: &str = "Paused by ";

const NOTHING_LEFT: &str = "The agent said nothing is left to do";

/// Why a task whose limits are reached can start no more Runs.
fn limit_reached(task: &Task, now: i64) -> Option<String> {
    if let Some(max) = task.input.max_runs.filter(|max| task.runs_started >= *max) {
        return Some(if max == 1 { "Its one run is done".into() } else { format!("All {max} runs are done") });
    }
    task.input.ends_at.filter(|at| *at <= now).map(|_| "Its end date has passed".into())
}

impl WorkspaceStore {
    fn repeating<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, AbundioError>,
    ) -> Result<T, AbundioError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        // Immediate: another process on the same data waits for all of it.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn repeating_task(&self, id: &str) -> Result<Option<Task>, AbundioError> {
        Ok(get_task(&self.conn.lock().unwrap(), id)?)
    }

    /// Every task there is, or those of one Profile's Workspaces.
    pub fn repeating_tasks(&self, profile_id: Option<&str>) -> Result<Vec<Task>, AbundioError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM repeating_tasks t JOIN workspaces w ON w.id = t.workspace_id
             WHERE ?1 IS NULL OR w.profile_id = ?1 ORDER BY t.created_at, t.id"
        ))?;
        let rows = stmt.query_map([profile_id], task_of)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `by`: the Agent that makes it, `None` for the user.
    pub fn create_repeating_task(&self, input: &TaskInput, by: Option<&str>, now: i64) -> Result<Task, AbundioError> {
        let id = uuid::Uuid::new_v4().to_string();
        self.repeating(|c| {
            c.execute(
                "INSERT INTO repeating_tasks (id, workspace_id, name, input, prompt, agent_id, target_pane_id, schedule,
                     max_runs, ends_at, time_limit_minutes, state, next_at, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'active', ?12, ?13, ?14)",
                params![
                    id,
                    input.workspace_id,
                    input.name,
                    input.input,
                    input.prompt,
                    input.agent_id,
                    input.target_pane_id,
                    schedule_json(&input.schedule),
                    input.max_runs,
                    input.ends_at,
                    input.time_limit_minutes,
                    input.schedule.first(now),
                    now,
                    by
                ],
            )?;
            get_task(c, &id)?.ok_or_else(gone)
        })
    }

    /// Edit a task; a Run going on keeps what it started with. A new schedule
    /// counts from the last Run, or from now. `by`: the Agent that edits it,
    /// `None` for the user.
    pub fn update_repeating_task(
        &self,
        id: &str,
        input: &TaskInput,
        by: Option<&str>,
        now: i64,
    ) -> Result<(), AbundioError> {
        self.repeating(|c| {
            let before = get_task(c, id)?.ok_or_else(gone)?;
            c.execute(
                "UPDATE repeating_tasks SET name = ?2, input = ?3, prompt = ?4, agent_id = ?5, target_pane_id = ?6,
                     schedule = ?7, max_runs = ?8, ends_at = ?9, time_limit_minutes = ?10, changed_by = ?11 WHERE id = ?1",
                params![
                    id,
                    input.name,
                    input.input,
                    input.prompt,
                    input.agent_id,
                    input.target_pane_id,
                    schedule_json(&input.schedule),
                    input.max_runs,
                    input.ends_at,
                    input.time_limit_minutes,
                    by
                ],
            )?;
            if before.state != TaskState::Active || before.input.schedule == input.schedule {
                return Ok(());
            }
            let last = runs_where(c, "task_id = ?1 AND state != 'skipped' ORDER BY id DESC LIMIT 1", [id])?.pop();
            let from_now = |at: i64| input.schedule.allowed_from(at.max(now));
            let next = match (last, &input.schedule) {
                (_, Schedule::Times { .. }) | (None, _) => input.schedule.first(now),
                (Some(run), Schedule::Interval { .. }) => input.schedule.after_start(run.started_at).and_then(from_now),
                (Some(run), Schedule::BackToBack { .. }) => {
                    let report = if resumed_since(c, &run)? { None } else { run.report };
                    let next = run.ended_at.and_then(|end| next_after(&input.schedule, end, run.state, report));
                    next.and_then(from_now)
                }
            };
            c.execute("UPDATE repeating_tasks SET next_at = ?2 WHERE id = ?1", params![id, next])?;
            Ok(())
        })
    }

    pub fn delete_repeating_task(&self, id: &str) -> Result<(), AbundioError> {
        self.conn.lock().unwrap().execute("DELETE FROM repeating_tasks WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The user pauses it, or the Agent `by`. A Run going on is left alone,
    /// and one that is paused already keeps its reason.
    pub fn pause_repeating_task(&self, id: &str, by: Option<&str>) -> Result<(), AbundioError> {
        self.repeating(|c| match get_task(c, id)?.ok_or_else(gone)?.state {
            TaskState::Active => {
                let reason = by.map(|by| format!("{PAUSED_BY}{by}"));
                Ok(set_state(c, id, TaskState::Paused, reason.as_deref())?)
            }
            TaskState::Paused => Ok(()),
            TaskState::Ended => Err(AbundioError::InvalidOperation("This task has ended already".into())),
        })
    }

    /// Active again, its failures forgotten. Refused while a limit is reached.
    pub fn resume_repeating_task(&self, id: &str, now: i64) -> Result<(), AbundioError> {
        self.repeating(|c| {
            let task = get_task(c, id)?.ok_or_else(gone)?;
            if task.state == TaskState::Active {
                return Ok(());
            }
            if let Some(why) = limit_reached(&task, now) {
                return Err(AbundioError::InvalidOperation(format!("{why}. Edit the task first")));
            }
            let running = !runs_where(c, "task_id = ?1 AND state = 'running'", [id])?.is_empty();
            // The end of the Run going on sets a back-to-back task's next time.
            let next = match (&task.input.schedule, running) {
                (Schedule::BackToBack { .. }, true) => None,
                (schedule, true) => schedule.after_start(now),
                (schedule, false) => schedule.first(now),
            };
            set_state(c, id, TaskState::Active, None)?;
            c.execute(
                "UPDATE repeating_tasks SET next_at = ?2, failures_from = ?3 WHERE id = ?1",
                params![id, next, now],
            )?;
            Ok(set_notice(c, id, None, None)?)
        })
    }

    /// The task cannot go on without the user. `false`: it was not active.
    pub fn repeating_paused_itself(&self, id: &str, reason: &str) -> Result<bool, AbundioError> {
        self.repeating(|c| {
            let Some(task) = get_task(c, id)?.filter(|t| t.state == TaskState::Active) else { return Ok(false) };
            set_state(c, id, TaskState::Paused, Some(reason))?;
            set_notice(c, id, Some(&format!("{} paused: {reason}", task.input.name)), None)?;
            Ok(true)
        })
    }

    /// End an active task whose limit is reached while nothing runs.
    pub fn end_repeating_if_done(&self, id: &str, now: i64) -> Result<bool, AbundioError> {
        self.repeating(|c| {
            if !runs_where(c, "task_id = ?1 AND state = 'running'", [id])?.is_empty() {
                return Ok(false);
            }
            let Some(task) = get_task(c, id)?.filter(|t| t.state == TaskState::Active) else { return Ok(false) };
            let Some(why) = limit_reached(&task, now) else { return Ok(false) };
            set_state(c, id, TaskState::Ended, Some(&why))?;
            set_notice(c, id, Some(&format!("{} ended: {why}", task.input.name)), None)?;
            Ok(true)
        })
    }

    // ── Runs ──

    /// The newest first.
    pub fn repeating_runs(&self, task_id: &str) -> Result<Vec<Run>, AbundioError> {
        Ok(runs_where(&self.conn.lock().unwrap(), "task_id = ?1 ORDER BY id DESC", [task_id])?)
    }

    /// The Run going on, which may have skipped times after it, else the
    /// newest line; without its text, for a list of tasks is read often.
    pub fn repeating_last_run(&self, task_id: &str) -> Result<Option<Run>, AbundioError> {
        let columns = RUN_COLUMNS.replace("final_text", "NULL");
        let sql = format!(
            "SELECT {columns} FROM repeating_task_runs WHERE task_id = ?1 ORDER BY state = 'running' DESC, id DESC LIMIT 1"
        );
        Ok(self.conn.lock().unwrap().query_row(&sql, [task_id], run_of).optional()?)
    }

    pub fn repeating_run(&self, id: i64) -> Result<Option<Run>, AbundioError> {
        Ok(get_run(&self.conn.lock().unwrap(), id)?)
    }

    pub fn running_repeating_runs(&self) -> Result<Vec<Run>, AbundioError> {
        Ok(runs_where(&self.conn.lock().unwrap(), "state = 'running' ORDER BY id", [])?)
    }

    /// The newest Run in terminal `pty_id`, or the one starting in `pane_id`
    /// now: its Agent may be faster than the start that notes its terminal.
    pub fn repeating_run_of(&self, pty_id: &str, pane_id: &str) -> Result<Option<Run>, AbundioError> {
        let conn = self.conn.lock().unwrap();
        let rest = "pty_id = ?1 OR (pty_id IS NULL AND pane_id = ?2 AND state = 'running') ORDER BY id DESC LIMIT 1";
        Ok(runs_where(&conn, rest, [pty_id, pane_id])?.pop())
    }

    /// Take the Run that is due at `due` (`None`: one the user asked for), in
    /// one step. `None`: another process took it, the task changed meanwhile,
    /// or a Run is going on.
    pub fn claim_repeating_run(
        &self,
        task: &Task,
        due: Option<i64>,
        pane_id: &str,
        process_id: u32,
        now: i64,
    ) -> Result<Option<Run>, AbundioError> {
        self.repeating(|c| {
            let Some(current) = get_task(c, &task.id)? else { return Ok(None) };
            if due.is_some() && (current.state != TaskState::Active || current.next_at != due) {
                return Ok(None);
            }
            if let Some(why) = limit_reached(&current, now) {
                return Err(AbundioError::InvalidOperation(format!("{why}. Edit the task first")));
            }
            if !runs_where(c, "task_id = ?1 AND state = 'running'", [&task.id])?.is_empty() {
                return Ok(None);
            }
            let schedule = &current.input.schedule;
            let after = || due.map_or_else(|| schedule.after_start(now), |due| schedule.after_due_start(due, now));
            let next = (current.state == TaskState::Active).then(after).flatten();
            // Run now outside the working hours takes no Run inside them away.
            let outside = due.is_none() && schedule.allowed_from(now) != Some(now);
            let next = next.map(|next| current.next_at.filter(|at| outside && *at > now).unwrap_or(next));
            c.execute(
                "UPDATE repeating_tasks SET next_at = ?2, runs_started = runs_started + 1 WHERE id = ?1",
                params![task.id, next],
            )?;
            c.execute(
                "INSERT INTO repeating_task_runs (task_id, state, started_at, pane_id, opened_tab, process_id)
                 VALUES (?1, 'running', ?2, ?3, ?4, ?5)",
                params![task.id, now, pane_id, current.input.target_pane_id.is_none(), process_id],
            )?;
            let id = c.last_insert_rowid();
            prune(c, &task.id)?;
            Ok(get_run(c, id)?)
        })
    }

    /// The time `due` passes with no Run. Whether that added a line: one per
    /// reason until a Run comes between.
    pub fn skip_repeating_run(&self, id: &str, due: i64, reason: &str, now: i64) -> Result<bool, AbundioError> {
        self.repeating(|c| {
            let Some(task) = get_task(c, id)?.filter(|t| t.state == TaskState::Active && t.next_at == Some(due)) else {
                return Ok(false);
            };
            c.execute(
                "UPDATE repeating_tasks SET next_at = ?2 WHERE id = ?1",
                params![id, task.input.schedule.after_skip(due, now)],
            )?;
            if already_skipped(c, id, reason, 0)? {
                return Ok(false);
            }
            c.execute(
                "INSERT INTO repeating_task_runs (task_id, state, started_at, ended_at, reason, process_id)
                 VALUES (?1, 'skipped', ?2, ?2, ?3, 0)",
                params![id, now, reason],
            )?;
            prune(c, id)?;
            Ok(true)
        })
    }

    /// The Run due at `due` did not start before the working hours ended: it
    /// starts at the next opening instead, and is not listed as skipped.
    pub fn defer_repeating_run(&self, id: &str, due: i64, now: i64) -> Result<(), AbundioError> {
        self.repeating(|c| {
            let Some(task) = get_task(c, id)?.filter(|t| t.state == TaskState::Active && t.next_at == Some(due)) else {
                return Ok(());
            };
            c.execute(
                "UPDATE repeating_tasks SET next_at = ?2 WHERE id = ?1",
                params![id, task.input.schedule.allowed_from(now)],
            )?;
            Ok(())
        })
    }

    /// A claimed Run that could not start after all, for a reason that is not
    /// the Agent's: it counts for nothing.
    pub fn unclaim_repeating_run(&self, run_id: i64, reason: &str, now: i64) -> Result<(), AbundioError> {
        self.repeating(|c| {
            let Some(run) = get_run(c, run_id)?.filter(|r| r.state == RunState::Running) else { return Ok(()) };
            if already_skipped(c, &run.task_id, reason, run_id)? {
                c.execute("DELETE FROM repeating_task_runs WHERE id = ?1", [run_id])?;
            } else {
                c.execute(
                    "UPDATE repeating_task_runs SET state = 'skipped', ended_at = ?2, reason = ?3, pane_id = NULL WHERE id = ?1",
                    params![run_id, now, reason],
                )?;
            }
            uncount(c, &run.task_id)?;
            if let Some(task) = get_task(c, &run.task_id)?.filter(|t| t.state == TaskState::Active && t.next_at.is_none()) {
                c.execute(
                    "UPDATE repeating_tasks SET next_at = ?2 WHERE id = ?1",
                    params![task.id, task.input.schedule.after_skip(now, now)],
                )?;
            }
            Ok(())
        })
    }

    pub fn repeating_run_started(&self, run_id: i64, pty_id: &str) -> Result<(), AbundioError> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE repeating_task_runs SET pty_id = ?2 WHERE id = ?1", params![run_id, pty_id])?;
        Ok(())
    }

    /// Keep the Agent's report until its Turn ends. The last one counts.
    pub fn repeating_run_reported(&self, run_id: i64, report: Report, text: &str) -> Result<bool, AbundioError> {
        let conn = self.conn.lock().unwrap();
        let (word, wait) = report.stored();
        let n = conn.execute(
            "UPDATE repeating_task_runs SET report = ?2, wait_seconds = ?3, final_text = ?4
             WHERE id = ?1 AND state = 'running'",
            params![run_id, word, wait, kept_text(text)],
        )?;
        Ok(n > 0)
    }

    /// The Run ends as `state`: its text, what it means for the task, and
    /// what the user is told. `None`: it had ended, or its task is gone.
    pub fn end_repeating_run(
        &self,
        run_id: i64,
        state: RunState,
        reason: Option<&str>,
        text: Option<&str>,
        now: i64,
    ) -> Result<Option<Run>, AbundioError> {
        self.repeating(|c| {
            let Some(run) = get_run(c, run_id)?.filter(|r| r.state == RunState::Running) else { return Ok(None) };
            c.execute(
                "UPDATE repeating_task_runs SET state = ?2, ended_at = ?3, reason = ?4,
                     final_text = COALESCE(final_text, ?5) WHERE id = ?1",
                params![run_id, word(state), now, reason, text.and_then(kept_text)],
            )?;
            if state == RunState::NothingToDo {
                // Before the limit is looked at: the last allowed one ends nothing.
                uncount(c, &run.task_id)?;
                merge_with_previous(c, &run)?;
            }
            let task = get_task(c, &run.task_id)?.ok_or_else(gone)?;
            let name = &task.input.name;
            let mut notice = (state == RunState::Failed)
                .then(|| format!("{name}: a run failed. {}", reason.unwrap_or_default()).trim_end().to_string());
            // Answered or over by now. What an earlier Run left to tell stays.
            set_question(c, &task.id, None)?;
            if state == RunState::Good && run.report == Some(Report::Last) && task.state != TaskState::Ended {
                set_state(c, &task.id, TaskState::Ended, Some(NOTHING_LEFT))?;
                notice = Some(format!("{name} ended: {NOTHING_LEFT}"));
            } else if task.state == TaskState::Active {
                if let Some(why) = limit_reached(&task, now) {
                    set_state(c, &task.id, TaskState::Ended, Some(&why))?;
                    let failed = if state == RunState::Failed { ". The last run failed" } else { "" };
                    notice = Some(format!("{name} ended: {why}{failed}"));
                } else if state == RunState::Failed && failures(c, &task.id)? >= FAILURES_TO_PAUSE {
                    let why = format!("{FAILURES_TO_PAUSE} runs in a row failed");
                    set_state(c, &task.id, TaskState::Paused, Some(&why))?;
                    notice = Some(format!("{name} paused: {why}"));
                } else if let Some(next) = next_after(&task.input.schedule, now, state, run.report) {
                    c.execute("UPDATE repeating_tasks SET next_at = ?2 WHERE id = ?1", params![task.id, next])?;
                }
            }
            if let Some(text) = notice {
                set_notice(c, &task.id, Some(&text), Some(&run))?;
            } else {
                // That it was still going, not told yet.
                let of_this = "UPDATE repeating_tasks SET notice = NULL, notice_pane_id = NULL, notice_run_id = NULL
                     WHERE id = ?1 AND notice_run_id = ?2";
                c.execute(of_this, params![task.id, run_id])?;
            }
            prune(c, &task.id)?;
            Ok(get_run(c, run_id)?)
        })
    }

    /// A failed Run whose Agent says later that it is done, or that there was
    /// nothing to do: not failed after all. The task goes on as it is, but for
    /// its failures, which are counted from the Runs, for `Last`, which ends
    /// it, and for `Wait`, which leaves the count and may move the next Run
    /// back. `None`: it had not failed.
    pub fn correct_repeating_run(&self, run_id: i64, report: Report, text: &str, now: i64) -> Result<Option<Run>, AbundioError> {
        let (state, reason) = report.outcome(Some(text.trim()));
        if state == RunState::Failed {
            return Ok(None);
        }
        self.repeating(|c| {
            let Some(run) = get_run(c, run_id)?.filter(|r| r.state == RunState::Failed) else { return Ok(None) };
            // It waits from now, and is kept as counted from the Run's end, as
            // any other is.
            let report = match report {
                Report::Wait { seconds } => {
                    let since = (now - run.ended_at.unwrap_or(now)).max(0);
                    Report::Wait { seconds: seconds.saturating_add(((since + 999) / 1000).try_into().unwrap_or(u32::MAX)) }
                }
                other => other,
            };
            let (stored, wait) = report.stored();
            c.execute(
                "UPDATE repeating_task_runs SET state = ?2, reason = ?3, report = ?4, wait_seconds = ?5, final_text = ?6
                 WHERE id = ?1",
                params![run_id, word(state), reason, stored, wait, kept_text(text)],
            )?;
            if state == RunState::NothingToDo {
                uncount(c, &run.task_id)?;
            }
            let task = get_task(c, &run.task_id)?.ok_or_else(gone)?;
            if state == RunState::NothingToDo && task.state == TaskState::Active {
                let newer = runs_where(c, "task_id = ?1 AND id > ?2 AND state != 'skipped' LIMIT 1", params![task.id, run_id])?;
                let next = run.ended_at.and_then(|end| next_after(&task.input.schedule, end, state, Some(report)));
                if newer.is_empty() && next > task.next_at && !resumed_since(c, &run)? {
                    c.execute("UPDATE repeating_tasks SET next_at = ?2 WHERE id = ?1", params![task.id, next])?;
                }
            }
            if report == Report::Last && task.state != TaskState::Ended {
                set_state(c, &task.id, TaskState::Ended, Some(NOTHING_LEFT))?;
                set_notice(c, &task.id, Some(&format!("{} ended: {NOTHING_LEFT}", task.input.name)), Some(&run))?;
                return Ok(get_run(c, run_id)?);
            }
            // Not told yet that it failed: no need any more.
            let about: Option<i64> =
                c.query_row("SELECT notice_run_id FROM repeating_tasks WHERE id = ?1", [&task.id], |r| r.get(0))?;
            if about == Some(run_id) {
                let why = task.state_reason.as_deref().unwrap_or_default();
                match task.state {
                    TaskState::Ended => set_notice(c, &task.id, Some(&format!("{} ended: {why}", task.input.name)), Some(&run))?,
                    // It paused itself after this Run, and still is.
                    TaskState::Paused if !why.is_empty() && !why.starts_with(PAUSED_BY) => {}
                    _ => set_notice(c, &task.id, None, None)?,
                }
            }
            Ok(get_run(c, run_id)?)
        })
    }

    // ── What the user must be told ──

    /// The Agent of `task_id`'s Run asks something and no app is there to
    /// show it; `None`: no longer.
    pub fn set_repeating_question(&self, task_id: &str, pane_id: Option<&str>) -> Result<(), AbundioError> {
        self.repeating(|c| Ok(set_question(c, task_id, pane_id)?))
    }

    /// `run` goes on, and Abundio cannot tell what its Agent waits for. What an
    /// earlier Run left to tell stays instead. `false`: the Run has ended.
    pub fn repeating_run_still_going(&self, run_id: i64) -> Result<bool, AbundioError> {
        self.repeating(|c| {
            let Some(run) = get_run(c, run_id)?.filter(|r| r.state == RunState::Running) else { return Ok(false) };
            let task = get_task(c, &run.task_id)?.ok_or_else(gone)?;
            let taken: bool =
                c.query_row("SELECT notice IS NOT NULL FROM repeating_tasks WHERE id = ?1", [&task.id], |r| r.get(0))?;
            if !taken {
                let text = format!("{} is still going, but its agent has not said why it waits", task.input.name);
                set_notice(c, &task.id, Some(&text), Some(&run))?;
            }
            Ok(true)
        })
    }

    /// Take what the Profile's user must be told: the first Client to ask
    /// shows it, so each is shown once.
    pub fn take_repeating_notices(&self, profile_id: &str) -> Result<Vec<Notice>, AbundioError> {
        self.repeating(|c| {
            let notices = {
                let mut stmt = c.prepare(
                    "SELECT t.id, t.workspace_id, t.notice_pane_id, t.notice, t.created_at AS made, 0 AS asks
                     FROM repeating_tasks t JOIN workspaces w ON w.id = t.workspace_id
                     WHERE w.profile_id = ?1 AND t.notice IS NOT NULL
                     UNION ALL
                     SELECT t.id, t.workspace_id, t.question_pane_id, t.name || ': the agent asks you something',
                         t.created_at, 1
                     FROM repeating_tasks t JOIN workspaces w ON w.id = t.workspace_id
                     WHERE w.profile_id = ?1 AND t.question_pane_id IS NOT NULL
                     ORDER BY made, 1, asks",
                )?;
                let rows = stmt.query_map([profile_id], |r| {
                    Ok(Notice { task_id: r.get(0)?, workspace_id: r.get(1)?, pane_id: r.get(2)?, text: r.get(3)? })
                })?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            for n in &notices {
                set_notice(c, &n.task_id, None, None)?;
                set_question(c, &n.task_id, None)?;
            }
            Ok(notices)
        })
    }
}

fn schedule_json(s: &Schedule) -> String {
    serde_json::to_string(s).expect("a Schedule is plain data")
}

fn gone() -> AbundioError {
    AbundioError::NotFound("that Repeating task is gone".into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::repeating_schedule::WorkingHours;

    pub(crate) const PROFILE: &str = "00000000-0000-0000-0000-000000000001";
    const MINUTE: i64 = 60_000;

    pub(crate) fn input(workspace_id: &str, schedule: Schedule) -> TaskInput {
        TaskInput {
            workspace_id: workspace_id.into(),
            name: "Check the tests".into(),
            input: "Check the tests".into(),
            prompt: "Please check the tests".into(),
            agent_id: "claude".into(),
            target_pane_id: None,
            schedule,
            max_runs: None,
            ends_at: None,
            time_limit_minutes: None,
        }
    }

    fn store() -> (WorkspaceStore, String) {
        let conn = Connection::open_in_memory().unwrap();
        crate::migrations::run_migrations(&conn).unwrap();
        let s = WorkspaceStore::new(conn);
        let ws = s.create("App", "/tmp/app", PROFILE).unwrap().workspace.id;
        (s, ws)
    }

    const EVERY_10: Schedule = Schedule::Interval { minutes: 10, hours: None };
    const AGAIN: Schedule = Schedule::BackToBack { pause_minutes: 2, hours: None };

    /// One Run from claim to end.
    fn run(s: &WorkspaceStore, id: &str, state: RunState, now: i64) -> Run {
        let task = s.repeating_task(id).unwrap().unwrap();
        let run = s.claim_repeating_run(&task, None, "p", 1, now).unwrap().expect("a Run");
        s.end_repeating_run(run.id, state, Some("why"), Some("text"), now + 1).unwrap().unwrap()
    }

    #[test]
    fn a_due_run_is_claimed_once() {
        let (s, ws) = store();
        let task = s.create_repeating_task(&input(&ws, EVERY_10), None, 1000).unwrap();
        assert_eq!(task.next_at, Some(1000), "right away");
        let run = s.claim_repeating_run(&task, Some(1000), "p", 1, 1500).unwrap().unwrap();
        assert!(run.opened_tab && run.state == RunState::Running);
        assert_eq!(s.claim_repeating_run(&task, Some(1000), "p", 2, 1500).unwrap(), None, "taken");
        assert_eq!(s.claim_repeating_run(&task, None, "p", 2, 1500).unwrap(), None, "busy");
        let now = s.repeating_task(&task.id).unwrap().unwrap();
        assert_eq!((now.next_at, now.runs_started), (Some(1500 + 10 * MINUTE), 1));
        assert_eq!(serde_json::to_value(&now).unwrap()["schedule"], serde_json::json!({ "kind": "interval", "minutes": 10 }));
    }

    #[test]
    fn a_back_to_back_task_is_due_after_the_end_of_its_run() {
        let (s, ws) = store();
        let task = s.create_repeating_task(&input(&ws, AGAIN), None, 0).unwrap();
        let run = s.claim_repeating_run(&task, Some(0), "p", 1, 5).unwrap().unwrap();
        assert_eq!(s.repeating_task(&task.id).unwrap().unwrap().next_at, None);
        s.end_repeating_run(run.id, RunState::Good, None, None, 9000).unwrap();
        assert_eq!(s.repeating_task(&task.id).unwrap().unwrap().next_at, Some(9000 + 2 * MINUTE));
    }

    #[test]
    fn three_failures_in_a_row_pause_it_and_a_good_run_starts_the_count_again() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, EVERY_10), None, 0).unwrap().id;
        use RunState::*;
        for state in [Failed, Failed, Good, Failed, Stopped, Interrupted, Failed] {
            run(&s, &id, state, 10);
        }
        assert_eq!(s.repeating_task(&id).unwrap().unwrap().state, TaskState::Active);
        s.take_repeating_notices(PROFILE).unwrap();
        run(&s, &id, Failed, 20);
        let task = s.repeating_task(&id).unwrap().unwrap();
        assert_eq!((task.state, task.next_at), (TaskState::Paused, None));
        let told = s.take_repeating_notices(PROFILE).unwrap();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].text, "Check the tests paused: 3 runs in a row failed");
        assert_eq!(s.take_repeating_notices(PROFILE).unwrap(), [], "once");
        // Resumed, one more failure is the first again.
        s.resume_repeating_task(&id, 30).unwrap();
        assert_eq!(s.repeating_task(&id).unwrap().unwrap().next_at, Some(30));
        run(&s, &id, Failed, 40);
        assert_eq!(s.repeating_task(&id).unwrap().unwrap().state, TaskState::Active);
    }

    #[test]
    fn a_late_done_corrects_the_run_and_the_count_but_resumes_nothing() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, EVERY_10), None, 0).unwrap().id;
        let runs: Vec<Run> = (0..3).map(|i| run(&s, &id, RunState::Failed, i)).collect();
        assert_eq!(s.repeating_last_run(&id).unwrap().unwrap(), Run { final_text: None, ..runs[2].clone() });
        let good = s.correct_repeating_run(runs[2].id, Report::Done, "it was done", 100).unwrap().unwrap();
        assert_eq!((good.state, good.final_text.as_deref(), good.reason), (RunState::Good, Some("it was done"), None));
        assert_eq!(s.correct_repeating_run(runs[2].id, Report::Done, "again", 100).unwrap(), None);
        assert_eq!(s.repeating_task(&id).unwrap().unwrap().state, TaskState::Paused);
        assert_eq!(failures(&s.conn.lock().unwrap(), &id).unwrap(), 0);
        assert_eq!(s.take_repeating_notices(PROFILE).unwrap().len(), 1, "it is still paused");
    }

    #[test]
    fn what_is_left_to_tell_outlives_good_runs_and_follows_a_correction() {
        let (s, ws) = store();
        let texts = |s: &WorkspaceStore| -> Vec<String> {
            s.take_repeating_notices(PROFILE).unwrap().into_iter().map(|n| n.text).collect()
        };
        let id = s.create_repeating_task(&input(&ws, EVERY_10), None, 0).unwrap().id;
        run(&s, &id, RunState::Failed, 1);
        s.set_repeating_question(&id, Some("p")).unwrap();
        assert_eq!(texts(&s).len(), 2, "a question hides no failure");
        run(&s, &id, RunState::Failed, 2);
        run(&s, &id, RunState::Good, 3);
        assert_eq!(texts(&s), ["Check the tests: a run failed. why"]);
        // Corrected before anyone was told: nothing to say, or that it ended.
        let failed = run(&s, &id, RunState::Failed, 4);
        s.correct_repeating_run(failed.id, Report::Done, "done", 100).unwrap().unwrap();
        assert_eq!(texts(&s), [""; 0]);
        let failed = run(&s, &id, RunState::Failed, 5);
        s.correct_repeating_run(failed.id, Report::Last, "done", 100).unwrap().unwrap();
        assert_eq!(texts(&s), [format!("Check the tests ended: {NOTHING_LEFT}")]);
    }

    /// One Run from claim at `now` to an end a millisecond later that asks to
    /// wait `seconds`.
    fn nothing(s: &WorkspaceStore, id: &str, seconds: u32, text: &str, now: i64) -> Run {
        let task = s.repeating_task(id).unwrap().unwrap();
        let run = s.claim_repeating_run(&task, None, "p", 1, now).unwrap().expect("a Run");
        let report = Report::Wait { seconds };
        assert!(s.repeating_run_reported(run.id, report, text).unwrap());
        let (state, reason) = report.outcome(Some(text));
        s.end_repeating_run(run.id, state, reason.as_deref(), Some("the screen"), now + 1).unwrap().unwrap()
    }

    fn task_now(s: &WorkspaceStore, id: &str) -> Task {
        s.repeating_task(id).unwrap().unwrap()
    }

    #[test]
    fn a_run_with_nothing_to_do_waits_the_longer_of_its_wait_and_the_pause() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, AGAIN), None, 0).unwrap().id;
        let run = nothing(&s, &id, 600, "No open items\nI looked twice", 1000);
        assert_eq!(run.state, RunState::NothingToDo);
        assert_eq!(run.reason.as_deref(), Some("No open items"));
        assert_eq!(run.final_text.as_deref(), Some("No open items\nI looked twice"));
        assert_eq!(task_now(&s, &id).next_at, Some(1001 + 600_000));
        nothing(&s, &id, 1, "x", 2000);
        assert_eq!(task_now(&s, &id).next_at, Some(2001 + 2 * MINUTE), "the user's pause is the least");
        assert_eq!(s.take_repeating_notices(PROFILE).unwrap(), [], "silent");
        // The Run keeps its end when the schedule changed under it; the new one decides.
        s.update_repeating_task(&id, &input(&ws, EVERY_10), None, 2500).unwrap();
        nothing(&s, &id, 6000, "x", 3000);
        assert_eq!(task_now(&s, &id).next_at, Some(3000 + 10 * MINUTE));
    }

    #[test]
    fn nothing_to_do_uses_up_no_run_but_an_end_date_still_ends_it() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&TaskInput { max_runs: Some(2), ..input(&ws, AGAIN) }, None, 0).unwrap().id;
        run(&s, &id, RunState::Good, 10);
        for i in 0..3 {
            nothing(&s, &id, 5, "x", 20 + i);
            let task = task_now(&s, &id);
            assert_eq!((task.state, task.runs_started), (TaskState::Active, 1), "also the last allowed one");
        }
        run(&s, &id, RunState::Good, 30);
        assert_eq!(task_now(&s, &id).state, TaskState::Ended);

        let dated = s.create_repeating_task(&TaskInput { ends_at: Some(5000), ..input(&ws, AGAIN) }, None, 0).unwrap().id;
        nothing(&s, &dated, 600, "x", 100);
        assert!(!s.end_repeating_if_done(&dated, 4999).unwrap());
        assert!(s.end_repeating_if_done(&dated, 5000).unwrap(), "during the wait");
        let late = s.create_repeating_task(&TaskInput { ends_at: Some(5000), ..input(&ws, AGAIN) }, None, 0).unwrap().id;
        nothing(&s, &late, 600, "x", 4999);
        assert_eq!(task_now(&s, &late).state_reason.as_deref(), Some("Its end date has passed"));
    }

    #[test]
    fn nothing_to_do_starts_the_count_of_failures_again() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, AGAIN), None, 0).unwrap().id;
        for i in 0..2 {
            run(&s, &id, RunState::Failed, i);
        }
        nothing(&s, &id, 5, "x", 10);
        for i in 0..2 {
            run(&s, &id, RunState::Failed, 20 + i);
        }
        assert_eq!(task_now(&s, &id).state, TaskState::Active);
        run(&s, &id, RunState::Failed, 30);
        assert_eq!(task_now(&s, &id).state, TaskState::Paused);
    }

    #[test]
    fn several_with_nothing_to_do_are_one_line_until_another_comes_between() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, AGAIN), None, 0).unwrap().id;
        let lines = |s: &WorkspaceStore| -> Vec<(RunState, u32, i64)> {
            s.repeating_runs(&id).unwrap().iter().map(|r| (r.state, r.times, r.first_started_at)).collect()
        };
        use RunState::*;
        run(&s, &id, Good, 10);
        nothing(&s, &id, 5, "first", 20);
        nothing(&s, &id, 5, "second", 30);
        let newest = nothing(&s, &id, 5, "third", 40);
        assert_eq!(lines(&s), [(NothingToDo, 3, 20), (Good, 1, 10)]);
        assert_eq!((newest.times, newest.first_started_at, newest.started_at), (3, 20, 40));
        let shown = s.repeating_last_run(&id).unwrap().unwrap();
        assert_eq!((shown.id, shown.reason.as_deref()), (newest.id, Some("third")));
        assert_eq!(serde_json::to_value(&shown).unwrap()["state"], "nothingToDo");
        // A skipped time is a line of its own.
        let due = task_now(&s, &id).next_at.unwrap();
        assert!(s.skip_repeating_run(&id, due, "closed", due).unwrap());
        nothing(&s, &id, 5, "x", 50);
        assert_eq!(lines(&s)[..3], [(NothingToDo, 1, 50), (Skipped, 1, due), (NothingToDo, 3, 20)]);
        run(&s, &id, Stopped, 60);
        nothing(&s, &id, 5, "x", 70);
        assert_eq!(lines(&s)[0], (NothingToDo, 1, 70));
    }

    #[test]
    fn a_late_wait_corrects_a_failed_run_and_only_ever_moves_the_next_one_back() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, AGAIN), None, 0).unwrap().id;
        nothing(&s, &id, 5, "x", 1);
        let failed = run(&s, &id, RunState::Failed, 10);
        assert_eq!(task_now(&s, &id).runs_started, 1);
        let late = s.correct_repeating_run(failed.id, Report::Wait { seconds: 600 }, "nothing\nthere", 100).unwrap().unwrap();
        assert_eq!((late.state, late.reason.as_deref(), late.times), (RunState::NothingToDo, Some("nothing"), 1));
        assert_eq!(s.repeating_runs(&id).unwrap().len(), 2, "a line of its own");
        let task = task_now(&s, &id);
        assert_eq!((task.runs_started, task.next_at), (0, Some(11 + 601_000)), "from when it was said, in whole seconds");
        assert_eq!(s.take_repeating_notices(PROFILE).unwrap(), [], "withdrawn");
        assert_eq!(failures(&s.conn.lock().unwrap(), &id).unwrap(), 0);
        assert_eq!(nothing(&s, &id, 5, "x", 20).times, 2, "a later one joins it");

        let wait = Report::Wait { seconds: 600 };
        // Shorter than the pause.
        let failed = run(&s, &id, RunState::Failed, 30);
        s.correct_repeating_run(failed.id, Report::Wait { seconds: 5 }, "x", 100).unwrap().unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(31 + 2 * MINUTE));
        // Said long after the Run failed, with no Run since; an edit keeps it.
        let failed = run(&s, &id, RunState::Failed, 35);
        s.correct_repeating_run(failed.id, wait, "x", 36 + 20 * MINUTE).unwrap().unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(36 + 30 * MINUTE));
        s.update_repeating_task(&id, &input(&ws, Schedule::BackToBack { pause_minutes: 1, hours: None }), None, 21 * MINUTE).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(36 + 30 * MINUTE));
        s.update_repeating_task(&id, &input(&ws, AGAIN), None, 21 * MINUTE).unwrap();
        // A newer Run has started, and has ended.
        let failed = run(&s, &id, RunState::Failed, 40);
        run(&s, &id, RunState::Good, 50);
        s.correct_repeating_run(failed.id, wait, "x", 100).unwrap().unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(51 + 2 * MINUTE));
        // Resumed since: the user asked for a Run without waiting, also after an edit.
        let failed = run(&s, &id, RunState::Failed, 52);
        s.pause_repeating_task(&id, None).unwrap();
        s.resume_repeating_task(&id, 55).unwrap();
        s.correct_repeating_run(failed.id, wait, "x", 57).unwrap().unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(55));
        s.update_repeating_task(&id, &input(&ws, Schedule::BackToBack { pause_minutes: 0, hours: None }), None, 58).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(58));
        s.update_repeating_task(&id, &input(&ws, AGAIN), None, 58).unwrap();
        // Paused stays paused.
        let failed = run(&s, &id, RunState::Failed, 60);
        s.pause_repeating_task(&id, None).unwrap();
        s.correct_repeating_run(failed.id, wait, "x", 100).unwrap().unwrap();
        let task = task_now(&s, &id);
        assert_eq!((task.state, task.next_at), (TaskState::Paused, None));
    }

    #[test]
    fn an_edit_keeps_the_wait_and_run_now_and_resume_do_not() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, AGAIN), None, 0).unwrap().id;
        let pause = |pause_minutes| input(&ws, Schedule::BackToBack { pause_minutes, hours: None });
        nothing(&s, &id, 600, "x", 1000);
        s.update_repeating_task(&id, &pause(5), None, 2000).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(1001 + 600_000));
        s.update_repeating_task(&id, &pause(30), None, 2000).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(1001 + 30 * MINUTE));
        s.update_repeating_task(&id, &pause(0), None, 2000).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(1001 + 600_000));
        s.pause_repeating_task(&id, None).unwrap();
        s.resume_repeating_task(&id, 3000).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(3000));
        s.update_repeating_task(&id, &pause(1), None, 3500).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(1001 + MINUTE), "an edit does not bring the wait back");
        nothing(&s, &id, 600, "x", 4000);
        let task = task_now(&s, &id);
        assert!(s.claim_repeating_run(&task, None, "p", 1, 5000).unwrap().is_some(), "Run now");
    }

    #[test]
    fn run_now_keeps_to_the_limits() {
        let (s, ws) = store();
        let task = s.create_repeating_task(&TaskInput { max_runs: Some(1), ..input(&ws, EVERY_10) }, None, 0).unwrap();
        let going_on = s.claim_repeating_run(&task, None, "p", 1, 1).unwrap().unwrap();
        s.pause_repeating_task(&task.id, None).unwrap();
        s.end_repeating_run(going_on.id, RunState::Good, None, None, 2).unwrap();
        let refused = s.claim_repeating_run(&task, None, "p", 1, 3).unwrap_err();
        assert!(refused.to_string().contains("Edit the task first"), "{refused}");
    }

    #[test]
    fn a_pause_says_which_agent_did_it_and_is_not_the_task_s_own() {
        let (s, ws) = store();
        let task = s.create_repeating_task(&input(&ws, EVERY_10), Some("Claude 2"), 0).unwrap();
        run(&s, &task.id, RunState::Failed, 10);
        let failed = s.repeating_runs(&task.id).unwrap().remove(0);
        s.pause_repeating_task(&task.id, Some("Codex 1")).unwrap();
        // Paused already: the first reason stays.
        s.pause_repeating_task(&task.id, None).unwrap();
        let now = s.repeating_task(&task.id).unwrap().unwrap();
        assert_eq!((now.state, now.state_reason.as_deref()), (TaskState::Paused, Some("Paused by Codex 1")));
        assert_eq!((now.created_by.as_deref(), now.changed_by), (Some("Claude 2"), None));
        // The Run was good after all: nothing is left to tell.
        s.correct_repeating_run(failed.id, Report::Done, "done", 100).unwrap().unwrap();
        assert_eq!(s.take_repeating_notices(PROFILE).unwrap().len(), 0);

        s.resume_repeating_task(&task.id, 200).unwrap();
        s.update_repeating_task(&task.id, &input(&ws, AGAIN), Some("Codex 1"), 300).unwrap();
        assert_eq!(s.repeating_task(&task.id).unwrap().unwrap().changed_by.as_deref(), Some("Codex 1"));
        s.update_repeating_task(&task.id, &input(&ws, AGAIN), None, 400).unwrap();
        let now = s.repeating_task(&task.id).unwrap().unwrap();
        assert_eq!((now.created_by.as_deref(), now.changed_by), (Some("Claude 2"), None), "the user's own edit");
    }

    #[test]
    fn it_ends_at_its_limits_and_when_nothing_is_left() {
        let (s, ws) = store();
        let two = s.create_repeating_task(&TaskInput { max_runs: Some(2), ..input(&ws, EVERY_10) }, None, 0).unwrap().id;
        run(&s, &two, RunState::Good, 10);
        assert_eq!(s.repeating_task(&two).unwrap().unwrap().state, TaskState::Active);
        run(&s, &two, RunState::Good, 20);
        assert_eq!(s.repeating_task(&two).unwrap().unwrap().state_reason.as_deref(), Some("All 2 runs are done"));
        assert!(s.resume_repeating_task(&two, 30).is_err(), "its limit first");

        let dated = s.create_repeating_task(&TaskInput { ends_at: Some(100), ..input(&ws, EVERY_10) }, None, 0).unwrap();
        assert!(!s.end_repeating_if_done(&dated.id, 99).unwrap());
        let going = s.claim_repeating_run(&dated, Some(0), "p", 1, 99).unwrap().unwrap();
        assert!(!s.end_repeating_if_done(&dated.id, 100).unwrap(), "the Run may finish");
        s.end_repeating_run(going.id, RunState::Good, None, None, 120).unwrap();
        assert_eq!(s.repeating_task(&dated.id).unwrap().unwrap().state, TaskState::Ended);

        let list = s.create_repeating_task(&input(&ws, AGAIN), None, 0).unwrap();
        let last = s.claim_repeating_run(&list, Some(0), "p", 1, 1).unwrap().unwrap();
        assert!(s.repeating_run_reported(last.id, Report::Last, "all done").unwrap());
        s.end_repeating_run(last.id, RunState::Good, None, Some("the screen"), 2).unwrap();
        let task = s.repeating_task(&list.id).unwrap().unwrap();
        assert_eq!((task.state, task.next_at), (TaskState::Ended, None));
        assert_eq!(s.repeating_runs(&list.id).unwrap()[0].final_text.as_deref(), Some("all done"));
    }

    #[test]
    fn one_skipped_line_per_reason_until_a_run_comes_between() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, EVERY_10), None, 0).unwrap().id;
        let next = |s: &WorkspaceStore| s.repeating_task(&id).unwrap().unwrap().next_at.unwrap();
        assert!(s.skip_repeating_run(&id, 0, "closed", 5).unwrap());
        assert_eq!(next(&s), 10 * MINUTE);
        assert!(!s.skip_repeating_run(&id, 0, "closed", 5).unwrap(), "not due then any more");
        assert!(!s.skip_repeating_run(&id, next(&s), "closed", next(&s)).unwrap());
        assert!(s.skip_repeating_run(&id, next(&s), "folder", next(&s)).unwrap());
        assert_eq!(s.repeating_runs(&id).unwrap().len(), 2);
        run(&s, &id, RunState::Good, 10);
        assert!(s.skip_repeating_run(&id, next(&s), "closed", next(&s)).unwrap());
        assert_eq!(s.repeating_task(&id).unwrap().unwrap().runs_started, 1);
        // One that was claimed first counts the same.
        let task = s.repeating_task(&id).unwrap().unwrap();
        let run = s.claim_repeating_run(&task, None, "p", 1, 50).unwrap().unwrap();
        s.unclaim_repeating_run(run.id, "closed", 60).unwrap();
        assert_eq!(s.repeating_runs(&id).unwrap().len(), 4);
        assert_eq!(s.repeating_task(&id).unwrap().unwrap().runs_started, 1);
    }

    #[test]
    fn keeps_the_last_runs_and_a_limited_text_and_goes_with_its_workspace() {
        let (s, ws) = store();
        let id = s.create_repeating_task(&input(&ws, EVERY_10), None, 0).unwrap().id;
        for i in 0..RUNS_KEPT + 5 {
            run(&s, &id, RunState::Good, i);
        }
        assert_eq!(s.repeating_runs(&id).unwrap().len() as i64, RUNS_KEPT);
        let long = format!("start{}end", "é".repeat(TEXT_MAX));
        let kept = kept_text(&long).unwrap();
        assert!(kept.chars().count() == TEXT_MAX && kept.ends_with("end") && !kept.starts_with("start"));
        assert_eq!(kept_text("  \n"), None);
        assert_eq!(s.repeating_tasks(Some(PROFILE)).unwrap().len(), 1);
        assert_eq!(s.repeating_tasks(Some("other")).unwrap().len(), 0);
        s.delete(&ws).unwrap();
        assert_eq!(s.repeating_tasks(None).unwrap().len(), 0);
        let left: i64 = s.conn.lock().unwrap().query_row("SELECT COUNT(*) FROM repeating_task_runs", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn an_edit_counts_from_the_last_run() {
        let (s, ws) = store();
        let task = s.create_repeating_task(&input(&ws, EVERY_10), None, 0).unwrap();
        s.claim_repeating_run(&task, Some(0), "p", 1, 100).unwrap().unwrap();
        let next = || s.repeating_task(&task.id).unwrap().unwrap().next_at;
        s.update_repeating_task(&task.id, &TaskInput { name: "Other".into(), ..input(&ws, EVERY_10) }, None, 200).unwrap();
        assert_eq!(next(), Some(100 + 10 * MINUTE), "the same schedule");
        s.update_repeating_task(&task.id, &input(&ws, Schedule::Interval { minutes: 30, hours: None }), None, 200).unwrap();
        assert_eq!(next(), Some(100 + 30 * MINUTE));
        s.update_repeating_task(&task.id, &input(&ws, AGAIN), None, 200).unwrap();
        assert_eq!(next(), None, "the Run going on sets it at its end");
        s.pause_repeating_task(&task.id, None).unwrap();
        s.update_repeating_task(&task.id, &input(&ws, EVERY_10), None, 300).unwrap();
        assert_eq!(next(), None, "paused stays paused");
    }

    #[test]
    fn refuses_what_makes_no_sense() {
        let ok = input("w", EVERY_10);
        assert!(ok.check(10).is_ok());
        for bad in [
            TaskInput { ends_at: Some(10), ..ok.clone() },
            TaskInput { max_runs: Some(0), ..ok.clone() },
            TaskInput { time_limit_minutes: Some(0), ..ok.clone() },
            TaskInput { input: " ".into(), ..ok.clone() },
            TaskInput { name: "two\nlines".into(), ..ok.clone() },
            TaskInput { schedule: Schedule::Interval { minutes: 0, hours: None }, ..ok.clone() },
        ] {
            assert!(bad.check(10).is_err(), "{bad:?}");
        }
    }

    fn at(text: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(text).unwrap().timestamp_millis()
    }

    /// Weekdays from `from` to `to`, UTC.
    fn hours(from: &str, to: &str) -> Option<WorkingHours> {
        Some(WorkingHours { days: vec![1, 2, 3, 4, 5], from: from.into(), to: to.into(), time_zone: "UTC".into() })
    }

    #[test]
    fn no_path_gives_a_due_time_outside_the_working_hours() {
        let (s, ws) = store();
        // A Monday.
        let (noon, late, night) = (at("2027-01-11T12:00:00Z"), at("2027-01-11T17:50:00Z"), at("2027-01-11T20:00:00Z"));
        let tuesday = Some(at("2027-01-12T09:00:00Z"));
        let every = |hours| input(&ws, Schedule::Interval { minutes: 30, hours });
        let again = |hours| input(&ws, Schedule::BackToBack { pause_minutes: 5, hours });
        let office = || hours("09:00", "18:00");

        // Made outside them, and Run now there.
        let id = s.create_repeating_task(&every(office()), None, night).unwrap().id;
        assert_eq!(task_now(&s, &id).next_at, tuesday);
        run(&s, &id, RunState::Good, night);
        assert_eq!(task_now(&s, &id).next_at, tuesday);
        run(&s, &id, RunState::Good, tuesday.unwrap() - 10 * MINUTE);
        assert_eq!(task_now(&s, &id).next_at, tuesday, "they still begin with a Run");
        run(&s, &id, RunState::Good, night);
        s.pause_repeating_task(&id, None).unwrap();
        s.resume_repeating_task(&id, night).unwrap();
        assert_eq!(task_now(&s, &id).next_at, tuesday);
        // Other hours, and none, count at once.
        s.update_repeating_task(&id, &every(hours("09:00", "22:00")), None, night + 45 * MINUTE).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(night + 45 * MINUTE), "now is inside");
        s.update_repeating_task(&id, &every(hours("21:30", "06:00")), None, night + 45 * MINUTE).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(at("2027-01-11T21:30:00Z")));
        s.update_repeating_task(&id, &every(office()), None, night + 45 * MINUTE).unwrap();
        assert_eq!(task_now(&s, &id).next_at, tuesday);
        s.update_repeating_task(&id, &every(None), None, night + 45 * MINUTE).unwrap();
        assert_eq!(task_now(&s, &id).next_at, Some(night + 45 * MINUTE));

        // Back-to-back: a Run's end, its Agent's wait, an edit, a skip.
        let id = s.create_repeating_task(&again(office()), None, noon).unwrap().id;
        assert_eq!(task_now(&s, &id).next_at, Some(noon));
        nothing(&s, &id, 7 * 3600, "x", noon);
        assert_eq!(task_now(&s, &id).next_at, tuesday, "the wait ends at 19:00");
        s.update_repeating_task(&id, &again(hours("09:00", "18:30")), None, night).unwrap();
        assert_eq!(task_now(&s, &id).next_at, tuesday);
        run(&s, &id, RunState::Good, late);
        assert_eq!(task_now(&s, &id).next_at, Some(late + 1 + 5 * MINUTE));
        run(&s, &id, RunState::Good, late + 36 * MINUTE);
        assert_eq!(task_now(&s, &id).next_at, tuesday);
        let evening = at("2027-01-12T18:28:00Z");
        assert!(s.skip_repeating_run(&id, tuesday.unwrap(), "why", evening).unwrap());
        assert_eq!(task_now(&s, &id).next_at, Some(at("2027-01-13T09:00:00Z")));
    }

    #[test]
    fn the_limits_still_end_a_task_with_working_hours() {
        let (s, ws) = store();
        let (noon, night) = (at("2027-01-11T12:00:00Z"), at("2027-01-11T20:00:00Z"));
        let schedule = Schedule::Interval { minutes: 30, hours: hours("09:00", "18:00") };
        let once = TaskInput { max_runs: Some(1), ..input(&ws, schedule.clone()) };
        let id = s.create_repeating_task(&once, None, noon).unwrap().id;
        run(&s, &id, RunState::Good, noon);
        assert_eq!(task_now(&s, &id).state, TaskState::Ended);
        let dated = TaskInput { ends_at: Some(night), ..input(&ws, schedule) };
        let id = s.create_repeating_task(&dated, None, noon).unwrap().id;
        assert!(!s.end_repeating_if_done(&id, night - 1).unwrap());
        assert!(s.end_repeating_if_done(&id, night).unwrap(), "also outside them");
    }
}
