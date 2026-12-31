import { BellRing } from "lucide-react";
import { useAgentHandle } from "../../hooks/useAgentHandle";
import { usePaneStatus, usePaneSubagents } from "../../hooks/usePaneStatus";
import { FallbackAgentIcon, getAgentIconComponent } from "../../lib/agentIcons";
import { agentRowText } from "../../lib/agentRowTitle";
import type { FleetTile } from "../../lib/fleetConsole";
import { clashingJoinedPanesCached } from "../../lib/handleClash";
import { isOrchestratorPane } from "../../lib/orchestrator";
import { switchToPane } from "../../lib/paneLocation";
import { isOrchestrator } from "../../lib/workspaceKind";
import { useAgentSignalsStore } from "../../stores/agentSignalsStore";
import { useControlBadgeStore } from "../../stores/controlBadgeStore";
import { useAgentsForWorkspace } from "../../stores/hostAgentsStore";
import { usePtyActivityStore } from "../../stores/ptyActivityStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { AgentStatusIcon } from "../AgentStatusIcon";
import { ControlBadge } from "../ControlBadge";
import { HostChip, useJoinedHostName } from "../HostChip";
import { useAgentMenu } from "./useAgentMenu";

/**
 * One **Agent row** of the **Agents list**: status icon, Agent icon and the
 * Agent handle, with the **Control badge** at the line's end while another
 * Agent drives the pane; then the Progress line, else the Agent's terminal title; and,
 * in a flat list only, the Workspace and Tab on a small third line (a grouped
 * list's label already names the Workspace). The tooltip says where it is. Clicking it is
 * **Switch to**; right-clicking opens the **Agent menu**. Each row selects only its own pane's slices, so a chatty
 * Agent's title changes redraw its row, not the list.
 */
export function AgentRow({
	tile,
	variant = "flat",
}: {
	tile: FleetTile;
	/** `grouped`: inside a Workspace card, so no location line and a denser
	 *  row. `flat`: a third line with Workspace and Tab, normal density. */
	variant?: "flat" | "grouped";
}) {
	const grouped = variant === "grouped";
	const { paneId, ptyId, workspaceId, tabName } = tile;
	const status = usePaneStatus(paneId);
	const subagents = usePaneSubagents(paneId);
	const xtermTitle = usePtyActivityStore((s) => s.titles[paneId] ?? "");
	const ownHandle = useAgentHandle(paneId);
	// A Joined profile's Agent whose handle one of another backend shares
	// reads `Agent Two @ build-box` (phase 10).
	const hostName = useJoinedHostName(workspaceId);
	const clash = useWorkspaceStore((s) =>
		clashingJoinedPanesCached(s.workspaces).has(paneId),
	);
	const handle =
		ownHandle && clash && hostName ? `${ownHandle} @ ${hostName}` : ownHandle;
	const agentId = usePtyActivityStore((s) => s.detectedAgentIds[ptyId]);
	// Named by its own Host's Agent list (ADR-0064).
	const hostAgents = useAgentsForWorkspace(workspaceId);
	const agentName = agentId
		? (hostAgents.find((a) => a.id === agentId)?.name ?? "")
		: "";
	const workspaceName = useWorkspaceStore(
		(s) => s.workspaces.find((w) => w.id === workspaceId)?.name ?? "",
	);
	const selected = useWorkspaceStore(
		(s) => s.activeWorkspaceId === workspaceId && s.focusedPaneId === paneId,
	);

	// What the Agent says it is doing, and whether it asked for the user
	// (ADR-0056).
	const progress = useAgentSignalsStore((s) => s.progress[paneId]);
	const flag = useAgentSignalsStore((s) => s.flags[paneId]);

	// Who is driving this pane right now, for the tooltip.
	const controlledBy = useControlBadgeStore((s) => s.badges[paneId]?.by);

	const AgentIcon = (agentId && getAgentIconComponent(agentId)) || undefined;
	const displayName = agentName || "Agent";
	const text = agentRowText({
		agentName: displayName,
		xtermTitle,
		handle,
		progress,
		flagMessage: flag?.message,
		subagents: subagents.tooltip,
		controlledBy,
		workspaceName,
		tabName,
	});

	const label = `${handle ?? displayName} (${workspaceName} · ${tabName})`;
	const orchestrator = useWorkspaceStore((s) => {
		if (!isOrchestrator(s.workspaces.find((w) => w.id === workspaceId))) {
			return undefined;
		}
		return isOrchestratorPane(s.workspaces, paneId) ? "self" : "helper";
	});
	const menu = useAgentMenu({ paneId, handle, label, orchestrator });

	return (
		<>
			<button
				type="button"
				// Keep DOM focus where it is (the terminal): Switch to focuses the
				// target pane only when the Focused pane changes, so clicking the row
				// of the pane that is already focused would otherwise leave focus on
				// this button and lose the next keystroke.
				onMouseDown={(e) => e.preventDefault()}
				onClick={() => switchToPane(paneId)}
				onContextMenu={(e) => {
					e.preventDefault();
					menu.open(e.clientX, e.clientY);
				}}
				title={text.tooltip}
				aria-current={selected ? "true" : undefined}
				data-testid="agent-row"
				className={`flex items-start gap-2 w-full rounded-lg cursor-pointer transition-colors select-none text-left ${
					selected
						? "bg-[var(--row-active-bg)]"
						: "hover:bg-[var(--row-hover-bg)]"
				}`}
				style={{
					// Tighter inside a grouped list's cards: it can hold many Agents.
					padding: grouped ? "3px 10px 3px 8px" : "6px 10px 6px 8px",
					borderLeft: selected
						? "2px solid var(--accent)"
						: "2px solid transparent",
					transitionDuration: "var(--transition-fast)",
				}}
			>
				<span
					className="flex items-center flex-shrink-0 gap-1.5"
					style={{ height: 18 }}
				>
					<AgentStatusIcon
						status={status}
						size={12}
						subagents={subagents.count}
						held={subagents.held}
					/>
					<span
						className="flex items-center"
						style={{ color: "var(--fg-secondary)" }}
					>
						{AgentIcon ? (
							<AgentIcon size={13} />
						) : (
							<FallbackAgentIcon size={12} />
						)}
					</span>
				</span>
				<span className="flex flex-col min-w-0 flex-1">
					<span className="flex items-center min-w-0" style={{ gap: 5 }}>
						<span
							className="truncate"
							data-testid="agent-row-primary"
							style={{
								fontSize: 12.5,
								lineHeight: "18px",
								color: "var(--fg-primary)",
							}}
						>
							{text.primary}
						</span>
						<HostChip workspaceId={workspaceId} canShrink />
						{flag && (
							<span
								className="flex-shrink-0 flex items-center"
								style={{ color: "var(--warning)" }}
							>
								<BellRing size={11} />
							</span>
						)}
						<ControlBadge paneId={paneId} inRow />
					</span>
					<span
						className="truncate"
						data-testid="agent-row-secondary"
						style={{
							fontSize: 11,
							lineHeight: "15px",
							color: "var(--fg-secondary)",
						}}
					>
						{text.secondary}
					</span>
					{!grouped && (
						<span
							className="truncate"
							data-testid="agent-row-location"
							style={{
								fontSize: 10,
								lineHeight: "14px",
								color: "var(--fg-secondary)",
								opacity: 0.8,
							}}
						>
							{text.location}
						</span>
					)}
				</span>
			</button>
			{menu.element}
		</>
	);
}
