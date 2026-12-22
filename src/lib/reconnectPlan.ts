/**
 * A Window back on a Host after time away (ADR-0097). The Host forgot it
 * when its connection ended, so another Window may have closed one of its
 * Opened workspaces meanwhile, ending that Workspace's terminals.
 *
 * `reconnectPlan` is pure: from the Host's restore list (`null`: it could
 * not be read) it says which Workspaces Opened here were closed elsewhere
 * (they show closed, nothing starts), which are still open (this Window
 * holds them again, and their panes recover as before), and whether to
 * recover at all: when the Host cannot say, nothing is restarted, but this
 * Window still holds every one again, or another app's close would end
 * terminals shown here.
 *
 * `openedElsewhere` are the ones opened meanwhile, by an Agent or in another
 * app (ADR-0100): a Joined profile's open here too, in the background.
 *
 * The list cannot speak for every Workspace: the Orchestrator workspace is
 * never on it, nor one whose folder is missing (ADR-0053). Those
 * (`unjudged`) are never taken for closed elsewhere.
 */
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import {
	detachClosedElsewhere,
	useWorkspaceStore,
} from "../stores/workspaceStore";
import { workspaces as workspacesApi } from "./ipc";
import type { WorkspaceWithTabs } from "./types";
import { isOrchestrator } from "./workspaceKind";
import { rememberOpened } from "./workspaceRestore";

export function reconnectPlan(
	openedHere: readonly string[],
	hostOpened: readonly string[] | null,
	unjudged: ReadonlySet<string> = new Set(),
): {
	closedElsewhere: string[];
	stillOpen: string[];
	openedElsewhere: string[];
	recover: boolean;
} {
	if (!hostOpened) {
		return {
			closedElsewhere: [],
			stillOpen: [...openedHere],
			openedElsewhere: [],
			recover: false,
		};
	}
	const listed = new Set(hostOpened);
	const closed = (id: string) => !listed.has(id) && !unjudged.has(id);
	return {
		closedElsewhere: openedHere.filter(closed),
		stillOpen: openedHere.filter((id) => !closed(id)),
		openedElsewhere: hostOpened.filter((id) => !openedHere.includes(id)),
		recover: true,
	};
}

/** What a Host's lists say of the Workspaces Opened here: its restore list
 *  and its Missing folders, both read, or `null` for either unreadable. */
export function planFromHost(
	here: readonly WorkspaceWithTabs[],
	restoreOpened: readonly string[] | null,
	missingFolders: readonly string[] | null,
): ReturnType<typeof reconnectPlan> {
	const ids = here.map((w) => w.id);
	if (!restoreOpened || !missingFolders) return reconnectPlan(ids, null);
	const unjudged = new Set([
		...missingFolders,
		...here.filter(isOrchestrator).map((w) => w.id),
	]);
	return reconnectPlan(ids, restoreOpened, unjudged);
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
	const [set, missing] = await Promise.all([
		workspacesApi.restoreSet(profileId).catch(() => null),
		workspacesApi.missingFolders(profileId).catch(() => null),
	]);
	const opened = usePtyActivityStore.getState().openedWorkspaceIds;
	const here = useWorkspaceStore
		.getState()
		.workspaces.filter((w) => opened.has(w.id) && !w.joined);
	applyReconnectPlan(planFromHost(here, set ? set.opened : null, missing));
}
