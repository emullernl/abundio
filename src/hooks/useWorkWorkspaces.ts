import { useMemo } from "react";
import { workWorkspaces } from "../lib/workspaceKind";
import { isRemoving } from "../lib/worktreeRemoval";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { useWorktreeRemovalStore } from "../stores/worktreeRemovalStore";

/** The store's Workspaces without the Orchestrator workspace (ADR-0057) and
 *  without a **Removing worktree** (ADR-0068), whose folder is on its way
 *  out, as a stable array: a selector that filtered would return a new array
 *  on every store change and re-render forever. */
export function useWorkWorkspaces() {
	const all = useWorkspaceStore((s) => s.workspaces);
	const removals = useWorktreeRemovalStore((s) => s.view);
	return useMemo(
		() => workWorkspaces(all).filter((w) => !isRemoving(removals, w.id)),
		[all, removals],
	);
}
