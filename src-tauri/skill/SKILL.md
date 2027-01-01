---
name: abundio
description: Inside an Abundio pane (ABUNDIO_AGENT_TOKEN set), use whenever the user asks for anything beyond your own pane — open, start or spin up a new or helper agent ("open a new agent", "start Codex on this", "start another Claude in a new pane"); open a new pane, tab, split or terminal, or run something in another one; work in a new git worktree, or in parallel in another pane or worktree; prompt, check on, read, review or wait for another agent or pane; read or add to the Workspace notes; notify the user or show progress; set up, change, pause or check a repeating task ("run this every hour", "every weekday at nine"). Use it even when the user does not say "Abundio" or "skill". The `abundio` command lists, reads, prompts, starts and waits for the agents and panes of your Workspace and of the other Workspaces of your Profile. Outside an Abundio pane it does nothing; for work you can do yourself, such as your own subagents, it is not needed.
---

# Abundio: other agents and panes

Abundio is the terminal app you may be running in. Its `abundio` command lets
you see and drive the other panes of your Workspace, and of the other
Workspaces of your Profile.

## First, check you are inside Abundio

Run `printenv ABUNDIO_AGENT_TOKEN`. If it prints nothing, you are **not** in
an Abundio pane: stop here and do not use this skill or the `abundio` command.

## Learn the commands

`abundio help` prints every command. Each one prints one JSON object on
stdout and exits 0. Errors print `{"error":{"code","message"}}` on stderr and
exit 1; a usage error exits 2. Read the message: it says what to do next.

## Look before you act

Start with `abundio agent list` (or `abundio pane list` for shells too). Each
pane has a **Pane number** (`p1`, `p2`, …), and every agent has a name, its
**Agent handle** ("Claude 1" or "Codex 2" by default, or one the user chose,
like "Reviewer"). Address a pane by either; a name is matched ignoring case, so
`reviewer` finds "Reviewer". Quote a name with spaces: `"Claude 2"`.
`"self": true` is you. `"subagents"` is how many subagents an agent is running;
0 can also mean it does not report them, and Copilot's can be too low.
`abundio agent rename "<name>"` names you, if the user asks.

## Talk to another agent

- `abundio agent prompt <agent> "<text>" --wait` sends a prompt and returns
  when that agent has finished its turn (`status`: `ready`, `waiting` or
  `error`). Prefer this to sending and polling.
- `status: "waiting"` means it is asking a question or wants permission:
  `abundio pane read <agent> --lines 40` to see it. Answer it yourself only
  when your own task settles it (a permission prompt for work you asked it
  to do, a detail you already know), with `abundio agent send-keys <agent> …`
  (`enter`, `esc`, `up`, `down`, `tab`, `ctrl+c`, …). If it needs the user's
  judgment, ask the user in your own conversation, then pass their answer
  on the same way.
- After a prompt, `abundio pane read <agent> --lines 80` shows its answer.
- An agent's input box can show a suggested next prompt in faint text;
  `pane read` leaves it out, so text you do see after its prompt sign was
  really typed. A suggestion never blocks `agent prompt`: your text replaces
  it.
- `stalled` means it never started working; read the pane before sending
  again. After a `timeout` or `connection_lost`, the prompt may have arrived:
  read the pane before you re-send anything.
- `busy` means it is waiting on its user; do not push past that.

## Start a helper

`abundio agent start --kind <agent-id> --handle <name> --prompt "<task>"`
opens a new pane beside yours and starts that agent with the task. The kinds
are the agents switched on in Abundio (`agent list` shows the ones running;
an unknown kind's error lists the valid ones). Then
`abundio agent wait <name>` until it is done, and read its pane.

To give the agent its own command-line arguments, add one `--agent-arg` per
argument: `--agent-arg --model --agent-arg o3`. This works in every shell,
PowerShell too (which would drop a bare `--`).

The new pane does not take the user's keyboard focus, so they can keep
typing to you. Add `--focus` (to `agent start`, `pane split` or `tab new`)
only when the user asks to be taken to the new pane.

### In a Tab of its own

Add `--tab` to `agent start` to open the helper in a new Tab instead of
splitting yours. Prefer it when:

- a reply came back with a `"hint"` (your Tab is getting crowded), or
- your Tab already has several panes, or the helper's work is long and
  separate from yours.

The Tab is named after the task; `--tab-name "<name>"` sets a better one.
`abundio tab rename "<name>"` names your own Tab, for example after the
task you are on. `--tab <pane>` renames the Tab holding that pane.

`abundio pane split` opens a plain shell beside you, `abundio tab new` one in
a new Tab; `abundio pane run <pane> "<command>"` runs one line in a shell
that is at its prompt.


### Waiting for output

`abundio pane watch <pane> --match "<regex>"` waits for a line of output,
printed after you call it, that matches (a regex in Rust syntax, so no
lookaround or backreferences; `-i` ignores case), and prints it. Use it after `pane run` to wait for a dev server
("ready in", "listening on") or a build to finish, instead of polling.

### In a worktree of its own

`abundio worktree new <branch> --agent <kind> --prompt "<task>"` makes a git
worktree of your repository (a branch in its own folder), opens it as a new
Workspace in the background, and starts the helper there. Use it when the
helper's work should happen on a separate branch. The helper is yours, as
with `agent start`; address it with `--workspace` (the reply names the
Workspace). Without `--agent` it only makes the worktree.

## The Workspace's notes

`abundio notes read` prints the Workspace's notes (the Notes panel), which the
user and other agents share. `abundio notes append "<text>"` adds to the end,
signed with your name: paragraphs, `- ` bullets and `- [ ] ` checklist items.
Use it to leave a short handoff or decision others will need.

To change what is there, `abundio notes edit --old "<text>" --new "<text>"`
replaces the one place that text appears, copied exactly from `notes read`
(an empty `--new` deletes it); for example, tick an item with
`--old "- [ ] run tests" --new "- [x] run tests"`. If the text appears more
than once, quote more of it. `abundio notes write "<text>"` replaces the
whole note. Write `**bold**`, `*italic*` and `~~strike~~` as `notes read`
shows them, and indent two spaces to nest an item. Edit or rewrite only
your own lines, unless the user asks you to change theirs.

## When the user is away

Your work does not need the user's Abundio app. On a Host (another machine)
it may be closed, or its computer asleep: starting agents, worktrees,
Workspaces and notes all work the same, and the user finds them when they
are back. `"appConnected"` in `abundio workspace list` says whether an app
shows your Profile now. Only `file open` needs one: `no_app` means nobody
can see the file, so name it in an `abundio notify` instead and carry on.

If Abundio on that Host restarts while you work, it starts you again in this
conversation, with or without an app, and may tell you to continue. Commands
and subagents you had running are gone then: check what is done first.

## When you are one run of a repeating task

If your first prompt says that Abundio started you as a run of a repeating
task, end by reporting it, from your own pane, once the work is over:

- `abundio task done "<short summary>"`: this run is done. Abundio closes
  your Tab after this turn, unless the user typed in it.
- `abundio task done --last "<short summary>"`: done, and nothing is left for
  a later run, so the repeating task ends.
- `abundio task wait <seconds> "<reason>"`: there was nothing to do now, but
  there may be later. The next run starts after that time (1 second to 4
  weeks), or after the task's own pause if that is longer. If the task says
  how long to wait, use that; otherwise 300 seconds or more, by how soon there
  may be new work. Only for a back-to-back task, whose prompt then names it;
  in any other it answers `not_back_to_back`: use `done`.
- `abundio task failed "<reason>"`: you could not do it.

Ending a turn to wait for something in the background is fine: the run goes
on. To wait for another agent use `abundio agent wait`, during which you are
never reminded. If Abundio reminds you that you have not reported yet, always
answer: report if you have finished; if you are still waiting, say so in one
short line and go on. Report at the end in any case.

Without a report the run counts as failed. In any other pane these answer
`no_run`. During a run you, and the helpers you started, can only list and
show repeating tasks, and `task update` or `task pause` the one you are a run
of; anything else is `in_run`.

## Repeating tasks

Abundio can start an agent on the same task again and again: every so often,
at set times, or back-to-back. Make, change, start, stop, pause, resume or
delete one only when the user asks for it.

`abundio task create "<text>" <schedule>` makes one, active at once, in your
own Workspace. The schedule is one of `--every 2h`, `--at 09:00 --days
weekdays` (without `--days`: every day) or `--back-to-back` (`--pause 10m`
between two runs). `--every` and `--back-to-back` start the first run right
away. Write the text as a full task for an agent that knows nothing of this
conversation. How to report the end of a run is added to it.

- Each run gets a new Tab and an agent of your own kind; `--kind <agent>`
  picks another. Use `--agent <name>` only when the user asks for an existing
  agent, and tell them that every run replaces that agent's conversation.
- `--hours "weekdays 09:00-18:00"` gives a task with `--every` or
  `--back-to-back` working hours: no run starts by itself outside them, and
  one starts when they begin. The days are as for `--days`, every day without
  them; `22:00-06:00` goes on past midnight.
- `--max-runs 10`, `--ends 2027-01-31` and `--time-limit 1h` set limits.
  Without them it goes on until someone stops it, so suggest one.
- Times are on the clock of the user's computer; `--time-zone
  Europe/Amsterdam` sets another.
- Afterwards tell the user the schedule with its time zone, when it ends (or
  that it does not), the next run, and where the runs happen: the reply has
  all of it. If runs will come while they are away, add that `abundio task`,
  and what else the task needs, must be allowed in the agent's own settings,
  or a run waits for a permission.

`abundio task list` shows the tasks of your Workspace (`--all`: of the whole
Profile), `abundio task show <task>` one with its last runs. `<task>` is its
name or id. `abundio task update <task>` changes only what you give it, such as
`--prompt "<new text>"` or `--every 4h`, from the next run on. A new `--every` or `--back-to-back`
keeps the working hours, `--no-hours` takes them away, and `--at` drops them
(the reply then has a `note`: tell the user). `pause`,
`resume`, `run` (start one now), `stop` (end the run going on) and `delete`
take the task and nothing else. See `abundio help task`.

## Reaching the user

These act on your own pane only.

- `abundio progress "<what you are doing>"` shows a short line (up to 80
  characters) beside your name; update it at each stage of a long task, and
  `abundio progress --clear` when done.
- `abundio notify "<message>"` marks your pane so the user comes and looks,
  and may show a desktop notification. Use it when you have finished
  something they are waiting for, not for every step. With no app connected
  (`"appConnected": false`) the mark is kept, and the user is told when
  they are back; do not repeat it.
- To ask the user something, use your own way of asking questions. Your
  pane then shows as waiting and the user is notified; if another agent
  started you, it will pass the question on.

## Other Workspaces

Your Profile may have other Workspaces (other repositories, or other worktrees
of yours). `abundio workspace list` shows them, with their agents and whether
each is open. Add `--workspace <name>` to any command to act there, e.g.
`abundio agent prompt "Reviewer" "<text>" --wait --workspace api`.

- Stay in your own Workspace unless the user names another one or asks you
  to work across them.
- A Workspace that is not open is opened for your call, which starts all its
  agents. Never do that uninvited. (Of the `task` commands only `create` does.)
- A new pane in another Workspace always gets a Tab of its own there.

### Workspaces on another machine

`abundio workspace list` may also show Workspaces of another machine (a
Host the user joined), named `<name>@<host>`, with `"host"` and `"online"`.
Name them, and their agents, with that `@<host>` ending:
`abundio agent prompt "Reviewer@build-box" "<text>" --wait`,
`abundio pane list --workspace app@build-box`.

- A Host that is not connected answers `host_offline`: tell the user rather
  than retrying in a loop.
- There you have no pane of your own, so `pane split` is refused: start an
  agent there with `agent start --tab --workspace <name>@<host>`.
- Agents on a Host can never reach yours; only you reach theirs.

`abundio workspace close <name>` closes another Workspace, in every Abundio
app that shows it: its terminals and agents stop, and its row, folder and
files stay. You can never close your own. It is refused while an agent there is
working or waiting for the user, or a command is running; `--force` closes
anyway, so use it only when the user asks. It is always refused while that
Workspace has unsaved edits. Close a Workspace you made with `worktree new`
once its helper's work is done, or one the user names; leave the rest open.

- While the Workspace's Host is not connected, `workspace close`,
  `workspace remove` and `pane close` there are refused (`host_offline`):
  nothing was closed. Tell the user; do not retry in a loop.

### Add and remove Workspaces

`abundio workspace add <folder> [--name <name>]` adds a Workspace for a
folder (absolute, or relative to your folder), as the user's New Workspace
does. It opens in the background: the user is not switched to it. It is
named after the folder unless you give `--name`. The answer gives its name
and folder; use that name with `--workspace`. A folder in a git repository
with several worktrees is moved to its worktree's top folder, and the
repository's other worktrees are listed too, closed (`worktrees`), named
after their folders.

- It is refused for a folder that does not exist (`folder_missing`: create
  it first, if the user wants that), one another Workspace already has
  (`folder_taken`: work in that one instead), and a name already in use
  (`name_taken`: pick another with `--name`), and the Orchestrator's own
  folder (`orchestrator_folder`: choose another folder).
- When the user runs all of a Profile's Workspaces in one container, the
  new Workspace goes into it too. If that container is running, its
  terminals wait until the user restarts it: the answer's `note` says so.
  Ask the user to restart it; never wait for it. A folder the container
  cannot take stays on the host, and the `note` says why.

`abundio workspace remove <name> [--force]` takes another Workspace off the
list, as the user's Remove does: its terminals and agents stop, and no file
or folder is ever deleted. Removing a repository's main folder also removes
its worktree Workspaces. It is refused like `close`: never your own
Workspace (nor a main folder one of whose worktrees is yours), always over
unsaved edits, and over live work unless `--force`.

- Remove only Workspaces you added, or ones the user asked you to remove.
  Use `--force` only when the user asks.
- Removing a Workspace that runs in a container also deletes its container
  and that container's home folder (`containersRemoved`); the project's own
  files stay.

### Remove a worktree

`abundio worktree remove <name> [--force]` deletes the git worktree of
another Workspace: its folder and the Workspace go, its branch stays. Use it
instead of `git worktree remove` once a helper's work in a worktree is done
and committed. It answers when the deletion has ended, which can take
minutes, with the Workspace's name, its folder and the kept `branch` (`null`
when it was on none). Interrupting it ends the wait, not the deletion.

- Remove only worktrees you made, or ones the user named. Use `--force` only
  when the user asks: what it overrides can lose work for good.
- Refused unless `--force`: uncommitted changes (`uncommitted`), commits no
  branch or tag holds (`commits_lost`), a git state that cannot be read or a
  rebase or merge halfway (`state_unknown`), and live work (`busy`). Commits
  on a branch are no problem.
- Always refused: your own worktree, unsaved edits (`unsaved`), a locked
  worktree (`locked`), and a folder that is not a linked worktree, such as a
  repository's main folder (`not_a_worktree`).
- Files git ignores, such as `.env`, go with the folder without a warning.
- Refused unless `--force`, too: another worktree inside the folder
  (`contains_worktree`) and submodules (`submodules`). Always refused: a
  folder another Workspace uses (`folder_taken`).
- If it fails (`remove_failed`), the Workspace is still there, and part of
  the folder may be gone; the message says how to finish it. After a lost
  connection, check `abundio workspace list` before trying again.

## Show the user a file

`abundio file open <path>` puts a file of your Workspace on the user's
screen; add `--workspace <name>` for another Workspace's. `<path>` is
absolute, or relative to your folder (with `--workspace`, relative to that
Workspace's folder), and must be inside that Workspace.

- It opens in a new Tab of the file's Workspace (or the Tab already showing
  it). `--window` opens a window of its own instead. If you are the
  Orchestrator, it opens in your own tabs, and the Workspace is not opened
  for it.
- `--line <n>` shows the source at that line, `--diff` the file's
  uncommitted changes, `--commit <sha>` the file as that commit changed it.
  Markdown opens rendered unless the user set it to open as text;
  `--preview` opens it rendered either way.
- It does not take the user's focus. Add `--focus` only when the user asked
  to see the file ("show me…", "open…"); never to get their attention, which
  is what `notify` is for.

## Be a good neighbour

- You can type into, run commands in and close any pane, and rename any
  Tab, not only your own. Touch panes, Tabs and Agents you did not start
  only when the user asks; otherwise close only the panes you created
  (`abundio pane close <pane>`) and leave the rest alone. You can never
  close your own pane; exit instead.
- Do not prompt an agent the user is working with unless the user asked you
  to.
- Keep prompts self-contained: the other agent cannot see your conversation.
