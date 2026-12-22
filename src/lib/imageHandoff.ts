/**
 * When an image gesture is a **remote or container image hand-off**: the
 * pane's Agent runs on another **Host** (this Window's **Remote profile**,
 * or a Workspace of a **Joined profile**) or inside a container (its own, a
 * **Shared container** or a **Profile container**), so it can reach neither
 * this computer's clipboard nor its files. There, terminal paste, Smart
 * image drop and a Prompt action's **Paste from clipboard** send the image
 * to the Host (`pastedImages.handoff`) and use the path it saved it at. A
 * local Workspace outside a container keeps the clipboard routes.
 */
import { useContainerStore } from "../stores/containerStore";
import { useProfileStore } from "../stores/profileStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { joinedHostOfWorkspace } from "./hostRouting";

/** Where a hand-off for a Workspace goes: its id, and the backend as
 *  `host_call` names it (`null`: the Window's own). */
export interface HandoffTarget {
	workspaceId: string;
	host: string | null;
}

/** Whether a Workspace's Agents need the hand-off. Pure. */
export function needsHandoff(where: {
	remoteWindow: boolean;
	joined: boolean;
	container: boolean;
}): boolean {
	return where.remoteWindow || where.joined || where.container;
}

/** The hand-off target for `workspaceId`, or `null` when its Agents run on
 *  this computer outside a container. */
export function handoffTargetForWorkspace(
	workspaceId: string | null | undefined,
): HandoffTarget | null {
	if (!workspaceId) return null;
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === workspaceId);
	// The routing map first, as every other command; the Workspace's own
	// mark if the map lost it, so a joined image never lands on this computer.
	const host =
		joinedHostOfWorkspace(workspaceId) ?? ws?.joined?.hostId ?? null;
	const where = {
		remoteWindow: useProfileStore.getState().remote !== null,
		joined: !!ws?.joined || host !== null,
		container:
			useContainerStore.getState().byWorkspace[workspaceId]?.enabled === true,
	};
	return needsHandoff(where) ? { workspaceId, host } : null;
}

/** The hand-off target for the Workspace holding `paneId`. */
export function handoffTargetForPane(paneId: string): HandoffTarget | null {
	const ws = useWorkspaceStore.getState().findWorkspaceForPane(paneId);
	return handoffTargetForWorkspace(ws?.id);
}
