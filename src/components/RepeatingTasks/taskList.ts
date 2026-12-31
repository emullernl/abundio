// Pure rules of what the Repeating tasks overview lists: its Workspace filter
// and its order.

import {
	type RepeatingTask,
	type TaskMood,
	type TaskSort,
	type TaskSortBy,
	taskMood,
} from "../../lib/repeatingTasks";
import type { WorkspaceWithTabs } from "../../lib/types";
import { type FilterOption, shortPath } from "../Statistics/statsFilter";

/** The tasks of one backend. */
export interface TaskSection {
	source: string;
	hostId: string | null;
	/** Null for this Window's own, with no heading beside it. */
	title: string | null;
	/** The machine they run on, by name. */
	machine: string;
	offline: boolean;
	error: string | undefined;
	tasks: RepeatingTask[];
}

type NamedWorkspace = Pick<WorkspaceWithTabs, "id" | "name" | "rootFolder">;

/** "Beta 2" before "beta 10". */
const { compare: compareNames } = new Intl.Collator(undefined, {
	numeric: true,
	sensitivity: "accent",
});

export const workspaceName = (
	workspaces: readonly NamedWorkspace[],
	id: string,
): string => workspaces.find((w) => w.id === id)?.name ?? "Workspace";

// ── Filter ──

/** The filter menu's rows: every Workspace with a task, by name. Those that
 *  share a name say on which machine they are, or in which folder. */
export function taskWorkspaceOptions(
	sections: readonly TaskSection[],
	workspaces: readonly NamedWorkspace[],
): FilterOption[] {
	const machines = new Map<string, string>();
	for (const s of sections)
		for (const t of s.tasks) machines.set(t.workspaceId, s.machine);
	const rows = [...machines].map(([key, machine]) => ({
		key,
		machine,
		label: workspaceName(workspaces, key),
		path: workspaces.find((w) => w.id === key)?.rootFolder ?? "",
	}));
	return rows
		.map(({ key, label, machine, path }) => {
			const twins = rows.filter((r) => r.label === label && r.key !== key);
			const hint = [
				twins.some((r) => r.machine !== machine) && machine,
				twins.some((r) => r.machine === machine) && shortPath(path),
			]
				.filter(Boolean)
				.join(" · ");
			return hint ? { key, label, hint } : { key, label };
		})
		.sort(
			(a, b) =>
				compareNames(a.label, b.label) ||
				compareNames(a.hint ?? "", b.hint ?? "") ||
				order(a.key, b.key),
		);
}

/** The picked Workspaces that still have a task. */
export function livePicks(
	sections: readonly TaskSection[],
	picked: readonly string[],
): string[] {
	return picked.filter((id) =>
		sections.some((s) => s.tasks.some((t) => t.workspaceId === id)),
	);
}

/** The sections to draw, with only the tasks of the picked Workspaces (none
 *  picked: all). One without tasks stays only for its error. */
export function filterSections(
	sections: readonly TaskSection[],
	picked: readonly string[],
): TaskSection[] {
	return sections
		.map((s) =>
			picked.length
				? { ...s, tasks: s.tasks.filter((t) => picked.includes(t.workspaceId)) }
				: s,
		)
		.filter((s) => s.tasks.length > 0 || s.error);
}

// ── Sort ──

export const SORT_LABEL: Record<TaskSortBy, string> = {
	name: "Name",
	lastRun: "Last run",
	nextRun: "Next run",
	status: "Status",
	workspace: "Workspace",
};

const DIRECTIONS: Record<TaskSortBy, readonly [string, string]> = {
	name: ["A to Z", "Z to A"],
	lastRun: ["newest first", "oldest first"],
	nextRun: ["soonest first", "latest first"],
	status: ["waiting for you first", "ended first"],
	workspace: ["A to Z", "Z to A"],
};

export const directionLabel = ({ by, reversed }: TaskSort): string =>
	DIRECTIONS[by][reversed ? 1 : 0];

const MOOD_ORDER: readonly TaskMood[] = [
	"waiting",
	"running",
	"active",
	"paused",
	"ended",
];

function order<T extends string | number>(a: T, b: T): number {
	return a < b ? -1 : a > b ? 1 : 0;
}

/** When `task` runs next; one that is due already counts as now. */
function nextRunAt(task: RepeatingTask, now: number): number | null {
	if (task.state !== "active") return null;
	if (task.held) return now;
	return task.nextAt === null ? null : Math.max(task.nextAt, now);
}

/**
 * `tasks` in the order of `sort`. Reversing turns round only the chosen
 * field: tasks without a last or next Run stay last, and equal ones go by
 * name, then by when they were made.
 */
export function sortTasks(
	tasks: readonly RepeatingTask[],
	sort: TaskSort,
	nameOf: (workspaceId: string) => string,
	now: number,
): RepeatingTask[] {
	const turn = sort.reversed ? -1 : 1;
	const byTime = (a: number | null, b: number | null, usual: 1 | -1) => {
		if (a === null || b === null)
			return Number(a === null) - Number(b === null);
		return order(a, b) * usual * turn;
	};
	const byField: Record<
		TaskSortBy,
		(a: RepeatingTask, b: RepeatingTask) => number
	> = {
		name: (a, b) => compareNames(a.name, b.name) * turn,
		lastRun: (a, b) =>
			byTime(a.lastRun?.startedAt ?? null, b.lastRun?.startedAt ?? null, -1),
		nextRun: (a, b) => byTime(nextRunAt(a, now), nextRunAt(b, now), 1),
		status: (a, b) =>
			(MOOD_ORDER.indexOf(taskMood(a)) - MOOD_ORDER.indexOf(taskMood(b))) *
			turn,
		// By id too: two Workspaces of one name do not mix.
		workspace: (a, b) =>
			(compareNames(nameOf(a.workspaceId), nameOf(b.workspaceId)) ||
				order(a.workspaceId, b.workspaceId)) * turn,
	};
	return [...tasks].sort(
		(a, b) =>
			byField[sort.by](a, b) ||
			compareNames(a.name, b.name) ||
			order(a.createdAt, b.createdAt) ||
			order(a.id, b.id),
	);
}
