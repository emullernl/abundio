/**
 * Unsaved text in this Window by Workspace: which files hold some (an Agent's
 * close asks first), and keeping it when a Workspace was closed or removed
 * elsewhere without anyone being asked (ADR-0100).
 */
import { useExplorerStore } from "../stores/explorerStore";
import { useOrchestratorStore } from "../stores/orchestratorStore";
import {
	type UnsavedText,
	useUnsavedTextStore,
} from "../stores/unsavedTextStore";
import { useWorkspaceStore } from "../stores/workspaceStore";
import { appWindow } from "./appWindow";
import { fileWindows, machineFiles } from "./ipc";
import { tabPaneId } from "./orchestratorTabId";
import { collectPaneIds, parseTabLayout } from "./paneTree";
import type { WorkspaceWithTabs } from "./types";

const fileNameOf = (path: string) => path.split(/[\\/]/).pop() || path;

/** The folder a file is in, POSIX or Windows. */
export function folderOf(path: string): string {
	const cut = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
	if (cut < 0) return path;
	const folder = path.slice(0, cut);
	// The top itself: "/" or "C:\".
	return folder === "" || /^[A-Za-z]:$/.test(folder)
		? path.slice(0, cut + 1)
		: folder;
}

/** The File pane ids of a Workspace: those of its Tabs, and the
 *  **Orchestrator tabs** showing its files. */
function filePaneIds(
	ws: WorkspaceWithTabs,
	opts: { orchestratorTabs: boolean },
): string[] {
	const ids = ws.tabs.flatMap((t) => {
		const layout = parseTabLayout(t.layoutJson);
		return layout ? collectPaneIds(layout) : [];
	});
	if (opts.orchestratorTabs) {
		for (const tab of useOrchestratorStore.getState().fileTabs) {
			if (tab.workspaceId === ws.id) ids.push(tabPaneId(tab.id));
		}
	}
	return ids;
}

/** Names of these Workspaces' files with unsaved text in this Window: its
 *  File panes, Orchestrator tabs and File windows. */
export async function unsavedFileNames(
	workspaceIds: readonly string[],
): Promise<string[]> {
	const panes = useExplorerStore.getState().filePanes;
	const names = new Set<string>();
	for (const ws of useWorkspaceStore.getState().workspaces) {
		if (!workspaceIds.includes(ws.id)) continue;
		for (const id of filePaneIds(ws, { orchestratorTabs: true })) {
			if (panes[id]?.isDirty) names.add(panes[id].fileName);
		}
	}
	for (const w of await fileWindows.dirty([...workspaceIds])) {
		names.add(fileNameOf(w.filePath));
	}
	return [...names].sort();
}

/**
 * These Workspaces were closed (`removed`: deleted) elsewhere, and their
 * panes are about to go: keep their unsaved text. Call it before the teardown
 * and before they leave the store. Their File windows send theirs and close.
 *
 * An Orchestrator tab outlives a closed Workspace and keeps its own text;
 * only a removed one takes it along.
 */
export function keepUnsavedText(
	workspaceIds: readonly string[],
	opts: { removed: boolean },
): void {
	if (workspaceIds.length === 0) return;
	const panes = useExplorerStore.getState().filePanes;
	const texts: Omit<UnsavedText, "id">[] = [];
	for (const ws of useWorkspaceStore.getState().workspaces) {
		if (!workspaceIds.includes(ws.id)) continue;
		for (const id of filePaneIds(ws, { orchestratorTabs: opts.removed })) {
			const pane = panes[id];
			if (!pane?.isDirty || pane.content === null) continue;
			texts.push({
				filePath: pane.filePath,
				fileName: pane.fileName,
				workspaceName: ws.name,
				hostId: ws.joined?.hostId ?? null,
				content: pane.content,
				base: pane.baseContent ?? null,
			});
		}
	}
	useUnsavedTextStore.getState().add(texts);
	const label = appWindow()?.label;
	if (label) {
		fileWindows
			.handOver([...workspaceIds], label)
			.catch((e) => console.warn("[file-window] cannot hand over", e));
	}
}

/** Hear the text of File windows handed over. Returns the stop. */
export function startUnsavedTextHandOver(): () => void {
	const unlisten = fileWindows.onUnsavedText((t) => {
		useUnsavedTextStore.getState().add([
			{
				filePath: t.filePath,
				fileName: fileNameOf(t.filePath),
				workspaceName: t.workspaceName,
				// File windows show this computer's files only.
				hostId: null,
				content: t.content,
				base: t.base,
			},
		]);
	});
	return () => {
		unlisten.then((fn) => fn()).catch(() => {});
	};
}

/** Whether the folder of a kept text still exists; `null` when its machine
 *  cannot say now. */
export async function folderExists(
	t: Pick<UnsavedText, "hostId" | "filePath">,
): Promise<boolean | null> {
	try {
		const [kind] = await machineFiles.kinds(t.hostId, [folderOf(t.filePath)]);
		return kind === "dir";
	} catch {
		return null;
	}
}

export type SaveTextResult =
	| { state: "saved" }
	/** The file changed on disk since: ask before writing over it. */
	| { state: "changed" }
	| { state: "failed"; reason: string };

/** Write a kept text to its file, and drop it once it is there. */
export async function saveUnsavedText(
	t: UnsavedText,
	opts: { overwrite?: boolean } = {},
): Promise<SaveTextResult> {
	try {
		const there = await folderExists(t);
		if (there === false) {
			return { state: "failed", reason: "Its folder no longer exists." };
		}
		if (!opts.overwrite) {
			const [kind] = await machineFiles.kinds(t.hostId, [t.filePath]);
			if (kind !== "missing") {
				const now = await machineFiles.read(t.hostId, t.filePath);
				if (now.content !== t.base && now.content !== t.content) {
					return { state: "changed" };
				}
			}
		}
		await machineFiles.write(t.hostId, t.filePath, t.content);
	} catch (e) {
		return { state: "failed", reason: String(e) };
	}
	useUnsavedTextStore.getState().drop(t.id);
	return { state: "saved" };
}

/** Save every kept text that can be without asking. False, with the dialog
 *  on screen, when some could not. */
export async function saveAllUnsavedText(): Promise<boolean> {
	for (const t of useUnsavedTextStore.getState().entries) {
		await saveUnsavedText(t);
	}
	const left = useUnsavedTextStore.getState().entries.length > 0;
	if (left) useUnsavedTextStore.getState().setOpen(true);
	return !left;
}
