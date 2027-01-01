import { Network } from "lucide-react";
import { useState } from "react";
import { stoppedOrchestratorMenuEntries } from "../../lib/agentMenu";
import { startOrchestratorFromList } from "../../lib/orchestratorSession";
import { useOrchestratorStore } from "../../stores/orchestratorStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { PaneContextMenu } from "../Terminal/PaneContextMenu";

/**
 * The **Orchestrator**'s row in the **Agents list** while its Agent does not
 * run: dimmed and with no status, since there is no PTY behind it. A click
 * starts it in the Workspace view (ADR-0106). While it is starting the row
 * says so and a click does nothing. Right-clicking opens a short menu of its
 * own, not the **Agent menu**, which needs a pane. As tall as an `AgentRow` of
 * the same `variant`, so the list does not jump when it starts.
 */
export function StoppedOrchestratorRow({
	variant,
}: {
	variant: "flat" | "grouped";
}) {
	const grouped = variant === "grouped";
	const starting = useOrchestratorStore((s) => s.starting);
	const noAgent = useOrchestratorStore((s) => s.agentChosen === false);
	const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
	const start = () => void startOrchestratorFromList();
	const openView = () =>
		useWindowUiStore.getState().setOrchestratorViewOpen(true);
	const secondary = starting
		? "Starting…"
		: noAgent
			? "Choose an agent to start it"
			: "Not running";
	return (
		<>
			<button
				type="button"
				// Keep DOM focus in the terminal, as an Agent row does.
				onMouseDown={(e) => e.preventDefault()}
				onClick={start}
				onContextMenu={(e) => {
					e.preventDefault();
					setMenuAt({ x: e.clientX, y: e.clientY });
				}}
				aria-disabled={starting || undefined}
				title={
					starting
						? "The Orchestrator is starting"
						: noAgent
							? "Click to choose an agent and start the Orchestrator"
							: "The Orchestrator is not running. Click to start it."
				}
				data-testid="orchestrator-row-stopped"
				className={`flex items-start gap-2 w-full rounded-lg transition-colors select-none text-left ${
					starting
						? "cursor-default"
						: "cursor-pointer hover:bg-[var(--row-hover-bg)]"
				}`}
				style={{
					padding: grouped ? "3px 10px 3px 8px" : "6px 10px 6px 8px",
					borderLeft: "2px solid transparent",
					color: "var(--fg-secondary)",
					transitionDuration: "var(--transition-fast)",
				}}
			>
				<span
					className="flex items-center flex-shrink-0 justify-end"
					// As wide as an Agent row's two icons, so the names line up.
					style={{ height: 18, width: 31, opacity: 0.6 }}
				>
					<Network size={13} />
				</span>
				<span className="flex flex-col min-w-0 flex-1" style={{ opacity: 0.6 }}>
					<span
						className="truncate"
						style={{ fontSize: 12.5, lineHeight: "18px" }}
					>
						Orchestrator
					</span>
					<span
						className="truncate"
						style={{ fontSize: 11, lineHeight: "15px" }}
					>
						{secondary}
					</span>
					{/* The line an Agent row has for its Workspace and Tab. */}
					{!grouped && <span aria-hidden="true" style={{ height: 14 }} />}
				</span>
			</button>
			{/* Beside the button: inside it, a click in the menu would count as a
		    click on the row. */}
			{menuAt && (
				<PaneContextMenu
					x={menuAt.x}
					y={menuAt.y}
					items={stoppedOrchestratorMenuEntries({ starting, noAgent }).map(
						(e) => ({
							label: e.label,
							disabled: e.disabled,
							onClick: e.id === "start-orchestrator" ? start : openView,
						}),
					)}
					onClose={() => setMenuAt(null)}
				/>
			)}
		</>
	);
}
