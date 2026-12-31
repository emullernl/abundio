/**
 * **Orchestrator tabs** holding files (ADR-0058): opening, selecting and
 * closing them, and the File pane id each one's buffer lives under. Kept per
 * Profile in the database; loaded when the Orchestrator session starts.
 */

import { useExplorerStore } from "../stores/explorerStore";
import { useOrchestratorStore } from "../stores/orchestratorStore";
import { fallbackProfileId } from "../stores/profileStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import {
	type MarkdownView,
	type NewOrchestratorFileTab,
	type OrchestratorFileTab,
	orchestrator as orchestratorApi,
} from "./ipc";
import { tabPaneId } from "./orchestratorTabId";
import type { PdfPosition } from "./pdfView";
import { inOrder } from "./tabOrder";
import { createTabOrderSaver } from "./tabOrderSaver";
import { workWorkspaces } from "./workspaceKind";
import { workspaceUnreachable } from "./workspaceReach";

export { tabPaneId };

const store = () => useOrchestratorStore.getState();

/** The name a file tab shows: the file's own name. */
export function tabLabel(tab: Pick<OrchestratorFileTab, "path">): string {
	return tab.path.split("/").pop() || tab.path;
}

/** The title a file tab shows in the tab strip: its Workspace's name, then
 *  the file's name, so tabs of two Workspaces tell apart at a glance. Just
 *  the file's name while the Workspace is unknown. */
export function tabTitle(
	tab: Pick<OrchestratorFileTab, "path">,
	workspaceName: string,
): string {
	const name = tabLabel(tab);
	return workspaceName ? `${workspaceName} › ${name}` : name;
}

/** Loads the Profile's file tabs and the selected one. */
export async function loadOrchestratorTabs(profileId: string): Promise<void> {
	try {
		const { tabs, selected } = await orchestratorApi.tabs(profileId);
		store().set({ fileTabs: tabs, selectedTabId: selected });
	} catch (e) {
		console.warn("[orchestrator] could not load its tabs", e);
	}
}

/** Selects a file tab, or the graph (`null`), and remembers it. */
export function selectOrchestratorTab(id: string | null): void {
	store().set({ selectedTabId: id, fileTabFocused: false });
	orchestratorApi.selectTab(fallbackProfileId(), id).catch(() => {});
}

/**
 * Opens a file in an Orchestrator tab, or finds the tab it is already open
 * in. `focus` selects it; otherwise it opens behind the current tab.
 * Returns the tab.
 */
export async function openOrchestratorFile(
	tab: NewOrchestratorFileTab,
	{ focus }: { focus: boolean },
): Promise<OrchestratorFileTab> {
	const made = await orchestratorApi.addTab(fallbackProfileId(), tab);
	adoptTab(made, !!tab.view);
	if (focus) selectOrchestratorTab(made.id);
	return made;
}

/** Puts a tab Rust made or found into the store. `replace`: it was opened
 *  again with a view, which the tab took. */
function adoptTab(made: OrchestratorFileTab, replace: boolean): void {
	const tabs = store().fileTabs;
	if (!tabs.some((t) => t.id === made.id)) {
		store().set({ fileTabs: [...tabs, made] });
	} else if (replace) {
		store().set({
			fileTabs: tabs.map((t) => (t.id === made.id ? made : t)),
		});
	}
}

/**
 * Opens a file the user dropped into the Orchestrator view (**File open
 * drop**), or finds its tab, and selects it. The file may lie outside
 * every Workspace folder (ADR-0067); it belongs to `workspaceId`.
 */
export async function openDroppedOrchestratorFile(
	workspaceId: string,
	path: string,
	{ focus }: { focus: boolean },
): Promise<OrchestratorFileTab> {
	const made = await orchestratorApi.addDroppedTab(
		fallbackProfileId(),
		workspaceId,
		path,
	);
	adoptTab(made, false);
	if (focus) selectOrchestratorTab(made.id);
	return made;
}

/** Remembers a file tab's markdown view (ADR-0061). */
export function setOrchestratorTabView(id: string, view: MarkdownView): void {
	store().set({
		fileTabs: store().fileTabs.map((t) => (t.id === id ? { ...t, view } : t)),
	});
	orchestratorApi
		.setTabView(fallbackProfileId(), id, view)
		.catch((e) =>
			console.warn("[orchestrator] could not keep a tab's view", e),
		);
}

/** Remember a PDF tab's page and zoom. */
export function setOrchestratorTabPdfPosition(
	id: string,
	position: PdfPosition,
): void {
	store().set({
		fileTabs: store().fileTabs.map((t) =>
			t.id === id ? { ...t, pdfPosition: position } : t,
		),
	});
	orchestratorApi
		.setTabPdfPosition(fallbackProfileId(), id, position)
		.catch((e) =>
			console.warn("[orchestrator] could not keep a tab's PDF position", e),
		);
}

/** By Profile: one it no longer shows has none of these tabs, so a late
 *  answer changes nothing. */
const tabOrder = createTabOrderSaver({
	read: () => store().fileTabs.map((t) => t.id),
	show: (_profileId, ids) =>
		store().set({ fileTabs: inOrder(store().fileTabs, ids) }),
	save: (profileId, ids) => orchestratorApi.reorderTabs(profileId, ids),
	load: async (profileId) =>
		(await orchestratorApi.tabs(profileId)).tabs.map((t) => t.id),
});

/** Puts the file tabs in this order. The graph is not one of them: it always
 *  comes first. */
export function reorderOrchestratorTabs(ids: string[]): void {
	if (workspaceUnreachable(null)) return;
	tabOrder.move(fallbackProfileId(), ids);
}

/** Whether a file tab holds unsaved edits. */
export function tabIsDirty(tabId: string): boolean {
	return !!useExplorerStore.getState().filePanes[tabPaneId(tabId)]?.isDirty;
}

/** Asks to close a file tab: closes it at once, or, with unsaved edits,
 *  asks first (the tab strip shows the question). */
export function requestCloseOrchestratorTab(id: string): void {
	if (tabIsDirty(id)) store().set({ closingTabId: id });
	else closeOrchestratorTab(id);
}

/** Closes a file tab (the caller asked about unsaved edits first). The tab
 *  to its left, or the graph, is selected if it was. */
export function closeOrchestratorTab(id: string): void {
	const { fileTabs, selectedTabId } = store();
	const i = fileTabs.findIndex((t) => t.id === id);
	if (i < 0) return;
	const rest = fileTabs.filter((t) => t.id !== id);
	store().set({ fileTabs: rest });
	if (selectedTabId === id) {
		selectOrchestratorTab(rest[i - 1]?.id ?? null);
	}
	orchestratorApi.removeTab(fallbackProfileId(), id).catch(() => {});
}

/** The Workspaces whose files are open in Orchestrator tabs: their folders
 *  are watched, so the tabs reload on outside changes. */
export function tabWorkspaceIds(
	tabs: readonly OrchestratorFileTab[],
): string[] {
	return [...new Set(tabs.map((t) => t.workspaceId))];
}

/**
 * Opens (or closes) the file search over the Profile's Workspaces, for an
 * Orchestrator tab: every Workspace but the Orchestrator's own, or only
 * `workspaceIds` (a Workspace's "Open file…").
 */
export function toggleOrchestratorFileSearch(workspaceIds?: string[]): void {
	if (store().fileSearch && !workspaceIds) {
		store().set({ fileSearch: null });
		return;
	}
	const { workspaces, missingFolderIds } = useWorkspaceStore.getState();
	const ids =
		workspaceIds ??
		workWorkspaces(workspaces)
			.filter((w) => !missingFolderIds.has(w.id))
			.map((w) => w.id);
	store().set({ fileSearch: { workspaceIds: ids } });
}
