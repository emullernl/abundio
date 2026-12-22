import { FolderOpen, Layers } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useConfirmCloseWorkspace } from "../../hooks/useConfirmCloseWorkspace";
import { useEscapeKey } from "../../hooks/useEscapeKey";
import { useWorkWorkspaces } from "../../hooks/useWorkWorkspaces";
import { hasFleetAgents, relaunchablePanes } from "../../lib/dormantWorkspaces";
import type { WorkspaceWithTabs } from "../../lib/types";
import { useReachability } from "../../lib/workspaceReach";
import {
	buildWorkspaceRows,
	flattenRowsToIds,
} from "../../lib/worktreeGrouping";
import { allAgents, useAllAgents } from "../../stores/hostAgentsStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceGitStore } from "../../stores/workspaceGitStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { ConfirmDialog } from "../ConfirmDialog";
import { MissingFolderMark } from "../Sidebar/MissingFolderMark";

/**
 * Open and close Workspaces from the **Fleet Console**. Opening one adds its
 * Agents to the Console; closing one removes them. See GLOSSARY.md.
 *
 * Opening happens in the background — the Workspace is Opened, not made
 * Active — so the Workspace view behind the Console is left alone. Its
 * remembered Agents are shown as tiles straight away (`expectFleetTiles`):
 * a remembered Agent relaunches only once its terminal is drawn, and a
 * Workspace nobody has looked at has no Tab on screen to draw it in.
 *
 * Closing is the Left sidebar's **Close Workspace**, with the same
 * confirmation when an Agent is Working or a command is running.
 */
export function WorkspacePicker({
	agentCountByWorkspace,
	open: openProp,
	onOpenChange,
	title = "Open or close workspaces — their agents join or leave the console",
	align = "right",
}: {
	/** How many tiles each Workspace has in the Console now. */
	agentCountByWorkspace: ReadonlyMap<string, number>;
	/** Controlled from outside (the Orchestrator graph's '+' node opens it). */
	open?: boolean;
	onOpenChange?: (open: boolean) => void;
	title?: string;
	/** Which edge of the button the list hangs from. */
	align?: "left" | "right";
}) {
	const [ownOpen, setOwnOpen] = useState(false);
	const open = openProp ?? ownOpen;
	const setOpen = onOpenChange ?? setOwnOpen;
	const rootRef = useRef<HTMLDivElement>(null);
	const listRef = useRef<HTMLDivElement>(null);
	const anchor = useAnchorRect(rootRef, open);
	const allWorkspaces = useWorkWorkspaces();
	const agents = useAllAgents();
	const openedIds = usePtyActivityStore((s) => s.openedWorkspaceIds);
	// Every Opened Workspace, so it can always be closed here (the Console
	// hides both sidebars), even after its last Agent exited. A closed one only
	// if opening it would add Agents.
	const workspaces = useMemo(() => {
		const known = new Set(agents.map((a) => a.id));
		return allWorkspaces.filter(
			(w) =>
				openedIds.has(w.id) ||
				hasFleetAgents(w, known, agentCountByWorkspace.get(w.id) ?? 0),
		);
	}, [allWorkspaces, agents, openedIds, agentCountByWorkspace]);
	const { requestClose, dialogProps } = useConfirmCloseWorkspace();

	useEffect(() => {
		if (!open) return;
		const onDown = (e: MouseEvent) => {
			const t = e.target as Node;
			if (rootRef.current?.contains(t)) return;
			if (listRef.current?.contains(t)) return;
			// The Close Workspace confirmation is portaled to <body>; clicking it must
			// not also close this list underneath.
			if ((t as Element).closest?.('[role="dialog"]')) return;
			setOpen(false);
		};
		document.addEventListener("mousedown", onDown, true);
		return () => document.removeEventListener("mousedown", onDown, true);
	}, [open, setOpen]);

	const openedCount = workspaces.filter((w) => openedIds.has(w.id)).length;

	return (
		<div ref={rootRef} className="relative">
			<button
				type="button"
				onClick={() => setOpen(!open)}
				aria-expanded={open}
				title={title}
				className="flex items-center text-[var(--fg-secondary)] hover:text-[var(--fg-primary)] hover:bg-[var(--bg-tertiary)]"
				style={{
					height: 24,
					padding: "0 8px",
					gap: 6,
					borderRadius: 5,
					border: "1px solid var(--border)",
					fontFamily: "var(--font-mono)",
					fontSize: 11,
					cursor: "pointer",
					transition: "background 120ms ease, color 120ms ease",
				}}
			>
				<Layers size={12} />
				{openedCount}/{workspaces.length} open
			</button>
			{open && anchor && (
				<WorkspaceList
					listRef={listRef}
					anchor={anchor}
					workspaces={workspaces}
					allWorkspaces={allWorkspaces}
					openedIds={openedIds}
					agentCountByWorkspace={agentCountByWorkspace}
					onOpen={(id) => {
						openInBackground(id);
						setOpen(false);
					}}
					onCloseWorkspace={(id) => {
						// The Close Workspace confirmation lives outside the list, so it
						// survives the list closing.
						requestClose(id);
						setOpen(false);
					}}
					onClose={() => setOpen(false)}
					align={align}
				/>
			)}
			{dialogProps && <ConfirmDialog {...dialogProps} />}
		</div>
	);
}

/** Open a Workspace without making it Active, and show its remembered Agents
 *  as tiles so they get drawn — and therefore relaunched. Only Agents Abundio
 *  still knows get a tile; the rest come back as plain shells. Exported for
 *  tests. */
export function openInBackground(workspaceId: string): void {
	const ws = useWorkspaceStore
		.getState()
		.workspaces.find((w) => w.id === workspaceId);
	if (!ws) return;
	const activity = usePtyActivityStore.getState();
	if (activity.openedWorkspaceIds.has(workspaceId)) return;
	// No tiles for a Workspace that cannot open (ADR-0053).
	if (useWorkspaceStore.getState().missingFolderIds.has(workspaceId)) return;
	activity.markWorkspaceOpened(workspaceId);
	const known = new Set(allAgents().map((a) => a.id));
	useWindowUiStore.getState().expectFleetTiles(relaunchablePanes(ws, known));
}

/**
 * Where the button is on screen while the list is open, kept current every
 * frame: the button moves without any resize (a file tab opening beside it
 * in the Orchestrator view, a sidebar folding). The list is drawn on <body>
 * and placed from it: hung inside its view, it would sit under any layer the
 * view's own stacking context cannot rise above (the Orchestrator view's
 * file tabs). The list is open only briefly, so the frame loop costs little.
 */
function useAnchorRect(
	ref: React.RefObject<HTMLDivElement | null>,
	open: boolean,
): DOMRect | null {
	const [rect, setRect] = useState<DOMRect | null>(null);
	useLayoutEffect(() => {
		if (!open) {
			setRect(null);
			return;
		}
		let last: DOMRect | null = null;
		let frame = 0;
		const measure = () => {
			const el = ref.current;
			if (el) {
				const r = el.getBoundingClientRect();
				// A new rect only when the button moved, or every frame re-renders.
				if (
					!last ||
					r.left !== last.left ||
					r.right !== last.right ||
					r.bottom !== last.bottom
				) {
					last = r;
					setRect(r);
				}
			}
			frame = requestAnimationFrame(measure);
		};
		measure();
		return () => cancelAnimationFrame(frame);
	}, [open, ref]);
	return rect;
}

function WorkspaceList({
	listRef,
	anchor,
	workspaces,
	allWorkspaces,
	openedIds,
	agentCountByWorkspace,
	onOpen,
	onCloseWorkspace,
	onClose,
	align = "right",
}: {
	listRef: React.RefObject<HTMLDivElement | null>;
	/** The button's place on screen; the list hangs below it. */
	anchor: DOMRect;
	workspaces: WorkspaceWithTabs[];
	/** Every Workspace, so Worktree sets group as in the Left sidebar even when
	 *  some members are not listed. */
	allWorkspaces: WorkspaceWithTabs[];
	openedIds: ReadonlySet<string>;
	agentCountByWorkspace: ReadonlyMap<string, number>;
	onOpen: (id: string) => void;
	onCloseWorkspace: (id: string) => void;
	onClose: () => void;
	/** Which edge of the button the list hangs from. */
	align?: "left" | "right";
}) {
	useEscapeKey(onClose);
	const facts = useWorkspaceGitStore((s) => s.worktreeFacts);
	const missingFolderIds = useWorkspaceStore((s) => s.missingFolderIds);
	const gitById = useWorkspaceGitStore((s) => s.byWorkspaceId);
	const unreachable = useReachability();
	const [query, setQuery] = useState("");

	const ordered = useMemo(() => {
		const byId = new Map(workspaces.map((w) => [w.id, w]));
		const list = flattenRowsToIds(buildWorkspaceRows(allWorkspaces, facts))
			.map((id) => byId.get(id))
			.filter((w): w is WorkspaceWithTabs => !!w);
		const q = query.trim().toLowerCase();
		return q
			? list.filter(
					(w) =>
						w.name.toLowerCase().includes(q) ||
						w.rootFolder.toLowerCase().includes(q),
				)
			: list;
	}, [workspaces, allWorkspaces, facts, query]);

	return createPortal(
		<div
			ref={listRef}
			className="fixed flex flex-col select-none"
			style={{
				zIndex: 150,
				top: anchor.bottom + 6,
				...(align === "left"
					? { left: anchor.left }
					: { right: window.innerWidth - anchor.right }),
				width: 380,
				maxHeight: "min(520px, 70vh)",
				borderRadius: 8,
				border: "1px solid var(--border)",
				background: "var(--bg-secondary)",
				boxShadow: "0 12px 32px rgb(0 0 0 / 0.35)",
			}}
		>
			<div style={{ padding: 8 }}>
				<input
					// biome-ignore lint/a11y/noAutofocus: the list opens to be searched
					autoFocus
					value={query}
					onChange={(e) => setQuery(e.target.value)}
					onKeyDown={(e) => e.stopPropagation()}
					placeholder="Filter workspaces"
					spellCheck={false}
					style={{
						width: "100%",
						height: 28,
						padding: "0 10px",
						fontSize: 12,
						borderRadius: 6,
						color: "var(--fg-primary)",
						backgroundColor: "var(--bg-primary)",
						border: "1px solid var(--border)",
						outline: "none",
					}}
				/>
			</div>
			<div className="overflow-y-auto" style={{ padding: "0 6px 6px" }}>
				{ordered.length === 0 && (
					<div
						style={{
							padding: "10px 8px",
							fontSize: 12,
							color: "var(--fg-secondary)",
						}}
					>
						{query.trim()
							? "No workspace matches."
							: "No workspace has agents to show."}
					</div>
				)}
				{ordered.map((w) => {
					const isOpen = openedIds.has(w.id);
					// Can still be closed when Opened; never opened (ADR-0053).
					const missing = missingFolderIds.has(w.id);
					// Closing is off while its backend is not connected (ADR-0097).
					const off = isOpen ? unreachable(w.id) : null;
					const agents = agentCountByWorkspace.get(w.id) ?? 0;
					const branch = gitById[w.id]?.currentBranch ?? w.lastBranch;
					return (
						<div
							key={w.id}
							className="flex items-center hover:bg-[var(--bg-tertiary)]"
							style={{ padding: "6px 8px", gap: 10, borderRadius: 6 }}
						>
							<div className="flex flex-col min-w-0 flex-1" style={{ gap: 1 }}>
								<span
									className="truncate"
									style={{
										fontSize: 12.5,
										color: isOpen ? "var(--fg-primary)" : "var(--fg-secondary)",
										fontWeight: isOpen ? 600 : 400,
									}}
								>
									{w.name}
								</span>
								<span
									className="truncate"
									style={{
										fontFamily: "var(--font-mono)",
										fontSize: 10.5,
										color: "var(--fg-secondary)",
										opacity: 0.7,
									}}
								>
									{branch ?? w.rootFolder}
									{isOpen &&
										` · ${agents === 0 ? "no agents" : `${agents} agent${agents === 1 ? "" : "s"}`}`}
								</span>
							</div>
							{missing && <MissingFolderMark rootFolder={w.rootFolder} />}
							<button
								type="button"
								disabled={(missing && !isOpen) || off !== null}
								title={
									missing && !isOpen
										? `Folder not found: ${w.rootFolder}`
										: (off ?? undefined)
								}
								onClick={() => (isOpen ? onCloseWorkspace(w.id) : onOpen(w.id))}
								aria-label={isOpen ? `Close ${w.name}` : `Open ${w.name}`}
								className={`flex items-center shrink-0 ${
									isOpen
										? "text-[var(--fg-secondary)] enabled:hover:text-[var(--error)] disabled:opacity-50 disabled:cursor-default"
										: "text-[var(--accent)] enabled:hover:bg-[color-mix(in_srgb,var(--accent)_14%,transparent)] disabled:opacity-50 disabled:cursor-default"
								}`}
								style={{
									height: 24,
									padding: "0 9px",
									gap: 5,
									borderRadius: 5,
									fontSize: 11.5,
									cursor: (missing && !isOpen) || off ? "default" : "pointer",
									border: `1px solid ${
										isOpen
											? "var(--border)"
											: "color-mix(in srgb, var(--accent) 45%, transparent)"
									}`,
								}}
							>
								{isOpen ? (
									"Close"
								) : (
									<>
										<FolderOpen size={12} />
										Open
									</>
								)}
							</button>
						</div>
					);
				})}
			</div>
		</div>,
		document.body,
	);
}
