import { useEffect, useRef, useState } from "react";
import { writeClipboardText } from "../../lib/clipboard";
import { gitFolderMenuEntries } from "../../lib/gitFolderMenu";
import { gitRowMenuEntries } from "../../lib/gitRowMenu";
import { fs as fsApi, type GitOperation, git } from "../../lib/ipc";
import { withoutLocalOnly } from "../../lib/localOnlyEntries";
import {
	openFileWindow,
	openFileWindowForPath,
} from "../../lib/openFileWindow";
import { resolveWorkspacePath } from "../../lib/resolveWorkspacePath";
import type { GitChangedFile } from "../../lib/types";
import { isOrchestrator } from "../../lib/workspaceKind";
import { useExplorerStore } from "../../stores/explorerStore";
import { useGitChangesStore } from "../../stores/gitChangesStore";
import { useHostOfWorkspace } from "../../stores/hostAgentsStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWorkspaceGitStore } from "../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { BranchSelector } from "../GitChanges/BranchSelector";
import {
	type FolderTarget,
	GitChangesFileList,
} from "../GitChanges/GitChangesFileList";
import { NotAGitRepoEmpty } from "../GitChanges/NotAGitRepoEmpty";
import { ListBullet, ListTree, RefreshCw } from "../Icons";
import type { ContextMenuItem } from "../Terminal/PaneContextMenu";
import { PaneContextMenu } from "../Terminal/PaneContextMenu";

/** Abundio never runs these — the line exists so the user knows the operation
 *  is still open and what finishes it. See ADR-0029. */
const OPERATION_LABELS: Record<GitOperation, string> = {
	merge: "Merge",
	rebase: "Rebase",
	cherry_pick: "Cherry-pick",
	revert: "Revert",
};

const OPERATION_CONTINUE: Record<GitOperation, string> = {
	merge: "git merge --continue",
	rebase: "git rebase --continue",
	cherry_pick: "git cherry-pick --continue",
	revert: "git revert --continue",
};

export function GitChangesTab() {
	const changedFiles = useGitChangesStore((s) => s.changedFiles);
	const baseBranch = useGitChangesStore((s) => s.baseBranch);
	const currentBranch = useGitChangesStore((s) => s.currentBranch);
	const loading = useGitChangesStore((s) => s.loading);
	const error = useGitChangesStore((s) => s.error);
	const fetchChanges = useGitChangesStore((s) => s.fetchChanges);
	const operationInProgress = useGitChangesStore((s) => s.operationInProgress);

	const [selectedFile, setSelectedFile] = useState<GitChangedFile | null>(null);
	const [refreshing, setRefreshing] = useState(false);
	// The **Row menu**'s target is captured *by value*, so a refresh that drops
	// the row from the list leaves the menu open and its path actions correct.
	const [menu, setMenu] = useState<{
		x: number;
		y: number;
		file: GitChangedFile;
		/** Opened from the keyboard, so the menu must take focus itself. */
		fromKeyboard: boolean;
	} | null>(null);
	// The **Folder menu**. Whether the folder still exists is looked up before
	// the menu opens, so Reveal is never briefly enabled on a deleted folder.
	const [folderMenu, setFolderMenu] = useState<{
		x: number;
		y: number;
		folder: FolderTarget;
		existsOnDisk: boolean;
		fromKeyboard: boolean;
	} | null>(null);
	// Bumped whenever a menu opens or the Workspace changes. A Folder menu
	// whose disk lookup finishes after a newer request is dropped, so a slow
	// lookup can neither open on the wrong folder nor open beside the Row menu.
	const menuRequest = useRef(0);
	const treeView = useSettingsStore((s) => s.gitChangesTreeView);
	const setTreeView = useSettingsStore((s) => s.setGitChangesTreeView);

	const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const activeWorkspace = workspaces.find((s) => s.id === activeWorkspaceId);
	// A Host's files cannot be revealed in this computer's file manager.
	const onHost = useHostOfWorkspace(activeWorkspaceId) !== null;
	const cwd = activeWorkspace?.rootFolder ?? null;
	const workspaceBaseBranch = activeWorkspace?.baseBranch ?? null;
	const knownGitRepo = useWorkspaceGitStore((s) =>
		activeWorkspaceId
			? s.byWorkspaceId[activeWorkspaceId]?.isGitRepo
			: undefined,
	);
	// The Orchestrator folder never shows git, even inside a repository.
	const isGitRepo = isOrchestrator(activeWorkspace) ? false : knownGitRepo;

	// The **Row menu**'s target row is captured by value, but its *workspace* is
	// not: this tab is not keyed by workspace, so an open menu would otherwise
	// survive a switch and resolve the old repo's path against the new root.
	// A pointer-driven switch closes the menu incidentally (the click reaches
	// PaneContextMenu's outside handler); the command palette switches from the
	// keyboard alone and does not.
	// biome-ignore lint/correctness/useExhaustiveDependencies: clears on switch only
	useEffect(() => {
		menuRequest.current++;
		setMenu(null);
		setFolderMenu(null);
	}, [activeWorkspaceId]);

	async function openFolderMenu(
		x: number,
		y: number,
		folder: FolderTarget,
		fromKeyboard: boolean,
	) {
		if (!cwd) return;
		const request = ++menuRequest.current;
		setMenu(null);
		const existsOnDisk = await fsApi
			.fileExists(resolveWorkspacePath(cwd, folder.path))
			.catch(() => false);
		// A newer menu request, or a Workspace switch, came in while we waited.
		if (request !== menuRequest.current) return;
		setFolderMenu({ x, y, folder, existsOnDisk, fromKeyboard });
	}

	function buildFolderMenuItems(): ContextMenuItem[] {
		if (!folderMenu || !cwd) return [];
		const { folder } = folderMenu;
		const absolutePath = resolveWorkspacePath(cwd, folder.path);
		const close = () => setFolderMenu(null);
		const run: Record<string, () => void> = {
			reveal: () => {
				close();
				fsApi.revealInFolder(absolutePath).catch(console.error);
			},
			"copy-relative-path": () => {
				close();
				writeClipboardText(folder.path).catch(console.error);
			},
			"copy-path": () => {
				close();
				writeClipboardText(absolutePath).catch(console.error);
			},
		};
		return withoutLocalOnly(
			gitFolderMenuEntries(folderMenu.existsOnDisk),
			onHost,
		).map((entry) =>
			"separator" in entry
				? { separator: true as const }
				: {
						label: entry.label,
						disabled: entry.disabled,
						onClick: run[entry.id],
					},
		);
	}

	async function handleSelectFile(file: GitChangedFile) {
		if (!cwd || !activeWorkspaceId) return;
		setSelectedFile(file);
		// A conflicted file is something you resolve, not something you review —
		// so its primary action opens the editable text pane. This is also the
		// only section `git_file_diff` has no meaningful endpoint pair for.
		if (file.section === "conflicted") {
			handleOpenFile(file);
			return;
		}
		try {
			const diff = await git.fileDiff(
				cwd,
				file.path,
				file.section,
				workspaceBaseBranch,
			);
			useExplorerStore
				.getState()
				.openDiff(
					activeWorkspaceId,
					file.path,
					diff.original,
					diff.modified,
					file.section,
					file.status === "D",
				);
		} catch {
			// Failed to load diff
		}
	}

	function handleOpenFile(file: GitChangedFile) {
		if (!cwd || !activeWorkspaceId) return;
		const absolutePath = resolveWorkspacePath(cwd, file.path);
		useExplorerStore
			.getState()
			.openFile(activeWorkspaceId, absolutePath)
			.catch(() => {
				// Failed to open file (e.g. createTab rejected) — nothing to recover
			});
	}

	function buildMenuItems(): ContextMenuItem[] {
		if (!menu || !cwd) return [];
		const { file } = menu;
		const close = () => setMenu(null);

		const run: Record<string, () => void> = {
			"open-diff": () => {
				close();
				handleSelectFile(file);
			},
			"open-file": () => {
				close();
				handleOpenFile(file);
			},
			"open-diff-window": () => {
				close();
				if (activeWorkspaceId) {
					void openFileWindow(activeWorkspaceId, {
						kind: "diff",
						filePath: file.path,
						diffSection: file.section,
					});
				}
			},
			"open-file-window": () => {
				close();
				if (activeWorkspaceId) {
					void openFileWindowForPath(
						activeWorkspaceId,
						resolveWorkspacePath(cwd, file.path),
					);
				}
			},
			reveal: () => {
				close();
				fsApi
					.revealInFolder(resolveWorkspacePath(cwd, file.path))
					.catch(console.error);
			},
			"copy-relative-path": () => {
				close();
				writeClipboardText(file.path).catch(console.error);
			},
			"copy-path": () => {
				close();
				writeClipboardText(resolveWorkspacePath(cwd, file.path)).catch(
					console.error,
				);
			},
		};

		return withoutLocalOnly(gitRowMenuEntries(file), onHost).map((entry) =>
			"separator" in entry
				? { separator: true as const }
				: {
						label: entry.label,
						disabled: entry.disabled,
						onClick: run[entry.id],
					},
		);
	}

	async function handleRefresh() {
		if (!cwd || refreshing) return;
		setRefreshing(true);
		try {
			// Floor the spin at a single rotation so a sub-second fetch reads as a
			// deliberate refresh rather than an icon twitch.
			await Promise.all([
				fetchChanges(cwd, workspaceBaseBranch),
				new Promise((resolve) => setTimeout(resolve, 600)),
			]);
		} finally {
			setRefreshing(false);
		}
	}

	if (isGitRepo === false) {
		return (
			<div className="flex-1 min-h-0">
				<NotAGitRepoEmpty />
			</div>
		);
	}

	const totalAdditions = changedFiles.reduce((s, f) => s + f.additions, 0);
	const totalDeletions = changedFiles.reduce((s, f) => s + f.deletions, 0);

	return (
		<div className="flex flex-col min-h-0 h-full">
			{/* Sub-header: branch selector + stats + refresh.
			 *  The tab strip above provides the section identity (icon + tooltip),
			 *  so this sub-header skips the label and goes straight to the controls. */}
			<div
				className="flex items-center gap-2 flex-shrink-0"
				style={{
					height: 30,
					paddingLeft: 10,
					paddingRight: 8,
					borderBottom: "1px solid var(--border)",
				}}
			>
				{cwd && activeWorkspaceId && (
					<BranchSelector cwd={cwd} workspaceId={activeWorkspaceId} />
				)}

				<div className="flex-1" />

				{changedFiles.length > 0 && (
					<span
						className="flex items-center gap-1 flex-shrink-0"
						style={{ fontSize: 11, fontFamily: "var(--font-mono)" }}
					>
						<span style={{ color: "var(--fg-secondary)" }}>
							{changedFiles.length}F
						</span>
						{totalAdditions > 0 && (
							<span style={{ color: "var(--success)" }}>+{totalAdditions}</span>
						)}
						{totalDeletions > 0 && (
							<span style={{ color: "var(--error)" }}>-{totalDeletions}</span>
						)}
					</span>
				)}

				<button
					type="button"
					onClick={() => setTreeView(!treeView)}
					className="flex items-center justify-center rounded w-6 h-6 transition-colors flex-shrink-0 text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] hover:bg-[var(--bg-tertiary)]"
					style={{ transitionDuration: "var(--transition-fast)" }}
					title={treeView ? "View as List" : "View as Tree"}
					aria-label={treeView ? "View as List" : "View as Tree"}
				>
					{treeView ? <ListBullet size={12} /> : <ListTree size={12} />}
				</button>

				<button
					type="button"
					onClick={handleRefresh}
					className="flex items-center justify-center rounded w-6 h-6 transition-colors flex-shrink-0"
					style={{
						color: "var(--fg-secondary)",
						transitionDuration: "var(--transition-fast)",
					}}
					onMouseEnter={(e) => {
						e.currentTarget.style.backgroundColor = "var(--bg-tertiary)";
						e.currentTarget.style.color = "var(--fg-primary)";
					}}
					onMouseLeave={(e) => {
						e.currentTarget.style.backgroundColor = "transparent";
						e.currentTarget.style.color = "var(--fg-secondary)";
					}}
					title="Refresh"
				>
					<RefreshCw
						size={12}
						className={refreshing ? "animate-spin" : undefined}
					/>
				</button>
			</div>

			{operationInProgress && (
				<div
					className="flex items-baseline gap-1.5 py-1.5 flex-shrink-0"
					style={{
						borderBottom: "1px solid var(--border)",
						backgroundColor:
							"color-mix(in srgb, var(--warning) 12%, transparent)",
						paddingLeft: 12,
						paddingRight: 12,
					}}
				>
					<span style={{ fontSize: 11, color: "var(--fg-primary)" }}>
						{OPERATION_LABELS[operationInProgress]} in progress — finish with
					</span>
					<span
						style={{
							fontSize: 11,
							color: "var(--fg-primary)",
							fontFamily: "var(--font-mono)",
						}}
					>
						{OPERATION_CONTINUE[operationInProgress]}
					</span>
				</div>
			)}

			{currentBranch && (
				<div
					className="flex items-center gap-1.5 py-1.5 flex-shrink-0"
					style={{
						borderBottom: "1px solid var(--border)",
						backgroundColor:
							"color-mix(in srgb, var(--bg-tertiary) 30%, transparent)",
						paddingLeft: 12,
						paddingRight: 12,
					}}
				>
					<span style={{ fontSize: 11, color: "var(--fg-secondary)" }}>On</span>
					<span
						style={{
							fontSize: 11,
							color: "var(--fg-primary)",
							fontFamily: "var(--font-mono)",
							fontWeight: 500,
						}}
					>
						{currentBranch}
					</span>
				</div>
			)}

			<div className="flex-1 min-h-0 overflow-hidden flex flex-col">
				{loading && changedFiles.length === 0 ? (
					<div
						className="flex items-center justify-center h-32"
						style={{ color: "var(--fg-secondary)", fontSize: 13 }}
					>
						<span className="animate-pulse">Loading changes...</span>
					</div>
				) : error && changedFiles.length === 0 ? (
					<div
						className="flex items-center justify-center h-32 px-4 text-center"
						style={{ color: "var(--fg-secondary)", fontSize: 12 }}
					>
						{error}
					</div>
				) : !cwd ? (
					<div
						className="flex items-center justify-center h-32"
						style={{ color: "var(--fg-secondary)", fontSize: 13 }}
					>
						No workspace selected
					</div>
				) : (
					<div className="flex-1 overflow-y-auto">
						<GitChangesFileList
							files={changedFiles}
							baseBranch={baseBranch}
							onSelectFile={handleSelectFile}
							onOpenFile={handleOpenFile}
							onContextMenu={(x, y, file, fromKeyboard) => {
								menuRequest.current++;
								setFolderMenu(null);
								setMenu({ x, y, file, fromKeyboard });
							}}
							selectedFile={selectedFile}
							menuTargetFile={menu?.file ?? null}
							onFolderContextMenu={(x, y, folder, fromKeyboard) => {
								void openFolderMenu(x, y, folder, fromKeyboard);
							}}
							menuTargetFolder={folderMenu?.folder ?? null}
						/>
					</div>
				)}
			</div>

			{menu && cwd && (
				<PaneContextMenu
					x={menu.x}
					y={menu.y}
					items={buildMenuItems()}
					autoFocus={menu.fromKeyboard}
					onClose={() => setMenu(null)}
				/>
			)}

			{folderMenu && cwd && (
				<PaneContextMenu
					x={folderMenu.x}
					y={folderMenu.y}
					items={buildFolderMenuItems()}
					autoFocus={folderMenu.fromKeyboard}
					onClose={() => setFolderMenu(null)}
				/>
			)}
		</div>
	);
}
