import { useEffect, useMemo, useRef } from "react";
import type { OrchestratorFileTab } from "../lib/ipc";
import { fs as fsApi } from "../lib/ipc";
import { tabPaneId, tabWorkspaceIds } from "../lib/orchestratorTabs";
import { isOutsideFile } from "../lib/outsideFile";
import { parseTabLayout } from "../lib/paneTree";
import type { PaneNode } from "../lib/types";
import {
	applyFsChange as applyIndexFsChange,
	dropWorkspaceIndex,
	loadWorkspaceIndex,
} from "../lib/workspaceFileIndex";
import { useExplorerStore } from "../stores/explorerStore";
import { useOrchestratorStore } from "../stores/orchestratorStore";
import { usePtyActivityStore } from "../stores/ptyActivityStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

interface ActiveWatcher {
	workspaceId: string;
	unlisten: (() => void) | null;
	cancelled: boolean;
}

/**
 * Compute the set of roots that should currently be watched: the intersection
 * of workspaces with a non-empty `rootFolder` and the opened-workspace set.
 * Exported for testing.
 */
export function computeDesiredRoots(
	workspaces: ReadonlyArray<{ id: string; rootFolder: string }>,
	openedWorkspaceIds: ReadonlySet<string>,
): Map<string, string> {
	const out = new Map<string, string>();
	for (const w of workspaces) {
		if (openedWorkspaceIds.has(w.id) && w.rootFolder) {
			out.set(w.rootFolder, w.id);
		}
	}
	return out;
}

/** The File panes of a Workspace's Orchestrator tabs, which are in no
 *  Tab's layout. Exported for testing. */
export function orchestratorPaneIdsFor(
	tabs: readonly OrchestratorFileTab[],
	workspaceId: string,
): string[] {
	return tabs
		.filter((t) => t.workspaceId === workspaceId)
		.map((t) => tabPaneId(t.id));
}

function filePathsOf(node: PaneNode, out: string[]): void {
	if (node.type === "file") out.push(node.filePath);
	else if (node.type === "split") {
		filePathsOf(node.first, out);
		filePathsOf(node.second, out);
	}
}

/**
 * The **Outside files** (ADR-0067) to watch one by one, since no
 * Workspace's own watch covers them: each file's path and the Workspaces
 * showing it, in a Tab of a watched Workspace or in an Orchestrator tab.
 * Exported for testing.
 */
export function computeOutsideFiles(
	workspaces: ReadonlyArray<{
		id: string;
		rootFolder: string;
		tabs: ReadonlyArray<{ layoutJson: string }>;
	}>,
	watchedWorkspaceIds: ReadonlySet<string>,
	fileTabs: readonly OrchestratorFileTab[],
): Map<string, Set<string>> {
	const out = new Map<string, Set<string>>();
	const add = (path: string, workspaceId: string) => {
		const set = out.get(path) ?? new Set<string>();
		set.add(workspaceId);
		out.set(path, set);
	};
	for (const w of workspaces) {
		if (!watchedWorkspaceIds.has(w.id) || !w.rootFolder) continue;
		for (const tab of w.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			const paths: string[] = [];
			filePathsOf(layout, paths);
			for (const p of paths) if (isOutsideFile(p, w.rootFolder)) add(p, w.id);
		}
	}
	for (const t of fileTabs) {
		if (t.kind !== "file") continue;
		const w = workspaces.find((x) => x.id === t.workspaceId);
		if (w && isOutsideFile(t.path, w.rootFolder)) add(t.path, w.id);
	}
	return out;
}

/**
 * Decide how an `fs-change` payload should be routed into the explorer store.
 * `refreshPaths` are parent dirs whose listing must be re-fetched; `reload` is
 * whether open file panes need a content reload / conflict check. The two are
 * independent: a metadata-only touch yields `refreshPaths` but no `reload`.
 * Exported for testing.
 */
export function routeFsChange(change: {
	paths: string[];
	changedFiles: string[];
	removedFiles: string[];
}): { refreshPaths: string[]; reload: boolean } {
	return {
		refreshPaths: change.paths,
		reload: change.changedFiles.length > 0 || change.removedFiles.length > 0,
	};
}

/**
 * Given the currently-active roots and the desired roots, return which roots
 * to start watching and which to stop. Exported for testing.
 */
export function diffRoots(
	active: ReadonlySet<string>,
	desired: ReadonlyMap<string, string>,
): { toStart: string[]; toStop: string[] } {
	const toStart: string[] = [];
	const toStop: string[] = [];
	for (const root of active) {
		if (!desired.has(root)) toStop.push(root);
	}
	for (const root of desired.keys()) {
		if (!active.has(root)) toStart.push(root);
	}
	return { toStart, toStop };
}

/**
 * Owns the Rust `fs_watch_start` / `fs_watch_stop` lifecycle for every
 * currently-opened workspace, and routes `fs-change` events into the explorer
 * store: directory listings are refreshed (`refreshDirs`) and open tabs
 * auto-reload (clean tabs) or surface a conflict banner (dirty tabs).
 *
 * The watcher set is driven by `ptyActivityStore.openedWorkspaceIds`, not by
 * which workspace is visible. Switching workspaces is a no-op for this hook —
 * opened workspaces keep their watchers alive in the background, so edits
 * made elsewhere are still picked up, including their explorer-tree listings.
 * Closing or deleting a workspace stops its watcher.
 */
export function useFileReloadWatcher() {
	const opened = usePtyActivityStore((s) => s.openedWorkspaceIds);
	const fileTabs = useOrchestratorStore((s) => s.fileTabs);
	// Workspaces with a file open in an Orchestrator tab are watched too,
	// Opened or not, so those tabs reload on outside changes (ADR-0058).
	const openedWorkspaceIds = useMemo(() => {
		const extra = tabWorkspaceIds(fileTabs);
		if (extra.every((id) => opened.has(id))) return opened;
		return new Set([...opened, ...extra]);
	}, [opened, fileTabs]);
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const activeRef = useRef<Map<string, ActiveWatcher>>(new Map());

	useEffect(() => {
		const active = activeRef.current;
		const desired = computeDesiredRoots(workspaces, openedWorkspaceIds);
		const { toStart, toStop } = diffRoots(new Set(active.keys()), desired);

		for (const root of toStop) {
			const entry = active.get(root);
			if (entry) {
				entry.cancelled = true;
				entry.unlisten?.();
				dropWorkspaceIndex(entry.workspaceId);
				active.delete(root);
			}
			fsApi.watchStop(root).catch(() => {});
		}

		for (const root of toStart) {
			const workspaceId = desired.get(root);
			if (!workspaceId) continue;
			const entry: ActiveWatcher = {
				workspaceId,
				unlisten: null,
				cancelled: false,
			};
			active.set(root, entry);
			fsApi.watchStart(root).catch((err) => {
				console.error("[useFileReloadWatcher] watchStart failed:", err);
			});
			// The terminal-file-link feature needs a sync membership check on
			// every link-provider hover. Build the index here, in parallel with
			// watchStart, so subsequent fs-change events arrive at a populated
			// set. Watcher and index then drift together.
			loadWorkspaceIndex(workspaceId, root).catch((err) => {
				console.error("[useFileReloadWatcher] loadWorkspaceIndex failed:", err);
			});
			fsApi
				.onFsChange(root, (change) => {
					applyIndexFsChange(
						entry.workspaceId,
						change.changedFiles,
						change.removedFiles,
					);
					const { refreshPaths, reload } = routeFsChange(change);
					if (refreshPaths.length > 0) {
						useExplorerStore
							.getState()
							.refreshDirs(refreshPaths)
							.catch((err) => {
								console.error(
									"[useFileReloadWatcher] refreshDirs failed:",
									err,
								);
							});
					}
					if (!reload) return;
					useExplorerStore
						.getState()
						.handleFsChange(
							entry.workspaceId,
							change.changedFiles,
							change.removedFiles,
							orchestratorPaneIdsFor(
								useOrchestratorStore.getState().fileTabs,
								entry.workspaceId,
							),
						)
						.catch((err) => {
							console.error(
								"[useFileReloadWatcher] handleFsChange failed:",
								err,
							);
						});
				})
				.then((unlisten) => {
					if (entry.cancelled) unlisten();
					else entry.unlisten = unlisten;
				})
				.catch((err) => {
					console.error(
						"[useFileReloadWatcher] onFsChange listen failed:",
						err,
					);
				});
		}
	}, [openedWorkspaceIds, workspaces]);

	// Outside files: one watch per file, on top of the Workspace watches.
	const outside = useMemo(
		() => computeOutsideFiles(workspaces, openedWorkspaceIds, fileTabs),
		[workspaces, openedWorkspaceIds, fileTabs],
	);
	const outsideRef = useRef(outside);
	outsideRef.current = outside;
	const fileWatchesRef = useRef<Map<string, ActiveWatcher>>(new Map());
	useEffect(() => {
		const watches = fileWatchesRef.current;
		for (const [path, entry] of watches) {
			if (outside.has(path)) continue;
			entry.cancelled = true;
			entry.unlisten?.();
			watches.delete(path);
			fsApi.watchFileStop(path).catch(() => {});
		}
		for (const path of outside.keys()) {
			if (watches.has(path)) continue;
			const entry: ActiveWatcher = {
				workspaceId: "",
				unlisten: null,
				cancelled: false,
			};
			watches.set(path, entry);
			fsApi.watchFileStart(path).catch((err) => {
				console.warn("[useFileReloadWatcher] watchFileStart failed:", err);
				// Forget it, so the next change of the layouts tries again.
				if (watches.get(path) === entry) {
					entry.cancelled = true;
					entry.unlisten?.();
					watches.delete(path);
				}
			});
			fsApi
				.onFsChange(path, (change) => {
					if (!routeFsChange(change).reload) return;
					const fileTabsNow = useOrchestratorStore.getState().fileTabs;
					for (const workspaceId of outsideRef.current.get(path) ?? []) {
						useExplorerStore
							.getState()
							.handleFsChange(
								workspaceId,
								change.changedFiles,
								change.removedFiles,
								orchestratorPaneIdsFor(fileTabsNow, workspaceId),
							)
							.catch((err) => {
								console.error(
									"[useFileReloadWatcher] handleFsChange failed:",
									err,
								);
							});
					}
				})
				.then((unlisten) => {
					if (entry.cancelled) unlisten();
					else entry.unlisten = unlisten;
				})
				.catch(() => {});
		}
	}, [outside]);

	useEffect(() => {
		const watches = fileWatchesRef.current;
		return () => {
			for (const [path, entry] of watches) {
				entry.cancelled = true;
				entry.unlisten?.();
				fsApi.watchFileStop(path).catch(() => {});
			}
			watches.clear();
		};
	}, []);

	useEffect(() => {
		const active = activeRef.current;
		return () => {
			for (const [root, entry] of active) {
				entry.cancelled = true;
				entry.unlisten?.();
				dropWorkspaceIndex(entry.workspaceId);
				fsApi.watchStop(root).catch(() => {});
			}
			active.clear();
		};
	}, []);
}
