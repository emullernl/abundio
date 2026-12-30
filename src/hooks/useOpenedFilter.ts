import { useMemo } from "react";
import { shownWorkspaceIds } from "../lib/openedFilter";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useWindowUiStore } from "../stores/windowUiStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

/** The Workspaces the **Opened filter** shows in this Window's Workspace list,
 *  or `null` while it is off and every Workspace is shown. */
export function useOpenedFilter(): ReadonlySet<string> | null {
	const on = useWindowUiStore((s) => s.openedWorkspacesOnly);
	const openedIds = usePtyActivityStore((s) => s.openedWorkspaceIds);
	const activeId = useWorkspaceStore((s) => s.activeWorkspaceId);
	const switchingId = useWorkspaceStore((s) => s.switchingWorkspaceId);
	return useMemo(
		() => (on ? shownWorkspaceIds(openedIds, activeId, switchingId) : null),
		[on, openedIds, activeId, switchingId],
	);
}
