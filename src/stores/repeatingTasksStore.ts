import { create } from "zustand";
import { endedWell, type RepeatingTask } from "../lib/repeatingTasks";

/** Whose tasks: this Window's own backend, or a joined Host's by its id. */
export const OWN_TASKS = "";

/**
 * This Window's copy of the **Repeating tasks** (ADR-0103) its Profile's
 * backends keep, read by `lib/repeatingTasksSync.ts`. In memory only.
 */
interface RepeatingTasksState {
	bySource: Record<string, RepeatingTask[]>;
	/** Why a backend's could not be read; what was read before stays. */
	errors: Record<string, string>;
	/** Runs that ended well whose pane went on to something else: the user typed there, a
	 *  new Turn started, or they ended before this Window first read them. */
	overRuns: ReadonlySet<number>;
	take: (source: string, tasks: RepeatingTask[]) => void;
	fail: (source: string, error: string) => void;
	drop: (source: string) => void;
	/** The user typed into `paneId`, or a new Turn started there. */
	noteNewTurn: (paneId: string) => void;
}

export const useRepeatingTasksStore = create<RepeatingTasksState>((set) => ({
	bySource: {},
	errors: {},
	overRuns: new Set(),
	take: (source, tasks) =>
		set((s) => {
			const { [source]: _, ...errors } = s.errors;
			const read = { bySource: { ...s.bySource, [source]: tasks }, errors };
			if (s.bySource[source]) return read;
			const over = tasks.flatMap(({ lastRun }) =>
				lastRun && endedWell(lastRun.state) ? [lastRun.id] : [],
			);
			return { ...read, overRuns: new Set([...s.overRuns, ...over]) };
		}),
	fail: (source, error) =>
		set((s) => ({ errors: { ...s.errors, [source]: error } })),
	drop: (source) =>
		set((s) => {
			const { [source]: _t, ...bySource } = s.bySource;
			const { [source]: _e, ...errors } = s.errors;
			return { bySource, errors };
		}),
	noteNewTurn: (paneId) =>
		set((s) => {
			for (const tasks of Object.values(s.bySource)) {
				for (const { lastRun } of tasks) {
					if (lastRun?.paneId !== paneId || !endedWell(lastRun.state)) continue;
					if (s.overRuns.has(lastRun.id)) continue;
					return { overRuns: new Set([...s.overRuns, lastRun.id]) };
				}
			}
			return s;
		}),
}));

/**
 * The panes whose finished Turn is no news: a Run goes on there, or one ended
 * well and no new Turn came after it (its Agent reports before its last Turn
 * ends). Waiting and Error still count, and a Run that ended any
 * other way does too.
 */
export function quietPanes(
	s: Pick<RepeatingTasksState, "bySource" | "overRuns">,
): Set<string> {
	const out = new Set<string>();
	for (const tasks of Object.values(s.bySource)) {
		for (const { lastRun } of tasks) {
			if (!lastRun?.paneId) continue;
			if (
				lastRun.state === "running" ||
				(endedWell(lastRun.state) && !s.overRuns.has(lastRun.id))
			)
				out.add(lastRun.paneId);
		}
	}
	return out;
}

export function isQuietPane(paneId: string): boolean {
	return quietPanes(useRepeatingTasksStore.getState()).has(paneId);
}
