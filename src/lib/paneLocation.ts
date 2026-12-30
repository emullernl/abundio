import { useOrchestratorStore } from "../stores/orchestratorStore";
import { useWindowUiStore, viewCovered } from "../stores/windowUiStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { isRemovingWorkspace } from "../stores/worktreeRemovalStore";
import { containsPane, parseTabLayout } from "./paneTree";
import { isOrchestrator } from "./workspaceKind";

/**
 * Search all workspaces/tabs to find which workspace and tab contain a given pane.
 */
export function findPaneLocation(
	paneId: string,
): { workspaceId: string; tabId: string } | null {
	const { workspaces } = useWorkspaceStore.getState();

	for (const workspace of workspaces) {
		for (const tab of workspace.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (layout && containsPane(layout, paneId)) {
				return { workspaceId: workspace.id, tabId: tab.id };
			}
		}
	}
	return null;
}

/**
 * Show a pane in the Workspace view: its Workspace becomes Active, its Tab
 * active and the pane the Focused pane. `workspaceId`/`tabId` may be passed
 * when the caller already knows them (a notification carries them).
 */
export function revealPane(
	paneId: string | null,
	workspaceId: string,
	tabId: string,
): void {
	// A Removing worktree is never entered, not even its panes (ADR-0068).
	if (isRemovingWorkspace(workspaceId)) return;
	const ws = useWorkspaceStore.getState();
	ws.beginWorkspaceSwitch(workspaceId);
	ws.setActiveTab(workspaceId, tabId);
	if (paneId) ws.setFocusedPane(paneId);
}

/**
 * Go to a pane of the Orchestrator workspace that has news (a notification,
 * the server restart notice): where it is when the Workspace view is showing
 * that Workspace, with nothing over it, else the Orchestrator view.
 */
export function goToOrchestratorPane(
	paneId: string | null,
	workspaceId: string,
	tabId: string,
): void {
	const ui = useWindowUiStore.getState();
	const inPlace =
		!ui.orchestratorViewOpen &&
		!ui.fleetConsoleOpen &&
		!viewCovered(ui) &&
		useWorkspaceStore.getState().activeWorkspaceId === workspaceId;
	if (inPlace) revealPane(paneId, workspaceId, tabId);
	else ui.setOrchestratorViewOpen(true);
}

/**
 * **Switch to**: leave the Fleet Console or the Orchestrator view for one
 * pane's place in the Workspace view, the Orchestrator's own and its helpers'
 * included (ADR-0106). The only way the console changes that view (ADR-0040).
 */
export function switchToPane(paneId: string): void {
	const loc = findPaneLocation(paneId);
	if (!loc || isRemovingWorkspace(loc.workspaceId)) return;
	const ui = useWindowUiStore.getState();
	const { workspaces } = useWorkspaceStore.getState();
	if (
		ui.orchestratorViewOpen &&
		isOrchestrator(workspaces.find((w) => w.id === loc.workspaceId))
	) {
		// Leaving the view would first make another Workspace Active.
		useOrchestratorStore.getState().set({ returnToOrchestrator: true });
	}
	ui.showWorkspaceView();
	revealPane(paneId, loc.workspaceId, loc.tabId);
}
