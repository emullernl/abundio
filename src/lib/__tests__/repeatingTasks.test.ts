import { describe, expect, it } from "vitest";
import {
	automaticName,
	DEFAULT_TASK_SORT,
	emptyRepeatForm,
	limitsText,
	nameFieldOf,
	nextText,
	originText,
	REPEATING_NAME_MAX,
	type RepeatForm,
	type RepeatingRun,
	type RepeatingTask,
	RUN_LABEL,
	readName,
	readRepeatForm,
	readTaskSort,
	refusalText,
	repeatFormOf,
	runLengthText,
	scheduleText,
	taskMood,
	timesText,
	withEnds,
	withKind,
} from "../repeatingTasks";

const NOW = new Date(2026, 11, 23, 12, 0).getTime();
const ZONE = "Europe/Amsterdam";
const form = (change: Partial<RepeatForm>): RepeatForm => ({
	...emptyRepeatForm(ZONE),
	...change,
});
const errorOf = (change: Partial<RepeatForm>) => {
	const r = readRepeatForm(form(change), NOW);
	return r.ok ? null : r.error;
};
const readOf = (change: Partial<RepeatForm>) => {
	const r = readRepeatForm(form(change), NOW);
	if (!r.ok) throw new Error(r.error);
	return r.value;
};

const run = (change: Partial<RepeatingRun> = {}): RepeatingRun => ({
	id: 1,
	taskId: "t",
	state: "good",
	startedAt: NOW,
	endedAt: NOW + 60_000,
	reason: null,
	finalText: null,
	paneId: null,
	times: 1,
	firstStartedAt: NOW,
	...change,
});
const task = (change: Partial<RepeatingTask> = {}): RepeatingTask => ({
	id: "t",
	workspaceId: "w",
	name: "Task",
	input: "Do it",
	prompt: "Do it",
	agentId: "claude",
	targetPaneId: null,
	schedule: { kind: "interval", minutes: 60 },
	maxRuns: null,
	endsAt: null,
	timeLimitMinutes: null,
	state: "active",
	stateReason: null,
	nextAt: NOW + 5 * 60_000,
	runsStarted: 1,
	createdAt: NOW,
	createdBy: null,
	changedBy: null,
	waiting: false,
	held: false,
	lastRun: null,
	...change,
});

describe("the name", () => {
	const LONG = "Run the end-to-end tests and fix what fails";

	it("follows the text while nobody gave one", () => {
		const automatic = automaticName(LONG);
		expect(automatic.length).toBeLessThan(LONG.length);
		expect(nameFieldOf({ name: automatic, input: LONG })).toBe("");
		expect(readName("", LONG)).toEqual({ ok: true, name: automatic });
		expect(readName("  ", "Other")).toEqual({ ok: true, name: "Other" });
	});

	it("stays as typed, on one line", () => {
		expect(nameFieldOf({ name: "Nightly", input: LONG })).toBe("Nightly");
		expect(readName(" Nightly\t tests\u0007 ", "Other")).toEqual({
			ok: true,
			name: "Nightly tests",
		});
	});

	it("is refused when too long, counted as Rust does", () => {
		const longest = "🙂".repeat(REPEATING_NAME_MAX);
		expect(readName(longest, LONG)).toEqual({ ok: true, name: longest });
		expect(readName(`${longest}x`, LONG)).toEqual({
			ok: false,
			error: "The name is too long: use at most 200 characters.",
		});
	});
});

describe("readTaskSort", () => {
	it("keeps a known sort and falls back to the default", () => {
		const sort = { by: "status", reversed: true };
		expect(readTaskSort(sort)).toEqual(sort);
		expect(readTaskSort({ by: "name", reversed: "yes" })).toEqual({
			by: "name",
			reversed: false,
		});
		for (const wrong of [undefined, null, 3, "name", { by: "size" }])
			expect(readTaskSort(wrong)).toEqual(DEFAULT_TASK_SORT);
	});
});

describe("readRepeatForm", () => {
	it("reads the three schedules", () => {
		expect(
			readOf({ kind: "interval", every: "2", unit: "hours" }).schedule,
		).toEqual({ kind: "interval", minutes: 120 });
		expect(readOf({ kind: "backToBack" }).schedule).toEqual({
			kind: "backToBack",
			pauseMinutes: 0,
		});
		expect(
			readOf({ kind: "times", days: [5, 0, 1], time: "9:05" }).schedule,
		).toEqual({
			kind: "times",
			days: [0, 1, 5],
			time: "09:05",
			timeZone: ZONE,
		});
	});

	it("refuses a wrong interval, pause, weekday or time", () => {
		expect(errorOf({ kind: "interval", every: "0" })).toMatch(/1 minute/);
		expect(errorOf({ kind: "interval", every: "0.5" })).toMatch(/number/);
		expect(errorOf({ kind: "interval", every: "" })).toMatch(/number/);
		expect(errorOf({ kind: "interval", every: "29", unit: "days" })).toMatch(
			/4 weeks/,
		);
		expect(errorOf({ kind: "backToBack", pause: "-1" })).toMatch(/minutes/);
		expect(errorOf({ kind: "times", days: [] })).toMatch(/weekday/);
		expect(errorOf({ kind: "times", time: "25:00" })).toMatch(/HH:MM/);
	});

	const office = {
		days: [1, 2, 3, 4, 5],
		from: "09:00",
		to: "18:00",
		timeZone: ZONE,
	};

	it("reads working hours, for an interval and back-to-back only", () => {
		expect(readOf({ kind: "interval", hoursOn: true }).schedule).toEqual({
			kind: "interval",
			minutes: 60,
			hours: office,
		});
		const night = { hoursDays: [5, 0], hoursFrom: "22:00", hoursTo: "6:00" };
		expect(
			readOf({ kind: "backToBack", hoursOn: true, ...night }).schedule,
		).toEqual({
			kind: "backToBack",
			pauseMinutes: 0,
			hours: { days: [0, 5], from: "22:00", to: "06:00", timeZone: ZONE },
		});
		// Off, or with a set time, they say nothing, right or wrong.
		const off = { hoursDays: [], hoursFrom: "x" };
		expect(readOf({ kind: "interval", ...off }).schedule).toEqual({
			kind: "interval",
			minutes: 60,
		});
		expect(
			readOf({ kind: "times", hoursOn: true, ...off }).schedule,
		).not.toHaveProperty("hours");
	});

	it("refuses working hours that can never be", () => {
		const on = { kind: "interval", hoursOn: true } as const;
		expect(errorOf({ ...on, hoursDays: [] })).toMatch(/weekday/);
		expect(errorOf({ ...on, hoursFrom: "" })).toMatch(/HH:MM/);
		expect(errorOf({ ...on, hoursTo: "24:00" })).toMatch(/HH:MM/);
		expect(errorOf({ ...on, hoursFrom: "9:00", hoursTo: "09:00" })).toMatch(
			/another time/,
		);
	});

	it("shows saved working hours as they were typed, in their own zone", () => {
		const hours = { ...office, days: [1, 3], timeZone: "Asia/Tokyo" };
		for (const schedule of [
			{ kind: "interval", minutes: 30, hours },
			{ kind: "backToBack", pauseMinutes: 5, hours },
		] as const) {
			const again = readRepeatForm(repeatFormOf(task({ schedule })), NOW);
			expect(again).toMatchObject({ ok: true, value: { schedule } });
		}
		expect(repeatFormOf(task()).hoursOn).toBe(false);
	});

	it("does not carry a time zone from working hours to a set time", () => {
		const there = form({ kind: "interval", timeZone: "Asia/Tokyo" });
		expect(withKind(there, "backToBack", ZONE).timeZone).toBe("Asia/Tokyo");
		const times = withKind(there, "times", ZONE);
		expect([times.kind, times.timeZone]).toEqual(["times", ZONE]);
	});

	it("reads the limits, and refuses an end in the past", () => {
		const v = readOf({
			kind: "backToBack",
			maxRuns: "3",
			timeLimit: "30",
			ends: "date",
			endDate: "2026-12-24",
		});
		expect(v.maxRuns).toBe(3);
		expect(v.timeLimitMinutes).toBe(30);
		// A date alone means the end of that day.
		expect(v.endsAt).toBe(new Date(2026, 11, 24, 23, 59).getTime());
		const kind = "backToBack" as const;
		const ends = "date" as const;
		expect(errorOf({ kind, ends, endDate: "2026-12-22" })).toMatch(/past/);
		expect(
			errorOf({ kind, ends, endDate: "2026-12-23", endTime: "11:59" }),
		).toMatch(/past/);
		expect(errorOf({ kind, ends, endDate: "2027-04-31" })).toMatch(/date/);
		expect(errorOf({ kind, ends, endTime: "10:00" })).toMatch(/end date/);
		expect(errorOf({ kind, maxRuns: "0" })).toMatch(/at least 1/);
		expect(errorOf({ kind, timeLimit: "x" })).toMatch(/1 minute/);
	});

	it("has no end by default, and none with a date left over", () => {
		expect(emptyRepeatForm(ZONE).ends).toBe("never");
		expect(readOf({ kind: "backToBack" }).endsAt).toBeNull();
		expect(
			readOf({ kind: "backToBack", endDate: "2020-01-01", endTime: "x" })
				.endsAt,
		).toBeNull();
		expect(errorOf({ kind: "backToBack", ends: "date" })).toMatch(/end date/);
	});

	it("starts an end one week ahead, and keeps one filled in", () => {
		const end = withEnds(form({}), "date", NOW);
		expect([end.ends, end.endDate, end.endTime]).toEqual([
			"date",
			"2026-12-30",
			"23:59",
		]);
		const late = new Date(2027, 0, 28, 23, 30).getTime();
		expect(withEnds(form({}), "date", late).endDate).toBe("2027-02-04");
		const own = { ...end, endDate: "2027-03-01", endTime: "" };
		const back = withEnds(withEnds(own, "never", NOW), "date", NOW);
		expect(back).toEqual(own);
	});

	it("opens a saved task on its end choice", () => {
		expect(repeatFormOf(task()).ends).toBe("never");
		const at = new Date(2027, 0, 5, 10, 0).getTime();
		expect(repeatFormOf(task({ endsAt: at }))).toMatchObject({
			ends: "date",
			endDate: "2027-01-05",
			endTime: "10:00",
		});
	});

	it("shows a saved task as it was typed", () => {
		const saved = {
			...task(),
			...readOf({
				kind: "times",
				days: [1, 3],
				time: "08:30",
				maxRuns: "4",
				ends: "date",
				endDate: "2027-01-05",
				endTime: "10:00",
			}),
		};
		const again = readRepeatForm(repeatFormOf(saved), NOW);
		expect(again).toEqual({
			ok: true,
			value: {
				schedule: saved.schedule,
				maxRuns: 4,
				endsAt: saved.endsAt,
				timeLimitMinutes: null,
			},
		});
		const daily = repeatFormOf(
			task({ schedule: { kind: "interval", minutes: 2880 } }),
		);
		expect([daily.every, daily.unit]).toEqual(["2", "days"]);
	});
});

describe("texts", () => {
	it("says a schedule", () => {
		expect(scheduleText({ kind: "interval", minutes: 60 })).toBe("Every hour");
		expect(scheduleText({ kind: "interval", minutes: 90 })).toBe(
			"Every 90 minutes",
		);
		expect(scheduleText({ kind: "backToBack", pauseMinutes: 0 })).toBe(
			"Back-to-back",
		);
		expect(scheduleText({ kind: "backToBack", pauseMinutes: 5 })).toBe(
			"Back-to-back, 5 minutes apart",
		);
		const at = (days: number[], zone = ZONE) =>
			scheduleText(
				{ kind: "times", days, time: "09:00", timeZone: zone },
				ZONE,
			);
		expect(at([1, 2, 3, 4, 5])).toBe("Weekdays at 09:00");
		expect(at([0, 1, 2, 3, 4, 5, 6])).toBe("Every day at 09:00");
		expect(at([0, 3])).toBe("Wed, Sun at 09:00");
		expect(at([0, 6], "Asia/Tokyo")).toBe("Weekends at 09:00 (Asia/Tokyo)");
	});

	it("says the working hours", () => {
		const hours = (days: number[], timeZone = ZONE) => ({
			days,
			from: "09:00",
			to: "18:00",
			timeZone,
		});
		const every = (days: number[], zone = ZONE) =>
			scheduleText(
				{ kind: "interval", minutes: 30, hours: hours(days, zone) },
				ZONE,
			);
		expect(every([1, 2, 3, 4, 5])).toBe(
			"Every 30 minutes, weekdays 09:00–18:00",
		);
		expect(every([0, 1, 2, 3, 4, 5, 6])).toBe(
			"Every 30 minutes, every day 09:00–18:00",
		);
		expect(every([1, 3])).toBe("Every 30 minutes, Mon, Wed 09:00–18:00");
		expect(every([0, 6], "Asia/Tokyo")).toBe(
			"Every 30 minutes, weekends 09:00–18:00 (Asia/Tokyo)",
		);
		expect(
			scheduleText(
				{ kind: "backToBack", pauseMinutes: 5, hours: hours([5]) },
				ZONE,
			),
		).toBe("Back-to-back, 5 minutes apart, Fri 09:00–18:00");
	});

	it("says when the next run comes, or why none does", () => {
		expect(nextText(task(), NOW)).toBe("Next run in 5 min");
		expect(nextText(task({ nextAt: NOW + 3 * 3_600_000 }), NOW)).toBe(
			"Next run 15:00",
		);
		expect(nextText(task({ nextAt: NOW - 1 }), NOW)).toBe("Next run now");
		expect(nextText(task({ nextAt: NOW - 1, held: true }), NOW)).toBe(
			"Next run when its agent is free",
		);
		expect(nextText(task({ nextAt: null }), NOW)).toMatch(/when this one ends/);
		expect(nextText(task({ state: "paused" }), NOW)).toBe("Paused by you");
		expect(
			nextText(
				task({ state: "ended", stateReason: "All 5 runs are done" }),
				NOW,
			),
		).toBe("All 5 runs are done");
	});

	it("says the limits, the mood and a run's length", () => {
		expect(
			limitsText(
				task({ maxRuns: 10, runsStarted: 3, timeLimitMinutes: 45 }),
				NOW,
			),
		).toBe("3 of 10 runs · at most 45 minutes per run");
		expect(taskMood(task({ lastRun: run({ state: "running" }) }))).toBe(
			"running",
		);
		expect(
			taskMood(task({ waiting: true, lastRun: run({ state: "running" }) })),
		).toBe("waiting");
		expect(taskMood(task({ state: "paused", lastRun: run() }))).toBe("paused");
		expect(runLengthText(run({ endedAt: NOW + 45_000 }), NOW)).toBe("45 s");
		expect(runLengthText(run({ endedAt: NOW + 65 * 60_000 }), NOW)).toBe(
			"1 h 5 min",
		);
		expect(runLengthText(run({ endedAt: null }), NOW + 120_000)).toBe("2 min");
		expect(runLengthText(run({ state: "skipped" }), NOW)).toBe("");
	});

	it("says how many Runs with nothing to do a line stands for", () => {
		expect(RUN_LABEL.nothingToDo).toBe("Nothing to do");
		const line = run({
			state: "nothingToDo",
			startedAt: NOW,
			times: 12,
			firstStartedAt: NOW - 3 * 3_600_000,
		});
		expect(timesText(line, NOW)).toBe("12 times since 09:00");
		expect(runLengthText(line, NOW)).toBe("1 min");
		expect(timesText(run({ state: "nothingToDo" }), NOW)).toBe("");
	});

	it("shows a refusal without its prefix", () => {
		expect(refusalText("Invalid operation: the end is in the past")).toBe(
			"The end is in the past",
		);
	});
});

describe("originText", () => {
	it("names only the Agents that made or changed a task", () => {
		expect(originText(task())).toBeNull();
		expect(originText(task({ createdBy: "Claude 2" }))).toBe(
			"Made by Claude 2",
		);
		expect(originText(task({ changedBy: "Codex 1" }))).toBe(
			"Changed by Codex 1",
		);
		expect(
			originText(task({ createdBy: "Claude 2", changedBy: "Codex 1" })),
		).toBe("Made by Claude 2 · changed by Codex 1");
	});
});
