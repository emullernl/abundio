import {
	ArrowUpRight,
	BellRing,
	Maximize2,
	Minimize2,
	MoreHorizontal,
	Mouse,
	MouseOff,
	SquareSplitHorizontal,
	SquareSplitVertical,
	X,
} from "lucide-react";
import { useCallback, useSyncExternalStore } from "react";
import { useAgentHandle } from "../../hooks/useAgentHandle";
import { usePaneDrag } from "../../hooks/usePaneDrag";
import {
	type PaneSubagents,
	usePaneStatus,
	usePaneSubagents,
} from "../../hooks/usePaneStatus";
import { useShortcutLabel, withShortcut } from "../../hooks/useShortcutLabel";
import { FallbackAgentIcon, getAgentIconComponent } from "../../lib/agentIcons";
import {
	mouseBadgeState,
	subscribePaneRevision,
	togglePaneMouseBlocked,
} from "../../lib/terminalManager";
import { usePaneUnreachable } from "../../lib/workspaceReach";
import { useAgentSignalsStore } from "../../stores/agentSignalsStore";
import { useControlBadgeStore } from "../../stores/controlBadgeStore";
import { useAgentsForPane } from "../../stores/hostAgentsStore";
import {
	type DotStatus,
	usePtyActivityStore,
} from "../../stores/ptyActivityStore";
import { AgentStatusIcon } from "../AgentStatusIcon";
import { PaneContainerMark } from "../Container/ContainerMark";
import { Terminal } from "../Icons";

/** What a slot needs to know when it is a **Fleet tile** — the pane borrowed
 *  into the Fleet Console (ADR-0040). */
export interface FleetSlotInfo {
	workspaceName: string;
	branch: string | null;
	tabName: string;
	/** Leave the console for this pane's place in the Workspace view. */
	onSwitchTo: () => void;
	/** Whether this tile is the one in **Spotlight**. */
	spotlighted: boolean;
	/** Spotlight this tile, or end Spotlight if it already is. Absent where
	 *  there is no Spotlight (the Orchestrator view's **Peek**): no button. */
	onToggleSpotlight?: () => void;
	/** No Close Pane, in the bar or its menu (the Orchestrator view's
	 *  **Peek**, where closing would end an Agent by accident). */
	noClose?: boolean;
}

interface Props {
	paneId: string;
	agentId?: string;
	/** Draw the Fleet tile's bar: where the pane lives instead of split
	 *  controls, no pane drag, double-click to Switch to. */
	fleet?: FleetSlotInfo;
	onSplitDown: () => void;
	onSplitRight: () => void;
	onClose: () => void;
	/** Open the pane context menu, anchored under the button that was clicked.
	 *  This button is the standing guarantee that the menu is reachable: in a
	 *  mouse-reporting pane the right button belongs to the program, so there is
	 *  no other way in. See ADR-0031. */
	onOpenMenu: (anchor: { x: number; y: number }) => void;
}

interface ButtonProps {
	icon: React.ComponentType<{ size?: number }>;
	onClick: (event: React.MouseEvent<HTMLButtonElement>) => void;
	label: string;
	/** Marks this button as the thing that raises the pane menu, so the menu's
	 *  outside-click handler leaves its mousedown alone and the button can close
	 *  what it opened. */
	menuAnchor?: boolean;
	/** Shown but not clickable; `label` says why. */
	disabled?: boolean;
}

function TitleBarButton({
	icon: Icon,
	onClick,
	label,
	menuAnchor,
	disabled,
}: ButtonProps) {
	return (
		<button
			type="button"
			title={label}
			aria-label={label}
			disabled={disabled}
			data-pane-menu-anchor={menuAnchor ? "" : undefined}
			onClick={(e) => {
				e.stopPropagation();
				if (disabled) return;
				onClick(e);
			}}
			style={{
				display: "flex",
				alignItems: "center",
				justifyContent: "center",
				width: 22,
				height: 22,
				border: "none",
				borderRadius: 4,
				background: "transparent",
				cursor: disabled ? "default" : "pointer",
				color: "var(--fg-secondary)",
				opacity: disabled ? 0.4 : 1,
				flexShrink: 0,
				padding: 0,
				transition: "background 100ms ease, color 100ms ease",
			}}
			onMouseEnter={(e) => {
				if (disabled) return;
				e.currentTarget.style.background = "var(--bg-tertiary)";
				e.currentTarget.style.color = "var(--fg-primary)";
			}}
			onMouseLeave={(e) => {
				e.currentTarget.style.background = "transparent";
				e.currentTarget.style.color = "var(--fg-secondary)";
			}}
		>
			<Icon size={12} />
		</button>
	);
}

/** The pane's **Agent handle**, the name other Agents call it by. */
function HandleChip({ handle }: { handle: string }) {
	return (
		<span
			className="shrink-0 truncate select-none"
			title={`Agent handle: other Agents address this one as "${handle}"`}
			style={{
				fontFamily: "var(--font-mono)",
				fontSize: 11,
				lineHeight: "22px",
				color: "var(--accent)",
				maxWidth: 120,
				marginRight: 6,
			}}
		>
			{handle}
		</span>
	);
}

/** The **Control badge**: another Agent is driving this pane right now. */
function ControlBadge({ paneId }: { paneId: string }) {
	const by = useControlBadgeStore((s) => s.badges[paneId]?.by);
	if (!by) return null;
	return (
		<span
			className="shrink-0 truncate select-none rounded"
			title={`${by} is controlling this pane through Agent control`}
			style={{
				fontSize: 10,
				lineHeight: "16px",
				padding: "0 6px",
				maxWidth: 140,
				marginLeft: 6,
				color: "var(--bg-primary)",
				backgroundColor: "var(--accent)",
			}}
		>
			{`← ${by}`}
		</span>
	);
}

/** The **Attention flag**: the pane's Agent asked the user to look
 *  (ADR-0056). Its message is the tooltip. */
export function AttentionFlagBadge({ paneId }: { paneId: string }) {
	const flag = useAgentSignalsStore((s) => s.flags[paneId]);
	if (!flag) return null;
	return (
		<span
			className="shrink-0 flex items-center select-none"
			title={flag.message}
			role="img"
			aria-label={`Wants your attention: ${flag.message}`}
			style={{ marginLeft: 6, color: "var(--warning)" }}
		>
			<BellRing size={12} />
		</span>
	);
}

/** The **Progress line**: what the pane's Agent says it is doing. */
export function ProgressText({
	paneId,
	maxWidth = 220,
}: {
	paneId: string;
	maxWidth?: number;
}) {
	const text = useAgentSignalsStore((s) => s.progress[paneId]);
	if (!text) return null;
	return (
		<span
			className="shrink truncate select-none"
			title={text}
			style={{
				fontSize: 10.5,
				lineHeight: "16px",
				maxWidth,
				marginLeft: 6,
				color: "var(--fg-secondary)",
				opacity: 0.8,
				fontStyle: "italic",
			}}
		>
			{text}
		</span>
	);
}

/** The pane's mouse badge, or nothing at all when the program never asked for
 *  the mouse. Both states are worth surfacing: "blocked" explains why a TUI's
 *  mouse support appears broken, and "reporting" explains why right-click
 *  stopped opening this menu. Clicking flips this pane, and only this pane.
 *  See ADR-0031. */
function MouseBadge({ paneId }: { paneId: string }) {
	const state = useSyncExternalStore(
		useCallback(
			(onChange: () => void) => subscribePaneRevision(paneId, onChange),
			[paneId],
		),
		useCallback(() => mouseBadgeState(paneId), [paneId]),
		useCallback(() => mouseBadgeState(paneId), [paneId]),
	);

	if (state === "none") return null;

	const blocked = state === "blocked";
	const Icon = blocked ? MouseOff : Mouse;
	const label = blocked
		? "Mouse blocked — this program asked for the mouse and was refused. Click to allow it here."
		: "This program is receiving the mouse, including the right button. Click to block it here.";

	return (
		<button
			type="button"
			title={label}
			aria-label={label}
			aria-pressed={!blocked}
			onClick={(e) => {
				e.stopPropagation();
				togglePaneMouseBlocked(paneId);
			}}
			style={{
				display: "flex",
				alignItems: "center",
				justifyContent: "center",
				width: 18,
				height: 18,
				marginLeft: 8,
				border: "none",
				borderRadius: 4,
				background: "transparent",
				cursor: "pointer",
				padding: 0,
				flexShrink: 0,
				// Reporting is the noteworthy state — the program has the mouse and
				// the right button — so it reads at full secondary weight, while a
				// blocked pane sits back as a quiet explanation.
				color: blocked ? "var(--fg-secondary)" : "var(--accent)",
				opacity: blocked ? 0.55 : 0.9,
			}}
		>
			<Icon size={11} />
		</button>
	);
}

/** Close Pane, off while the pane's backend is not connected (ADR-0097). */
function CloseButton({
	paneId,
	onClose,
}: {
	paneId: string;
	onClose: () => void;
}) {
	const unreachable = usePaneUnreachable(paneId);
	return (
		<TitleBarButton
			icon={X}
			onClick={onClose}
			label={unreachable ? `Close Pane (${unreachable})` : "Close Pane"}
			disabled={unreachable !== null}
		/>
	);
}

function basename(path: string): string {
	if (!path) return "";
	return path.split("/").filter(Boolean).pop() ?? path;
}

export function TerminalTitleBar({
	paneId,
	fleet,
	onSplitDown,
	onSplitRight,
	onClose,
	onOpenMenu,
}: Props) {
	const xtermTitle = usePtyActivityStore((s) => s.titles[paneId] ?? "");
	const ptyId = usePtyActivityStore((s) => s.panePtyMap[paneId] ?? "");
	const runningCmd = usePtyActivityStore((s) =>
		ptyId ? (s.runningCommands[ptyId] ?? "") : "",
	);
	const cwd = usePtyActivityStore((s) => (ptyId ? (s.cwds[ptyId] ?? "") : ""));
	const detectedAgentId = usePtyActivityStore((s) =>
		ptyId ? s.detectedAgentIds[ptyId] : undefined,
	);
	const dotStatus = usePaneStatus(paneId);
	const subagents = usePaneSubagents(paneId);
	const handle = useAgentHandle(paneId);

	// Only show agent identity while the agent is actively running (detectedAgentId set).
	// Once it exits and detection clears, fall back to plain terminal title.
	const effectiveAgentId = detectedAgentId;

	const paneAgents = useAgentsForPane(paneId);
	const agentName = effectiveAgentId
		? paneAgents.find((a) => a.id === effectiveAgentId)?.name
		: undefined;

	const title = agentName
		? xtermTitle
			? `${agentName} : ${xtermTitle}`
			: agentName
		: xtermTitle || runningCmd || basename(cwd);

	// Pick the left icon
	const AgentIcon = effectiveAgentId
		? getAgentIconComponent(effectiveAgentId)
		: undefined;
	const showAgentIcon = !!effectiveAgentId;

	const { handleMouseDown } = usePaneDrag(paneId);

	if (fleet) {
		return (
			<FleetTitleBar
				paneId={paneId}
				fleet={fleet}
				title={handle ? `${handle} · ${title}` : title}
				agentIcon={
					AgentIcon ? <AgentIcon size={14} /> : <FallbackAgentIcon size={13} />
				}
				dotStatus={dotStatus}
				subagents={subagents}
				onClose={onClose}
				onOpenMenu={onOpenMenu}
			/>
		);
	}

	return (
		// biome-ignore lint/a11y/noStaticElementInteractions: drag handle for pane repositioning
		<div
			className="flex items-center shrink-0"
			style={{
				height: 22,
				padding: "0 4px 0 6px",
				// Transparent so the workspace ambient gradient shows through the
				// pane's title bar too (matches the transparent terminal/editor body).
				background: "transparent",
				borderBottom:
					"1px solid color-mix(in srgb, var(--border) 40%, transparent)",
				cursor: "grab",
			}}
			onMouseDown={handleMouseDown}
		>
			{/* Status icon first, as in a Fleet tile's bar: it is what the eye
			    looks for when scanning panes. */}
			<div
				className="shrink-0 flex items-center"
				style={{ marginRight: 6 }}
				title={subagents.tooltip || undefined}
			>
				<AgentStatusIcon
					status={dotStatus}
					size={12}
					subagents={subagents.count}
					held={subagents.held}
				/>
			</div>
			{/* Left icon */}
			<span
				className="shrink-0 flex items-center"
				style={{ marginRight: 5, color: "var(--fg-secondary)", opacity: 0.7 }}
			>
				{showAgentIcon ? (
					AgentIcon ? (
						<AgentIcon size={14} />
					) : (
						<FallbackAgentIcon size={13} />
					)
				) : (
					<Terminal size={12} />
				)}
			</span>
			<PaneContainerMark paneId={paneId} />
			{handle && <HandleChip handle={handle} />}
			<span
				className="truncate flex-1 min-w-0 select-none"
				style={{
					fontFamily: "var(--font-mono)",
					fontSize: 11,
					color: "var(--fg-secondary)",
					lineHeight: "22px",
				}}
			>
				{title}
			</span>
			<ProgressText paneId={paneId} />
			<AttentionFlagBadge paneId={paneId} />
			<ControlBadge paneId={paneId} />
			<MouseBadge paneId={paneId} />
			<div className="shrink-0" style={{ width: 8 }} />
			<TitleBarButton
				icon={MoreHorizontal}
				onClick={(e) => {
					const r = e.currentTarget.getBoundingClientRect();
					onOpenMenu({ x: r.left, y: r.bottom + 2 });
				}}
				label="Pane Menu"
				menuAnchor
			/>
			<TitleBarButton
				icon={SquareSplitVertical}
				onClick={onSplitDown}
				label="Split Down"
			/>
			<TitleBarButton
				icon={SquareSplitHorizontal}
				onClick={onSplitRight}
				label="Split Right"
			/>
			<CloseButton paneId={paneId} onClose={onClose} />
		</div>
	);
}

/** The Fleet tile's bar. It answers "which agent, where, doing what" at a
 *  glance: the status icon leads, then the Workspace in full weight with its
 *  branch (which is what tells a Worktree set's members apart), then the Tab.
 *  The running title moves to the tooltip — a tile is narrow. Double-click
 *  toggles **Spotlight**; **Switch to** keeps its own button. */
function FleetTitleBar({
	paneId,
	fleet,
	title,
	agentIcon,
	dotStatus,
	subagents,
	onClose,
	onOpenMenu,
}: {
	paneId: string;
	fleet: FleetSlotInfo;
	title: string;
	agentIcon: React.ReactNode;
	dotStatus: DotStatus;
	subagents: PaneSubagents;
	onClose: () => void;
	onOpenMenu: (anchor: { x: number; y: number }) => void;
}) {
	const spotlightKey = useShortcutLabel("fleet-spotlight");
	return (
		// biome-ignore lint/a11y/noStaticElementInteractions: double-click is a shortcut for the Switch to button beside it
		<div
			className="flex items-center shrink-0 select-none"
			title={[title, subagents.tooltip].filter(Boolean).join("\n")}
			onDoubleClick={fleet.onToggleSpotlight}
			style={{
				height: 26,
				padding: "0 4px 0 8px",
				gap: 7,
				background: "color-mix(in srgb, var(--bg-secondary) 55%, transparent)",
				borderBottom:
					"1px solid color-mix(in srgb, var(--border) 60%, transparent)",
			}}
		>
			<span className="shrink-0 flex items-center">
				<AgentStatusIcon
					status={dotStatus}
					size={12}
					subagents={subagents.count}
					held={subagents.held}
				/>
			</span>
			<span
				className="shrink-0 flex items-center"
				style={{ color: "var(--fg-secondary)", opacity: 0.8 }}
			>
				{agentIcon}
			</span>
			<span
				className="flex items-baseline min-w-0 flex-1"
				style={{ gap: 6, fontFamily: "var(--font-mono)", lineHeight: "26px" }}
			>
				<span
					className="truncate"
					style={{
						fontSize: 11.5,
						fontWeight: 600,
						color: "var(--fg-primary)",
						// The Workspace is what the tile is for: it gives way last.
						flexShrink: 0,
						maxWidth: "60%",
					}}
				>
					{fleet.workspaceName}
				</span>
				{fleet.branch && (
					<span
						className="truncate"
						style={{
							fontSize: 11,
							color: "var(--accent)",
							opacity: 0.85,
							flexShrink: 1,
							minWidth: 0,
						}}
					>
						{fleet.branch}
					</span>
				)}
				<span
					className="truncate"
					style={{
						fontSize: 10.5,
						color: "var(--fg-secondary)",
						opacity: 0.6,
						flexShrink: 100,
						minWidth: 0,
					}}
				>
					{fleet.tabName}
				</span>
			</span>
			<ProgressText paneId={paneId} maxWidth={140} />
			<AttentionFlagBadge paneId={paneId} />
			<ControlBadge paneId={paneId} />
			<MouseBadge paneId={paneId} />
			{fleet.onToggleSpotlight && (
				<TitleBarButton
					icon={fleet.spotlighted ? Minimize2 : Maximize2}
					onClick={fleet.onToggleSpotlight}
					label={withShortcut(
						fleet.spotlighted ? "Back to the grid" : "Spotlight this agent",
						spotlightKey,
					)}
				/>
			)}
			<TitleBarButton
				icon={ArrowUpRight}
				onClick={fleet.onSwitchTo}
				label="Switch to this agent in its workspace"
			/>
			<TitleBarButton
				icon={MoreHorizontal}
				onClick={(e) => {
					const r = e.currentTarget.getBoundingClientRect();
					onOpenMenu({ x: r.left, y: r.bottom + 2 });
				}}
				label="Pane Menu"
				menuAnchor
			/>
			{!fleet.noClose && <CloseButton paneId={paneId} onClose={onClose} />}
		</div>
	);
}
