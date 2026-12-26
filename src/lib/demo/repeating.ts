/** Sample **Repeating tasks** for the demo (ADR-0103), in memory: every
 *  state a task and a Run can have. Nothing ever starts by itself. */
import type {
	RepeatingAction,
	RepeatingRun,
	RepeatingTask,
	RepeatingTaskInput,
	RunState,
} from "../repeatingTasks";
import * as fixtures from "./fixtures";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
/** The samples are told from the moment the demo starts. */
const START = Date.now();

type Stored = Omit<RepeatingTask, "waiting" | "held" | "lastRun"> & {
	waiting?: boolean;
	runs: RepeatingRun[];
};

let nextRunId = 1;

function run(
	taskId: string,
	state: RunState,
	ago: number,
	length: number | null,
	more: Partial<RepeatingRun> = {},
): RepeatingRun {
	return {
		id: nextRunId++,
		taskId,
		state,
		startedAt: START - ago,
		endedAt: length === null ? null : START - ago + length,
		reason: null,
		finalText: null,
		paneId: null,
		times: 1,
		firstStartedAt: START - ago,
		...more,
	};
}

/** The first pane of a Workspace that runs `agentId`. */
function paneOf(workspaceId: string, agentId: string): string | null {
	return (
		fixtures.panesByWorkspace[workspaceId]?.find(
			(p) => fixtures.agentPanes[p]?.agentId === agentId,
		) ?? null
	);
}

function sample(
	id: string,
	task: Partial<Stored> & Pick<Stored, "workspaceId" | "input" | "schedule">,
	name: string,
): Stored {
	return {
		id,
		name,
		prompt: task.input,
		agentId: "claude",
		targetPaneId: null,
		maxRuns: null,
		endsAt: null,
		timeLimitMinutes: null,
		state: "active",
		stateReason: null,
		nextAt: null,
		runsStarted: task.runs?.length ?? 0,
		createdAt: START - 9 * DAY,
		createdBy: null,
		changedBy: null,
		runs: [],
		...task,
	};
}

const samples = (): Stored[] => [
	sample(
		"demo-repeat-flaky",
		{
			workspaceId: "ws-acme",
			input:
				"Run the end-to-end tests. If one fails twice in a row, find out why and fix it.",
			schedule: { kind: "interval", minutes: 120 },
			nextAt: START + 47 * MIN,
			timeLimitMinutes: 45,
			runsStarted: 31,
			runs: [
				run("demo-repeat-flaky", "good", 73 * MIN, 11 * MIN, {
					finalText:
						"All 214 end-to-end tests pass.\n\nThe checkout test was flaky: it clicked Pay before the price had loaded. It now waits for the total, and passed 20 times in a row.",
				}),
				run("demo-repeat-flaky", "failed", 193 * MIN, 24 * MIN, {
					reason: "The test database did not start",
					finalText:
						"I could not run the tests: the test database container exits right after it starts (port 5433 is already in use).",
				}),
				run("demo-repeat-flaky", "skipped", 313 * MIN, 0, {
					reason: "The previous run was still going",
				}),
				run("demo-repeat-flaky", "stopped", 433 * MIN, 45 * MIN, {
					reason: "You stopped it",
				}),
				run("demo-repeat-flaky", "interrupted", 553 * MIN, 6 * MIN, {
					reason: "Abundio stopped during this run",
				}),
				run("demo-repeat-flaky", "good", 673 * MIN, 9 * MIN, {
					finalText: "All 214 end-to-end tests pass. Nothing to fix.",
				}),
			],
		},
		"Keep the end-to-end tests green",
	),
	sample(
		"demo-repeat-backlog",
		{
			workspaceId: "ws-acme",
			input: "Pick the next open item in TODO.md, build it with tests.",
			schedule: { kind: "backToBack", pauseMinutes: 5 },
			targetPaneId: paneOf("ws-acme", "claude"),
			maxRuns: 20,
			runsStarted: 8,
			runs: [
				run("demo-repeat-backlog", "running", 14 * MIN, null, {
					paneId: paneOf("ws-acme", "claude"),
				}),
				run("demo-repeat-backlog", "good", 52 * MIN, 32 * MIN, {
					finalText: "Added the empty state of the cart, with tests.",
				}),
			],
		},
		"Work through the backlog",
	),
	sample(
		"demo-repeat-issues",
		{
			workspaceId: "ws-acme",
			input:
				"Take the oldest open issue labelled ready, fix it and open a pull request.",
			schedule: { kind: "backToBack", pauseMinutes: 0 },
			nextAt: START + 8 * MIN,
			createdBy: "Claude 2",
			runsStarted: 4,
			runs: [
				run("demo-repeat-issues", "nothingToDo", 3 * MIN, MIN, {
					reason: "No open issues labelled ready",
					finalText:
						"No open issues labelled ready.\n\nTwo issues are open (#318 and #321), but both still wait for a decision.",
					times: 7,
					firstStartedAt: START - 71 * MIN,
				}),
				run("demo-repeat-issues", "good", 96 * MIN, 22 * MIN, {
					finalText:
						"Fixed #312: the cart keeps its items after signing in. Opened a pull request with a test.",
				}),
			],
		},
		"Fix issues that are ready",
	),
	sample(
		"demo-repeat-webhooks",
		{
			workspaceId: "ws-payments",
			agentId: "copilot",
			input: "Look for failed webhooks in the staging log and fix their cause.",
			schedule: { kind: "interval", minutes: 360 },
			nextAt: START + 351 * MIN,
			createdBy: "Claude 2",
			changedBy: "Codex 1",
			runsStarted: 1,
			waiting: true,
			targetPaneId: paneOf("ws-payments", "copilot"),
			runs: [
				run("demo-repeat-webhooks", "running", 9 * MIN, null, {
					paneId: paneOf("ws-payments", "copilot"),
				}),
			],
		},
		"Fix failed webhooks",
	),
	sample(
		"demo-repeat-deps",
		{
			workspaceId: "ws-infra",
			input: "Update the dependencies and open a pull request.",
			schedule: {
				kind: "times",
				days: [1, 2, 3, 4, 5],
				time: "08:30",
				timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
			},
			state: "paused",
			stateReason: "3 runs in a row failed",
			runsStarted: 12,
			runs: [
				run("demo-repeat-deps", "failed", DAY, 3 * MIN, {
					reason: "The agent did not say how it went",
				}),
			],
		},
		"Update the dependencies",
	),
	sample(
		"demo-repeat-docs",
		{
			workspaceId: "ws-docs",
			input: "Check every link in the docs and fix the broken ones.",
			schedule: { kind: "interval", minutes: 1440 },
			state: "ended",
			stateReason: "All 5 runs are done",
			maxRuns: 5,
			runsStarted: 5,
			runs: [
				run("demo-repeat-docs", "good", 2 * DAY, 7 * MIN, {
					finalText: "Checked 1,204 links. 3 were broken and are fixed.",
				}),
			],
		},
		"Check the links in the docs",
	),
];

let tasks: Stored[] = samples();

function find(id: string): Stored {
	const t = tasks.find((x) => x.id === id);
	if (!t) throw "Not found: that repeating task";
	return t;
}

const refuse = (why: string): never => {
	throw `Invalid operation: ${why}`;
};

/** When a task saved or resumed now comes next. */
function firstDue(task: RepeatingTaskInput): number {
	const s = task.schedule;
	if (s.kind === "interval") return Date.now() + s.minutes * MIN;
	if (s.kind === "backToBack")
		return Date.now() + Math.max(1, s.pauseMinutes) * MIN;
	const [h, m] = s.time.split(":").map(Number);
	const at = new Date();
	at.setHours(h, m, 0, 0);
	while (at.getTime() <= Date.now() || !s.days.includes(at.getDay()))
		at.setDate(at.getDate() + 1);
	return at.getTime();
}

export function list(): RepeatingTask[] {
	return tasks.map(({ runs, ...t }) => {
		const last = runs.find((r) => r.state === "running") ?? runs[0];
		return {
			...t,
			waiting: t.waiting ?? false,
			held: false,
			lastRun: last ? { ...last, finalText: null } : null,
		};
	});
}

export function runs(id: string): RepeatingRun[] {
	return find(id).runs.map((r) => ({ ...r }));
}

export function create(
	workspaceId: string,
	task: RepeatingTaskInput,
): RepeatingTask {
	const id = crypto.randomUUID();
	tasks = [
		{
			...task,
			id,
			workspaceId,
			state: "active",
			stateReason: null,
			nextAt: firstDue(task),
			runsStarted: 0,
			createdAt: Date.now(),
			createdBy: null,
			changedBy: null,
			runs: [],
		},
		...tasks,
	];
	return list()[0];
}

export function update(id: string, task: RepeatingTaskInput): null {
	const t = find(id);
	Object.assign(t, task, { changedBy: null });
	if (t.state === "active") t.nextAt = firstDue(t);
	return null;
}

export function act(id: string, action: RepeatingAction): null {
	const t = find(id);
	const running = t.runs.find((r) => r.state === "running");
	if (action === "delete") {
		tasks = tasks.filter((x) => x !== t);
	} else if (action === "pause") {
		t.state = "paused";
		t.stateReason = null;
		t.nextAt = null;
	} else if (action === "resume") {
		if (t.maxRuns !== null && t.runsStarted >= t.maxRuns)
			refuse("All its runs are done. Raise the maximum number of runs first");
		t.state = "active";
		t.stateReason = null;
		t.nextAt = running ? null : firstDue(t);
	} else if (action === "runNow") {
		if (running) refuse("A run of this task is going on");
		t.runsStarted += 1;
		t.runs = [
			{
				...run(t.id, "running", 0, null),
				startedAt: Date.now(),
				firstStartedAt: Date.now(),
			},
			...t.runs,
		];
	} else {
		if (!running) return refuse("No run of this task is going on");
		running.state = "stopped";
		running.reason = "You stopped it";
		running.endedAt = Date.now();
		if (t.state === "active") t.nextAt = firstDue(t);
	}
	return null;
}

/** Test-only: the samples as they were. */
export function resetForTests(): void {
	tasks = samples();
}
