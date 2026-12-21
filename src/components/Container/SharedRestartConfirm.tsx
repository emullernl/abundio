import { collectLivePanes } from "../../lib/paneRestart";
import {
	impactLine,
	type PaneRef,
	restartImpact,
} from "../../lib/sharedContainer";
import { ConfirmDialog } from "../ConfirmDialog";
import { agentName } from "./ContainerAgents";

/** The live panes of these Workspaces in this Window, with their Agents. */
function panesOf(workspaceIds: string[]): PaneRef[] {
	return workspaceIds.flatMap((id) =>
		collectLivePanes(id).map((p) => ({
			workspaceId: id,
			agent: p.agentId ? agentName(p.agentId) : null,
		})),
	);
}

/**
 * The confirm before a **Shared container** is joined, left or made again
 * (ADR-0084): what it does, then each Workspace whose terminals restart here,
 * with the Agents running in them.
 */
export function SharedRestartConfirm({
	title,
	message,
	confirmLabel,
	confirmVariant,
	workspaceIds,
	names,
	onConfirm,
	onCancel,
}: {
	title: string;
	message: string;
	confirmLabel: string;
	confirmVariant?: "danger" | "default";
	/** The Workspaces whose terminals restart. */
	workspaceIds: string[];
	names: Record<string, string>;
	onConfirm: () => void;
	onCancel: () => void;
}) {
	const impact = restartImpact(
		[...new Set(workspaceIds)],
		names,
		panesOf(workspaceIds),
	);
	return (
		<ConfirmDialog
			title={title}
			message={message}
			confirmLabel={confirmLabel}
			confirmVariant={confirmVariant}
			onConfirm={onConfirm}
			onCancel={onCancel}
			details={
				impact.length > 0 ? (
					<ul
						data-restart-impact
						className="flex flex-col"
						style={{
							gap: 2,
							marginTop: 8,
							paddingLeft: 16,
							fontSize: 12,
							listStyle: "disc",
							color: "var(--fg-secondary)",
						}}
					>
						{impact.map((i) => (
							<li key={i.workspaceId}>{impactLine(i)}</li>
						))}
					</ul>
				) : null
			}
		/>
	);
}
