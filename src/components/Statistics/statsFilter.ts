// Pure rules of the **Statistics filter**: the overlay narrowed to some Agents
// and/or some Workspaces. The queries themselves filter in the backend
// (`TelemetryFilter`); this module holds what the Window decides.

import type { TelemetryWorkspace } from "../../lib/ipc";
import { UNKNOWN_WORKSPACE_KEY } from "../../lib/telemetryFilter";
import { agentLabel, type KeyAggregate } from "./statsCompute";

/** What the "Unknown workspace" choice is called: Turns with no Workspace id. */
export const UNKNOWN_WORKSPACE_LABEL = "Unknown workspace";

/** `keys` with `key` ticked if it was not, unticked if it was. */
export function toggleKey(keys: readonly string[], key: string): string[] {
	return keys.includes(key) ? keys.filter((k) => k !== key) : [...keys, key];
}

/** Whether a breakdown row is drawn dimmed: its own filter is on and it is
 *  not picked. */
export function isDimmed(key: string, picked: readonly string[]): boolean {
	return picked.length > 0 && !picked.includes(key);
}

/** The filter key of a Workspace the menu lists. */
export function workspaceKey(w: TelemetryWorkspace): string {
	return w.id ?? UNKNOWN_WORKSPACE_KEY;
}

/** A Workspace's label in the filter menu and in the breakdown. */
export function workspaceLabel(key: string, name: string): string {
	return key === UNKNOWN_WORKSPACE_KEY ? UNKNOWN_WORKSPACE_LABEL : name || key;
}

/** One row of a filter menu. */
export interface FilterOption {
	key: string;
	label: string;
	/** Shown at the row's right edge: a shortened folder when two Workspaces
	 *  share a name. */
	hint?: string;
}

/** The last two parts of a folder path, for telling Workspaces of the same
 *  name apart: `/Users/me/dev/abundio` → `…/dev/abundio`. */
export function shortPath(path: string): string {
	const parts = path.split(/[/\\]/).filter(Boolean);
	if (parts.length <= 2) return path;
	return `…/${parts.slice(-2).join("/")}`;
}

/** The Agents menu: the Agents with Turns in the range, plus any picked one
 *  that has none, sorted by label. */
export function agentOptions(
	active: readonly string[],
	picked: readonly string[],
): FilterOption[] {
	const keys = new Set([...active, ...picked]);
	return [...keys]
		.map((key) => ({ key, label: agentLabel(key) }))
		.sort((a, b) => a.label.localeCompare(b.label));
}

/** The Workspaces menu: the Workspaces with Turns in the range, plus any
 *  picked one that has none (named from `known`, what earlier ranges listed),
 *  sorted by label with "Unknown workspace" last. Workspaces sharing a label
 *  carry their folder as a hint. */
export function workspaceOptions(
	active: readonly TelemetryWorkspace[],
	picked: readonly string[],
	known: Readonly<Record<string, TelemetryWorkspace>>,
): FilterOption[] {
	const byKey = new Map<string, TelemetryWorkspace>();
	for (const w of active) byKey.set(workspaceKey(w), w);
	for (const key of picked) {
		if (byKey.has(key)) continue;
		byKey.set(
			key,
			known[key] ?? {
				id: key === UNKNOWN_WORKSPACE_KEY ? null : key,
				name: key,
				path: "",
			},
		);
	}
	const rows = [...byKey.entries()].map(([key, w]) => ({
		key,
		label: workspaceLabel(key, w.name),
		path: w.path,
	}));
	const counts = new Map<string, number>();
	for (const r of rows) counts.set(r.label, (counts.get(r.label) ?? 0) + 1);
	return rows
		.sort((a, b) => {
			const au = a.key === UNKNOWN_WORKSPACE_KEY;
			const bu = b.key === UNKNOWN_WORKSPACE_KEY;
			if (au !== bu) return au ? 1 : -1;
			return a.label.localeCompare(b.label) || a.key.localeCompare(b.key);
		})
		.map(({ key, label, path }) =>
			(counts.get(label) ?? 0) > 1 && path
				? { key, label, hint: shortPath(path) }
				: { key, label },
		);
}

/** The Workspace breakdown's rows: the top `max`, then every picked one
 *  outside them, so a pick can always be seen and unticked there. */
export function workspaceRows(
	all: readonly KeyAggregate[],
	picked: readonly string[],
	max: number,
): KeyAggregate[] {
	const top = all.slice(0, max);
	const rest = all.slice(max).filter((w) => picked.includes(w.key));
	return [...top, ...rest];
}

/** Which message the overlay shows instead of its figures, if any. */
export type StatsEmptyState = "none" | "no-activity" | "no-match";

export function emptyState(
	turnCount: number,
	filterActive: boolean,
): StatsEmptyState {
	if (turnCount > 0) return "none";
	return filterActive ? "no-match" : "no-activity";
}

/** The closed menu's text says what is shown: "All agents", the one picked
 *  item by name, or "3 agents". */
export function menuLabel(
	name: string,
	options: readonly FilterOption[],
	picked: readonly string[],
): string {
	if (picked.length === 0) return `All ${name}`;
	if (picked.length > 1) return `${picked.length} ${name}`;
	return options.find((o) => o.key === picked[0])?.label ?? picked[0];
}

/** A breakdown's rows narrowed to its picked keys (all of them when none is
 *  picked): what the fully filtered figures hold, since each breakdown's own
 *  query ignores its own filter. */
export function pickedOnly(
	rows: readonly KeyAggregate[],
	picked: readonly string[],
): KeyAggregate[] {
	return picked.length ? rows.filter((r) => picked.includes(r.key)) : [...rows];
}
