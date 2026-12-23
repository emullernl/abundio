import { useAgentSignalsStore } from "../stores/agentSignalsStore";
import { useExplorerStore } from "../stores/explorerStore";
import { releaseOwnerOnHosts } from "../stores/joinedStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { restoreTabFocus, useWorkspaceStore } from "../stores/workspaceStore";
import { agentControl } from "./ipc";
import {
	clearSpawnedBy,
	collectTerminals,
	containsPane,
	findNode,
	findPreviewForSource,
	parseTabLayout,
	removeNode,
} from "./paneTree";
import { detachTerminal, teardownTerminal } from "./terminalManager";
import type { PaneNode, Tab } from "./types";
import { paneUnreachable, UnreachableError } from "./workspaceReach";

/** The Tab holding `paneId`, in any Workspace, with its parsed layout. */
export function locatePane(
	paneId: string,
): { tab: Tab; layout: PaneNode } | null {
	for (const ws of useWorkspaceStore.getState().workspaces) {
		for (const tab of ws.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (layout && containsPane(layout, paneId)) return { tab, layout };
		}
	}
	return null;
}

/**
 * When a pane closes, its **Spawned panes** become ordinary ones, in every Workspace Opened in this Window. Since ADR-0055
 * they may sit in another Workspace than their owner. Only Opened ones are
 * edited: this Window's copy of a Workspace another Window has open is
 * stale, and writing it back would undo that Window's changes. Every Window
 * runs this when it hears the pane closed. An owner id left in a Workspace
 * open nowhere is inert, since pane ids are never reused.
 */
export async function releaseOwner(ownerPaneId: string): Promise<void> {
	const opened = usePtyActivityStore.getState().openedWorkspaceIds;
	const store = useWorkspaceStore.getState();
	for (const ws of store.workspaces) {
		if (!opened.has(ws.id)) continue;
		for (const tab of ws.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			const cleared = clearSpawnedBy(layout, ownerPaneId);
			if (cleared !== layout) await store.updateLayout(tab.id, cleared);
		}
	}
}

async function releaseSpawned(ownerPaneId: string) {
	await releaseOwner(ownerPaneId);
	await agentControl.paneClosed(ownerPaneId).catch(() => {});
	// It may own panes on a joined Host too (ADR-0065); a pane that owns
	// none there changes nothing.
	releaseOwnerOnHosts(ownerPaneId);
}

/**
 * Close a pane now, with no confirmation: tear its terminal down, remove it
 * from its Tab (closing the Tab if it was the last pane) and, if it was in
 * the Tab on screen, focus another. (An Agent's `pane close` is carried out
 * by the Host, ADR-0100: `dropClosedPane`.)
 */
export async function closePaneNow(paneId: string): Promise<void> {
	// Found by id rather than taken from the active Tab: a Fleet tile can
	// close a pane in any Opened workspace (ADR-0040).
	const loc = locatePane(paneId);
	if (!loc) return;
	// Its terminal ends and its layout changes on its backend: never while
	// that cannot be reached (ADR-0097). File panes too: the layout is there.
	const unreachable = paneUnreachable(paneId);
	if (unreachable) throw new UnreachableError(unreachable);
	const { tab, layout } = loc;
	const store = useWorkspaceStore.getState();
	// Focus moves only when the pane was in the Tab on screen in the
	// Workspace view; closing elsewhere must not rearrange that view.
	const inActiveTab = store.getActiveTab()?.id === tab.id;

	// Destroy terminal instance, kill PTY, and clean up log file
	const node = findNode(layout, paneId);
	// A file pane's bound preview pane is closed alongside it.
	let cascadePreviewId: string | null = null;
	if (node?.type === "terminal") {
		// Permanently tear down: stops the background tracker, kills the
		// PTY, and purges activity entries so the Overview bar counts drop
		// (ADR-0020). If this is the last pane, the closeTab cascade below
		// re-runs teardownTerminal over the still-stale stored layout — an
		// intentional, idempotent no-op.
		// The layout's ptyId stands in for a pane this Window never showed: on
		// a Host its PTY can still run (ADR-0097).
		teardownTerminal(paneId, node.ptyId);
		useAgentSignalsStore.getState().clearPane(paneId, true);
	} else if (node?.type === "file") {
		useExplorerStore.getState().unregisterFilePane(paneId);
		cascadePreviewId = findPreviewForSource(layout, paneId)?.id ?? null;
	}

	let newLayout = removeNode(layout, paneId);
	if (newLayout && cascadePreviewId) {
		newLayout = removeNode(newLayout, cascadePreviewId);
	}
	// Forget this pane as its Tab's remembered focus, so switching back
	// to a Tab it was closed in from a Fleet tile does not restore it.
	const remembered = useWorkspaceStore.getState().focusedPaneByTab;
	if (remembered[tab.id] === paneId) {
		const { [tab.id]: _gone, ...rest } = remembered;
		useWorkspaceStore.setState({ focusedPaneByTab: rest });
	}
	if (newLayout) {
		await store.updateLayout(tab.id, newLayout);
	} else {
		// Last pane removed — close the tab itself
		await store.closeTab(tab.id);
	}
	if (node?.type === "terminal") await releaseSpawned(paneId);
	if (!newLayout || !inActiveTab) return;
	const terminals = collectTerminals(newLayout);
	useWorkspaceStore
		.getState()
		.setFocusedPane(terminals.length > 0 ? terminals[0].id : null);
}

/**
 * A pane closed on its backend, by an Agent or in another Window: drop what
 * this Window still holds of it. Its layout came first, so a pane still in
 * one is not gone. Focus moves only when it was on that pane.
 */
export function dropClosedPane(paneId: string): void {
	if (locatePane(paneId)) return;
	if (usePtyActivityStore.getState().panePtyMap[paneId]) detachTerminal(paneId);
	useAgentSignalsStore.getState().forget(paneId);
	const s = useWorkspaceStore.getState();
	if (s.focusedPaneId !== paneId) return;
	const tab = s.getActiveTab();
	useWorkspaceStore.setState({
		focusedPaneId:
			tab && s.activeWorkspaceId
				? restoreTabFocus(
						s.workspaces,
						s.activeWorkspaceId,
						tab.id,
						s.focusedPaneByTab,
					)
				: null,
	});
}
