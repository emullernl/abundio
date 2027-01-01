// Pure rules and texts of **Repeating tasks** (ADR-0103): the New task form's
// Repeat part, and how a schedule, a state and a Run read in the overview.
// The Host decides when a Run starts; nothing here does.

import { stripControlChars } from "./promptActions";
import { taskTabName } from "./taskPrompt";

/** **Working hours** (ADR-0107): Runs start by themselves only from `from` up
 *  to `to` ("HH:MM") on `days` (0 = Sunday), by the clock in `timeZone`. A `to`
 *  before `from` is on the next day. */
export interface WorkingHours {
	days: number[];
	from: string;
	to: string;
	timeZone: string;
}

export type RepeatSchedule =
	| { kind: "interval"; minutes: number; hours?: WorkingHours }
	| { kind: "backToBack"; pauseMinutes: number; hours?: WorkingHours }
	/** Weekdays 0 (Sunday) to 6, at `time` ("HH:MM") in `timeZone`. */
	| { kind: "times"; days: number[]; time: string; timeZone: string };

export type RunState =
	| "running"
	| "good"
	/** Its Agent found no work and asked to wait. */
	| "nothingToDo"
	| "failed"
	| "stopped"
	| "interrupted"
	| "skipped";

export interface RepeatingRun {
	id: number;
	taskId: string;
	state: RunState;
	startedAt: number;
	endedAt: number | null;
	reason: string | null;
	finalText: string | null;
	paneId: string | null;
	/** How many Runs in a row with nothing to do this line stands for; 1 for
	 *  any other. The rest of the line is about the newest. */
	times: number;
	/** When the first of them started. */
	firstStartedAt: number;
}

/** Whether a Run in `state` ended well, so that it asks for nobody. */
export const endedWell = (state: RunState) =>
	state === "good" || state === "nothingToDo";

/** What New task sends to make or change one. */
export interface RepeatingTaskInput {
	name: string;
	/** The user's own words. */
	input: string;
	/** What the Agent gets: `input` through the Task template when saved. */
	prompt: string;
	agentId: string;
	/** An existing Agent's pane; `null`: a new Tab for each Run. */
	targetPaneId: string | null;
	schedule: RepeatSchedule;
	maxRuns: number | null;
	endsAt: number | null;
	timeLimitMinutes: number | null;
}

export interface RepeatingTask extends RepeatingTaskInput {
	id: string;
	workspaceId: string;
	state: "active" | "paused" | "ended";
	stateReason: string | null;
	nextAt: number | null;
	runsStarted: number;
	createdAt: number;
	/** The Agent that made it, and the one that changed it last, by the handle
	 *  it had then; `null`: the user. */
	createdBy: string | null;
	changedBy: string | null;
	/** Its current Run's Agent asks the user something. */
	waiting: boolean;
	/** It is due, and the existing Agent it uses is not free yet. */
	held: boolean;
	/** The Run going on, else the newest one, without its final text. */
	lastRun: RepeatingRun | null;
}

export type RepeatingAction = "pause" | "resume" | "runNow" | "stop" | "delete";

/** Something the Host wants the user told once. */
export interface RepeatingNotice {
	taskId: string;
	workspaceId: string;
	paneId: string | null;
	text: string;
}

// ── The name ──

/** The longest name, in Unicode characters: `NAME_MAX` in Rust's
 *  `repeating_store.rs`. */
export const REPEATING_NAME_MAX = 200;

/** The name a task gets from its text when nobody gives it one. */
export const automaticName = (input: string): string =>
	taskTabName({ kind: "text", input });

/** What the Name field starts with when `task` is edited: empty for an
 *  automatic name, so that it goes on following the text. Nothing records
 *  where a name came from: one typed that equals the automatic one counts as
 *  automatic, and an automatic one left behind when an Agent changed the text
 *  counts as typed. */
export function nameFieldOf(
	task: Pick<RepeatingTaskInput, "name" | "input">,
): string {
	return task.name === automaticName(task.input) ? "" : task.name;
}

export type NameRead =
	| { ok: true; name: string }
	| { ok: false; error: string };

/** The name to save: the one typed, else the automatic one of `input`. */
export function readName(typed: string, input: string): NameRead {
	const name = stripControlChars(typed.replace(/\s+/g, " ")).trim();
	if ([...name].length > REPEATING_NAME_MAX)
		return {
			ok: false,
			error: `The name is too long: use at most ${REPEATING_NAME_MAX} characters.`,
		};
	return { ok: true, name: name || automaticName(input) };
}

// ── The overview's order ──

export const TASK_SORTS = [
	"name",
	"lastRun",
	"nextRun",
	"status",
	"workspace",
] as const;
export type TaskSortBy = (typeof TASK_SORTS)[number];

/** How the overview is sorted: a saved setting. */
export interface TaskSort {
	by: TaskSortBy;
	/** Against the usual order of `by`. */
	reversed: boolean;
}

export const DEFAULT_TASK_SORT: TaskSort = { by: "name", reversed: false };

/** A stored sort; anything unknown is the default one. */
export function readTaskSort(value: unknown): TaskSort {
	const { by, reversed } = (value ?? {}) as Partial<TaskSort>;
	return by && TASK_SORTS.includes(by)
		? { by, reversed: reversed === true }
		: DEFAULT_TASK_SORT;
}

// ── The form ──

export type RepeatKind = "none" | RepeatSchedule["kind"];
export type IntervalUnit = "minutes" | "hours" | "days";
export type RepeatEnds = "never" | "date";

/** The Repeat part of New task as typed. */
export interface RepeatForm {
	kind: RepeatKind;
	every: string;
	unit: IntervalUnit;
	/** Minutes between two back-to-back Runs; empty for none. */
	pause: string;
	days: number[];
	time: string;
	/** Of the set time, or of the working hours. */
	timeZone: string;
	/** Whether an interval or back-to-back task has working hours; the three
	 *  after it count only then. */
	hoursOn: boolean;
	hoursDays: number[];
	hoursFrom: string;
	hoursTo: string;
	maxRuns: string;
	/** Whether it has an end date; `endDate` and `endTime` count only then. */
	ends: RepeatEnds;
	endDate: string;
	endTime: string;
	/** Minutes. */
	timeLimit: string;
}

export function localTimeZone(): string {
	return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
}

export function emptyRepeatForm(timeZone = localTimeZone()): RepeatForm {
	return {
		kind: "none",
		every: "1",
		unit: "hours",
		pause: "",
		days: [1, 2, 3, 4, 5],
		time: "09:00",
		timeZone,
		hoursOn: false,
		hoursDays: [1, 2, 3, 4, 5],
		hoursFrom: "09:00",
		hoursTo: "18:00",
		maxRuns: "",
		ends: "never",
		endDate: "",
		endTime: "",
		timeLimit: "",
	};
}

const UNIT_MINUTES: Record<IntervalUnit, number> = {
	minutes: 1,
	hours: 60,
	days: 1440,
};
/** The longest interval or pause: 4 weeks (as in Rust). */
export const MAX_REPEAT_MINUTES = 28 * 1440;

const pad = (n: number) => String(n).padStart(2, "0");

/** `at`'s day as a date field holds it, in this computer's time. */
const dateField = (at: Date) =>
	`${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;

/** `form` with its end choice changed. An end without a date yet starts one
 *  week from `now`, at the end of that day; one filled in before is kept. */
export function withEnds(
	form: RepeatForm,
	ends: RepeatEnds,
	now: number,
): RepeatForm {
	if (ends === "never" || form.endDate.trim()) return { ...form, ends };
	const day = new Date(now);
	day.setDate(day.getDate() + 7);
	return {
		...form,
		ends,
		endDate: dateField(day),
		endTime: form.endTime || "23:59",
	};
}

/** `form` repeating in another way. A set time and working hours each start in
 *  this computer's time zone, never in the other's. */
export function withKind(
	form: RepeatForm,
	kind: RepeatKind,
	here = localTimeZone(),
): RepeatForm {
	const same = (kind === "times") === (form.kind === "times");
	return { ...form, kind, timeZone: same ? form.timeZone : here };
}

/** The form that shows `task`, to change it. */
export function repeatFormOf(task: RepeatingTaskInput): RepeatForm {
	const form = emptyRepeatForm();
	const s = task.schedule;
	form.kind = s.kind;
	if (s.kind === "interval") {
		form.unit =
			s.minutes % 1440 === 0
				? "days"
				: s.minutes % 60 === 0
					? "hours"
					: "minutes";
		form.every = String(s.minutes / UNIT_MINUTES[form.unit]);
	} else if (s.kind === "backToBack") {
		form.pause = s.pauseMinutes ? String(s.pauseMinutes) : "";
	} else {
		form.days = [...s.days];
		form.time = s.time;
		form.timeZone = s.timeZone;
	}
	if (s.kind !== "times" && s.hours) {
		form.hoursOn = true;
		form.hoursDays = [...s.hours.days];
		form.hoursFrom = s.hours.from;
		form.hoursTo = s.hours.to;
		form.timeZone = s.hours.timeZone;
	}
	form.maxRuns = task.maxRuns === null ? "" : String(task.maxRuns);
	form.timeLimit =
		task.timeLimitMinutes === null ? "" : String(task.timeLimitMinutes);
	if (task.endsAt !== null) {
		const d = new Date(task.endsAt);
		form.ends = "date";
		form.endDate = dateField(d);
		form.endTime = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
	}
	return form;
}

export type RepeatRead =
	| {
			ok: true;
			value: Pick<
				RepeatingTaskInput,
				"schedule" | "maxRuns" | "endsAt" | "timeLimitMinutes"
			>;
	  }
	| { ok: false; error: string };

const wrong = (error: string): RepeatRead => ({ ok: false, error });

/** A whole number written in `text`, or `null`. */
function whole(text: string): number | null {
	const t = text.trim();
	return /^\d{1,9}$/.test(t) ? Number(t) : null;
}

const timeText = (t: { h: number; m: number }) => `${pad(t.h)}:${pad(t.m)}`;

/** The working hours of the form, what is wrong with them, or `undefined`. */
function readHours(form: RepeatForm): WorkingHours | string | undefined {
	if (!form.hoursOn) return undefined;
	if (form.hoursDays.length === 0)
		return "Choose at least one weekday for the working hours.";
	const from = readTime(form.hoursFrom);
	const to = readTime(form.hoursTo);
	if (!from || !to) return "Fill in the working hours as HH:MM.";
	if (timeText(from) === timeText(to))
		return "The working hours must end at another time than they start.";
	return {
		days: [...form.hoursDays].sort((a, b) => a - b),
		from: timeText(from),
		to: timeText(to),
		timeZone: form.timeZone,
	};
}

/** "9:5" is no time, "9:05" and "09:05" are. */
function readTime(text: string): { h: number; m: number } | null {
	const m = /^(\d{1,2}):(\d{2})(?::\d{2})?$/.exec(text.trim());
	if (!m || Number(m[1]) > 23 || Number(m[2]) > 59) return null;
	return { h: Number(m[1]), m: Number(m[2]) };
}

/** The end of a day, or the time given on it, in this computer's time. */
function readEnd(date: string, time: string): number | null {
	const d = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(date.trim());
	const t = time.trim() ? readTime(time) : { h: 23, m: 59 };
	if (!d || !t) return null;
	const [y, mo, day] = [Number(d[1]), Number(d[2]), Number(d[3])];
	const at = new Date(y, mo - 1, day, t.h, t.m);
	// 31 April would silently become 1 May.
	if (at.getMonth() !== mo - 1 || at.getDate() !== day) return null;
	return at.getTime();
}

/** What the form says, or the first thing wrong with it. */
export function readRepeatForm(form: RepeatForm, now: number): RepeatRead {
	let schedule: RepeatSchedule;
	if (form.kind === "interval") {
		const n = whole(form.every);
		if (n === null) return wrong("Fill in how often it runs, as a number.");
		const minutes = n * UNIT_MINUTES[form.unit];
		if (minutes < 1) return wrong("The shortest interval is 1 minute.");
		if (minutes > MAX_REPEAT_MINUTES)
			return wrong("The longest interval is 4 weeks.");
		schedule = { kind: "interval", minutes };
	} else if (form.kind === "backToBack") {
		const pauseMinutes = form.pause.trim() ? whole(form.pause) : 0;
		if (pauseMinutes === null)
			return wrong("Fill in the pause in minutes, or leave it empty.");
		if (pauseMinutes > MAX_REPEAT_MINUTES)
			return wrong("The longest pause is 4 weeks.");
		schedule = { kind: "backToBack", pauseMinutes };
	} else if (form.kind === "times") {
		if (form.days.length === 0) return wrong("Choose at least one weekday.");
		const t = readTime(form.time);
		if (!t) return wrong("Fill in the time as HH:MM.");
		schedule = {
			kind: "times",
			days: [...form.days].sort((a, b) => a - b),
			time: timeText(t),
			timeZone: form.timeZone,
		};
	} else {
		return wrong("Choose how it repeats.");
	}
	if (schedule.kind !== "times") {
		const hours = readHours(form);
		if (typeof hours === "string") return wrong(hours);
		if (hours) schedule.hours = hours;
	}

	const maxRuns = form.maxRuns.trim() ? whole(form.maxRuns) : null;
	if (form.maxRuns.trim() && !maxRuns)
		return wrong("The maximum number of runs is at least 1.");
	const timeLimitMinutes = form.timeLimit.trim() ? whole(form.timeLimit) : null;
	if (form.timeLimit.trim() && !timeLimitMinutes)
		return wrong("The time limit is at least 1 minute.");
	let endsAt: number | null = null;
	if (form.ends === "date") {
		if (!form.endDate.trim()) return wrong("Choose the end date.");
		endsAt = readEnd(form.endDate, form.endTime);
		if (endsAt === null)
			return wrong("Fill in the end as a date and, if you like, a time.");
		if (endsAt <= now) return wrong("The end is in the past.");
	}
	return { ok: true, value: { schedule, maxRuns, endsAt, timeLimitMinutes } };
}

// ── Texts ──

/** Monday first, as the form shows them. */
export const WEEKDAYS: readonly { day: number; short: string; name: string }[] =
	[
		{ day: 1, short: "Mon", name: "Monday" },
		{ day: 2, short: "Tue", name: "Tuesday" },
		{ day: 3, short: "Wed", name: "Wednesday" },
		{ day: 4, short: "Thu", name: "Thursday" },
		{ day: 5, short: "Fri", name: "Friday" },
		{ day: 6, short: "Sat", name: "Saturday" },
		{ day: 0, short: "Sun", name: "Sunday" },
	];

const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

function minutesText(minutes: number): string {
	if (minutes % 1440 === 0) return count(minutes / 1440, "day");
	if (minutes % 60 === 0) return count(minutes / 60, "hour");
	return count(minutes, "minute");
}

function daysText(days: readonly number[]): string {
	const has = new Set(days);
	if (has.size === 7) return "Every day";
	const work = [1, 2, 3, 4, 5].every((d) => has.has(d));
	if (work && has.size === 5) return "Weekdays";
	if (has.size === 2 && has.has(0) && has.has(6)) return "Weekends";
	return WEEKDAYS.filter((w) => has.has(w.day))
		.map((w) => w.short)
		.join(", ");
}

/** ", weekdays 09:00–18:00", or nothing. */
function hoursText(hours: WorkingHours | undefined, here: string): string {
	if (!hours) return "";
	// "Mon, Wed" keeps its capitals.
	const days = daysText(hours.days).replace(/^(Every|Week)/, (w) =>
		w.toLowerCase(),
	);
	return `, ${days} ${hours.from}–${hours.to}${zoneText(hours.timeZone, here)}`;
}

const zoneText = (zone: string, here: string) =>
	zone === here ? "" : ` (${zone})`;

/** "Every 2 hours, weekdays 09:00–18:00", "Weekdays at 09:00". Names the time zone when it is not
 *  `here`. */
export function scheduleText(
	s: RepeatSchedule,
	here = localTimeZone(),
): string {
	if (s.kind === "interval") {
		const every = minutesText(s.minutes);
		return `Every ${every.startsWith("1 ") ? every.slice(2) : every}${hoursText(s.hours, here)}`;
	}
	if (s.kind === "backToBack") {
		const pause = s.pauseMinutes
			? `, ${minutesText(s.pauseMinutes)} apart`
			: "";
		return `Back-to-back${pause}${hoursText(s.hours, here)}`;
	}
	return `${daysText(s.days)} at ${s.time}${zoneText(s.timeZone, here)}`;
}

/** "Mon 5 Jan, 09:00", or only the time for a moment on `now`'s day. */
export function momentText(at: number, now: number): string {
	const d = new Date(at);
	const n = new Date(now);
	const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
	if (d.toDateString() === n.toDateString()) return time;
	const day = d.toLocaleDateString("en-GB", {
		weekday: "short",
		day: "numeric",
		month: "short",
		...(d.getFullYear() !== n.getFullYear() && { year: "numeric" }),
	});
	return `${day}, ${time}`;
}

/** The limits of a task: "3 of 10 runs · until Mon 5 Jan, 09:00 · …". */
export function limitsText(task: RepeatingTask, now: number): string {
	const parts = [
		task.maxRuns === null
			? count(task.runsStarted, "run")
			: `${task.runsStarted} of ${count(task.maxRuns, "run")}`,
	];
	if (task.endsAt !== null) parts.push(`until ${momentText(task.endsAt, now)}`);
	if (task.timeLimitMinutes !== null)
		parts.push(`at most ${minutesText(task.timeLimitMinutes)} per run`);
	return parts.join(" · ");
}

/** How a task is doing, for its pill in the overview. */
export type TaskMood = "running" | "waiting" | "active" | "paused" | "ended";

export function taskMood(task: RepeatingTask): TaskMood {
	if (task.lastRun?.state === "running")
		return task.waiting ? "waiting" : "running";
	return task.state;
}

export const MOOD_LABEL: Record<TaskMood, string> = {
	running: "Running",
	waiting: "Waiting for you",
	active: "Active",
	paused: "Paused",
	ended: "Ended",
};

/** Which Agents had a hand in it; `null`: none, only the user. */
export function originText(
	task: Pick<RepeatingTask, "createdBy" | "changedBy">,
): string | null {
	const { createdBy, changedBy } = task;
	if (createdBy && changedBy)
		return `Made by ${createdBy} · changed by ${changedBy}`;
	if (createdBy) return `Made by ${createdBy}`;
	return changedBy ? `Changed by ${changedBy}` : null;
}

/** When its next Run comes, or why none does. */
export function nextText(task: RepeatingTask, now: number): string {
	if (task.state !== "active")
		return (
			task.stateReason ?? (task.state === "paused" ? "Paused by you" : "Ended")
		);
	if (task.held) return "Next run when its agent is free";
	if (task.nextAt === null) return "Next run when this one ends";
	const left = task.nextAt - now;
	if (left <= 30_000) return "Next run now";
	const minutes = Math.round(left / 60_000);
	if (minutes < 60) return `Next run in ${Math.max(1, minutes)} min`;
	return `Next run ${momentText(task.nextAt, now)}`;
}

export const RUN_LABEL: Record<RunState, string> = {
	running: "Running",
	good: "Good",
	nothingToDo: "Nothing to do",
	failed: "Failed",
	stopped: "Stopped",
	interrupted: "Interrupted",
	skipped: "Skipped",
};

/** "12 times since 03:10", for a line that stands for several Runs. */
export function timesText(run: RepeatingRun, now: number): string {
	if (run.times < 2) return "";
	return `${run.times} times since ${momentText(run.firstStartedAt, now)}`;
}

/** "45 s", "12 min", "1 h 5 min": how long a Run took (or takes). */
export function runLengthText(run: RepeatingRun, now: number): string {
	if (run.state === "skipped") return "";
	const s = Math.max(
		0,
		Math.round(((run.endedAt ?? now) - run.startedAt) / 1000),
	);
	if (s < 60) return `${s} s`;
	const min = Math.floor(s / 60);
	if (min < 60) return `${min} min`;
	return min % 60
		? `${Math.floor(min / 60)} h ${min % 60} min`
		: `${min / 60} h`;
}

/** A backend's refusal as shown to the user. */
export function refusalText(e: unknown): string {
	const text = String(e).replace(/^(Error: )?(Invalid operation: )?/i, "");
	return text.charAt(0).toUpperCase() + text.slice(1);
}
