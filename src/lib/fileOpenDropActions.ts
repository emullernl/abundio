/**
 * Carries out a **File open drop** (ADR-0067) once `decideDropTarget` has
 * chosen where it lands: new Tabs, a pane beside another, or Orchestrator
 * tabs. Every Tab goes through the explorer store's `openFile`, so a file
 * already open is brought forward instead of opened twice.
 */

import { useExplorerStore } from "../stores/explorerStore";
import { useOrchestratorStore } from "../stores/orchestratorStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { askToOpenMany, showDropNote } from "./fileDropStore";
import { type DropTarget, planDroppedFiles, skippedNote } from "./fileOpenDrop";
import { fs as fsApi } from "./ipc";
import { buildFilePaneLayout } from "./markdownPreview";
import { openDroppedOrchestratorFile } from "./orchestratorTabs";
import { workspaceHoldingPath } from "./outsideFile";
import {
	findFilePaneByPath,
	insertBesideNode,
	parseTabLayout,
} from "./paneTree";
import { isOrchestrator, workWorkspaces } from "./workspaceKind";

export type PathKind = "file" | "dir" | "missing";

/** What each dropped path is; every path counts as a file when Rust
 *  cannot say. */
export function droppedPathKinds(paths: string[]): Promise<PathKind[]> {
	return fsApi.pathKinds(paths).catch(() => paths.map((): PathKind => "file"));
}

type OpenTarget = Extract<
	DropTarget,
	{ kind: "beside" } | { kind: "tabs" } | { kind: "orchestrator" }
>;

/** Opens the dropped `paths` at `target`. Folders and missing paths are
 *  skipped with a note; more than ten files ask first. */
export async function openDroppedFiles(
	target: OpenTarget,
	paths: string[],
	known?: PathKind[],
): Promise<void> {
	const kinds = known ?? (await droppedPathKinds(paths));
	const plan = planDroppedFiles(paths, kinds);
	const note = skippedNote(plan);
	if (note) showDropNote(note);
	if (plan.files.length === 0) return;
	if (
		plan.needsConfirm &&
		!(await askToOpenMany(
			plan.files.length,
			target.kind === "orchestrator" ? "orchestrator" : "tabs",
		))
	)
		return;

	try {
		if (target.kind === "orchestrator") {
			await openInOrchestrator(plan.files);
		} else if (target.kind === "beside" && plan.files.length === 1) {
			await openBeside(target, plan.files[0]);
		} else {
			const workspaceId = target.workspaceId;
			for (const path of plan.files) {
				await useExplorerStore.getState().openFile(workspaceId, path);
			}
		}
	} catch (e) {
		console.warn("[fileDrop] could not open a dropped file", e);
		showDropNote("Could not open the dropped file");
	}
}

/** The file already open in the Workspace, or a new File pane beside the
 *  target pane, which takes focus. */
async function openBeside(
	target: Extract<DropTarget, { kind: "beside" }>,
	path: string,
): Promise<void> {
	const wsStore = useWorkspaceStore.getState();
	const workspace = wsStore.workspaces.find((w) => w.id === target.workspaceId);
	if (!workspace) return;
	for (const tab of workspace.tabs) {
		const tabLayout = parseTabLayout(tab.layoutJson);
		const existing = tabLayout ? findFilePaneByPath(tabLayout, path) : null;
		if (existing) {
			wsStore.setActiveTab(workspace.id, tab.id);
			wsStore.setFocusedPane(existing.id);
			return;
		}
	}
	const tab = workspace.tabs.find((t) => t.id === target.tabId);
	const layout = tab ? parseTabLayout(tab.layoutJson) : null;
	if (!tab || !layout) {
		await useExplorerStore.getState().openFile(workspace.id, path);
		return;
	}
	const { layout: node, filePaneId } = buildFilePaneLayout(path);
	const next = insertBesideNode(layout, target.paneId, node, target.edge);
	if (next === layout) {
		// The target pane went away during the drag.
		await useExplorerStore.getState().openFile(workspace.id, path);
		return;
	}
	await wsStore.updateLayout(tab.id, next);
	wsStore.setFocusedPane(filePaneId);
}

/** One Orchestrator tab per file, belonging to the Workspace whose folder
 *  holds it, else to the Orchestrator workspace. The last one is selected. */
async function openInOrchestrator(files: string[]): Promise<void> {
	const all = useWorkspaceStore.getState().workspaces;
	const orchestratorId = all.find((w) => isOrchestrator(w))?.id;
	const work = workWorkspaces(all);
	for (const [i, path] of files.entries()) {
		const workspaceId = workspaceHoldingPath(path, work) ?? orchestratorId;
		if (!workspaceId) return;
		const last = i === files.length - 1;
		await openDroppedOrchestratorFile(workspaceId, path, { focus: last });
		if (last) useOrchestratorStore.getState().set({ fileTabFocused: true });
	}
}
