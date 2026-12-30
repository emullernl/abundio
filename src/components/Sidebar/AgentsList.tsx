import { Bot, ChevronDown, ChevronRight, ListTree } from "lucide-react";
import { useAgentsListGroups } from "../../hooks/useAgentPanes";
import { useSettingsStore } from "../../stores/settingsStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import { HostChip } from "../HostChip";
import { AgentRow } from "./AgentRow";
import { StoppedOrchestratorRow } from "./StoppedOrchestratorRow";

const HEADER_HEIGHT = 30;

/**
 * The **Agents list**: one **Agent row** per agent-mode pane of this
 * Window's Opened workspaces. Grouped by Workspace (the default; groups in
 * Left sidebar order, Agents in **Handle order** inside each) or one flat
 * list in Handle order, switched from the header for the whole app. Never the
 * Fleet Console's derived order: the list is for finding an Agent by its
 * handle. The **Orchestrator** and its helpers come first in both, in a first
 * card without a label when grouped; while the Orchestrator is not running its
 * row stays, dimmed (ADR-0106). Sits below the Workspace list and collapses to its header.
 */
export function AgentsList() {
	const collapsed = useWindowUiStore((s) => s.agentsListCollapsed);
	const toggle = useWindowUiStore((s) => s.toggleAgentsListCollapsed);
	const setGrouped = useSettingsStore((s) => s.setAgentsListGrouped);
	const { grouped, groups, count } = useAgentsListGroups();

	return (
		<div
			className="flex flex-col min-h-0 h-full"
			style={{ borderTop: collapsed ? "1px solid var(--border)" : "none" }}
		>
			<div
				className="flex items-center flex-shrink-0"
				style={{
					height: HEADER_HEIGHT,
					borderBottom: collapsed ? "none" : "1px solid var(--border)",
				}}
			>
				<button
					type="button"
					onClick={toggle}
					aria-expanded={!collapsed}
					title={collapsed ? "Expand Agents" : "Collapse Agents"}
					className="flex items-center gap-1.5 flex-1 h-full min-w-0 transition-colors hover:bg-[var(--bg-tertiary)]"
					style={{
						paddingLeft: 14,
						paddingRight: 8,
						color: "var(--fg-secondary)",
						transitionDuration: "var(--transition-fast)",
						textAlign: "left",
					}}
				>
					{collapsed ? <ChevronRight size={11} /> : <ChevronDown size={11} />}
					<Bot size={12} style={{ color: "var(--accent)" }} />
					<span
						className="font-semibold"
						style={{
							fontSize: 11,
							letterSpacing: "0.05em",
							textTransform: "uppercase",
						}}
					>
						Agents
					</span>
					<span
						data-testid="agents-count"
						style={{
							fontSize: 10.5,
							fontVariantNumeric: "tabular-nums",
							opacity: 0.8,
						}}
					>
						· {count}
					</span>
				</button>
				<button
					type="button"
					onClick={() => setGrouped(!grouped)}
					aria-pressed={grouped}
					aria-label="Group by Workspace"
					title="Group by Workspace"
					data-testid="agents-group-toggle"
					// One fixed icon, drawn in the accent colour while pressed, so the
					// icon and its label never disagree.
					className={`flex items-center justify-center flex-shrink-0 h-full transition-colors hover:bg-[var(--bg-tertiary)] ${
						grouped
							? "text-[var(--accent)]"
							: "text-[var(--fg-secondary)] hover:text-[var(--fg-primary)]"
					}`}
					style={{
						width: 30,
						transitionDuration: "var(--transition-fast)",
					}}
				>
					<ListTree size={13} />
				</button>
			</div>

			{!collapsed && (
				<div
					className={`flex-1 min-h-0 overflow-y-auto flex flex-col ${
						grouped ? "gap-1" : "gap-0.5"
					}`}
					style={{ padding: "6px 8px" }}
				>
					{groups.map((group) => (
						<div
							key={group.workspaceId ?? "first"}
							className={`flex flex-col ${grouped ? "" : "gap-0.5"}`}
							role={grouped ? "group" : undefined}
							data-testid={grouped ? "agents-group" : undefined}
							// A grouped Workspace sits on a darker card, so its Agents read
							// as one block. Black at partial opacity darkens whatever the
							// sidebar is in every theme (--bg-primary is lighter than the
							// sidebar in many themes), and a row's hover still shows on it;
							// how much black follows the theme (`sunkenCardBg`).
							style={
								grouped
									? {
											background: "var(--sunken-card-bg, rgba(0, 0, 0, 0.25))",
											borderRadius: 6,
											padding: 2,
										}
									: undefined
							}
						>
							{group.workspaceId && (
								<GroupLabel workspaceId={group.workspaceId} />
							)}
							{group.stoppedOrchestrator && (
								<StoppedOrchestratorRow
									variant={grouped ? "grouped" : "flat"}
								/>
							)}
							{group.tiles.map((tile) => (
								<AgentRow
									key={tile.paneId}
									tile={tile}
									variant={grouped ? "grouped" : "flat"}
								/>
							))}
						</div>
					))}
				</div>
			)}
		</div>
	);
}

/** A grouped list's plain label: the Workspace's name. */
function GroupLabel({ workspaceId }: { workspaceId: string }) {
	const name = useWorkspaceStore(
		(s) => s.workspaces.find((w) => w.id === workspaceId)?.name ?? "",
	);
	// A Workspace being closed can outlive its tiles for a moment: draw no
	// empty, padded label then.
	if (!name) return null;
	return (
		<div
			className="flex items-center gap-1.5 min-w-0 select-none"
			data-testid="agents-group-label"
			style={{
				fontSize: 10.5,
				fontWeight: 600,
				lineHeight: "14px",
				color: "var(--fg-secondary)",
				padding: "3px 10px 1px",
			}}
		>
			<span className="truncate">{name}</span>
			<HostChip workspaceId={workspaceId} />
		</div>
	);
}
