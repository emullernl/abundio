import { create } from "zustand";
import type { RepeatingTask } from "../lib/repeatingTasks";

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
	/** Runs into whose pane the user typed after they ended. */
	typedRuns: ReadonlySet<number>;
	take: (source: string, tasks: RepeatingTask[]) => void;
	fail: (source: string, error: string) => void;
	drop: (source: string) => void;
	/** The user typed into `paneId`. */
	noteTyped: (paneId: string) => void;
}

export const useRepeatingTasksStore = create<RepeatingTasksState>((set) => ({
	bySource: {},
	errors: {},
	typedRuns: new Set(),
	take: (source, tasks) =>
		set((s) => {
			const { [source]: _, ...errors } = s.errors;
			return { bySource: { ...s.bySource, [source]: tasks }, errors };
		}),
	fail: (source, error) =>
		set((s) => ({ errors: { ...s.errors, [source]: error } })),
	drop: (source) =>
		set((s) => {
			const { [source]: _t, ...bySource } = s.bySource;
			const { [source]: _e, ...errors } = s.errors;
			return { bySource, errors };
		}),
	noteTyped: (paneId) =>
		set((s) => {
			for (const tasks of Object.values(s.bySource)) {
				for (const { lastRun } of tasks) {
					if (lastRun?.paneId !== paneId || lastRun.state !== "good") continue;
					if (s.typedRuns.has(lastRun.id)) continue;
					return { typedRuns: new Set([...s.typedRuns, lastRun.id]) };
				}
			}
			return s;
		}),
}));

/**
 * The panes whose finished Turn is no news: a Run goes on there, or one ended
 * well and the user has not typed there since (its Agent reports before its
 * last Turn ends). Waiting and Error still count, and a Run that ended any
 * other way does too.
 */
export function quietPanes(
	s: Pick<RepeatingTasksState, "bySource" | "typedRuns">,
): Set<string> {
	const out = new Set<string>();
	for (const tasks of Object.values(s.bySource)) {
		for (const { lastRun } of tasks) {
			if (!lastRun?.paneId) continue;
			if (
				lastRun.state === "running" ||
				(lastRun.state === "good" && !s.typedRuns.has(lastRun.id))
			)
				out.add(lastRun.paneId);
		}
	}
	return out;
}

export function isQuietPane(paneId: string): boolean {
	return quietPanes(useRepeatingTasksStore.getState()).has(paneId);
}
