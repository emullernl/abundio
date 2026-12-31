import { describe, expect, it } from "vitest";
import type {
	RepeatingRun,
	RepeatingTask,
	TaskSortBy,
} from "../../../lib/repeatingTasks";
import {
	directionLabel,
	filterSections,
	livePicks,
	sortTasks,
	type TaskSection,
	taskWorkspaceOptions,
} from "../taskList";

const NOW = 1_000_000;

const task = (
	id: string,
	change: Partial<RepeatingTask> = {},
): RepeatingTask => ({
	id,
	workspaceId: "w1",
	name: id,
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
	nextAt: null,
	runsStarted: 0,
	createdAt: 0,
	createdBy: null,
	changedBy: null,
	waiting: false,
	held: false,
	lastRun: null,
	...change,
});
const ran = (
	startedAt: number,
	state: RepeatingRun["state"] = "good",
): Partial<RepeatingTask> => ({
	lastRun: {
		id: startedAt,
		taskId: "",
		state,
		startedAt,
		endedAt: null,
		reason: null,
		finalText: null,
		paneId: null,
		times: 1,
		firstStartedAt: startedAt,
	},
});
const section = (
	source: string,
	tasks: RepeatingTask[],
	change: Partial<TaskSection> = {},
): TaskSection => ({
	source,
	hostId: source || null,
	title: source || null,
	machine: source || "This computer",
	offline: false,
	error: undefined,
	tasks,
	...change,
});

const NAMES: Record<string, string> = { w1: "beta", w2: "Alpha", w3: "beta" };
const ids = (tasks: RepeatingTask[], by: TaskSortBy, reversed = false) =>
	sortTasks(tasks, { by, reversed }, (w) => NAMES[w], NOW).map((t) => t.id);

describe("sortTasks", () => {
	it("sorts names in natural order, whatever their case", () => {
		const tasks = [
			task("c", { name: "check 10" }),
			task("z", { name: "Zoo" }),
			task("b", { name: "Check 9" }),
			task("a", { name: "apples" }),
		];
		expect(ids(tasks, "name")).toEqual(["a", "b", "c", "z"]);
		expect(ids(tasks, "name", true)).toEqual(["z", "c", "b", "a"]);
	});

	it("sorts by the last run's start, never-run ones last both ways", () => {
		const tasks = [
			task("never"),
			task("old", ran(10)),
			task("going", ran(30, "running")),
			task("mid", ran(20)),
		];
		expect(ids(tasks, "lastRun")).toEqual(["going", "mid", "old", "never"]);
		expect(ids(tasks, "lastRun", true)).toEqual([
			"old",
			"mid",
			"going",
			"never",
		]);
	});

	it("sorts by the next run: due counts as now, none comes last", () => {
		const tasks = [
			task("paused", { state: "paused", nextAt: NOW + 1 }),
			task("later", { nextAt: NOW + 500 }),
			task("none"),
			task("soon", { nextAt: NOW + 5 }),
			task("held", { held: true }),
			task("due", { nextAt: NOW - 900 }),
		];
		expect(ids(tasks, "nextRun")).toEqual([
			"due",
			"held",
			"soon",
			"later",
			"none",
			"paused",
		]);
		expect(ids(tasks, "nextRun", true)).toEqual([
			"later",
			"soon",
			"due",
			"held",
			"none",
			"paused",
		]);
	});

	it("sorts by status, those that need the user first", () => {
		const tasks = [
			task("ended", { state: "ended" }),
			task("active"),
			task("waiting", { ...ran(1, "running"), waiting: true }),
			task("paused", { state: "paused" }),
			task("running", ran(1, "running")),
		];
		const usual = ["waiting", "running", "active", "paused", "ended"];
		expect(ids(tasks, "status")).toEqual(usual);
		expect(ids(tasks, "status", true)).toEqual([...usual].reverse());
	});

	it("sorts by Workspace, two of one name kept apart", () => {
		const tasks = [
			task("1", { workspaceId: "w3" }),
			task("2", { workspaceId: "w1" }),
			task("3", { workspaceId: "w3" }),
			task("4", { workspaceId: "w2" }),
		];
		expect(ids(tasks, "workspace")).toEqual(["4", "2", "1", "3"]);
		expect(ids(tasks, "workspace", true)).toEqual(["1", "3", "2", "4"]);
	});

	it("breaks ties by name, date made and id, also when reversed", () => {
		const tasks = [
			task("d", { name: "b" }),
			task("c", { name: "a", createdAt: 2 }),
			task("b", { name: "a", createdAt: 1 }),
			task("a", { name: "a", createdAt: 1 }),
		];
		for (const reversed of [false, true])
			expect(ids(tasks, "status", reversed)).toEqual(["a", "b", "c", "d"]);
		expect(ids(tasks, "name", true)).toEqual(["d", "a", "b", "c"]);
	});

	it("says each direction", () => {
		expect(directionLabel({ by: "lastRun", reversed: false })).toBe(
			"newest first",
		);
		expect(directionLabel({ by: "lastRun", reversed: true })).toBe(
			"oldest first",
		);
	});
});

describe("the Workspace filter", () => {
	const own = section("", [task("1"), task("2", { workspaceId: "w2" })]);
	const box = section("Box", [task("3", { workspaceId: "w3" })]);

	it("narrows every section and hides one with nothing left", () => {
		const shown = filterSections([own, box], ["w2"]);
		expect(shown.map((s) => [s.source, s.tasks.map((t) => t.id)])).toEqual([
			["", ["2"]],
		]);
		expect(filterSections([own, box], ["w2", "w3"])).toHaveLength(2);
		expect(filterSections([own, box], [])).toEqual([own, box]);
		expect(filterSections([section("", [])], [])).toEqual([]);
	});

	it("keeps a section's read error in sight", () => {
		const [, failed] = filterSections([own, { ...box, error: "gone" }], ["w1"]);
		expect(failed).toMatchObject({ source: "Box", error: "gone", tasks: [] });
	});

	it("drops a picked Workspace without tasks", () => {
		expect(livePicks([own, box], ["w3", "left", "w1"])).toEqual(["w3", "w1"]);
	});

	it("offers only Workspaces with tasks, once each, by name", () => {
		const workspaces = [
			{ id: "w1", name: "beta 10", rootFolder: "/a/b/one" },
			{ id: "w2", name: "Beta 9", rootFolder: "/a/b/two" },
			{ id: "w4", name: "idle", rootFolder: "/a/b/idle" },
		];
		expect(
			taskWorkspaceOptions(
				[section("", [...own.tasks, task("4")])],
				workspaces,
			),
		).toEqual([
			{ key: "w2", label: "Beta 9" },
			{ key: "w1", label: "beta 10" },
		]);
	});

	it("tells Workspaces of one name apart by machine, else by folder", () => {
		const named = (id: string, rootFolder: string) => ({
			id,
			name: "app",
			rootFolder,
		});
		const a = task("1", { workspaceId: "a" });
		const b = task("2", { workspaceId: "b" });
		const c = task("3", { workspaceId: "c" });
		const all = [
			named("a", "/me/dev/app"),
			named("b", "/me/old/app"),
			named("c", "/me/dev/app"),
		];
		const hints = (sections: TaskSection[]) =>
			taskWorkspaceOptions(sections, all).map((o) => [o.key, o.hint]);
		expect(hints([section("", [a]), section("Box", [c])])).toEqual([
			["c", "Box"],
			["a", "This computer"],
		]);
		expect(hints([section("", [a, b])])).toEqual([
			["a", "…/dev/app"],
			["b", "…/old/app"],
		]);
		expect(hints([section("", [a, b]), section("Box", [c])])).toEqual([
			["c", "Box"],
			["a", "This computer · …/dev/app"],
			["b", "This computer · …/old/app"],
		]);
	});
});
