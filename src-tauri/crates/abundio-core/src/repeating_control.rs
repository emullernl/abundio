//! **Repeating tasks** through **Agent control** (ABUNDIO-69): an Agent, or a
//! user at a prompt, makes and manages them with `abundio task`. It finds the
//! task that is meant, fills in what the caller left out and words the
//! answer; the checks and the work are the overview's own
//! (`repeating_runs.rs`). While a **Run** goes on, its Agent and the helpers
//! it started may change or pause only that Run's task (ADR-0105).

use crossbeam_channel::Receiver;
use serde_json::{json, Value};

use crate::control_host::{container_reach, open_scope, profile_rows, refusal_within, HostLive};
use crate::control_local::{load_scope, pane_label, resolve_target, workspace_panes, CtlError, Live, Pane};
use crate::control_protocol::{
    error_answer, is_mutating, parse_args, split_workspace, workspace_in_profile, Answer, Caller, Parsed, Request, Scope,
    Target, TaskEdit, TaskRunner, TaskSchedule,
};
use crate::control_signals::runs_agent;
use crate::control_spawn::{self as spawn, err, find_pane};
use crate::error::AbundioError;
use crate::host_api::Host;
use crate::repeating_runs::{self as runs, Action, Listed};
use crate::repeating_schedule::{clock_text, machine_time_zone, moment_in, Schedule, WorkingHours};
use crate::repeating_store::{Run, RunState, Task, TaskInput};
use crate::status_machine::Mode;

/// Where a Host keeps the time zone of the app that connected last.
const CLIENT_ZONE_KEY: &str = "client_time_zone";

pub fn handles(request: &Request) -> bool {
    matches!(
        request,
        Request::TaskList { .. }
            | Request::TaskShow { .. }
            | Request::TaskCreate { .. }
            | Request::TaskUpdate { .. }
            | Request::TaskAct { .. }
    )
}

fn is_zone(zone: &str) -> bool {
    zone.parse::<chrono_tz::Tz>().is_ok()
}

/// An app says which time zone its computer is in: that of the user, also
/// once it is gone. One that is none is ignored.
pub fn note_client_time_zone(host: &Host<'_>, zone: &str) {
    if !is_zone(zone) || host.workspaces.get_setting(CLIENT_ZONE_KEY).is_ok_and(|z| z.as_deref() == Some(zone)) {
        return;
    }
    if let Err(e) = host.workspaces.set_setting(CLIENT_ZONE_KEY, zone) {
        log::warn!("[repeating] the time zone is not kept: {e}");
    }
}

/// The user's own time zone. The desktop app runs on their computer; a Host
/// goes by the last app that connected. `None`: nobody knows it.
fn user_zone(host: &Host<'_>) -> Option<String> {
    let told = if host.clients.ptys_outlive_clients() {
        host.workspaces.get_setting(CLIENT_ZONE_KEY).ok().flatten().filter(|z| is_zone(z))
    } else {
        None
    };
    told.or_else(machine_time_zone)
}

/// The time zone to show moments in, which the answer names.
fn shown_zone(host: &Host<'_>) -> String {
    user_zone(host).unwrap_or_else(|| "UTC".into())
}

// ── Which task, and where ──

fn internal(e: AbundioError) -> Answer {
    error_answer(500, "internal", &e.to_string())
}

/// The Workspace a call is about, and the call with the task it names found:
/// `task` is its id from here on. No Workspace is opened for it, and none
/// needs its folder: `create` sees to both itself.
pub fn scope(
    host: &Host<'_>,
    caller: &Caller,
    workspace: Option<&str>,
    request: Request,
) -> Result<(Request, Scope), Answer> {
    let named = workspace.map(|name| workspace_in_profile(host.workspaces, caller, name)).transpose()?;
    let reach = container_reach(host, caller);
    if let Some(refused) = named.as_ref().and_then(|w| refusal_within(reach.as_deref(), &w.id)) {
        return Err(refused);
    }
    let kind = host.workspaces.kind_of(&caller.workspace_id).map_err(internal)?;
    // The Orchestrator has no tasks of its own: it means the whole Profile.
    let everywhere = named.is_none() && kind.as_deref() == Some("orchestrator");
    let home = named.map_or_else(|| caller.workspace_id.clone(), |w| w.id);
    let at = |workspace_id: String| Scope { workspace_id, ..Scope::home(caller) };
    let find = |task: &str| find_task(host, caller, reach.as_deref(), (!everywhere).then_some(home.as_str()), task);
    Ok(match request {
        Request::TaskList { all } => (Request::TaskList { all: all || everywhere }, at(home)),
        Request::TaskCreate { .. } if everywhere => {
            return Err(error_answer(
                400,
                "usage",
                "the Orchestrator has no Workspace of its own for a task: say which with --workspace <name> \
                 (see `abundio workspace list`)",
            ))
        }
        Request::TaskShow { task, runs } => {
            let t = find(&task)?;
            (Request::TaskShow { task: t.id, runs }, at(t.input.workspace_id))
        }
        Request::TaskUpdate { task, edit } => {
            let t = find(&task)?;
            (Request::TaskUpdate { task: t.id, edit }, at(t.input.workspace_id))
        }
        Request::TaskAct { task, action } => {
            let t = find(&task)?;
            (Request::TaskAct { task: t.id, action }, at(t.input.workspace_id))
        }
        other => (other, at(home)),
    })
}

/// The task with the id `wanted` in the caller's Profile, or the one with
/// that name in the Workspace `within` (`None`: in all the caller reaches).
fn find_task(
    host: &Host<'_>,
    caller: &Caller,
    reach: Option<&[String]>,
    within: Option<&str>,
    wanted: &str,
) -> Result<Task, Answer> {
    let (profile, rows) = profile_rows(host, caller)?;
    let tasks = host.workspaces.repeating_tasks(Some(&profile)).map_err(internal)?;
    if let Some(task) = tasks.iter().find(|t| t.id.eq_ignore_ascii_case(wanted)) {
        // Another Workspace than a container pane reaches: refused by the caller.
        return Ok(task.clone());
    }
    let name = wanted.to_lowercase();
    let mut hits = tasks.into_iter().filter(|t| {
        let ws = t.input.workspace_id.as_str();
        t.input.name.to_lowercase() == name
            && within.is_none_or(|w| w == ws)
            && reach.is_none_or(|r| r.iter().any(|w| w == ws))
    });
    let place = |id: &str| rows.iter().find(|r| r.id == id).map_or("", |r| r.name.as_str()).to_string();
    match (hits.next(), hits.next()) {
        (Some(one), None) => Ok(one),
        (Some(one), Some(two)) => {
            let all: Vec<String> = [one, two]
                .into_iter()
                .chain(hits)
                .map(|t| format!("{} (in {})", t.id, place(&t.input.workspace_id)))
                .collect();
            let message = format!("{} repeating tasks are called {wanted:?}; give the id of one: {}", all.len(), all.join(", "));
            Err(error_answer(409, "ambiguous_task", &message))
        }
        (None, _) => {
            let place = within.map_or("your Profile".to_string(), |w| format!("the Workspace {:?}", place(w)));
            let hint = if within.is_some() { "abundio task list --all" } else { "abundio task list" };
            let message = format!("no repeating task has the id or name {wanted:?} in {place}; run `{hint}`");
            Err(error_answer(409, "not_found", &message))
        }
    }
}

// ── While a Run goes on ──

/// The Run the caller works for: the one going on in its own pane, else the
/// one that its pane was started for, by its Agent or by a helper of it.
fn run_of(host: &Host<'_>, caller: &Caller) -> Result<Option<Run>, AbundioError> {
    Ok(run_among(host, caller, &host.workspaces.running_repeating_runs()?))
}

fn run_among(host: &Host<'_>, caller: &Caller, going_on: &[Run]) -> Option<Run> {
    let own = going_on.iter().find(|r| r.pane_id.as_deref() == Some(caller.pane_id.as_str())).cloned();
    own.or_else(|| host.repeating.helped_run(&caller.pane_id, going_on))
}

/// `caller` is about to start something in the new pane `pane`: during a Run
/// it is a helper of that Run.
pub fn note_started(host: &Host<'_>, caller: &Caller, pane: &str) -> Result<(), AbundioError> {
    let going_on = host.workspaces.running_repeating_runs()?;
    if let Some(run) = run_among(host, caller, &going_on) {
        host.repeating.note_helper(pane, run.id, &going_on);
    }
    Ok(())
}

/// Unattended work must not multiply itself.
fn check_run(host: &Host<'_>, caller: &Caller, request: &Request) -> Result<(), CtlError> {
    if !is_mutating(request) {
        return Ok(());
    }
    let Some(run) = run_of(host, caller)? else { return Ok(()) };
    match request {
        Request::TaskUpdate { task, .. } | Request::TaskAct { task, action: Action::Pause } if *task == run.task_id => Ok(()),
        _ => Err(err(
            "in_run",
            format!(
                "you are working on a run of a repeating task ({}), so you can only list and show tasks, and update or \
                 pause that one. Anything else is for the user to ask outside a run",
                run.task_id
            ),
        )),
    }
}

/// Why a call to a Host must not be sent there (ADR-0065); `None`: send it.
pub fn refuse_forward(host: &Host<'_>, caller: &Caller, argv: &[String], retry: bool) -> Option<Answer> {
    let (_, rest) = split_workspace(argv).ok()?;
    let Ok(Parsed::Request(request)) = parse_args(&rest) else { return None };
    if !handles(&request) || !is_mutating(&request) {
        return None;
    }
    if retry {
        return Some(error_answer(
            409,
            "connection_lost",
            "the connection dropped during this call, so it may already have happened; check before running it again",
        ));
    }
    // No task here has the name or id of one there.
    let request = match request {
        Request::TaskUpdate { edit, .. } => Request::TaskUpdate { task: String::new(), edit },
        Request::TaskAct { action, .. } => Request::TaskAct { task: String::new(), action },
        other => other,
    };
    check_run(host, caller, &request).err().map(|e| error_answer(409, e.code, &e.message))
}

// ── Carrying it out ──

/// A refusal of the shared functions, for an Agent.
fn refused(e: AbundioError) -> CtlError {
    match e {
        AbundioError::InvalidOperation(why) => err("refused", why),
        AbundioError::NotFound(what) => err("not_found", what),
        other => other.into(),
    }
}

/// Who a change is said to be by: the Agent, as it is named now. `None`: the
/// user, at a prompt.
fn actor(host: &Host<'_>, caller: &Caller) -> Result<Option<String>, CtlError> {
    if caller.is_outside() {
        return Ok(caller.label.clone().filter(|_| !caller.plain_shell));
    }
    if !runs_agent(host, caller) {
        return Ok(None);
    }
    Ok(Some(load_scope(&HostLive { host }, caller, &caller.workspace_id)?.caller_name))
}

pub fn run(
    host: &Host<'_>,
    caller: &Caller,
    scope: &Scope,
    request: &Request,
    cancel: &Receiver<Value>,
) -> Result<Value, CtlError> {
    check_run(host, caller, request)?;
    let by = actor(host, caller)?;
    let by = by.as_deref();
    let ws = scope.workspace_id.as_str();
    match request {
        Request::TaskList { all } => list(host, caller, (!all).then_some(ws)),
        Request::TaskShow { task, runs } => {
            let task = the_task(host, task)?;
            let zone = shown_zone(host);
            let history = runs::runs(host, ws, &task.id).map_err(refused)?;
            let zone_of_runs = task.input.schedule.time_zone().unwrap_or(&zone).to_string();
            let history: Vec<Value> = history.iter().take(*runs).map(|r| run_json(r, &zone_of_runs, true)).collect();
            Ok(json!({ "task": task_json(host, task, &zone, true)?, "runs": history }))
        }
        Request::TaskCreate { edit } => create(host, caller, scope, edit, by, cancel),
        Request::TaskUpdate { task, edit } => {
            let before = the_task(host, task)?;
            let zone = zone_for(host, edit, Some(&before.input.schedule));
            let mut input = before.input.clone();
            apply(host, ws, edit, &mut input, zone.as_deref())?;
            runs::update(host, ws, task, input.clone(), by).map_err(refused)?;
            let mut v = changed(host, caller, task, &input, edit, zone.as_deref())?;
            if before.input.schedule.hours().is_some() && matches!(input.schedule, Schedule::Times { .. }) {
                v["note"] = json!("working hours dropped: set times have none");
            }
            Ok(v)
        }
        Request::TaskAct { task, action } => {
            let before = runs::listed(host, the_task(host, task)?).map_err(refused)?;
            runs::act(host, ws, task, *action, by).map_err(refused)?;
            let goes_on = before.last_run.is_some_and(|r| r.state == RunState::Running);
            if *action == Action::Delete {
                let mut v = json!({ "deleted": true, "id": before.task.id, "name": before.task.input.name });
                if goes_on {
                    v["note"] = json!("the run that is going on continues as an ordinary Agent");
                }
                return Ok(v);
            }
            let mut v = json!({ "task": task_json(host, the_task(host, task)?, &shown_zone(host), false)? });
            if *action == Action::Pause && goes_on {
                v["note"] = json!("the run that is going on finishes first");
            }
            Ok(v)
        }
        _ => Ok(Value::Null),
    }
}

fn the_task(host: &Host<'_>, id: &str) -> Result<Task, CtlError> {
    host.workspaces.repeating_task(id)?.ok_or_else(|| err("not_found", "that repeating task is gone"))
}

fn list(host: &Host<'_>, caller: &Caller, within: Option<&str>) -> Result<Value, CtlError> {
    let profile = host.workspaces.profile_of(&caller.workspace_id)?.unwrap_or_default();
    let reach = container_reach(host, caller);
    let zone = shown_zone(host);
    let mut tasks = Vec::new();
    for task in host.workspaces.repeating_tasks(Some(&profile))? {
        let ws = &task.input.workspace_id;
        if within.is_none_or(|w| w == ws) && reach.as_ref().is_none_or(|r| r.contains(ws)) {
            tasks.push(task_json(host, task, &zone, false)?);
        }
    }
    Ok(json!({ "tasks": tasks }))
}

fn create(
    host: &Host<'_>,
    caller: &Caller,
    scope: &Scope,
    edit: &TaskEdit,
    by: Option<&str>,
    cancel: &Receiver<Value>,
) -> Result<Value, CtlError> {
    let ws = scope.workspace_id.as_str();
    let root = host.workspaces.root_folder(ws)?.unwrap_or_default();
    if !std::path::Path::new(&root).is_dir() {
        return Err(err("folder_missing", format!("that Workspace has lost its folder ({root})")));
    }
    let zone = zone_for(host, edit, None);
    let agent_id = match &edit.runner {
        // `apply` fills it in.
        Some(_) => String::new(),
        None => own_kind(host, caller).ok_or_else(|| {
            err("usage", "say which Agent does it: --kind <agent> for a new one each run, or --agent <handle|pane> for one that is there")
        })?,
    };
    let text = edit.text.clone().unwrap_or_default();
    let mut input = TaskInput {
        workspace_id: ws.to_string(),
        name: crate::control_work::task_tab_name(&text),
        input: String::new(),
        prompt: String::new(),
        agent_id,
        target_pane_id: None,
        // Always replaced: the command line has one.
        schedule: Schedule::BackToBack { pause_minutes: 0, hours: None },
        max_runs: None,
        ends_at: None,
        time_limit_minutes: None,
    };
    apply(host, ws, edit, &mut input, zone.as_deref())?;
    // All of it is checked before the Workspace is opened for it.
    let input = runs::checked(host, ws, input).map_err(refused)?;
    if !crate::control_work::in_use(host, ws) {
        let profile = host.workspaces.profile_of(ws)?.unwrap_or_default();
        open_scope(host, &profile, caller, scope, cancel)?;
    }
    let task = runs::create(host, ws, input.clone(), by).map_err(refused)?;
    changed(host, caller, &task.id, &input, edit, zone.as_deref())
}

/// The kind of Agent that runs in the caller's own pane.
fn own_kind(host: &Host<'_>, caller: &Caller) -> Option<String> {
    let pane = find_pane(host, &caller.workspace_id, &caller.pane_id)?;
    runs_agent(host, caller).then(|| kind_in(host, &pane))?
}

fn kind_in(host: &Host<'_>, pane: &Pane) -> Option<String> {
    let live = HostLive { host };
    let mode = pane.pty_id().filter(|p| live.is_live(p)).and_then(|p| live.view(p)).map(|v| v.mode);
    if mode.is_some_and(|m| m != Mode::Agent) {
        return None;
    }
    // The layout learns of another Agent a moment later.
    live.facts(pane.id()).detected_agent_id.filter(|a| !a.is_empty()).or_else(|| pane.str("agentId").map(str::to_string))
}

/// The time zone `edit`'s clock times are in: the one given, else that of
/// the set times or working hours it changes or keeps, else the user's.
fn zone_for(host: &Host<'_>, edit: &TaskEdit, now: Option<&Schedule>) -> Option<String> {
    let own = || {
        let now = now?;
        let set_times = matches!(now, Schedule::Times { .. });
        let gone = match &edit.schedule {
            Some(TaskSchedule::Every { .. } | TaskSchedule::BackToBack { .. }) if set_times => true,
            Some(TaskSchedule::Times { .. }) if !set_times => true,
            _ => edit.hours == Some(None) && !set_times,
        };
        now.time_zone().filter(|_| !gone).map(str::to_string)
    };
    edit.time_zone.clone().or_else(own).or_else(|| user_zone(host))
}

/// Change `input` as `edit` says; what that does not mention stays.
fn apply(host: &Host<'_>, ws: &str, edit: &TaskEdit, input: &mut TaskInput, zone: Option<&str>) -> Result<(), CtlError> {
    let given_hours = matches!(edit.hours, Some(Some(_)));
    let clock =
        matches!(edit.schedule, Some(TaskSchedule::Times { .. })) || matches!(edit.ends, Some(Some(_))) || given_hours;
    if zone.is_none() && clock {
        return Err(err("usage", "the user's time zone is not known here: add --time-zone, such as --time-zone Europe/Amsterdam"));
    }
    let zone = zone.unwrap_or("UTC");
    if !is_zone(zone) {
        return Err(err("refused", format!("{zone:?} is not a time zone; use a name such as Europe/Amsterdam")));
    }
    if let Some(text) = &edit.text {
        // The Task template is the app's, and not applied, as for `agent start`.
        input.input = text.clone();
        input.prompt = text.clone();
    }
    if let Some(name) = &edit.name {
        input.name = name.clone();
    }
    match (&edit.schedule, &mut input.schedule) {
        (Some(TaskSchedule::Every { minutes }), now) => {
            *now = Schedule::Interval { minutes: *minutes, hours: now.hours().cloned() }
        }
        (Some(TaskSchedule::BackToBack { pause_minutes }), now) => {
            *now = Schedule::BackToBack { pause_minutes: *pause_minutes, hours: now.hours().cloned() }
        }
        (Some(TaskSchedule::Times { time, days }), Schedule::Times { time: t, days: d, time_zone }) => {
            if let Some(time) = time {
                *t = time.clone();
            }
            if let Some(days) = days {
                *d = days.clone();
            }
            *time_zone = zone.to_string();
        }
        (Some(TaskSchedule::Times { time: Some(time), days }), now) => {
            *now = Schedule::Times {
                time: time.clone(),
                days: days.clone().unwrap_or_else(|| (0..7).collect()),
                time_zone: zone.to_string(),
            }
        }
        (Some(TaskSchedule::Times { time: None, .. }), _) => {
            return Err(err("refused", "this task has no set times yet, so give --at HH:MM with --days"))
        }
        (None, Schedule::Times { time_zone, .. }) => {
            if let Some(zone) = &edit.time_zone {
                *time_zone = zone.clone();
            }
        }
        (None, Schedule::Interval { hours: Some(hours), .. } | Schedule::BackToBack { hours: Some(hours), .. })
            if edit.hours != Some(None) =>
        {
            // With an end, it is the end's: that says nothing of the hours.
            if let Some(zone) = edit.time_zone.as_ref().filter(|_| !matches!(edit.ends, Some(Some(_)))) {
                hours.time_zone = zone.clone();
            }
        }
        (None, _) if edit.time_zone.is_some() && !matches!(edit.ends, Some(Some(_))) && !given_hours => {
            return Err(err(
                "refused",
                "--time-zone is for --at, --hours and --ends, and this task has no set times or working hours",
            ))
        }
        (None, _) => {}
    }
    if let Some(given) = &edit.hours {
        let given = given.as_ref().map(|h| WorkingHours {
            days: h.days.clone(),
            from: h.from.clone(),
            to: h.to.clone(),
            time_zone: zone.to_string(),
        });
        match &mut input.schedule {
            Schedule::Interval { hours, .. } | Schedule::BackToBack { hours, .. } => *hours = given,
            Schedule::Times { .. } if given.is_some() => {
                return Err(err(
                    "usage",
                    "this task runs at set times, which have no working hours; give --every or --back-to-back with --hours",
                ))
            }
            Schedule::Times { .. } => {}
        }
    }
    if let Some(ends) = &edit.ends {
        input.ends_at = match ends {
            None => None,
            Some(text) => {
                let local = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").ok();
                let at = local.and_then(|local| moment_in(zone, local));
                Some(at.ok_or_else(|| err("refused", format!("{text:?} is no moment in {zone}")))?)
            }
        };
    }
    if let Some(max_runs) = edit.max_runs {
        input.max_runs = max_runs;
    }
    if let Some(minutes) = edit.time_limit_minutes {
        input.time_limit_minutes = minutes;
    }
    match &edit.runner {
        None => {}
        Some(TaskRunner::NewTab) => input.target_pane_id = None,
        Some(TaskRunner::Kind(kind)) => {
            // Its error names the kinds there are.
            if let Err(e) = spawn::agent_argv(host, kind, Some("x"), &[]) {
                if e.code == "not_found" {
                    return Err(e);
                }
            }
            input.agent_id = kind.clone();
            input.target_pane_id = None;
        }
        Some(TaskRunner::Agent(target)) => {
            let pane = resolve(host, ws, target)?;
            input.agent_id = kind_in(host, &pane).ok_or_else(|| {
                err("not_an_agent", "no Agent runs in that pane; choose one of `abundio agent list`, or use --kind for a new one each run")
            })?;
            input.target_pane_id = Some(pane.id().to_string());
        }
    }
    Ok(())
}

fn resolve(host: &Host<'_>, ws: &str, target: &Target) -> Result<Pane, CtlError> {
    let panes = workspace_panes(&host.workspaces.list_tabs(ws)?);
    let ids: Vec<String> = panes.iter().map(|p| p.id().to_string()).collect();
    let numbers = host.workspaces.pane_numbers(ws, &ids)?.into_iter().collect();
    resolve_target(target, &panes, &numbers).cloned()
}

// ── The answer ──

/// The task as saved, and what the caller must know of an existing Agent.
fn changed(
    host: &Host<'_>,
    caller: &Caller,
    id: &str,
    input: &TaskInput,
    edit: &TaskEdit,
    zone: Option<&str>,
) -> Result<Value, CtlError> {
    let shown = shown_zone(host);
    let zone = zone.unwrap_or(&shown);
    let mut v = json!({ "task": task_json(host, the_task(host, id)?, zone, true)? });
    if let (Some(TaskRunner::Agent(_)), Some(pane)) = (&edit.runner, &input.target_pane_id) {
        let warning = if *pane != caller.pane_id {
            "each run ends that Agent's conversation and starts a fresh one in its pane. Tell the user".to_string()
        } else {
            let when = match input.schedule {
                Schedule::Times { .. } => "",
                _ => " A run that is due starts as soon as your turn ends.",
            };
            format!("each run ends your own conversation and starts a fresh one in your pane.{when} Tell the user")
        };
        v["warning"] = json!(warning);
    }
    Ok(v)
}

fn moment(at: i64, zone: &str) -> Value {
    json!({ "at": at, "text": clock_text(at, zone) })
}

/// `zone` is what its times are read in when it has no set times or working hours of its own.
/// `whole`: with its text.
fn task_json(host: &Host<'_>, task: Task, zone: &str, whole: bool) -> Result<Value, CtlError> {
    let Listed { task, waiting, held, last_run } = runs::listed(host, task).map_err(refused)?;
    let input = &task.input;
    let zone = input.schedule.time_zone().unwrap_or(zone);
    let runs_in = match &input.target_pane_id {
        None => json!("a new tab each run"),
        Some(id) => match find_pane(host, &input.workspace_id, id) {
            Some(pane) => {
                let number = host.workspaces.pane_numbers(&input.workspace_id, std::slice::from_ref(id))?;
                let number = number.first().map(|(_, n)| pane_label(*n));
                json!({ "pane": number, "handle": pane.str("agentHandle") })
            }
            None => json!({ "pane": null, "note": "its pane was closed" }),
        },
    };
    let mut v = json!({
        "id": task.id,
        "name": input.name,
        "workspace": host.workspaces.name_of(&input.workspace_id)?,
        "state": task.state,
        "stateReason": task.state_reason,
        "schedule": input.schedule.text(),
        "hours": input.schedule.hours(),
        "timeZone": zone,
        "nextRun": task.next_at.map(|at| moment(at, zone)),
        "ends": input.ends_at.map(|at| moment(at, zone)),
        "maxRuns": input.max_runs,
        "runsStarted": task.runs_started,
        "timeLimitMinutes": input.time_limit_minutes,
        "agent": input.agent_id,
        "runsIn": runs_in,
        "createdBy": task.created_by,
        "changedBy": task.changed_by,
        "lastRun": last_run.map(|r| run_json(&r, zone, false)),
    });
    if held {
        v["waitsFor"] = json!("its Agent to be free");
    }
    if waiting {
        v["waitsFor"] = json!("the user, to answer its Agent");
    }
    if whole {
        v["text"] = json!(input.input);
        if input.prompt != input.input {
            v["prompt"] = json!(input.prompt);
        }
    }
    Ok(v)
}

fn run_json(run: &Run, zone: &str, whole: bool) -> Value {
    let mut v = json!({
        "state": run.state,
        "reason": run.reason,
        "startedAt": moment(run.started_at, zone),
        "endedAt": run.ended_at.map(|at| moment(at, zone)),
    });
    // One line for several with nothing to do.
    if run.times > 1 {
        v["times"] = json!(run.times);
        v["firstStartedAt"] = moment(run.first_started_at, zone);
    }
    if whole {
        v["finalText"] = json!(run.final_text);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container_store::ContainerRow;
    use crate::control_protocol::error_answer;
    use crate::host_api::tests::{host_of, world, World, PID};
    use crate::repeating_store::RunState;

    struct Place {
        w: World,
        dirs: Vec<tempfile::TempDir>,
        ids: Vec<String>,
    }

    fn place(names: &[&str]) -> Place {
        let w = world();
        let settings = json!({ "agentSwitches": { "claude": true, "codex": true }, "shellPath": "/bin/bash" });
        w.workspaces.set_setting(crate::host_settings::KEY, &settings.to_string()).unwrap();
        let dirs: Vec<_> = names.iter().map(|_| tempfile::tempdir().unwrap()).collect();
        let make = |(name, dir): (&&str, &tempfile::TempDir)| {
            let id = w.workspaces.create(name, &dir.path().to_string_lossy(), PID).unwrap().workspace.id;
            w.holders.hold("w1", &id);
            id
        };
        let ids = names.iter().zip(&dirs).map(make).collect();
        Place { w, dirs, ids }
    }

    impl Place {
        /// Make the first Tab of Workspace `ws` hold these panes.
        fn panes(&self, ws: usize, panes: &[Value]) {
            let mut tree = panes[0].clone();
            for (i, pane) in panes.iter().enumerate().skip(1) {
                tree = json!({ "type": "split", "id": format!("s{ws}{i}"), "direction": "horizontal", "ratio": 0.5,
                    "first": tree, "second": pane });
            }
            let tab = self.w.workspaces.list_tabs(&self.ids[ws]).unwrap()[0].id.clone();
            self.w.workspaces.set_tab_layout(&tab, &tree.to_string()).unwrap();
        }

        /// The caller in pane `pane` of Workspace `ws`, an Agent or a shell.
        fn caller(&self, ws: usize, pane: &str, agent: bool) -> Caller {
            let pty = format!("pty-{pane}");
            host_of(&self.w).status.init(&pty, Some(if agent { Mode::Agent } else { Mode::Shell }));
            Caller {
                pty_id: pty,
                pane_id: pane.into(),
                workspace_id: self.ids[ws].clone(),
                window_label: "w1".into(),
                label: None,
                plain_shell: false,
            }
        }

        fn ask(&self, caller: &Caller, argv: &[&str]) -> Result<Value, (String, String)> {
            let host = host_of(&self.w);
            let argv: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
            let of = |a: Answer| {
                let body: Value = serde_json::from_str(&a.body).unwrap();
                let text = |k: &str| body["error"][k].as_str().unwrap().to_string();
                (text("code"), text("message"))
            };
            let (ws, rest) = split_workspace(&argv).unwrap();
            let Ok(Parsed::Request(request)) = parse_args(&rest) else { panic!("{argv:?}") };
            let (request, scope) = scope(&host, caller, ws.as_deref(), request).map_err(of)?;
            run(&host, caller, &scope, &request, &crossbeam_channel::never())
                .map_err(|e| of(error_answer(409, e.code, &e.message)))
        }

        fn code(&self, caller: &Caller, argv: &[&str]) -> String {
            self.ask(caller, argv).unwrap_err().0
        }

        fn make(&self, caller: &Caller, argv: &[&str]) -> Value {
            self.ask(caller, argv).unwrap_or_else(|e| panic!("{argv:?}: {e:?}"))["task"].clone()
        }
    }

    fn leaf(id: &str, more: Value) -> Value {
        let mut v = json!({ "type": "terminal", "id": id, "ptyId": "" });
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    fn names(list: &Value) -> Vec<String> {
        let mut names: Vec<_> =
            list["tasks"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        names.sort();
        names
    }

    const HOURLY: &[&str] = &["--every", "1h"];

    fn create<'a>(text: &'a str, more: &[&'a str]) -> Vec<&'a str> {
        [&["task", "create", text], HOURLY, more].concat()
    }

    #[test]
    fn a_task_takes_its_agent_its_name_and_its_maker_from_the_caller() {
        let p = place(&["App"]);
        p.panes(0, &[
            leaf("a", json!({ "agentId": "claude", "agentHandle": "Claude 2" })),
            leaf("b", json!({ "agentId": "codex", "agentHandle": "Codex 1" })),
            leaf("sh", json!({})),
        ]);
        let (claude, codex, shell) = (p.caller(0, "a", true), p.caller(0, "b", true), p.caller(0, "sh", false));
        let t = p.make(&claude, &create("Check the build of the whole project\nand fix what broke", &["--max-runs", "3"]));
        assert_eq!((&t["agent"], &t["createdBy"], &t["changedBy"]), (&json!("claude"), &json!("Claude 2"), &Value::Null));
        assert_eq!(t["text"], "Check the build of the whole project\nand fix what broke");
        assert!(t["name"].as_str().unwrap().chars().count() <= 31, "{t}");
        assert_eq!((&t["schedule"], &t["runsIn"]), (&json!("every 1 hour"), &json!("a new tab each run")));
        assert_eq!((&t["ends"], &t["maxRuns"], &t["workspace"]), (&Value::Null, &json!(3), &json!("App")));
        assert!(t["nextRun"]["at"].is_i64() && t["nextRun"]["text"].is_string(), "{t}");
        let id = t["id"].as_str().unwrap();

        // Another Agent changes only what it says.
        let u = p.make(&codex, &["task", "update", id, "--prompt", "Only look", "--no-max-runs", "--time-limit", "2h"]);
        assert_eq!((&u["createdBy"], &u["changedBy"]), (&json!("Claude 2"), &json!("Codex 1")));
        assert_eq!((&u["name"], &u["text"], &u["maxRuns"]), (&t["name"], &json!("Only look"), &Value::Null));
        assert_eq!((&u["timeLimitMinutes"], &u["schedule"]), (&json!(120), &json!("every 1 hour")));
        // Pausing is no change; its reason says who.
        let paused = p.make(&claude, &["task", "pause", id]);
        assert_eq!((&paused["stateReason"], &paused["changedBy"]), (&json!("Paused by Claude 2"), &json!("Codex 1")));
        // The user at a prompt is no Agent, and must say which kind.
        assert_eq!(p.make(&shell, &["task", "update", id, "--name", "Look"])["changedBy"], Value::Null);
        assert_eq!(p.code(&shell, &create("x", &[])), "usage");
        assert_eq!(p.make(&shell, &create("x", &["--kind", "codex"]))["createdBy"], Value::Null);
        // An outside Agent goes by its label, a shell there by none.
        let outside = Caller { label: Some("Claude 1@laptop".into()), pane_id: "outside:w1:p".into(), pty_id: "o".into(), ..shell };
        assert_eq!(p.code(&outside, &create("x", &[])), "usage");
        assert_eq!(p.make(&outside, &create("x", &["--kind", "claude"]))["createdBy"], "Claude 1@laptop");
        let typed = Caller { plain_shell: true, ..outside };
        assert_eq!(p.make(&typed, &create("x", &["--kind", "claude"]))["createdBy"], Value::Null);
        // An unknown kind names those there are.
        let (code, why) = p.ask(&claude, &create("x", &["--kind", "nope"])).unwrap_err();
        assert!(code == "not_found" && why.contains("codex"), "{code} {why}");

        let r = p.ask(&claude, &["task", "delete", id]).unwrap();
        assert_eq!(r["deleted"], true);
        assert_eq!(p.code(&claude, &["task", "show", id]), "not_found");
    }

    #[test]
    fn an_existing_agent_is_used_only_with_a_warning() {
        let p = place(&["App", "Api"]);
        p.panes(0, &[leaf("a", json!({ "agentId": "claude", "agentHandle": "Claude 1" })), leaf("sh", json!({}))]);
        p.panes(1, &[leaf("r", json!({ "agentId": "codex", "agentHandle": "Reviewer" }))]);
        let me = p.caller(0, "a", true);
        let r = p.ask(&me, &create("x", &["--agent", "reviewer", "--workspace", "api"])).unwrap();
        assert_eq!((&r["task"]["agent"], &r["task"]["runsIn"]["handle"]), (&json!("codex"), &json!("Reviewer")));
        assert!(r["warning"].as_str().unwrap().contains("that Agent's conversation"), "{r}");
        let id = r["task"]["id"].as_str().unwrap().to_string();
        let own = p.ask(&me, &create("y", &["--agent", "Claude 1"])).unwrap();
        assert!(own["warning"].as_str().unwrap().contains("as soon as your turn ends"), "{own}");
        let own = p.ask(&me, &["task", "create", "z", "--at", "09:00", "--agent", "Claude 1"]).unwrap();
        assert!(!own["warning"].as_str().unwrap().contains("as soon as"), "{own}");
        // Only an Agent of the task's own Workspace, and only an Agent.
        assert_eq!(p.code(&me, &create("x", &["--agent", "Reviewer"])), "not_found");
        assert_eq!(p.code(&me, &create("x", &["--agent", "p2"])), "not_an_agent");
        // Back to new Tabs: the same kind, or another.
        assert_eq!(p.make(&me, &["task", "update", &id, "--new-tab"])["runsIn"], "a new tab each run");
        p.make(&me, &["task", "update", &id, "--agent", "Reviewer"]);
        let u = p.ask(&me, &["task", "update", &id, "--kind", "claude"]).unwrap();
        assert_eq!((&u["task"]["agent"], &u["task"]["runsIn"]), (&json!("claude"), &json!("a new tab each run")));
        assert!(u.get("warning").is_none());
    }

    #[test]
    fn a_task_is_found_by_id_anywhere_and_by_name_in_its_workspace() {
        let p = place(&["App", "Api"]);
        let me = p.caller(0, "a", false);
        let make = |ws: &str, name: &str| {
            let t = p.make(&me, &create("x", &["--kind", "claude", "--name", name, "--workspace", ws]));
            t["id"].as_str().unwrap().to_string()
        };
        let (build, twin, api) = (make("App", "Build"), make("App", "build"), make("Api", "Deploy"));
        assert_eq!(names(&p.ask(&me, &["task", "list"]).unwrap()), ["Build", "build"]);
        assert_eq!(names(&p.ask(&me, &["task", "list", "--workspace", "Api"]).unwrap()), ["Deploy"]);
        assert_eq!(names(&p.ask(&me, &["task", "list", "--all"]).unwrap()), ["Build", "Deploy", "build"]);
        let (code, why) = p.ask(&me, &["task", "show", "BUILD"]).unwrap_err();
        assert!(code == "ambiguous_task" && why.contains(&build) && why.contains(&twin) && why.contains("in App"), "{why}");
        assert_eq!(p.code(&me, &["task", "show", "Deploy"]), "not_found");
        assert_eq!(p.make(&me, &["task", "show", "deploy", "--workspace", "Api"])["id"], api.as_str());
        assert_eq!(p.make(&me, &["task", "show", &api])["workspace"], "Api");
        // Another Profile's reads as none.
        p.w.workspaces.conn.lock().unwrap().execute("INSERT INTO profiles (id, name) VALUES ('p2', 'Else')", []).unwrap();
        let ws = p.w.workspaces.create("There", "/nowhere", "p2").unwrap().workspace.id;
        let there = crate::repeating_store::tests::input(&ws, Schedule::Interval { minutes: 5, hours: None });
        let there = p.w.workspaces.create_repeating_task(&there, None, 0).unwrap();
        assert_eq!(p.code(&me, &["task", "show", &there.id]), "not_found");

        // A container pane keeps to its own.
        p.w.workspaces.put_container_row(&ContainerRow { workspace_id: p.ids[0].clone(), enabled: true, ..Default::default() }).unwrap();
        assert_eq!(names(&p.ask(&me, &["task", "list", "--all"]).unwrap()), ["Build", "build"]);
        assert!(p.ask(&me, &["task", "list", "--workspace", "Api"]).is_err());
        let argv: Vec<String> = ["task", "show", &api].iter().map(|a| a.to_string()).collect();
        let Ok(Parsed::Request(request)) = parse_args(&argv) else { panic!() };
        let host = host_of(&p.w);
        let (_, scope) = scope(&host, &me, None, request).unwrap();
        assert!(refusal_within(container_reach(&host, &me).as_deref(), &scope.workspace_id).is_some(), "run_call refuses it");
    }

    #[test]
    fn the_orchestrator_means_the_whole_profile() {
        let mut p = place(&["App", "Api"]);
        let dir = tempfile::tempdir().unwrap();
        let orch = p.w.workspaces.ensure_orchestrator(PID, &dir.path().to_string_lossy()).unwrap().workspace.id;
        p.ids.push(orch);
        p.panes(2, &[leaf("o", json!({ "agentId": "claude", "agentHandle": "Orchestrator" }))]);
        let me = p.caller(2, "o", true);
        let (code, why) = p.ask(&me, &create("x", &[])).unwrap_err();
        assert!(code == "usage" && why.contains("--workspace"), "{why}");
        p.make(&me, &create("x", &["--name", "One", "--workspace", "App"]));
        p.make(&me, &create("x", &["--name", "Two", "--workspace", "Api"]));
        assert_eq!(names(&p.ask(&me, &["task", "list"]).unwrap()), ["One", "Two"]);
        assert_eq!(names(&p.ask(&me, &["task", "list", "--workspace", "Api"]).unwrap()), ["Two"]);
        assert_eq!(p.make(&me, &["task", "show", "two"])["createdBy"], "Orchestrator");
    }

    #[test]
    fn during_a_run_only_its_own_task_can_be_changed_or_paused() {
        let p = place(&["App", "Api"]);
        p.panes(0, &[
            leaf("run", json!({ "agentId": "claude", "agentHandle": "Claude 1" })),
            // Started by an earlier conversation in the Run's pane.
            leaf("free", json!({ "agentId": "claude", "agentHandle": "Claude 9", "spawnedBy": "run" })),
        ]);
        p.panes(1, &[
            leaf("h1", json!({ "agentId": "codex", "agentHandle": "Codex 1" })),
            leaf("h2", json!({ "agentId": "codex", "agentHandle": "Codex 2" })),
        ]);
        let free = p.caller(0, "free", true);
        let own = p.make(&free, &create("x", &["--name", "Own"]))["id"].as_str().unwrap().to_string();
        let other = p.make(&free, &create("x", &["--name", "Other"]))["id"].as_str().unwrap().to_string();
        let task = p.w.workspaces.repeating_task(&own).unwrap().unwrap();
        let run = p.w.workspaces.claim_repeating_run(&task, task.next_at, "run", std::process::id(), 1).unwrap().unwrap();
        // What each call that makes a pane does first; whether the pane between
        // them is closed again does not matter.
        note_started(&host_of(&p.w), &p.caller(0, "run", true), "h1").unwrap();
        note_started(&host_of(&p.w), &p.caller(1, "h1", true), "h2").unwrap();
        note_started(&host_of(&p.w), &free, "h3").unwrap();
        assert!(run_of(&host_of(&p.w), &p.caller(0, "h3", true)).unwrap().is_none());
        for caller in [p.caller(0, "run", true), p.caller(1, "h1", true), p.caller(1, "h2", true)] {
            for refused in [
                create("x", &[]),
                vec!["task", "resume", &own],
                vec!["task", "run", &own],
                vec!["task", "stop", &own],
                vec!["task", "delete", &own],
                vec!["task", "pause", &other],
                vec!["task", "update", &other, "--name", "y"],
            ] {
                assert_eq!(p.code(&caller, &refused), "in_run", "{} {refused:?}", caller.pane_id);
            }
            p.ask(&caller, &["task", "list", "--all"]).unwrap();
            p.ask(&caller, &["task", "show", &other]).unwrap();
            p.ask(&caller, &["task", "update", &own, "--every", "3h"]).unwrap();
            p.ask(&caller, &["task", "pause", &own]).unwrap();
            // Nor on a Host this computer has joined, where nobody knows.
            let argv = |a: &[&str]| a.iter().map(|a| a.to_string()).collect::<Vec<_>>();
            let host = host_of(&p.w);
            assert!(refuse_forward(&host, &caller, &argv(&["task", "pause", "x", "--workspace", "a@box"]), false).is_some());
            assert!(refuse_forward(&host, &caller, &argv(&["task", "list", "--workspace", "a@box"]), false).is_none());
            assert!(refuse_forward(&host, &caller, &argv(&["agent", "list"]), false).is_none());
        }
        let argv: Vec<String> = create("x", &["--workspace", "a@box"]).iter().map(|a| a.to_string()).collect();
        assert!(refuse_forward(&host_of(&p.w), &free, &argv, false).is_none());
        assert!(refuse_forward(&host_of(&p.w), &free, &argv, true).unwrap().body.contains("connection_lost"));
        // Paused by its Agent; a third failure would have said so itself.
        let mine = p.make(&free, &["task", "show", &own]);
        assert_eq!((&mine["state"], &mine["stateReason"]), (&json!("paused"), &json!("Paused by Claude 1")));
        let stopped = p.ask(&free, &["task", "stop", &own]).unwrap();
        assert_eq!(stopped["task"]["lastRun"]["reason"], "Claude 9 stopped it");
        assert_ne!(p.w.workspaces.repeating_runs(&own).unwrap()[0].state, RunState::Running, "{}", run.id);
        p.make(&p.caller(0, "run", true), &create("x", &["--name", "After"]));
        p.make(&p.caller(1, "h2", true), &create("x", &["--name", "After too"]));
    }

    #[test]
    fn set_times_change_in_parts_and_keep_their_zone() {
        let p = place(&["App"]);
        let me = p.caller(0, "a", false);
        let t = p.make(&me, &["task", "create", "x", "--kind", "claude", "--at", "09:00", "--time-zone", "America/New_York",
            "--ends", "2099-01-31"]);
        assert_eq!((&t["schedule"], &t["timeZone"]), (&json!("every day at 09:00"), &json!("America/New_York")));
        assert_eq!(t["ends"]["text"], "Sat 2099-01-31 23:59");
        let id = t["id"].as_str().unwrap();
        let update = |args: &[&str]| p.make(&me, &[&["task", "update", id], args].concat());
        assert_eq!(update(&["--days", "weekdays"])["schedule"], "weekdays at 09:00");
        let u = update(&["--at", "17:30"]);
        assert_eq!((&u["schedule"], &u["timeZone"]), (&json!("weekdays at 17:30"), &json!("America/New_York")));
        // Its end is a clock time where the task is.
        assert_eq!(update(&["--ends", "2099-02-01 08:00"])["ends"]["text"], "Sun 2099-02-01 08:00");
        let u = update(&["--time-zone", "Europe/Amsterdam"]);
        assert_eq!((&u["schedule"], &u["timeZone"]), (&json!("weekdays at 17:30"), &json!("Europe/Amsterdam")));
        assert_eq!(p.code(&me, &["task", "update", id, "--time-zone", "Mars/Olympus"]), "refused");
        assert_eq!(update(&["--every", "2h"])["schedule"], "every 2 hours");
        assert_eq!(p.code(&me, &["task", "update", id, "--days", "mon"]), "refused");
        assert_eq!(p.code(&me, &["task", "update", id, "--time-zone", "UTC"]), "refused");
        assert_eq!(p.code(&me, &["task", "update", id, "--ends", "2001-01-01"]), "refused");
        assert_eq!(update(&["--back-to-back", "--pause", "5m", "--no-end"])["ends"], Value::Null);
    }

    #[test]
    fn working_hours_are_set_kept_and_taken_away() {
        let p = place(&["App"]);
        let me = p.caller(0, "a", false);
        let t = p.make(&me, &create("x", &["--kind", "claude", "--hours", "weekdays 09:00-18:00", "--time-zone", "America/New_York"]));
        assert_eq!(t["schedule"], "every 1 hour, weekdays 09:00–18:00");
        let office = json!({ "days": [1, 2, 3, 4, 5], "from": "09:00", "to": "18:00", "timeZone": "America/New_York" });
        assert_eq!((&t["hours"], &t["timeZone"]), (&office, &json!("America/New_York")));
        let id = t["id"].as_str().unwrap();
        let ask = |args: &[&str]| p.ask(&me, &[&["task", "update", id], args].concat()).unwrap();
        let update = |args: &[&str]| ask(args)["task"].clone();
        // Another rhythm keeps them, and their zone, which the end goes by.
        let u = update(&["--back-to-back", "--ends", "2099-01-31 08:00"]);
        assert_eq!((&u["schedule"], &u["hours"]), (&json!("back-to-back, weekdays 09:00–18:00"), &office));
        assert_eq!(u["ends"]["text"], "Sat 2099-01-31 08:00");
        let u = update(&["--every", "2h"]);
        assert_eq!((&u["schedule"], &u["hours"]), (&json!("every 2 hours, weekdays 09:00–18:00"), &office));
        // They change alone, and so does their zone.
        let u = update(&["--hours", "22:00-06:00"]);
        assert_eq!((&u["schedule"], &u["timeZone"]), (&json!("every 2 hours, every day 22:00–06:00"), &json!("America/New_York")));
        let u = update(&["--time-zone", "Asia/Tokyo"]);
        assert_eq!((&u["hours"]["timeZone"], &u["hours"]["from"]), (&json!("Asia/Tokyo"), &json!("22:00")));
        let u = update(&["--ends", "2099-01-31 08:00", "--time-zone", "UTC"]);
        assert_eq!((&u["hours"]["timeZone"], &u["ends"]["text"]), (&json!("Asia/Tokyo"), &json!("Sat 2099-01-31 17:00")));
        let shown = p.ask(&me, &["task", "list"]).unwrap();
        assert_eq!(shown["tasks"][0]["hours"], u["hours"]);
        assert_eq!(p.code(&me, &["task", "update", id, "--hours", "09:00-09:00"]), "refused");

        let u = update(&["--no-hours"]);
        assert_eq!((&u["schedule"], &u["hours"]), (&json!("every 2 hours"), &Value::Null));
        assert_eq!(p.code(&me, &["task", "update", id, "--time-zone", "UTC"]), "refused");
        update(&["--hours", "weekends 10:00-12:00", "--time-zone", "Pacific/Chatham"]);
        let r = ask(&["--at", "09:00"]);
        assert_eq!(r["task"]["timeZone"], shown_zone(&host_of(&p.w)), "the user's, as for a new task");
        assert_eq!((&r["task"]["hours"], &r["note"]), (&Value::Null, &json!("working hours dropped: set times have none")));
        assert!(ask(&["--at", "10:00"]).get("note").is_none());
        assert_eq!(p.code(&me, &["task", "update", id, "--hours", "09:00-18:00"]), "usage");
        assert_eq!(update(&["--every", "1h", "--hours", "09:00-18:00"])["schedule"], "every 1 hour, every day 09:00–18:00");
    }

    #[test]
    fn a_workspace_without_its_folder_can_be_looked_at_but_not_used() {
        let mut p = place(&["App"]);
        let me = p.caller(0, "a", false);
        let id = p.make(&me, &create("x", &["--kind", "claude"]))["id"].as_str().unwrap().to_string();
        p.dirs.remove(0).close().unwrap();
        assert_eq!(p.code(&me, &create("x", &["--kind", "claude"])), "folder_missing");
        p.ask(&me, &["task", "list"]).unwrap();
        p.ask(&me, &["task", "show", &id]).unwrap();
        p.ask(&me, &["task", "pause", &id]).unwrap();
        assert_eq!(p.code(&me, &["task", "run", &id]), "refused");
        p.ask(&me, &["task", "delete", &id]).unwrap();
    }

    #[test]
    fn a_time_zone_that_is_none_is_not_kept() {
        let p = place(&["App"]);
        let host = host_of(&p.w);
        note_client_time_zone(&host, "Asia/Tokyo");
        note_client_time_zone(&host, "Nowhere");
        note_client_time_zone(&host, "");
        assert_eq!(p.w.workspaces.get_setting(CLIENT_ZONE_KEY).unwrap().as_deref(), Some("Asia/Tokyo"));
    }
}
