import { useMemo } from "react";
import {
	agentPanesFrom,
	groupByWorkspace,
	inHandleOrder,
	orchestratorTiles,
} from "../lib/agentPanes";
import type { FleetTile } from "../lib/fleetConsole";
import { isRemoving } from "../lib/worktreeRemoval";
import { useJoinedStore } from "../stores/joinedStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { useWindowUiStore } from "../stores/windowUiStore";
import { useWorkspaceGitStore } from "../stores/workspaceGitStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { useWorktreeRemovalStore } from "../stores/worktreeRemovalStore";

type PtyActivities = ReturnType<
	typeof usePtyActivityStore.getState
>["activities"];

/** Stable empty set, so `includePending: false` never changes identity. */
const NO_PENDING: ReadonlySet<string> = new Set();

let lastActivities: PtyActivities | null = null;
let lastKey = "";

/**
 * A stable key of the agent-mode ptyIds. The store's selectors run on
 * *every* store update (titles, cwds, running commands…), but `activities`
 * is only replaced when a status changes, so the key is recomputed only for
 * a new `activities` object. One cache serves every caller, since they all
 * read the same store. Exported for tests.
 */
export function agentModeKey(activities: PtyActivities): string {
	if (activities !== lastActivities) {
		lastActivities = activities;
		lastKey = Object.keys(activities)
			.filter((id) => activities[id]?.detectionMode === "agent")
			.sort()
			.join("|");
	}
	return lastKey;
}

/**
 * Every agent-mode pane of this Window's Opened workspaces, in **derived
 * order** — the **Fleet Console**'s tiles and the **Agents list**'s rows.
 *
 * `includePending` adds the Console's pending tiles: an Agent just started
 * from the Console needs its tile before it reaches agent mode. The Agents
 * list leaves them out, because such a pane is not running an Agent yet.
 */
export function useAgentPanes({
	includePending,
}: {
	includePending: boolean;
}): FleetTile[] {
	const all = useWorkspaceStore((s) => s.workspaces);
	// A Removing worktree's Agents leave the Fleet Console and the Agents list
	// (ADR-0068).
	const removals = useWorktreeRemovalStore((s) => s.view);
	const workspaces = useMemo(
		() => all.filter((w) => !isRemoving(removals, w.id)),
		[all, removals],
	);
	const worktreeFacts = useWorkspaceGitStore((s) => s.worktreeFacts);
	const openedWorkspaceIds = usePtyActivityStore((s) => s.openedWorkspaceIds);
	const panePtyMap = usePtyActivityStore((s) => s.panePtyMap);
	// The Joined profiles' order, so their groups follow the sidebar's.
	const joinedEntries = useJoinedStore((s) => s.entries);
	// Membership only changes with detection mode, so select a stable key of
	// the agent-mode ptyIds rather than the whole (hot) activities map.
	const agentKey = usePtyActivityStore((s) => agentModeKey(s.activities));
	const pendingTiles = useWindowUiStore((s) =>
		includePending ? s.pendingTiles : undefined,
	);
	return useMemo(() => {
		void agentKey;
		return agentPanesFrom({
			alsoShow: pendingTiles ? new Set(Object.keys(pendingTiles)) : NO_PENDING,
			workspaces,
			worktreeFacts,
			openedWorkspaceIds,
			activities: usePtyActivityStore.getState().activities,
			panePtyMap,
			hostOrder: joinedEntries.map((e) => e.hostId),
		});
	}, [
		joinedEntries,
		workspaces,
		worktreeFacts,
		openedWorkspaceIds,
		panePtyMap,
		agentKey,
		pendingTiles,
	]);
}

/** One block of the **Agents list**. */
export interface AgentsListGroup {
	/** Its label's Workspace; null for no label. */
	workspaceId: string | null;
	tiles: FleetTile[];
	/** Starts with the dimmed row of an Orchestrator that is not running. */
	stoppedOrchestrator: boolean;
}

/** The **Agents list**'s rows: the **Orchestrator** and its helpers first,
 *  then one group per Workspace when grouped, else every Agent in **Handle
 *  order** in the same single group. The count is of running Agents. */
export function useAgentsListGroups(): {
	grouped: boolean;
	groups: AgentsListGroup[];
	count: number;
} {
	const tiles = useAgentPanes({ includePending: false });
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const grouped = useSettingsStore((s) => s.agentsListGrouped);
	const panePtyMap = usePtyActivityStore((s) => s.panePtyMap);
	const agentKey = usePtyActivityStore((s) => agentModeKey(s.activities));
	return useMemo(() => {
		// `orchestratorTiles` reads only `detectionMode` from the activities,
		// which is exactly what `agentKey` follows.
		void agentKey;
		const { own, helpers } = orchestratorTiles(
			workspaces,
			panePtyMap,
			usePtyActivityStore.getState().activities,
		);
		const first: AgentsListGroup = {
			workspaceId: null,
			tiles: own ? [own, ...helpers] : helpers,
			stoppedOrchestrator: !own,
		};
		const count = first.tiles.length + tiles.length;
		const groups: AgentsListGroup[] = grouped
			? [
					first,
					...groupByWorkspace(tiles, workspaces).map((g) => ({
						...g,
						stoppedOrchestrator: false,
					})),
				]
			: [
					{
						...first,
						tiles: [...first.tiles, ...inHandleOrder(tiles, workspaces)],
					},
				];
		return { grouped, groups, count };
	}, [tiles, workspaces, grouped, panePtyMap, agentKey]);
}
