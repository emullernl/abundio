/**
 * The **Removing worktrees** this Window shows (ADR-0068), and its own failed
 * removal waiting for the user. The set is the Host's (shared, the same for
 * every Window of the Profile); `pending`, `gone` and `failure` are this
 * Window's view. The rules are in `lib/worktreeRemoval.ts`.
 */
import { create } from "zustand";
import type { WorktreeRemoval } from "../lib/types";
import {
	applyHostRemovals,
	awaitHost,
	EMPTY_REMOVALS,
	endPending,
	isRemoving,
	pruneGone,
	type RemovalEnded,
	type RemovalFailure,
	type RemovalView,
	startPending,
} from "../lib/worktreeRemoval";

interface WorktreeRemovalState {
	view: RemovalView;
	failure: RemovalFailure | null;
	/** The Host's set arrived; returns the removals new to this Window. */
	setHostRemovals: (
		list: WorktreeRemoval[],
		ended?: RemovalEnded,
	) => WorktreeRemoval[];
	startPending: (workspaceId: string) => void;
	endPending: (workspaceId: string, ok: boolean) => void;
	awaitHost: (workspaceId: string) => void;
	pruneGone: (workspaceIds: ReadonlySet<string>) => void;
	setFailure: (failure: RemovalFailure | null) => void;
}

export const useWorktreeRemovalStore = create<WorktreeRemovalState>(
	(set, get) => ({
		view: EMPTY_REMOVALS,
		failure: null,
		setHostRemovals: (list, ended) => {
			const { view, started } = applyHostRemovals(get().view, list, ended);
			set({ view });
			return started;
		},
		startPending: (id) => set({ view: startPending(get().view, id) }),
		endPending: (id, ok) => set({ view: endPending(get().view, id, ok) }),
		awaitHost: (id) => set({ view: awaitHost(get().view, id) }),
		pruneGone: (ids) => {
			const next = pruneGone(get().view, ids);
			if (next !== get().view) set({ view: next });
		},
		setFailure: (failure) => set({ failure }),
	}),
);

/** Whether `workspaceId` is a Removing worktree right now. Every way into a
 *  Workspace (sidebar, Navigator, Agent cycle, Fleet Console, command
 *  palette) asks here. */
export function isRemovingWorkspace(workspaceId: string): boolean {
	return isRemoving(useWorktreeRemovalStore.getState().view, workspaceId);
}

export function useIsRemovingWorkspace(workspaceId: string): boolean {
	return useWorktreeRemovalStore((s) => isRemoving(s.view, workspaceId));
}
