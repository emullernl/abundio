import { Cloud, Monitor } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useConfirmCloseWorkspace } from "../../hooks/useConfirmCloseWorkspace";
import { useOpenedFilter } from "../../hooks/useOpenedFilter";
import {
	type HiddenRollup,
	useHiddenRollup as useRollupOf,
} from "../../hooks/useWorkspaceRollups";
import { useWorktreeProgress } from "../../hooks/useWorktreeProgress";
import { worktrees } from "../../lib/ipc";
import { filterOpenedRows, orderAfterDrop } from "../../lib/openedFilter";
import { openNewTask } from "../../lib/openNewTask";
import { buildRemoveWorkspaceMessage } from "../../lib/removeWorkspaceMessage";
import type { WorkspaceWithTabs } from "../../lib/types";
import { workWorkspaces } from "../../lib/workspaceKind";
import { workspaceUnreachable } from "../../lib/workspaceReach";
import {
	buildWorkspaceRows,
	rowId,
	rowWorkspaces,
	type SetRow,
	type WorkspaceRow,
} from "../../lib/worktreeGrouping";
import {
	guardRemovingRow,
	isRemoving,
	removalErrorText,
} from "../../lib/worktreeRemoval";
import { confirmFileWindowsClean } from "../../stores/fileWindowCloseConfirmStore";
import { useProfileStore } from "../../stores/profileStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceGitStore } from "../../stores/workspaceGitStore";
import { useWorkspaceRemoveRequestStore } from "../../stores/workspaceRemoveRequestStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { useWorktreeRemovalStore } from "../../stores/worktreeRemovalStore";
import {
	AddWorktreeDialog,
	type AddWorktreePayload,
} from "../AddWorktreeDialog";
import { ConfirmDialog } from "../ConfirmDialog";
import {
	type ContextMenuItem,
	PaneContextMenu,
} from "../Terminal/PaneContextMenu";
import { WorkspaceSettingsDialog } from "../WorkspaceSettingsDialog";
import { WorktreeProgressDialog } from "../WorktreeProgressDialog";
import { CollapsedStrip } from "./CollapsedStrip";
import { JoinedSections } from "./JoinedSections";
import { WorkspaceItem } from "./WorkspaceItem";
import {
	useSectionFolded,
	WorkspaceSectionHeader,
} from "./WorkspaceSectionHeader";

const NO_HIDDEN_MEMBERS: WorkspaceWithTabs[] = [];

/** The **Hidden rollup** for a set block, or `undefined` when the set is
 *  unfolded — the Linked worktrees' own rows speak for themselves then. */
function useHiddenRollup(
	linked: WorkspaceWithTabs[],
	folded: boolean,
): HiddenRollup | undefined {
	return useRollupOf(folded ? linked : NO_HIDDEN_MEMBERS);
}

const DRAG_THRESHOLD = 5;
/** Left indent (px) of a Linked worktree under its Primary — shared by the
 *  expanded rail and the collapsed strip so both read identically. */
const LINKED_INDENT = 14;

interface WorkspaceListProps {
	variant?: "expanded" | "collapsed";
}

/** Per-workspace worktree role, derived from the grouped render rows. */
interface WorkspaceRole {
	/** Main worktree (Primary, or a standalone that can bootstrap a set). */
	isMainWorktree: boolean;
	/** When this workspace is a Linked worktree, the cwd of its set's primary. */
	linkedPrimaryCwd: string | null;
}

export function WorkspaceList({
	variant = "expanded",
}: WorkspaceListProps = {}) {
	const collapsed = variant === "collapsed";
	const workspaces = useWorkspaceStore((s) => s.workspaces);
	const activeWorkspaceId = useWorkspaceStore((s) => s.activeWorkspaceId);
	const switchingWorkspaceId = useWorkspaceStore((s) => s.switchingWorkspaceId);
	const beginWorkspaceSwitch = useWorkspaceStore((s) => s.beginWorkspaceSwitch);
	const openedIds = usePtyActivityStore((s) => s.openedWorkspaceIds);
	const deleteWorkspace = useWorkspaceStore((s) => s.deleteWorkspace);
	const renameWorkspace = useWorkspaceStore((s) => s.renameWorkspace);
	const reorderWorkspaces = useWorkspaceStore((s) => s.reorderWorkspaces);
	const removeWorktreeWorkspace = useWorkspaceStore(
		(s) => s.removeWorktreeWorkspace,
	);
	const createWorktreeWorkspace = useWorkspaceStore(
		(s) => s.createWorktreeWorkspace,
	);
	const worktreeFacts = useWorkspaceGitStore((s) => s.worktreeFacts);
	const foldedSetKeys = useWindowUiStore((s) => s.foldedSetKeys);
	const toggleSetFolded = useWindowUiStore((s) => s.toggleSetFolded);
	const setSetFolded = useWindowUiStore((s) => s.setSetFolded);
	const foldedKeys = useMemo(() => new Set(foldedSetKeys), [foldedSetKeys]);

	// "Close Workspace" tears down the workspace's PTYs; confirm first when an
	// agent is Working or a command is in progress.
	const { requestClose, dialogProps: closeDialogProps } =
		useConfirmCloseWorkspace();

	// Removing worktrees ignore clicks; a failed one started in this Window
	// waits for the user (ADR-0068).
	const removalView = useWorktreeRemovalStore((s) => s.view);
	const removalFailure = useWorktreeRemovalStore((s) => s.failure);
	const setRemovalFailure = useWorktreeRemovalStore((s) => s.setFailure);
	const startRemoval = useCallback(
		(t: {
			workspaceId: string;
			name: string;
			primaryCwd: string;
			worktreePath: string;
		}) => {
			// Its File windows close as it starts (their files are going):
			// unsaved edits there are asked about first.
			confirmFileWindowsClean([t.workspaceId])
				.then((clean) =>
					clean
						? removeWorktreeWorkspace(
								t.workspaceId,
								t.primaryCwd,
								t.worktreePath,
							)
						: null,
				)
				.then((r) => {
					if (r && !r.ok) {
						setRemovalFailure({ ...t, error: r.error ?? "" });
					}
				})
				.catch((e) => setRemovalFailure({ ...t, error: removalErrorText(e) }));
		},
		[removeWorktreeWorkspace, setRemovalFailure],
	);

	// Waiting modal for the (potentially slow) create worktree op.
	const {
		display: worktreeProgress,
		run: runWorktreeProgress,
		dismiss: dismissWorktreeProgress,
	} = useWorktreeProgress();
	// The values from the last create submit, kept so an error's "Edit & retry"
	// can reopen the form pre-filled.
	const [lastCreatePayload, setLastCreatePayload] =
		useState<AddWorktreePayload | null>(null);

	const ownFolded = useSectionFolded("local");
	// This Window's own Profile's Workspaces; a Joined profile's are drawn
	// in their own section below (phase 10, `JoinedSections`).
	const ownWorkspaces = useMemo(
		() => workWorkspaces(workspaces).filter((w) => !w.joined),
		[workspaces],
	);
	// Derived grouping into render blocks (sets + standalones).
	const rows = useMemo(
		() => buildWorkspaceRows(ownWorkspaces, worktreeFacts),
		[ownWorkspaces, worktreeFacts],
	);

	// Only what is drawn follows the **Opened filter**. Roles, the context menu
	// and what a removal takes along come from the complete rows.
	const shownIds = useOpenedFilter();
	const restoringOpened = useWorkspaceStore((s) => s.restoringOpened);
	const toggleOpenedOnly = useWindowUiStore(
		(s) => s.toggleOpenedWorkspacesOnly,
	);
	const visibleRows = useMemo(
		() => (shownIds ? filterOpenedRows(rows, shownIds) : rows),
		[rows, shownIds],
	);
	/** A Joined profile's rows to draw. */
	const joinedRowsToDraw = (list: WorkspaceWithTabs[]) => {
		const all = buildWorkspaceRows(list, worktreeFacts);
		return shownIds ? filterOpenedRows(all, shownIds) : all;
	};

	// Joined profiles' rows, grouped per Host as their sections draw them.
	const joinedRows = useMemo(() => {
		const byHost = new Map<string, WorkspaceWithTabs[]>();
		for (const w of workspaces) {
			if (!w.joined) continue;
			const list = byHost.get(w.joined.hostId) ?? [];
			list.push(w);
			byHost.set(w.joined.hostId, list);
		}
		return [...byHost.values()].flatMap((list) =>
			buildWorkspaceRows(list, worktreeFacts),
		);
	}, [workspaces, worktreeFacts]);

	// workspaceId → worktree role, for the context menu: own and joined.
	const roleById = useMemo(() => {
		const map = new Map<string, WorkspaceRole>();
		for (const row of [...rows, ...joinedRows]) {
			if (row.kind === "set") {
				map.set(row.primary.id, {
					isMainWorktree: true,
					linkedPrimaryCwd: null,
				});
				for (const linked of row.linked) {
					map.set(linked.id, {
						isMainWorktree: false,
						linkedPrimaryCwd: row.primary.rootFolder,
					});
				}
			} else {
				map.set(row.workspace.id, {
					isMainWorktree:
						worktreeFacts[row.workspace.id]?.isMainWorktree ?? false,
					linkedPrimaryCwd: null,
				});
			}
		}
		return map;
	}, [rows, joinedRows, worktreeFacts]);

	/** Whether this set's Active workspace is one of the Linked worktrees — i.e.
	 *  folding would hide it. The fold affordance is withheld in that state
	 *  rather than offered and ignored: the invariant below would unfold the set
	 *  again on the very next render, so the click would look broken. */
	const holdsActiveLinked = useCallback(
		(row: SetRow) =>
			Boolean(activeWorkspaceId) &&
			row.linked.some((w) => w.id === activeWorkspaceId),
		[activeWorkspaceId],
	);

	// A Folded set never hides the **Active workspace**. Activating a hidden
	// Linked worktree — command palette, live-sync, an in-app Add worktree
	// (which activates the new Workspace), launch restore — unfolds its set and
	// persists that, so there is only ever one rendered shape per set.
	useEffect(() => {
		if (!activeWorkspaceId) return;
		for (const row of rows) {
			if (row.kind !== "set") continue;
			if (!foldedKeys.has(row.groupKey)) continue;
			if (row.linked.some((w) => w.id === activeWorkspaceId)) {
				setSetFolded(row.groupKey, false);
			}
		}
	}, [rows, foldedKeys, activeWorkspaceId, setSetFolded]);

	const [draggedRowId, setDraggedRowId] = useState<string | null>(null);
	const [mousePos, setMousePos] = useState<{ x: number; y: number }>({
		x: 0,
		y: 0,
	});
	const [ghostWidth, setGhostWidth] = useState(0);
	const [nearestSlot, setNearestSlot] = useState<number | null>(null);

	const [contextMenu, setContextMenu] = useState<{
		x: number;
		y: number;
		workspaceId: string;
	} | null>(null);

	const [renamingId, setRenamingId] = useState<string | null>(null);
	const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);
	// The Missing folder panel asks for this same confirm (ADR-0053).
	const removeRequestId = useWorkspaceRemoveRequestStore((s) => s.requestedId);
	useEffect(() => {
		if (!removeRequestId) return;
		setPendingDeleteId(removeRequestId);
		useWorkspaceRemoveRequestStore.getState().clear();
	}, [removeRequestId]);
	const pendingWorkspace = pendingDeleteId
		? workspaces.find((w) => w.id === pendingDeleteId)
		: null;
	// If the pending-remove workspace is a primary with a set, removing it
	// cascades to its linked worktree workspaces (removed too — folders on disk
	// are kept). Scope is taken from `rows` (the complete grouping, with what the
	// Opened filter hides), so the dialog always names all that is removed: if
	// git facts haven't loaded yet the set isn't rendered as a set either, so
	// there's no cascade *and* the dialog shows the plain single-workspace
	// message — no false "and its N worktrees" promise.
	const pendingLinked: WorkspaceWithTabs[] = pendingDeleteId
		? (rows.find(
				(r): r is SetRow =>
					r.kind === "set" && r.primary.id === pendingDeleteId,
			)?.linked ?? [])
		: [];

	// Add worktree dialog target (the primary the worktree is added to). `initial`
	// pre-fills the form when reopening after a failed create.
	const [addWorktreeTarget, setAddWorktreeTarget] = useState<{
		primaryCwd: string;
		primaryName: string;
		/** The primary's Workspace: a Joined profile's makes its worktree on
		 *  its own Host. */
		primaryId?: string;
		initial?: { branch: string; folder: string; selectedIndex: number };
		/** Open the new Workspace without activating it (Fleet Console). */
		background?: boolean;
	} | null>(null);
	// Carried beside the payload so "Edit & retry" after a failure keeps it.
	const lastCreateBackgroundRef = useRef(false);
	const lastCreatePrimaryIdRef = useRef<string | undefined>(undefined);

	// Remove worktree confirmation target.
	const [removeWorktreeTarget, setRemoveWorktreeTarget] = useState<{
		workspaceId: string;
		name: string;
		primaryCwd: string;
		worktreePath: string;
		dirty: boolean;
	} | null>(null);

	// Workspace settings dialog target.
	const [settingsWorkspaceId, setSettingsWorkspaceId] = useState<string | null>(
		null,
	);

	const startPos = useRef<{ x: number; y: number } | null>(null);
	const pendingRowId = useRef<string | null>(null);
	const containerRef = useRef<HTMLDivElement>(null);
	// Block (row) DOM elements, keyed by row index, for slot computation.
	const blockRefs = useRef<Map<number, HTMLDivElement>>(new Map());

	const handleMouseDown = useCallback(
		(e: React.MouseEvent, blockRowId: string) => {
			if (e.button !== 0) return;
			if ((e.target as HTMLElement).closest("button")) return;
			e.preventDefault();
			pendingRowId.current = blockRowId;
			startPos.current = { x: e.clientX, y: e.clientY };
		},
		[],
	);

	useEffect(() => {
		if (collapsed) return;
		const onMouseMove = (e: MouseEvent) => {
			if (!startPos.current) return;
			const dx = e.clientX - startPos.current.x;
			const dy = e.clientY - startPos.current.y;
			if (
				Math.abs(dx) + Math.abs(dy) > DRAG_THRESHOLD &&
				pendingRowId.current
			) {
				setDraggedRowId(pendingRowId.current);
				setGhostWidth(
					containerRef.current?.getBoundingClientRect().width ?? 200,
				);
				pendingRowId.current = null;
			}
		};
		const onMouseUp = () => {
			startPos.current = null;
			pendingRowId.current = null;
		};
		document.addEventListener("mousemove", onMouseMove);
		document.addEventListener("mouseup", onMouseUp);
		return () => {
			document.removeEventListener("mousemove", onMouseMove);
			document.removeEventListener("mouseup", onMouseUp);
		};
	}, [collapsed]);

	// While dragging a block, track the cursor and compute the nearest drop slot
	// (between blocks). Slots are block boundaries, so a whole set moves as one.
	useEffect(() => {
		if (collapsed) return;
		if (draggedRowId === null) return;
		const draggedIndex = visibleRows.findIndex(
			(r) => rowId(r) === draggedRowId,
		);

		const onMouseMove = (e: MouseEvent) => {
			setMousePos({ x: e.clientX, y: e.clientY });
			let bestSlot: number | null = null;
			let bestDist = Number.POSITIVE_INFINITY;
			for (let i = 0; i <= visibleRows.length; i++) {
				if (i === draggedIndex || i === draggedIndex + 1) continue;
				let slotY: number;
				if (i < visibleRows.length) {
					const el = blockRefs.current.get(i);
					if (!el) continue;
					slotY = el.getBoundingClientRect().top;
				} else {
					const el = blockRefs.current.get(visibleRows.length - 1);
					if (!el) continue;
					slotY = el.getBoundingClientRect().bottom;
				}
				const dist = Math.abs(e.clientY - slotY);
				if (dist < bestDist && dist < 40) {
					bestDist = dist;
					bestSlot = i;
				}
			}
			setNearestSlot(bestSlot);
		};

		const onMouseUp = () => {
			setNearestSlot((slot) => {
				if (slot !== null) {
					const order = orderAfterDrop(rows, visibleRows, draggedRowId, slot);
					if (order) reorderWorkspaces(order);
				}
				return null;
			});
			setDraggedRowId(null);
		};

		document.addEventListener("mousemove", onMouseMove);
		document.addEventListener("mouseup", onMouseUp);
		return () => {
			document.removeEventListener("mousemove", onMouseMove);
			document.removeEventListener("mouseup", onMouseUp);
		};
	}, [collapsed, draggedRowId, rows, visibleRows, reorderWorkspaces]);

	// The rows on screen changed under a drag (a Workspace opened or closed
	// while filtered): the slot counted the old ones. The dragged row itself
	// gone ends the drag without a change.
	const visibleKey = visibleRows.map(rowId).join("\n");
	const draggedShown = visibleRows.some((r) => rowId(r) === draggedRowId);
	// biome-ignore lint/correctness/useExhaustiveDependencies: visibleKey is the trigger, a change of which rows are on screen
	useEffect(() => {
		if (draggedRowId === null) return;
		setNearestSlot(null);
		if (!draggedShown) setDraggedRowId(null);
	}, [draggedRowId, draggedShown, visibleKey]);

	// From the complete rows: its hidden members move along, so they count.
	const draggedRow = draggedRowId
		? rows.find((r) => rowId(r) === draggedRowId)
		: null;

	// Open the dirty-aware Remove-worktree confirm for a linked worktree. Shared
	// by the context-menu item and the row's X button.
	const requestRemoveWorktree = useCallback(
		async (ws: WorkspaceWithTabs, primaryCwd: string) => {
			// Probe dirtiness before showing the (escalated) confirm.
			const dirty = await worktrees
				.dirty(ws.rootFolder, ws.joined?.hostId ?? null)
				.catch(() => false);
			setRemoveWorktreeTarget({
				workspaceId: ws.id,
				name: ws.name,
				primaryCwd,
				worktreePath: ws.rootFolder,
				dirty,
			});
		},
		[],
	);

	const buildContextMenuItems = useCallback(
		(workspaceId: string): ContextMenuItem[] => {
			const role = roleById.get(workspaceId);
			const ws = workspaces.find((w) => w.id === workspaceId);
			// Closing and removing change what runs on the Workspace's backend:
			// off while it is not connected, saying why (ADR-0097).
			const off = workspaceUnreachable(workspaceId);
			const why = (label: string) => (off ? `${label} (${off})` : label);
			// Only an Opened workspace has terminals to close; a dormant one
			// offers to open instead (the same switch as clicking its row).
			const items: ContextMenuItem[] = [
				openedIds.has(workspaceId)
					? {
							label: why("Close Workspace"),
							disabled: off !== null,
							onClick: () => requestClose(workspaceId),
						}
					: {
							label: "Open Workspace",
							onClick: () => beginWorkspaceSwitch(workspaceId),
						},
			];
			const setRow = [...rows, ...joinedRows].find(
				(r): r is SetRow => r.kind === "set" && r.primary.id === workspaceId,
			);
			// Nothing to fold when the Opened filter hides every Linked worktree.
			if (setRow?.linked.some((w) => !shownIds || shownIds.has(w.id))) {
				const folded = foldedKeys.has(setRow.groupKey);
				const blocked = !folded && holdsActiveLinked(setRow);
				items.push({ separator: true });
				items.push({
					label: blocked
						? "Fold worktrees (active worktree is in this set)"
						: folded
							? "Unfold worktrees"
							: "Fold worktrees",
					disabled: blocked,
					onClick: () => toggleSetFolded(setRow.groupKey),
				});
			}
			if (ws) {
				items.push({ separator: true });
				items.push({
					label: "New task…",
					onClick: () => openNewTask({ workspaceId: ws.id }),
				});
			}
			if (role?.isMainWorktree && ws) {
				items.push({ separator: true });
				items.push({
					label: "Add worktree…",
					onClick: () =>
						setAddWorktreeTarget({
							primaryCwd: ws.rootFolder,
							primaryName: ws.name,
							primaryId: ws.id,
						}),
				});
			}
			items.push({ separator: true });
			items.push({
				label: "Workspace settings…",
				onClick: () => setSettingsWorkspaceId(workspaceId),
			});
			items.push({
				label: "Rename Workspace",
				onClick: () => setRenamingId(workspaceId),
			});
			// A linked worktree is removed via "Remove worktree…" (deletes the
			// folder), not "Remove Workspace" (which would just drop the list entry
			// and leave the worktree on disk to be re-discovered) — so hide it here.
			if (!role?.linkedPrimaryCwd) {
				items.push({
					label: why("Remove Workspace…"),
					disabled: off !== null,
					onClick: () => setPendingDeleteId(workspaceId),
				});
			}
			if (role?.linkedPrimaryCwd && ws) {
				const primaryCwd = role.linkedPrimaryCwd;
				items.push({ separator: true });
				items.push({
					label: why("Remove worktree…"),
					disabled: off !== null,
					onClick: () => requestRemoveWorktree(ws, primaryCwd),
				});
			}
			return items;
		},
		[
			roleById,
			workspaces,
			rows,
			joinedRows,
			shownIds,
			foldedKeys,
			holdsActiveLinked,
			toggleSetFolded,
			openedIds,
			requestClose,
			beginWorkspaceSwitch,
			requestRemoveWorktree,
		],
	);

	const contextMenuItems = contextMenu
		? buildContextMenuItems(contextMenu.workspaceId)
		: [];

	// Close the form and run the create behind the waiting modal.
	const handleAddWorktreeSubmit = useCallback(
		(payload: AddWorktreePayload) => {
			const background = addWorktreeTarget?.background ?? false;
			const primaryId = addWorktreeTarget?.primaryId;
			lastCreateBackgroundRef.current = background;
			lastCreatePrimaryIdRef.current = primaryId;
			setAddWorktreeTarget(null);
			setLastCreatePayload(payload);
			runWorktreeProgress({ verb: "Creating", target: payload.branch }, () =>
				createWorktreeWorkspace(
					payload.primaryCwd,
					payload.branch,
					payload.absolutePath,
					payload.setupCommands,
					payload.agent,
					{ background, primaryId },
				),
			);
		},
		[runWorktreeProgress, createWorktreeWorkspace, addWorktreeTarget],
	);

	// From a create error: dismiss the modal and reopen the form pre-filled.
	const handleEditCreate = useCallback(() => {
		const p = lastCreatePayload;
		dismissWorktreeProgress();
		if (p) {
			setAddWorktreeTarget({
				primaryCwd: p.primaryCwd,
				primaryName: p.primaryName,
				initial: {
					branch: p.branch,
					folder: p.folder,
					selectedIndex: p.selectedIndex,
				},
				background: lastCreateBackgroundRef.current,
				primaryId: lastCreatePrimaryIdRef.current,
			});
		}
	}, [lastCreatePayload, dismissWorktreeProgress]);

	// The Add worktree keyboard shortcut: App resolves the target Workspace;
	// the dialog lives here, so open it and consume the request.
	const addWorktreeRequest = useWindowUiStore((s) => s.addWorktreeRequest);
	useEffect(() => {
		if (!addWorktreeRequest) return;
		const ws = workspaces.find((w) => w.id === addWorktreeRequest.workspaceId);
		// Consume the request only once it can be served, so one that arrives
		// ahead of its Workspace in `workspaces` waits instead of vanishing.
		if (!ws) return;
		useWindowUiStore.getState().clearAddWorktreeRequest();
		// The dialog's launch list is "New Terminal" then the enabled Agents.
		const enabled = useSettingsStore.getState().agents.filter((a) => a.enabled);
		const agentIndex = addWorktreeRequest.agentId
			? enabled.findIndex((a) => a.id === addWorktreeRequest.agentId)
			: -1;
		setAddWorktreeTarget({
			primaryCwd: ws.rootFolder,
			primaryName: ws.name,
			primaryId: ws.id,
			initial:
				agentIndex >= 0
					? { branch: "", folder: "", selectedIndex: agentIndex + 1 }
					: undefined,
			background: addWorktreeRequest.background,
		});
	}, [addWorktreeRequest, workspaces]);

	// Per-item callbacks shared by standalone + set rendering.
	const itemHandlers = (workspace: WorkspaceWithTabs, blockRowId: string) =>
		guardRemovingRow(isRemoving(removalView, workspace.id), {
			isActive: workspace.id === (switchingWorkspaceId ?? activeWorkspaceId),
			isRenaming: workspace.id === renamingId,
			onClick: () => {
				if (draggedRowId) return;
				beginWorkspaceSwitch(workspace.id);
			},
			deleteLabel: roleById.get(workspace.id)?.linkedPrimaryCwd
				? "Remove worktree…"
				: "Remove Workspace…",
			onDelete: () => {
				// Never while its backend is out of reach (the X says why, ADR-0097).
				if (workspaceUnreachable(workspace.id)) return;
				// On a linked worktree the X removes the worktree (deletes the folder),
				// matching the context menu; everywhere else it removes the workspace.
				const role = roleById.get(workspace.id);
				if (role?.linkedPrimaryCwd) {
					requestRemoveWorktree(workspace, role.linkedPrimaryCwd);
				} else {
					setPendingDeleteId(workspace.id);
				}
			},
			onContextMenu: (e: React.MouseEvent) => {
				e.preventDefault();
				setContextMenu({
					x: e.clientX,
					y: e.clientY,
					workspaceId: workspace.id,
				});
			},
			onRename: (name: string) => {
				renameWorkspace(workspace.id, name);
				setRenamingId(null);
			},
			onRenameCancel: () => setRenamingId(null),
			onMouseDown: (e: React.MouseEvent) => handleMouseDown(e, blockRowId),
		});

	const renderCollapsedStrip = (
		workspace: WorkspaceWithTabs,
		indent: number,
		hidden?: HiddenRollup,
	) => {
		const h = itemHandlers(workspace, `ws:${workspace.id}`);
		return (
			<CollapsedStrip
				key={workspace.id}
				workspace={workspace}
				indent={indent}
				hidden={hidden}
				isActive={h.isActive}
				isRenaming={h.isRenaming}
				onClick={h.onClick}
				onDelete={h.onDelete}
				deleteLabel={h.deleteLabel}
				onContextMenu={h.onContextMenu}
				onRename={h.onRename}
				onRenameCancel={h.onRenameCancel}
			/>
		);
	};

	return (
		<div className="flex flex-col" ref={containerRef}>
			{!collapsed && <OwnSectionHeader workspaces={ownWorkspaces} />}

			{ownWorkspaces.length === 0 && !collapsed && !ownFolded && (
				<div
					className="px-3 py-4 text-center text-xs"
					style={{ color: "var(--fg-secondary)" }}
				>
					No workspaces yet
				</div>
			)}

			{ownWorkspaces.length > 0 &&
				visibleRows.length === 0 &&
				!restoringOpened &&
				!collapsed &&
				!ownFolded && (
					<div
						className="text-center text-xs"
						style={{ color: "var(--fg-secondary)", padding: "16px 12px" }}
					>
						<div>No opened workspaces</div>
						<button
							type="button"
							className="rounded hover:underline"
							style={{ color: "var(--accent)", padding: "4px 6px" }}
							onClick={toggleOpenedOnly}
						>
							Show all
						</button>
					</div>
				)}

			{collapsed
				? // Collapsed strips in grouped display order; Linked worktrees keep
					// the same indentation + rail as the expanded sidebar. Folding is
					// honoured here too — one fold state, both sidebar widths — with
					// the hidden members' status surviving as a badge dot. A folded
					// section shows no strips either.
					!ownFolded &&
					visibleRows.map((row) =>
						row.kind === "set" ? (
							<CollapsedSetBlock
								key={rowId(row)}
								row={row}
								folded={foldedKeys.has(row.groupKey)}
								renderStrip={renderCollapsedStrip}
							/>
						) : (
							renderCollapsedStrip(row.workspace, 0)
						),
					)
				: !ownFolded &&
					visibleRows.map((row, i) => {
						const id = rowId(row);
						return (
							<div
								key={id}
								ref={(el) => {
									if (el) blockRefs.current.set(i, el);
									else blockRefs.current.delete(i);
								}}
							>
								{nearestSlot === i && <DropIndicator />}
								<WorkspaceRowView
									row={row}
									isDragging={id === draggedRowId}
									itemHandlers={itemHandlers}
									folded={row.kind === "set" && foldedKeys.has(row.groupKey)}
									onToggleFold={
										row.kind === "set"
											? () => toggleSetFolded(row.groupKey)
											: undefined
									}
									foldBlockedReason={
										row.kind === "set" && holdsActiveLinked(row)
											? "Active worktree is in this set"
											: undefined
									}
								/>
							</div>
						);
					})}

			{!collapsed && nearestSlot === visibleRows.length && <DropIndicator />}

			{collapsed && (
				<JoinedSections
					collapsed
					ownShows={!ownFolded && visibleRows.length > 0}
					renderRows={() => null}
					renderCollapsed={(list) =>
						joinedRowsToDraw(list).map((row) =>
							row.kind === "set" ? (
								<CollapsedSetBlock
									key={rowId(row)}
									row={row}
									folded={foldedKeys.has(row.groupKey)}
									renderStrip={renderCollapsedStrip}
								/>
							) : (
								renderCollapsedStrip(row.workspace, 0)
							),
						)
					}
				/>
			)}

			{!collapsed && (
				<JoinedSections
					renderRows={(list) =>
						joinedRowsToDraw(list).map((row) => (
							<WorkspaceRowView
								key={rowId(row)}
								row={row}
								isDragging={false}
								// A Joined profile's rows are never dragged.
								itemHandlers={(w, id) => ({
									...itemHandlers(w, id),
									onMouseDown: () => {},
								})}
								folded={row.kind === "set" && foldedKeys.has(row.groupKey)}
								onToggleFold={
									row.kind === "set"
										? () => toggleSetFolded(row.groupKey)
										: undefined
								}
							/>
						))
					}
				/>
			)}

			{!collapsed && draggedRow && (
				<DragGhost row={draggedRow} mousePos={mousePos} width={ghostWidth} />
			)}

			{contextMenu && (
				<PaneContextMenu
					x={contextMenu.x}
					y={contextMenu.y}
					items={contextMenuItems}
					onClose={() => setContextMenu(null)}
				/>
			)}

			{pendingWorkspace && (
				<ConfirmDialog
					title="Remove Workspace"
					message={buildRemoveWorkspaceMessage(
						pendingWorkspace.name,
						pendingLinked.length,
					)}
					confirmLabel={
						pendingLinked.length > 0 ? "Remove workspaces" : "Remove Workspace"
					}
					confirmVariant="danger"
					onConfirm={async () => {
						const deleteId = pendingDeleteId;
						const linked = pendingLinked;
						setPendingDeleteId(null);
						if (!deleteId) return;
						// Remove the primary and any linked worktrees together. Run
						// them through allSettled so one failed delete doesn't abort
						// the rest and, crucially, isn't swallowed as an unhandled
						// rejection — surface it instead.
						const ids = [deleteId, ...linked.map((w) => w.id)];
						// Removing closes their File windows (the folder stays on
						// disk), so unsaved edits there are asked about first.
						if (!(await confirmFileWindowsClean(ids))) return;
						Promise.allSettled(ids.map((id) => deleteWorkspace(id))).then(
							(results) => {
								for (const r of results) {
									if (r.status === "rejected") {
										console.error("Failed to remove workspace:", r.reason);
									}
								}
							},
						);
					}}
					onCancel={() => setPendingDeleteId(null)}
				/>
			)}

			{closeDialogProps && <ConfirmDialog {...closeDialogProps} />}

			{addWorktreeTarget && (
				<AddWorktreeDialog
					primaryCwd={addWorktreeTarget.primaryCwd}
					primaryName={addWorktreeTarget.primaryName}
					initialBranch={addWorktreeTarget.initial?.branch}
					initialFolder={addWorktreeTarget.initial?.folder}
					initialSelectedIndex={addWorktreeTarget.initial?.selectedIndex}
					onSubmit={handleAddWorktreeSubmit}
					onClose={() => setAddWorktreeTarget(null)}
				/>
			)}

			{worktreeProgress && (
				<WorktreeProgressDialog
					verb={worktreeProgress.verb}
					target={worktreeProgress.target}
					status={worktreeProgress.status}
					error={worktreeProgress.error}
					onClose={dismissWorktreeProgress}
					onEdit={
						worktreeProgress.verb === "Creating" && lastCreatePayload
							? handleEditCreate
							: undefined
					}
				/>
			)}

			{removalFailure && (
				<WorktreeProgressDialog
					verb="Removing"
					target={`'${removalFailure.name}'`}
					status="error"
					error={removalFailure.error}
					onClose={() => setRemovalFailure(null)}
					onRetry={() => {
						const f = removalFailure;
						setRemovalFailure(null);
						startRemoval(f);
					}}
				/>
			)}

			{removeWorktreeTarget && (
				<ConfirmDialog
					title="Remove worktree"
					message={
						removeWorktreeTarget.dirty
							? `"${removeWorktreeTarget.name}" has uncommitted changes that will be permanently lost. This deletes the worktree's folder from disk. The branch is kept.`
							: `This permanently deletes the worktree folder for "${removeWorktreeTarget.name}" from disk. The branch is kept. This cannot be undone.`
					}
					confirmLabel="Remove worktree"
					confirmVariant="danger"
					onConfirm={() => {
						const t = removeWorktreeTarget;
						setRemoveWorktreeTarget(null);
						// In the background: the row shows "Removing…" (ADR-0068).
						startRemoval(t);
					}}
					onCancel={() => setRemoveWorktreeTarget(null)}
				/>
			)}

			{settingsWorkspaceId && (
				<WorkspaceSettingsDialog
					workspaceId={settingsWorkspaceId}
					isMainWorktree={
						roleById.get(settingsWorkspaceId)?.isMainWorktree ?? false
					}
					onClose={() => setSettingsWorkspaceId(null)}
				/>
			)}
		</div>
	);
}

/** Renders one block: a standalone workspace, or a Worktree set (primary +
 *  indented linked worktrees on a shared rail). The whole block is one drag
 *  unit — grabbing any member drags the set. */
function WorkspaceRowView({
	row,
	isDragging,
	itemHandlers,
	folded,
	onToggleFold,
	foldBlockedReason,
}: {
	row: WorkspaceRow;
	isDragging: boolean;
	folded: boolean;
	onToggleFold?: () => void;
	foldBlockedReason?: string;
	itemHandlers: (
		workspace: WorkspaceWithTabs,
		blockRowId: string,
	) => Omit<
		React.ComponentProps<typeof WorkspaceItem>,
		"workspace" | "isDragging"
	>;
}) {
	const id = rowId(row);
	// Hooks run unconditionally; a standalone row simply has no members to roll
	// up, and an unfolded set hides nothing.
	const hidden = useHiddenRollup(
		row.kind === "set" ? row.linked : NO_HIDDEN_MEMBERS,
		row.kind === "set" && folded,
	);

	if (row.kind === "standalone") {
		return (
			<WorkspaceItem
				workspace={row.workspace}
				isDragging={isDragging}
				{...itemHandlers(row.workspace, id)}
			/>
		);
	}
	return (
		<div style={{ opacity: isDragging ? 0.4 : 1 }}>
			<WorkspaceItem
				workspace={row.primary}
				isDragging={false}
				{...itemHandlers(row.primary, id)}
				fold={
					onToggleFold && row.linked.length > 0
						? {
								folded,
								toggle: onToggleFold,
								memberCount: row.linked.length,
								blockedReason: foldBlockedReason,
							}
						: undefined
				}
				hidden={hidden}
			/>
			{folded || row.linked.length === 0 ? null : (
				/* Linked worktrees: indented on a vertical rail tying them to the
				   repo above. Pixel polish via /frontend-design. */
				<div
					style={{
						position: "relative",
						marginLeft: LINKED_INDENT,
						paddingLeft: 10,
						borderLeft: "2px solid var(--border)",
					}}
				>
					{row.linked.map((linked) => (
						<WorkspaceItem
							key={linked.id}
							workspace={linked}
							isDragging={false}
							{...itemHandlers(linked, id)}
						/>
					))}
				</div>
			)}
		</div>
	);
}

/** A Worktree set in the narrow sidebar: the Primary's strip, then the Linked
 *  strips unless folded. Its own component so the rollup hooks have somewhere
 *  to live. */
function CollapsedSetBlock({
	row,
	folded,
	renderStrip,
}: {
	row: SetRow;
	folded: boolean;
	renderStrip: (
		workspace: WorkspaceWithTabs,
		indent: number,
		hidden?: HiddenRollup,
	) => React.ReactNode;
}) {
	const hidden = useHiddenRollup(row.linked, folded);
	return (
		<>
			{renderStrip(row.primary, 0, hidden)}
			{!folded &&
				row.linked.map((linked) => renderStrip(linked, LINKED_INDENT))}
		</>
	);
}

function DropIndicator() {
	return (
		<div
			className="mx-2 my-0.5 rounded-md"
			style={{
				height: 36,
				border: "2px dashed var(--accent)",
				backgroundColor: "color-mix(in srgb, var(--accent) 10%, transparent)",
			}}
		/>
	);
}

function DragGhost({
	row,
	mousePos,
	width,
}: {
	row: WorkspaceRow;
	mousePos: { x: number; y: number };
	width: number;
}) {
	const head = rowWorkspaces(row)[0];
	const count = rowWorkspaces(row).length;
	return (
		<div
			className="pointer-events-none"
			style={{
				position: "fixed",
				left: mousePos.x + 8,
				top: mousePos.y - 20,
				width,
				opacity: 0.75,
				zIndex: 9999,
				filter: "drop-shadow(0 4px 12px rgba(0, 0, 0, 0.3))",
			}}
		>
			<WorkspaceItem
				workspace={head}
				isActive={false}
				isDragging={false}
				isRenaming={false}
				onClick={() => {}}
				onDelete={() => {}}
				onContextMenu={() => {}}
				onRename={() => {}}
				onRenameCancel={() => {}}
				onMouseDown={() => {}}
			/>
			{count > 1 && (
				<div
					className="text-center"
					style={{ fontSize: 10, color: "var(--fg-secondary)", marginTop: 2 }}
				>
					+{count - 1} more worktree{count - 1 > 1 ? "s" : ""}
				</div>
			)}
		</div>
	);
}

/** The header of this Window's own Profile's section: its name, on this
 *  computer, or `host · Profile` in a remote Window (phase 10). */
function OwnSectionHeader({ workspaces }: { workspaces: WorkspaceWithTabs[] }) {
	const remote = useProfileStore((s) => s.remote);
	const name = useProfileStore(
		(s) => s.profiles.find((p) => p.id === s.activeProfileId)?.name ?? "",
	);
	return (
		<WorkspaceSectionHeader
			sectionKey="local"
			icon={remote ? <Cloud size={12} /> : <Monitor size={12} />}
			label={
				remote
					? `${remote.hostName} · ${remote.profileName}`
					: `${name} · this computer`
			}
			workspaces={workspaces}
		/>
	);
}
