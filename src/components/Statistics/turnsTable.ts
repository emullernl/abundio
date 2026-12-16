// Pure rules of the Statistics overlay's Turns table: its columns' sort order
// and its pages.

import type { AgentTurnRecord } from "../../lib/ipc";
import { agentLabel, turnModels, turnTokens } from "./statsCompute";

export const TURNS_PAGE_SIZE = 25;

export type TurnsColumn =
	| "started"
	| "agent"
	| "model"
	| "workspace"
	| "wall"
	| "working"
	| "lines"
	| "tokens";

export interface TurnsSort {
	column: TurnsColumn;
	descending: boolean;
}

/** Newest first. */
export const DEFAULT_TURNS_SORT: TurnsSort = {
	column: "started",
	descending: true,
};

const TEXT_COLUMNS: TurnsColumn[] = ["agent", "model", "workspace"];

/** The sort after a click on `column`'s header: the sorted column reverses;
 *  another starts at A for text, and at the newest or highest otherwise. */
export function nextSort(sort: TurnsSort, column: TurnsColumn): TurnsSort {
	if (sort.column === column) return { column, descending: !sort.descending };
	return { column, descending: !TEXT_COLUMNS.includes(column) };
}

/** What a column sorts by; null for a Turn with nothing measured there. */
function sortValue(
	t: AgentTurnRecord,
	column: TurnsColumn,
): string | number | null {
	switch (column) {
		case "started":
			return t.startedAt;
		case "agent":
			return agentLabel(t.agentId);
		case "model":
			return turnModels(t)[0] ?? null;
		case "workspace":
			return t.workspaceName || null;
		case "wall":
			return t.durationMs;
		case "working":
			return t.workingMs;
		case "lines":
			return t.linesAdded === null || t.linesDeleted === null
				? null
				: t.linesAdded + t.linesDeleted;
		case "tokens": {
			const tokens = turnTokens(t);
			return tokens && tokens.in + tokens.out;
		}
	}
}

/** `turns` in the table's order. Unmeasured ones come last in either
 *  direction, and equal ones are newest first. */
export function sortTurns(
	turns: readonly AgentTurnRecord[],
	sort: TurnsSort,
): AgentTurnRecord[] {
	const collator = new Intl.Collator(undefined, { numeric: true });
	const sign = sort.descending ? -1 : 1;
	return turns
		.map((turn) => ({ turn, value: sortValue(turn, sort.column) }))
		.sort((a, b) => {
			let order = 0;
			if (a.value === null || b.value === null) {
				order = Number(a.value === null) - Number(b.value === null);
			} else if (typeof a.value === "string" || typeof b.value === "string") {
				order = sign * collator.compare(String(a.value), String(b.value));
			} else {
				order = sign * (a.value - b.value);
			}
			return order || b.turn.startedAt - a.turn.startedAt;
		})
		.map(({ turn }) => turn);
}

export interface TurnsPage {
	/** The page shown, from 0: the asked one, or the last when there are
	 *  fewer now. */
	page: number;
	lastPage: number;
	/** The rows are `slice(start, end)`. */
	start: number;
	end: number;
}

export function pageOf(
	total: number,
	page: number,
	size = TURNS_PAGE_SIZE,
): TurnsPage {
	const lastPage = Math.max(0, Math.ceil(total / size) - 1);
	const shown = Math.min(Math.max(0, page), lastPage);
	const start = shown * size;
	return { page: shown, lastPage, start, end: Math.min(total, start + size) };
}

/** When a Turn started; the year only when it is not `now`'s. */
export function startedLabel(ms: number, now: number): string {
	const date = new Date(ms);
	const sameYear = date.getFullYear() === new Date(now).getFullYear();
	return date.toLocaleString(undefined, {
		year: sameYear ? undefined : "numeric",
		month: "short",
		day: "numeric",
		hour: "2-digit",
		minute: "2-digit",
	});
}
