// Every agent-mode pane of the Window's Opened workspaces: the **Fleet
// Console**'s tiles, the **Agents list**'s rows and the **Agent cycle**'s
// stops. One input builder serves the React hook (`useAgentPanes`) and the
// imperative path, so they always agree on which Agents exist.

import { useJoinedStore } from "../stores/joinedStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useSettingsStore } from "../stores/settingsStore";
import { useWorkspaceGitStore } from "../stores/workspaceGitStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { isRemovingWorkspace } from "../stores/worktreeRemovalStore";
import { handleForPane } from "./agentHandle";
import {
	type FleetTile,
	type FleetTilesInput,
	fleetTiles,
} from "./fleetConsole";
import { sortByHandle } from "./handleOrder";
import { orchestratorPane } from "./orchestrator";
import { collectTerminals, parseTabLayout } from "./paneTree";
import type { WorkspaceWithTabs } from "./types";
import { isOrchestrator } from "./workspaceKind";
import { buildWorkspaceRows, flattenRowsToIds } from "./worktreeGrouping";

export interface AgentPanesSource
	extends Omit<FleetTilesInput, "sidebarOrder"> {
	worktreeFacts: Parameters<typeof buildWorkspaceRows>[1];
	/** The Joined profiles' Hosts in sidebar order. */
	hostOrder?: readonly string[];
}

/** The agent-mode panes in **derived order**, from plain store values. */
export function agentPanesFrom({
	worktreeFacts,
	hostOrder,
	...rest
}: AgentPanesSource): FleetTile[] {
	return fleetTiles({
		...rest,
		sidebarOrder: flattenRowsToIds(
			buildWorkspaceRows(rest.workspaces, worktreeFacts, hostOrder),
		),
	});
}

/** The Joined profiles' Hosts in the sidebar's order. */
export function joinedHostOrder(): string[] {
	return useJoinedStore.getState().entries.map((e) => e.hostId);
}

/** The tiles in **Handle order**: the Agents list and the Agent cycle. */
export function inHandleOrder(
	tiles: readonly FleetTile[],
	workspaces: readonly WorkspaceWithTabs[],
): FleetTile[] {
	return sortByHandle(tiles, (t) => handleForPane(workspaces, t.paneId));
}

/** The **Agents list**'s first rows (ADR-0106). */
export interface OrchestratorTiles {
	/** The **Orchestrator**'s own pane while its Agent runs, else null: its
	 *  row is then drawn dimmed. */
	own: FleetTile | null;
	/** Its running helpers, in **Handle order**. */
	helpers: FleetTile[];
}

/**
 * The Agents of the Window's own **Orchestrator workspace**, which
 * `fleetTiles` leaves out. The same rule as the **Orchestrator badge**
 * (`badgeAgents`): agent-mode panes, whether or not the Workspace is Opened
 * here. A Joined profile's Orchestrator is never in the store.
 */
export function orchestratorTiles(
	workspaces: readonly WorkspaceWithTabs[],
	panePtyMap: Record<string, string>,
	activities: FleetTilesInput["activities"],
): OrchestratorTiles {
	const ws = workspaces.find(isOrchestrator);
	if (!ws) return { own: null, helpers: [] };
	const ownPaneId = orchestratorPane(ws.tabs)?.paneId;
	let own: FleetTile | null = null;
	const helpers: FleetTile[] = [];
	for (const tab of [...ws.tabs].sort((a, b) => a.position - b.position)) {
		const layout = parseTabLayout(tab.layoutJson);
		for (const t of layout ? collectTerminals(layout) : []) {
			const ptyId = panePtyMap[t.id] || t.ptyId;
			if (!ptyId || activities[ptyId]?.detectionMode !== "agent") continue;
			const tile: FleetTile = {
				paneId: t.id,
				ptyId,
				workspaceId: ws.id,
				tabId: tab.id,
				tabName: tab.name,
			};
			if (t.id === ownPaneId) own = tile;
			else helpers.push(tile);
		}
	}
	return { own, helpers: inHandleOrder(helpers, workspaces) };
}

/** One group of a grouped **Agents list**: a Workspace and its Agents. */
export interface AgentGroup {
	workspaceId: string;
	tiles: FleetTile[];
}

/**
 * The tiles grouped by Workspace, groups in the tiles' own (Left sidebar)
 * order, Agents in **Handle order** inside each. Workspaces with no Agent
 * have no group; each Linked worktree is its own Workspace, so its own group.
 */
export function groupByWorkspace(
	tiles: readonly FleetTile[],
	workspaces: readonly WorkspaceWithTabs[],
): AgentGroup[] {
	const groups = new Map<string, FleetTile[]>();
	for (const t of tiles) {
		const g = groups.get(t.workspaceId);
		if (g) g.push(t);
		else groups.set(t.workspaceId, [t]);
	}
	return [...groups].map(([workspaceId, g]) => ({
		workspaceId,
		tiles: inHandleOrder(g, workspaces),
	}));
}

/** The Agents list's rows top to bottom as drawn: grouped or flat. */
export function inListOrder(
	tiles: readonly FleetTile[],
	workspaces: readonly WorkspaceWithTabs[],
	grouped: boolean,
): FleetTile[] {
	return grouped
		? groupByWorkspace(tiles, workspaces).flatMap((g) => g.tiles)
		: inHandleOrder(tiles, workspaces);
}

/** The Agents list's rows right now, outside React (the Agent cycle): the
 *  running Orchestrator and its helpers first, never its dimmed row. */
export function agentsInListOrderNow(): FleetTile[] {
	const { workspaces } = useWorkspaceStore.getState();
	const act = usePtyActivityStore.getState();
	const tiles = agentPanesFrom({
		workspaces,
		worktreeFacts: useWorkspaceGitStore.getState().worktreeFacts,
		openedWorkspaceIds: act.openedWorkspaceIds,
		activities: act.activities,
		panePtyMap: act.panePtyMap,
		hostOrder: joinedHostOrder(),
	});
	const orchestrator = orchestratorTiles(
		workspaces,
		act.panePtyMap,
		act.activities,
	);
	const rest = inListOrder(
		// The Agent cycle never lands in a Removing worktree (ADR-0068).
		tiles.filter((t) => !isRemovingWorkspace(t.workspaceId)),
		workspaces,
		useSettingsStore.getState().agentsListGrouped,
	);
	return [
		...(orchestrator.own ? [orchestrator.own] : []),
		...orchestrator.helpers,
		...rest,
	];
}
