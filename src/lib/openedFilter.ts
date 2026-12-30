// The **Opened filter** of the Workspace list: which rows stay when it shows
// only the Opened workspaces, and where a drop on those rows lands in the
// complete order. Pure. It works on finished rows (`buildWorkspaceRows`), not
// on the Workspaces: filtering those first would break up a Worktree set whose
// main worktree is closed.

import { flattenRowsToIds, rowId, type WorkspaceRow } from "./worktreeGrouping";

/** The ids the filter shows for their own sake: Opened, Active (which may not
 *  be Opened, with a Missing folder), or being switched to. */
export function shownWorkspaceIds(
	openedIds: ReadonlySet<string>,
	activeId: string | null,
	switchingId: string | null,
): ReadonlySet<string> {
	const shown = new Set(openedIds);
	if (activeId) shown.add(activeId);
	if (switchingId) shown.add(switchingId);
	return shown;
}

/**
 * The rows to draw. A set stays when any member is shown: its main worktree
 * always, for context, and only the shown Linked worktrees. A set left without
 * Linked worktrees is still a set row (its identity is what a drag moves), and
 * is drawn as a plain one.
 */
export function filterOpenedRows(
	rows: WorkspaceRow[],
	shown: ReadonlySet<string>,
): WorkspaceRow[] {
	const result: WorkspaceRow[] = [];
	for (const row of rows) {
		if (row.kind === "standalone") {
			if (shown.has(row.workspace.id)) result.push(row);
			continue;
		}
		const linked = row.linked.filter((w) => shown.has(w.id));
		if (linked.length > 0 || shown.has(row.primary.id)) {
			result.push({ ...row, linked });
		}
	}
	return result;
}

/**
 * The complete Workspace order after dropping the block `movedId` at `slot`, a
 * position between the `visible` rows. The block, hidden members included, goes
 * directly before the visible row it was dropped above, or directly after the
 * last visible one. `null` when the drop changes nothing on screen, or the
 * block is no longer there.
 */
export function orderAfterDrop(
	rows: WorkspaceRow[],
	visible: WorkspaceRow[],
	movedId: string,
	slot: number,
): string[] | null {
	const from = visible.findIndex((r) => rowId(r) === movedId);
	if (from === -1 || slot === from || slot === from + 1) return null;
	const moved = rows.find((r) => rowId(r) === movedId);
	const atEnd = slot >= visible.length;
	const neighbour = visible[atEnd ? visible.length - 1 : slot];
	if (!moved || !neighbour) return null;
	const reordered = rows.filter((r) => r !== moved);
	const at = reordered.findIndex((r) => rowId(r) === rowId(neighbour));
	if (at === -1) return null;
	reordered.splice(atEnd ? at + 1 : at, 0, moved);
	return flattenRowsToIds(reordered);
}
