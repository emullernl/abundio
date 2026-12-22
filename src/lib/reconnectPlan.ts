/**
 * A Window back on a Host after time away (ADR-0097). The Host forgot it
 * when its connection ended, so another Window may have closed one of its
 * Opened workspaces meanwhile, ending that Workspace's terminals.
 *
 * `reconnectPlan` is pure: from the Host's restore list (`null`: it could
 * not be read) it says which Workspaces Opened here were closed elsewhere
 * (they show closed, nothing starts), which are still open (this Window
 * holds them again, and their panes recover as before), and whether to
 * recover at all: when the Host cannot say, nothing is restarted.
 */
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import {
	detachClosedElsewhere,
	useWorkspaceStore,
} from "../stores/workspaceStore";
import { workspaces as workspacesApi } from "./ipc";
import { rememberOpened } from "./workspaceRestore";

export function reconnectPlan(
	openedHere: readonly string[],
	hostOpened: readonly string[] | null,
): { closedElsewhere: string[]; stillOpen: string[]; recover: boolean } {
	if (!hostOpened)
		return { closedElsewhere: [], stillOpen: [], recover: false };
	const listed = new Set(hostOpened);
	return {
		closedElsewhere: openedHere.filter((id) => !listed.has(id)),
		stillOpen: openedHere.filter((id) => listed.has(id)),
		recover: true,
	};
}

/** Apply a plan: closed elsewhere detach, still open are held again. */
export function applyReconnectPlan(
	plan: ReturnType<typeof reconnectPlan>,
): void {
	for (const id of plan.closedElsewhere) detachClosedElsewhere(id);
	for (const id of plan.stillOpen) rememberOpened(id);
}

/**
 * A remote Window back on its Host without reloading (it kept unsaved
 * edits): its Opened workspaces are read against the Host's list. Nothing
 * is restarted here; the reload it offers does that.
 */
export async function reconcileRemoteWindow(profileId: string): Promise<void> {
	const set = await workspacesApi.restoreSet(profileId).catch(() => null);
	const opened = usePtyActivityStore.getState().openedWorkspaceIds;
	const here = useWorkspaceStore
		.getState()
		.workspaces.filter((w) => opened.has(w.id) && !w.joined)
		.map((w) => w.id);
	applyReconnectPlan(reconnectPlan(here, set ? set.opened : null));
}
