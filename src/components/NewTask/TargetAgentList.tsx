import { useAgentHandle } from "../../hooks/useAgentHandle";
import { usePaneStatus, usePaneSubagents } from "../../hooks/usePaneStatus";
import { FallbackAgentIcon, getAgentIconComponent } from "../../lib/agentIcons";
import { type AgentPane, targetRefusal } from "../../lib/newTask";
import type { CodingAgent } from "../../lib/types";
import { dotStatusLabel } from "../../stores/ptyActivityStore";
import { AgentStatusIcon } from "../AgentStatusIcon";

const ROW_HEIGHT = 34;

/**
 * The Agents a **Repeating task** can run in: one row for each agent-mode pane
 * of the Workspace. One that cannot be used is listed with the reason.
 */
export function TargetAgentList({
	panes,
	agents,
	selected,
	onSelect,
}: {
	panes: AgentPane[];
	/** The Agent list of the Workspace's Host. */
	agents: CodingAgent[];
	selected: AgentPane | null;
	onSelect: (paneId: string) => void;
}) {
	return (
		<div className="flex flex-col" style={{ gap: 6, marginTop: 10 }}>
			<div
				role="radiogroup"
				aria-label="Existing agent"
				className="overflow-y-auto rounded-lg"
				style={{
					// Half a row more than five, so a longer list shows that it scrolls.
					maxHeight: ROW_HEIGHT * 5.5,
					border: "1px solid var(--border)",
					backgroundColor: "var(--bg-primary)",
				}}
			>
				{panes.map((p) => (
					<TargetRow
						key={p.paneId}
						pane={p}
						agentName={agents.find((a) => a.id === p.agentId)?.name ?? "Agent"}
						refusal={targetRefusal(p.agentId, agents)}
						selected={p.paneId === selected?.paneId}
						onSelect={() => onSelect(p.paneId)}
					/>
				))}
			</div>
			{selected && (
				<div
					style={{
						fontSize: 11.5,
						lineHeight: 1.45,
						color: "var(--fg-secondary)",
					}}
				>
					Each run ends the session in “{selected.tabName}” and starts a fresh
					one. A run waits while that agent is busy.
				</div>
			)}
		</div>
	);
}

function TargetRow({
	pane,
	agentName,
	refusal,
	selected,
	onSelect,
}: {
	pane: AgentPane;
	agentName: string;
	refusal: string | null;
	selected: boolean;
	onSelect: () => void;
}) {
	const status = usePaneStatus(pane.paneId);
	const subagents = usePaneSubagents(pane.paneId);
	const handle = useAgentHandle(pane.paneId);
	const Icon = pane.agentId ? getAgentIconComponent(pane.agentId) : undefined;
	return (
		// biome-ignore lint/a11y/useSemanticElements: a row with icons, which a radio input cannot hold
		<button
			type="button"
			role="radio"
			aria-checked={selected}
			disabled={!!refusal}
			onClick={onSelect}
			className={`w-full flex items-center text-left disabled:cursor-default ${
				selected ? "" : "enabled:hover:bg-[var(--bg-tertiary)]"
			}`}
			style={{
				height: ROW_HEIGHT,
				padding: "0 12px",
				gap: 8,
				fontSize: 12.5,
				color: "var(--fg-primary)",
				background: selected
					? "color-mix(in srgb, var(--accent) 16%, transparent)"
					: undefined,
				boxShadow: selected ? "inset 2px 0 0 var(--accent)" : undefined,
			}}
		>
			<span
				className="flex items-center min-w-0 flex-1"
				style={{ gap: 8, opacity: refusal ? 0.5 : 1 }}
			>
				<AgentStatusIcon
					status={status}
					size={12}
					subagents={subagents.count}
					held={subagents.held}
				/>
				<span
					className="flex items-center flex-shrink-0"
					style={{ color: "var(--fg-secondary)" }}
				>
					{Icon ? <Icon size={14} /> : <FallbackAgentIcon size={13} />}
				</span>
				<span
					className="truncate"
					style={{ maxWidth: "50%", fontWeight: selected ? 600 : 400 }}
				>
					{handle ?? agentName}
				</span>
				<span
					className="truncate"
					style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
				>
					{pane.tabName}
				</span>
			</span>
			<span
				className="flex-shrink-0"
				style={{ fontSize: 11.5, color: "var(--fg-secondary)" }}
			>
				{refusal ?? (pane.stopped ? "Not running now" : dotStatusLabel(status))}
			</span>
		</button>
	);
}
