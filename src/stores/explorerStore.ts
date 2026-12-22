import { create } from "zustand";
import {
	clearEditorStateCache,
	getSerializableEditorState,
} from "../components/FileViewer/CodeEditor";
import {
	commitDiffKey,
	diffPaneName,
	diffRealPath,
	parseCommitDiffKey,
} from "../lib/commitDiffKey";
import { fs as fsApi, git as gitApi, tabs as tabsApi } from "../lib/ipc";
import { getLanguage } from "../lib/languageMap";
import {
	buildFilePaneLayout,
	pruneNonMarkdownPreviews,
} from "../lib/markdownPreview";
import {
	collectPaneIds,
	findFilePaneByPath,
	findNode,
	parseTabLayout,
	wrapInSplit,
} from "../lib/paneTree";
import type {
	DirEntry,
	GitChangedFile,
	MarkdownView,
	PaneNode,
} from "../lib/types";
import { isUnifiedDiffFile, parseUnifiedDiff } from "../lib/unifiedDiff";
import { useWorkspaceStore } from "./workspaceStore";

// Cache to survive unregisterFilePane calls (React Strict Mode unmount/remount and
// async updateLayout causing filePath prop changes). Keyed by paneId.
const diffContentCache = new Map<
	string,
	{ original: string; modified: string; filePath: string }
>();

// ── FilePaneState — runtime state for a file leaf, keyed by paneId ──

export interface FilePaneState {
	filePath: string;
	fileName: string;
	fileType: "text" | "image" | "pdf" | "binary" | "diff";
	content: string | null;
	mime: string | null;
	isDirty: boolean;
	/** What the file held when its unsaved edits began, so a save after its
	 *  Workspace is gone can tell whether the file changed since. */
	baseContent?: string | null;
	language: string | null;
	diffSource: "git" | "file" | null;
	externallyChanged: boolean;
	deletedOnDisk: boolean;
	loading: boolean;
	// Diff-specific fields
	diffOriginal: string | null;
	diffModified: string | null;
	diffSection: GitChangedFile["section"] | null;
	isDeleted: boolean;
	/** A Commit diff pane whose content could not be fetched — the commit
	 *  was rebased away or garbage-collected. The pane says so instead of
	 *  staying blank. */
	diffLoadFailed?: boolean;
	/** The file was not there when the pane loaded (a restored Tab whose
	 *  file was moved or deleted): the pane says so instead of showing an
	 *  empty editor. */
	notFound?: boolean;
}

function makeEmptyPaneState(filePath: string): FilePaneState {
	const fileName = filePath.split("/").pop() || "Untitled";
	const ext = fileName.includes(".") ? fileName.split(".").pop() || null : null;
	return {
		filePath,
		fileName,
		fileType: "text",
		content: null,
		mime: null,
		isDirty: false,
		language: getLanguage(ext),
		diffSource: null,
		externallyChanged: false,
		deletedOnDisk: false,
		loading: true,
		diffOriginal: null,
		diffModified: null,
		diffSection: null,
		isDeleted: false,
	};
}

interface ExplorerState {
	filePanes: Record<string, FilePaneState>; // paneId → state
	expandedDirs: Record<string, boolean>;
	dirContents: Record<string, DirEntry[]>;
	pendingGotoLine: { filePath: string; line: number } | null;
	pendingEdit: PendingEditMode | null;

	// Called by FilePane on mount — triggers content load
	registerFilePane: (
		paneId: string,
		filePath: string,
		isDiff?: boolean,
		diffSource?: "git" | "file",
		diffSection?: GitChangedFile["section"] | null,
		isDeleted?: boolean,
		diffOriginal?: string | null,
		diffModified?: string | null,
	) => void;
	// Called by FilePane on unmount
	unregisterFilePane: (paneId: string) => void;
	// Clears all file pane state for a workspace (used on workspace close)
	clearWorkspaceFilePanes: (workspaceId: string) => void;

	// Navigates to a file by updating the layout (or creating a new tab)
	/** `activate: false` opens it without switching to its Tab (Agent
	 *  control's `file open` without `--focus`). */
	openFile: (
		workspaceId: string,
		filePath: string,
		/** `view`: the markdown view a *new* pane starts in (ADR-0061). A Tab
		 *  already showing the file keeps its own. */
		opts?: { activate?: boolean; view?: MarkdownView },
	) => Promise<void>;
	openFileAsDiff: (workspaceId: string, filePath: string) => Promise<void>;
	openDiff: (
		workspaceId: string,
		filePath: string,
		original: string,
		modified: string,
		section?: GitChangedFile["section"] | null,
		isDeleted?: boolean,
		opts?: { activate?: boolean },
	) => void;
	/** Open (or focus) the read-only **Commit diff pane** for one file at one
	 *  commit. Keyed per commit, so it never replaces the live `diff:` pane. */
	openCommitDiff: (
		workspaceId: string,
		oid: string,
		filePath: string,
		original: string,
		modified: string,
		isDeleted?: boolean,
		opts?: { activate?: boolean },
	) => void;
	/** Shared body of `openDiff` / `openCommitDiff`, by pane key. */
	openDiffPane: (
		workspaceId: string,
		diffKey: string,
		original: string,
		modified: string,
		section: GitChangedFile["section"] | null,
		isDeleted: boolean,
		opts?: { activate?: boolean },
	) => void;
	/** Seed a diff pane's content under `paneId` before it mounts (an
	 *  Orchestrator tab showing a live diff, ADR-0058). */
	seedDiffPane: (
		paneId: string,
		diffKey: string,
		original: string,
		modified: string,
		section: GitChangedFile["section"] | null,
	) => void;
	/** Fill a Commit diff pane that has no content — one restored from a saved
	 *  layout, since diff content lives only in memory. Commits are immutable,
	 *  so this runs once and never again. */
	loadCommitDiff: (paneId: string, cwd: string) => Promise<void>;

	// Inline create / rename in the file tree
	startCreate: (parentDir: string, kind: "file" | "folder") => void;
	startRename: (targetPath: string, isDir: boolean) => void;
	cancelEdit: () => void;
	commitEdit: (name: string) => Promise<void>;

	// Open a file by splitting the focused pane in the given direction
	openFileInSplit: (
		workspaceId: string,
		filePath: string,
		direction: "horizontal" | "vertical",
	) => Promise<void>;

	updateFileContent: (paneId: string, content: string) => void;
	saveFile: (paneId: string) => Promise<void>;

	toggleDir: (path: string) => Promise<void>;
	loadDir: (path: string) => Promise<void>;
	refreshDirs: (paths: string[]) => Promise<void>;

	setPendingGotoLine: (
		target: { filePath: string; line: number } | null,
	) => void;
	/** `extraPaneIds`: File panes of this Workspace that are in no Tab's
	 *  layout (its Orchestrator tabs). */
	handleFsChange: (
		workspaceId: string,
		changedFiles: string[],
		removedFiles: string[],
		extraPaneIds?: Iterable<string>,
	) => Promise<void>;

	reloadPaneFromDisk: (paneId: string) => Promise<void>;
	openDiffAsText: (paneId: string) => void;
	viewFileAsDiff: (paneId: string) => void;
	reloadTabFromDisk: (paneId: string) => Promise<void>; // alias for compat
	dismissExternalChange: (paneId: string) => void;

	// Legacy compat helpers — these have no effect but prevent import errors
	// during the transition period. They will be removed in a follow-up.
	closeFileTab: (paneId: string) => void;
	setActiveFileTab: (paneId: string | null) => void;
}

// ── Pending edit state for inline create / rename in the file tree ──

export type PendingEditMode =
	| { kind: "create"; type: "file" | "folder"; parentDir: string }
	| {
			kind: "rename";
			targetPath: string;
			isDir: boolean;
			initialName: string;
	  };

// ── Internal helpers ──

function getActiveTabLayout(workspaceId: string): {
	tabId: string;
	layout: PaneNode;
} | null {
	const wsStore = useWorkspaceStore.getState();
	const workspace = wsStore.workspaces.find((w) => w.id === workspaceId);
	const tabId = wsStore.activeTabByWorkspace[workspaceId];
	const tab = workspace?.tabs.find((t) => t.id === tabId);
	if (!tab) return null;
	const layout = parseTabLayout(tab.layoutJson);
	if (!layout) return null;
	return { tabId, layout };
}

function renameFileInLayout(
	node: PaneNode,
	oldPath: string,
	newPath: string,
): PaneNode {
	if (node.type === "file") {
		if (node.filePath === oldPath) return { ...node, filePath: newPath };
		const diffKey = `diff:${oldPath}`;
		if (node.filePath === diffKey)
			return { ...node, filePath: `diff:${newPath}` };
		return node;
	}
	if (node.type !== "split") return node;
	const first = renameFileInLayout(node.first, oldPath, newPath);
	const second = renameFileInLayout(node.second, oldPath, newPath);
	if (first === node.first && second === node.second) return node;
	return { ...node, first, second };
}

async function loadFilePaneContent(paneId: string, filePath: string) {
	const store = useExplorerStore.getState();
	// Guard: pane may have unmounted
	if (!store.filePanes[paneId]) return;

	try {
		const result = await fsApi.readFile(filePath);
		useExplorerStore.setState((s) => {
			if (!s.filePanes[paneId]) return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...s.filePanes[paneId],
						fileType: result.fileType,
						content: result.content,
						mime: result.mime,
						loading: false,
						diffOriginal: null,
						diffModified: null,
						diffSource: null,
					},
				},
			};
		});
	} catch {
		// Read failed — mark not loading, and say so when the file is gone.
		const notFound = await fsApi
			.fileExists(filePath)
			.then((exists) => !exists)
			.catch(() => false);
		useExplorerStore.setState((s) => {
			if (!s.filePanes[paneId]) return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...s.filePanes[paneId],
						loading: false,
						...(notFound ? { notFound: true } : {}),
					},
				},
			};
		});
	}
}

async function loadStandaloneDiffPaneContent(paneId: string, filePath: string) {
	try {
		const result = await fsApi.readFile(filePath);
		const content = result.content ?? "";
		const parsed = parseUnifiedDiff(content);
		useExplorerStore.setState((s) => {
			if (!s.filePanes[paneId]) return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...s.filePanes[paneId],
						fileType: "diff",
						content,
						mime: result.mime,
						loading: false,
						diffSource: "file",
						diffOriginal: parsed.original,
						diffModified: parsed.modified,
						language: parsed.languagePath
							? getLanguage(parsed.languagePath.split(".").pop() ?? null)
							: null,
					},
				},
			};
		});
	} catch {
		useExplorerStore.setState((s) => {
			if (!s.filePanes[paneId]) return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: { ...s.filePanes[paneId], loading: false },
				},
			};
		});
	}
}

export const useExplorerStore = create<ExplorerState>((set, get) => ({
	filePanes: {},
	expandedDirs: {},
	dirContents: {},
	pendingGotoLine: null,
	pendingEdit: null,

	registerFilePane: (
		paneId,
		filePath,
		isDiff,
		diffSource,
		diffSection,
		isDeleted,
		diffOriginal,
		diffModified,
	) => {
		const existing = get().filePanes[paneId];
		// If already registered for same file, no-op
		if (existing && existing.filePath === filePath) return;

		if (isDiff && diffSource !== "file") {
			const realPath = diffRealPath(filePath);
			const ext = realPath.includes(".")
				? realPath.split(".").pop() || null
				: null;
			const fileName = diffPaneName(filePath);
			// Recover diff content from cache (survives unregisterFilePane due to
			// React Strict Mode unmount/remount or async layout updates).
			const cached = diffContentCache.get(paneId);
			if (cached?.filePath === filePath) diffContentCache.delete(paneId);
			const resolvedOriginal =
				diffOriginal ??
				(cached?.filePath === filePath ? cached.original : null);
			const resolvedModified =
				diffModified ??
				(cached?.filePath === filePath ? cached.modified : null);
			set((s) => ({
				filePanes: {
					...s.filePanes,
					[paneId]: {
						filePath,
						fileName,
						fileType: "diff",
						content: null,
						mime: null,
						isDirty: false,
						language: getLanguage(ext),
						diffSource: "git",
						externallyChanged: false,
						deletedOnDisk: false,
						loading: false,
						diffOriginal: resolvedOriginal,
						diffModified: resolvedModified,
						diffSection: diffSection ?? null,
						isDeleted: isDeleted ?? false,
					},
				},
			}));
		} else {
			set((s) => ({
				filePanes: {
					...s.filePanes,
					[paneId]: makeEmptyPaneState(filePath),
				},
			}));
			if (diffSource === "file") {
				loadStandaloneDiffPaneContent(paneId, filePath);
			} else {
				loadFilePaneContent(paneId, filePath);
			}
		}
	},

	unregisterFilePane: (paneId) => {
		const pane = get().filePanes[paneId];
		if (
			pane?.diffSource === "git" &&
			pane.diffOriginal != null &&
			pane.diffModified != null
		) {
			const cached = {
				original: pane.diffOriginal,
				modified: pane.diffModified,
				filePath: pane.filePath,
			};
			diffContentCache.set(paneId, cached);
			setTimeout(() => {
				if (diffContentCache.get(paneId) === cached)
					diffContentCache.delete(paneId);
			}, 0);
		}
		clearEditorStateCache(paneId);
		set((s) => {
			const { [paneId]: _removed, ...rest } = s.filePanes;
			return { filePanes: rest };
		});
	},

	clearWorkspaceFilePanes: (workspaceId) => {
		// Clear all file pane states that belong to this workspace's tabs
		const wsStore = useWorkspaceStore.getState();
		const workspace = wsStore.workspaces.find((w) => w.id === workspaceId);
		if (!workspace) return;
		const paneIdsToRemove = new Set<string>();
		for (const tab of workspace.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			for (const id of collectPaneIds(layout)) {
				paneIdsToRemove.add(id);
			}
		}
		set((s) => {
			const filePanes = { ...s.filePanes };
			for (const id of paneIdsToRemove) {
				clearEditorStateCache(id);
				delete filePanes[id];
			}
			return { filePanes, pendingEdit: null };
		});
	},

	openFile: async (workspaceId, filePath, opts) => {
		const activate = opts?.activate ?? true;
		const wsStore = useWorkspaceStore.getState();
		const workspace = wsStore.workspaces.find((w) => w.id === workspaceId);
		if (workspace) {
			for (const tab of workspace.tabs) {
				const layout = parseTabLayout(tab.layoutJson);
				if (!layout) continue;
				const existing = findFilePaneByPath(layout, filePath);
				if (existing) {
					if (activate) {
						wsStore.setActiveTab(workspaceId, tab.id);
						wsStore.setFocusedPane(existing.id);
					}
					return;
				}
			}
		}
		const { layout: seedLayout } = buildFilePaneLayout(filePath, opts?.view);
		await wsStore.createTab(workspaceId, undefined, seedLayout, { activate });
	},

	openFileAsDiff: async (workspaceId, filePath) => {
		const result = await fsApi.readFile(filePath);
		const content = result.content ?? "";
		if (!isUnifiedDiffFile(filePath, content)) {
			await get().openFile(workspaceId, filePath);
			return;
		}

		const parsed = parseUnifiedDiff(content);
		const wsStore = useWorkspaceStore.getState();
		const workspace = wsStore.workspaces.find((w) => w.id === workspaceId);

		if (workspace) {
			for (const tab of workspace.tabs) {
				const layout = parseTabLayout(tab.layoutJson);
				if (!layout) continue;
				const existing = findFilePaneByPath(layout, filePath);
				if (existing) {
					set((s) => ({
						filePanes: {
							...s.filePanes,
							[existing.id]: {
								...makeEmptyPaneState(filePath),
								fileType: "diff",
								content,
								mime: result.mime,
								loading: false,
								language: parsed.languagePath
									? getLanguage(parsed.languagePath.split(".").pop() ?? null)
									: (s.filePanes[existing.id]?.language ?? null),
								diffSource: "file",
								diffOriginal: parsed.original,
								diffModified: parsed.modified,
							},
						},
					}));
					wsStore.setActiveTab(workspaceId, tab.id);
					wsStore.setFocusedPane(existing.id);
					return;
				}
			}
		}

		const paneId = crypto.randomUUID();
		set((s) => ({
			filePanes: {
				...s.filePanes,
				[paneId]: {
					...makeEmptyPaneState(filePath),
					fileType: "diff",
					content,
					mime: result.mime,
					loading: false,
					language: parsed.languagePath
						? getLanguage(parsed.languagePath.split(".").pop() ?? null)
						: (s.filePanes[paneId]?.language ?? null),
					diffSource: "file",
					diffOriginal: parsed.original,
					diffModified: parsed.modified,
				},
			},
		}));
		await wsStore.createTab(workspaceId, undefined, {
			type: "file",
			id: paneId,
			filePath,
			diffSource: "file",
		});
	},

	openDiff: (
		workspaceId,
		filePath,
		original,
		modified,
		section,
		isDeleted,
		opts,
	) =>
		get().openDiffPane(
			workspaceId,
			`diff:${filePath}`,
			original,
			modified,
			section ?? null,
			isDeleted ?? false,
			opts,
		),

	openCommitDiff: (
		workspaceId,
		oid,
		filePath,
		original,
		modified,
		isDeleted,
		opts,
	) =>
		get().openDiffPane(
			workspaceId,
			commitDiffKey(oid, filePath),
			original,
			modified,
			null,
			isDeleted ?? false,
			opts,
		),

	loadCommitDiff: async (paneId, cwd) => {
		const pane = get().filePanes[paneId];
		const commit = pane ? parseCommitDiffKey(pane.filePath) : null;
		if (!pane || !commit || pane.diffOriginal != null) return;
		try {
			const diff = await gitApi.commitFileDiff(cwd, commit.oid, commit.path);
			set((s) => {
				const current = s.filePanes[paneId];
				// The pane may have closed, or been re-pointed, while we waited.
				if (!current || current.filePath !== pane.filePath) return s;
				return {
					filePanes: {
						...s.filePanes,
						[paneId]: {
							...current,
							diffOriginal: diff.original,
							diffModified: diff.modified,
							diffLoadFailed: false,
						},
					},
				};
			});
		} catch (e) {
			// Usually the commit is gone (rebased away, gc'd). A diff pane with no
			// content renders nothing, so record it and let the pane explain.
			console.error(e);
			set((s) => {
				const current = s.filePanes[paneId];
				if (!current || current.filePath !== pane.filePath) return s;
				return {
					filePanes: {
						...s.filePanes,
						[paneId]: { ...current, diffLoadFailed: true },
					},
				};
			});
		}
	},

	openDiffPane: (
		workspaceId,
		diffKey,
		original,
		modified,
		section,
		isDeleted,
		opts,
	) => {
		const activate = opts?.activate ?? true;
		const wsStore = useWorkspaceStore.getState();
		const workspace = wsStore.workspaces.find((w) => w.id === workspaceId);

		// Check if diff pane already exists in any tab
		if (workspace) {
			for (const tab of workspace.tabs) {
				const layout = parseTabLayout(tab.layoutJson);
				if (!layout) continue;
				const existing = findFilePaneByPath(layout, diffKey);
				if (existing) {
					// Update diff content, activate the tab, and focus
					set((s) => ({
						filePanes: {
							...s.filePanes,
							[existing.id]: {
								...s.filePanes[existing.id],
								diffOriginal: original,
								diffModified: modified,
								diffSection: section ?? null,
								isDeleted: isDeleted ?? false,
							},
						},
					}));
					if (activate) {
						wsStore.setActiveTab(workspaceId, tab.id);
						wsStore.setFocusedPane(existing.id);
					}
					return;
				}
			}
		}

		// Seed diff content eagerly so FilePane has it when it mounts
		const newPaneId = crypto.randomUUID();
		const realPath = diffRealPath(diffKey);
		const ext = realPath.includes(".")
			? realPath.split(".").pop() || null
			: null;
		set((s) => ({
			filePanes: {
				...s.filePanes,
				[newPaneId]: {
					filePath: diffKey,
					fileName: diffPaneName(diffKey),
					fileType: "diff",
					content: null,
					mime: null,
					isDirty: false,
					language: getLanguage(ext),
					diffSource: "git",
					externallyChanged: false,
					deletedOnDisk: false,
					loading: false,
					diffOriginal: original,
					diffModified: modified,
					diffSection: section ?? null,
					isDeleted: isDeleted ?? false,
				},
			},
		}));

		const seedLayout: PaneNode = {
			type: "file",
			id: newPaneId,
			filePath: diffKey,
			isDiff: true,
			diffSection: section || undefined,
			isDeleted: isDeleted || undefined,
		};

		// Always open diff in a new tab
		useWorkspaceStore
			.getState()
			.createTab(workspaceId, undefined, seedLayout, { activate })
			.catch(() => {});
	},

	seedDiffPane: (paneId, diffKey, original, modified, section) => {
		const realPath = diffRealPath(diffKey);
		const ext = realPath.includes(".")
			? realPath.split(".").pop() || null
			: null;
		set((s) => ({
			filePanes: {
				...s.filePanes,
				[paneId]: {
					filePath: diffKey,
					fileName: diffPaneName(diffKey),
					fileType: "diff",
					content: null,
					mime: null,
					isDirty: false,
					language: getLanguage(ext),
					diffSource: "git",
					externallyChanged: false,
					deletedOnDisk: false,
					loading: false,
					diffOriginal: original,
					diffModified: modified,
					diffSection: section,
					isDeleted: false,
				},
			},
		}));
	},

	startCreate: async (parentDir, kind) => {
		const { expandedDirs, loadDir } = get();
		if (!expandedDirs[parentDir]) {
			await loadDir(parentDir);
			set((s) => ({
				expandedDirs: { ...s.expandedDirs, [parentDir]: true },
			}));
		}
		set({ pendingEdit: { kind: "create", type: kind, parentDir } });
	},

	startRename: (targetPath, isDir) => {
		const { dirContents } = get();
		const parentDir = targetPath.substring(0, targetPath.lastIndexOf("/"));
		const entries = dirContents[parentDir] ?? [];
		const entry = entries.find((e) => e.path === targetPath);
		const initialName = entry?.name ?? targetPath.split("/").pop() ?? "";
		set({
			pendingEdit: { kind: "rename", targetPath, isDir, initialName },
		});
	},

	cancelEdit: () => set({ pendingEdit: null }),

	commitEdit: async (name) => {
		const trimmed = name.trim();
		const { pendingEdit } = get();
		if (!pendingEdit) return;

		// Validate: empty or contains path separators
		if (!trimmed || /[/\\:]/.test(trimmed)) {
			set({ pendingEdit: null });
			return;
		}

		try {
			if (pendingEdit.kind === "create") {
				const { parentDir, type } = pendingEdit;
				const newPath = `${parentDir}/${trimmed}`;
				if (type === "file") {
					await fsApi.createFile(newPath);
				} else {
					await fsApi.createFolder(newPath);
				}
				await get().refreshDirs([parentDir]);
			} else {
				// rename
				const { targetPath, initialName } = pendingEdit;
				if (trimmed === initialName) {
					set({ pendingEdit: null });
					return;
				}
				const parentDir = targetPath.substring(0, targetPath.lastIndexOf("/"));
				const newPath = `${parentDir}/${trimmed}`;
				await fsApi.rename(targetPath, newPath);
				await get().refreshDirs([parentDir]);

				// Update any open file panes pointing at the old path
				set((s) => {
					const updatedPanes: Record<string, FilePaneState> = {};
					for (const [paneId, pane] of Object.entries(s.filePanes)) {
						const realPath = pane.filePath.startsWith("diff:")
							? pane.filePath.slice("diff:".length)
							: pane.filePath;
						if (realPath === targetPath) {
							const isDiffPane = pane.filePath.startsWith("diff:");
							updatedPanes[paneId] = {
								...pane,
								filePath: isDiffPane ? `diff:${newPath}` : newPath,
								fileName: trimmed,
								deletedOnDisk: false,
							};
						} else {
							updatedPanes[paneId] = pane;
						}
					}
					return { filePanes: updatedPanes };
				});

				// Update pane layouts in all workspaces so file leaves reflect new path
				const wsStore = useWorkspaceStore.getState();
				for (const workspace of wsStore.workspaces) {
					for (const tab of workspace.tabs) {
						const layout = parseTabLayout(tab.layoutJson);
						if (!layout) continue;
						const renamed = renameFileInLayout(layout, targetPath, newPath);
						// A markdown file renamed to a non-markdown extension drops
						// its preview pane.
						const updated = pruneNonMarkdownPreviews(renamed);
						if (updated !== layout) {
							wsStore.updateLayout(tab.id, updated).catch(() => {});
						}
					}
				}
			}
		} finally {
			set({ pendingEdit: null });
		}
	},

	openFileInSplit: async (workspaceId, filePath, direction) => {
		const ctx = getActiveTabLayout(workspaceId);
		const wsStore = useWorkspaceStore.getState();
		const focusedPaneId = wsStore.focusedPaneId;

		if (!ctx || !focusedPaneId || !findNode(ctx.layout, focusedPaneId)) {
			// Fall back to opening as a new tab
			await get().openFile(workspaceId, filePath);
			return;
		}

		const { layout: newLeaf, filePaneId } = buildFilePaneLayout(filePath);
		const newLayout = wrapInSplit(
			ctx.layout,
			focusedPaneId,
			newLeaf,
			direction,
		);
		await wsStore.updateLayout(ctx.tabId, newLayout);
		wsStore.setFocusedPane(filePaneId);
	},

	updateFileContent: (paneId, content) => {
		set((s) => {
			const pane = s.filePanes[paneId];
			if (!pane) return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...pane,
						content,
						isDirty: true,
						baseContent: pane.isDirty ? pane.baseContent : pane.content,
					},
				},
			};
		});
	},

	saveFile: async (paneId) => {
		const pane = get().filePanes[paneId];
		// `content == null` means "not loaded yet"; an *empty* string is a
		// legitimate save — resolving a conflict can legitimately empty a file,
		// and a truthiness check would silently write nothing.
		if (!pane || pane.content == null || pane.fileType !== "text") return;

		await fsApi.writeFile(pane.filePath, pane.content);
		set((s) => {
			const p = s.filePanes[paneId];
			if (!p) return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...p,
						isDirty: false,
						externallyChanged: false,
						deletedOnDisk: false,
					},
				},
			};
		});
	},

	toggleDir: async (path) => {
		const expanded = get().expandedDirs[path];
		if (expanded) {
			set((s) => ({
				expandedDirs: { ...s.expandedDirs, [path]: false },
			}));
		} else {
			await get().loadDir(path);
			set((s) => ({
				expandedDirs: { ...s.expandedDirs, [path]: true },
			}));
		}
	},

	loadDir: async (path) => {
		const entries = await fsApi.listDir(path);
		set((s) => ({
			dirContents: { ...s.dirContents, [path]: entries },
		}));
	},

	refreshDirs: async (paths) => {
		const { dirContents } = get();
		const toRefresh = paths.filter((p) => p in dirContents);
		if (toRefresh.length === 0) return;

		const results = await Promise.allSettled(
			toRefresh.map(async (p) => {
				const entries = await fsApi.listDir(p);
				return [p, entries] as const;
			}),
		);

		set((s) => {
			const updated = { ...s.dirContents };
			for (const result of results) {
				if (result.status === "fulfilled") {
					const [p, entries] = result.value;
					updated[p] = entries;
				}
			}
			return { dirContents: updated };
		});
	},

	setPendingGotoLine: (target) => set({ pendingGotoLine: target }),

	handleFsChange: async (
		workspaceId,
		changedFiles,
		removedFiles,
		extraPaneIds,
	) => {
		const changedSet = new Set(changedFiles);
		const removedSet = new Set(removedFiles);
		if (changedSet.size === 0 && removedSet.size === 0) return;

		const { filePanes } = get();
		// Only look at panes belonging to this workspace
		const wsStore = useWorkspaceStore.getState();
		const workspace = wsStore.workspaces.find((w) => w.id === workspaceId);
		const workspacePaneIds = new Set<string>();
		for (const tab of workspace?.tabs ?? []) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			for (const id of collectPaneIds(layout)) workspacePaneIds.add(id);
		}
		for (const id of extraPaneIds ?? []) workspacePaneIds.add(id);

		for (const [paneId, pane] of Object.entries(filePanes)) {
			if (!workspacePaneIds.has(paneId)) continue;

			const realPath =
				pane.fileType === "diff"
					? pane.filePath.startsWith("diff:")
						? pane.filePath.slice("diff:".length)
						: pane.filePath
					: pane.filePath;

			// The fs watcher emits absolute paths, but a diff pane tracks a
			// repo-relative path (git requires it). Resolve to an absolute path
			// for set membership while keeping the relative `realPath` for the
			// git diff re-fetch below.
			const matchPath =
				pane.fileType === "diff" && !realPath.startsWith("/")
					? `${(workspace?.rootFolder ?? "").replace(/\/$/, "")}/${realPath}`
					: realPath;

			// ── Deletions ──
			if (removedSet.has(matchPath)) {
				set((s) => ({
					filePanes: {
						...s.filePanes,
						[paneId]: { ...s.filePanes[paneId], deletedOnDisk: true },
					},
				}));
				continue;
			}

			// ── Changes ──
			if (!changedSet.has(matchPath)) continue;

			if (pane.fileType === "text") {
				try {
					const result = await fsApi.readFile(pane.filePath);
					const current = get().filePanes[paneId];
					if (!current) continue;

					if (result.content === current.content) {
						if (current.externallyChanged || current.deletedOnDisk) {
							set((s) => ({
								filePanes: {
									...s.filePanes,
									[paneId]: {
										...s.filePanes[paneId],
										externallyChanged: false,
										deletedOnDisk: false,
									},
								},
							}));
						}
						continue;
					}

					if (current.isDirty) {
						set((s) => ({
							filePanes: {
								...s.filePanes,
								[paneId]: {
									...s.filePanes[paneId],
									externallyChanged: true,
									deletedOnDisk: false,
								},
							},
						}));
					} else {
						// Clean tab: silently reload
						set((s) => ({
							filePanes: {
								...s.filePanes,
								[paneId]: {
									...s.filePanes[paneId],
									content: result.content,
									mime: result.mime,
									fileType: result.fileType,
									externallyChanged: false,
									deletedOnDisk: false,
									// A file not found at load has come back.
									notFound: false,
								},
							},
						}));
					}
				} catch {
					// Transient read failure — leave as-is
				}
			} else if (pane.fileType === "pdf") {
				// Read-only, so nothing to lose: reload. The view keeps its
				// page and zoom (docs/plans/pdf-viewer.md).
				try {
					const result = await fsApi.readFile(pane.filePath);
					const current = get().filePanes[paneId];
					if (!current || result.content === current.content) continue;
					set((s) => ({
						filePanes: {
							...s.filePanes,
							[paneId]: {
								...s.filePanes[paneId],
								content: result.content,
								mime: result.mime,
								fileType: result.fileType,
								externallyChanged: false,
								deletedOnDisk: false,
							},
						},
					}));
				} catch {
					// Transient read failure — leave as-is
				}
			} else if (pane.fileType === "diff") {
				if (pane.diffSource === "file") {
					try {
						const result = await fsApi.readFile(pane.filePath);
						const rawContent = result.content ?? "";
						const parsed = parseUnifiedDiff(rawContent);
						set((s) => ({
							filePanes: {
								...s.filePanes,
								[paneId]: {
									...s.filePanes[paneId],
									content: rawContent,
									diffOriginal: parsed.original,
									diffModified: parsed.modified,
									language: parsed.languagePath
										? getLanguage(parsed.languagePath.split(".").pop() ?? null)
										: s.filePanes[paneId].language,
									externallyChanged: false,
									deletedOnDisk: false,
								},
							},
						}));
					} catch {
						// ignore
					}
					continue;
				}
				if (!pane.diffSection) continue;
				try {
					const diff = await gitApi.fileDiff(
						workspace?.rootFolder ?? "",
						realPath,
						pane.diffSection,
						workspace?.baseBranch ?? null,
					);
					set((s) => ({
						filePanes: {
							...s.filePanes,
							[paneId]: {
								...s.filePanes[paneId],
								diffOriginal: diff.original,
								diffModified: diff.modified,
								externallyChanged: false,
								deletedOnDisk: false,
							},
						},
					}));
				} catch {
					// ignore
				}
			}
		}
	},

	reloadPaneFromDisk: async (paneId) => {
		const pane = get().filePanes[paneId];
		if (!pane || (pane.fileType !== "text" && pane.diffSource !== "file"))
			return;
		try {
			const result = await fsApi.readFile(pane.filePath);
			const rawContent = result.content ?? "";
			const parsed =
				pane.diffSource === "file" ? parseUnifiedDiff(rawContent) : null;
			set((s) => ({
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...s.filePanes[paneId],
						content: pane.diffSource === "file" ? rawContent : result.content,
						mime: result.mime,
						fileType: pane.diffSource === "file" ? "diff" : result.fileType,
						diffOriginal: parsed?.original ?? null,
						diffModified: parsed?.modified ?? null,
						language: parsed?.languagePath
							? getLanguage(parsed.languagePath.split(".").pop() ?? null)
							: s.filePanes[paneId].language,
						isDirty: false,
						externallyChanged: false,
						deletedOnDisk: false,
					},
				},
			}));
		} catch {
			// ignore
		}
	},

	openDiffAsText: (paneId) => {
		set((s) => {
			const pane = s.filePanes[paneId];
			if (pane?.diffSource !== "file") return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...pane,
						fileType: "text",
						diffSource: null,
						diffOriginal: null,
						diffModified: null,
						content: pane.content ?? "",
						isDirty: false,
					},
				},
			};
		});
	},

	viewFileAsDiff: (paneId: string) => {
		set((s) => {
			const pane = s.filePanes[paneId];
			if (!pane) return s;
			if (
				pane.fileType !== "text" ||
				!isUnifiedDiffFile(pane.filePath, pane.content ?? "")
			)
				return s;
			const parsed = parseUnifiedDiff(pane.content ?? "");
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: {
						...pane,
						fileType: "diff",
						diffSource: "file",
						diffOriginal: parsed.original,
						diffModified: parsed.modified,
						language: parsed.languagePath
							? getLanguage(parsed.languagePath.split(".").pop() ?? null)
							: pane.language,
					},
				},
			};
		});
	},

	reloadTabFromDisk: async (paneId) => get().reloadPaneFromDisk(paneId),

	dismissExternalChange: (paneId) => {
		set((s) => {
			const pane = s.filePanes[paneId];
			if (!pane) return s;
			return {
				filePanes: {
					...s.filePanes,
					[paneId]: { ...pane, externallyChanged: false, deletedOnDisk: false },
				},
			};
		});
	},

	// Legacy compat — kept for callers that haven't been updated yet
	closeFileTab: (paneId) => get().unregisterFilePane(paneId),
	setActiveFileTab: (_paneId) => {
		// No-op: focus is now tracked via workspaceStore.focusedPaneId
	},
}));

// ── Persistence helpers ──

/** Persist editor state into the active tab's layout for all open file panes. */
export async function persistAllFilePanes() {
	const wsStore = useWorkspaceStore.getState();
	for (const workspace of wsStore.workspaces) {
		for (const tab of workspace.tabs) {
			const layout = parseTabLayout(tab.layoutJson);
			if (!layout) continue;
			// Persist editor state into each file leaf's layout node
			let mutated = false;
			const persist = (node: PaneNode): PaneNode => {
				if (node.type === "file") {
					const state = getSerializableEditorState(node.id);
					if (state) {
						mutated = true;
						return { ...node, _editorState: state } as PaneNode;
					}
					return node;
				}
				if (node.type !== "split") return node;
				return {
					...node,
					first: persist(node.first),
					second: persist(node.second),
				};
			};
			const updated = persist(layout);
			if (mutated) {
				tabsApi
					.update(tab.id, { layoutJson: JSON.stringify(updated) })
					.catch(() => {});
			}
		}
	}
}
