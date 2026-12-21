import { SectionTitle } from "./StatsActivityChart";
import { DIMMED_OPACITY } from "./StatsAgentBreakdown";
import {
	formatCompactCount,
	formatDuration,
	formatTokenSum,
	type KeyAggregate,
} from "./statsCompute";
import { isDimmed, workspaceLabel, workspaceRows } from "./statsFilter";

const MAX_ROWS = 8;

/** Every Workspace, following only the Agent filter; with a Workspace filter
 *  on the unpicked ones are dimmed. Shows the top rows plus every picked one.
 *  A row click ticks or unticks its Workspace. */
export function StatsWorkspaceBreakdown({
	workspaces,
	picked,
	onToggle,
}: {
	workspaces: KeyAggregate[];
	picked: readonly string[];
	onToggle: (key: string) => void;
}) {
	const rows = workspaceRows(workspaces, picked, MAX_ROWS);
	const max = Math.max(1, ...rows.map((w) => w.workingMs));

	return (
		<section style={{ display: "flex", flexDirection: "column", gap: 12 }}>
			<SectionTitle>By workspace</SectionTitle>
			<div
				style={{
					border: "1px solid var(--border)",
					borderRadius: 8,
					backgroundColor: "var(--bg-secondary)",
					padding: 14,
					display: "flex",
					flexDirection: "column",
					gap: 11,
				}}
			>
				{rows.length === 0 ? (
					<div
						style={{
							color: "var(--fg-secondary)",
							fontSize: 12,
							padding: "8px 0",
						}}
					>
						No workspace activity in this range
					</div>
				) : (
					rows.map((w) => (
						<button
							type="button"
							key={w.key}
							onClick={() => onToggle(w.key)}
							aria-pressed={picked.includes(w.key)}
							title={
								picked.includes(w.key)
									? "Remove from the filter"
									: "Add to the filter"
							}
							className="rounded bg-transparent hover:bg-[var(--bg-tertiary)]"
							style={{
								display: "flex",
								flexDirection: "column",
								gap: 4,
								width: "calc(100% + 8px)",
								padding: "3px 4px",
								margin: "-3px -4px",
								border: "none",
								cursor: "pointer",
								textAlign: "left",
								opacity: isDimmed(w.key, picked) ? DIMMED_OPACITY : 1,
							}}
						>
							<span
								style={{
									display: "flex",
									justifyContent: "space-between",
									fontSize: 12,
									gap: 8,
								}}
							>
								<span
									style={{
										color: "var(--fg-primary)",
										overflow: "hidden",
										textOverflow: "ellipsis",
										whiteSpace: "nowrap",
									}}
									title={workspaceLabel(w.key, w.name)}
								>
									{workspaceLabel(w.key, w.name)}
								</span>
								<span
									style={{
										color: "var(--fg-secondary)",
										fontFamily: "var(--font-mono)",
										fontSize: 11,
										whiteSpace: "nowrap",
										fontVariantNumeric: "tabular-nums",
									}}
								>
									{formatDuration(w.workingMs)} ·{" "}
									{formatCompactCount(w.turnCount)}t ·{" "}
									{formatTokenSum(w.tokens, w.tokenTurnCount)}
								</span>
							</span>
							<span
								style={{
									display: "block",
									height: 6,
									borderRadius: 3,
									backgroundColor: "var(--bg-tertiary)",
									overflow: "hidden",
								}}
							>
								<span
									className="stats-bar-grow-x"
									style={{
										display: "block",
										height: "100%",
										width: `${(w.workingMs / max) * 100}%`,
										minWidth: w.workingMs > 0 ? 3 : 0,
										borderRadius: 3,
										backgroundColor: "var(--accent)",
									}}
								/>
							</span>
						</button>
					))
				)}
			</div>
		</section>
	);
}
