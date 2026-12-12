import { subagentTooltip } from "../lib/subagentCount";
import { getTerminal } from "../lib/terminalManager";
import {
	computePtyDotStatus,
	type DotStatus,
	dotStatusLabel,
	usePtyActivityStore,
} from "../stores/ptyActivityStore";

function usePanePtyId(paneId: string): string {
	const panePtyId = usePtyActivityStore((s) => s.panePtyMap[paneId] ?? "");
	return getTerminal(paneId)?.ptyId || panePtyId;
}

/**
 * The **status icon** state of one pane's PTY. Shared by the pane title bar
 * and the **Agent row**, so both always show the same icon.
 */
export function usePaneStatus(paneId: string): DotStatus {
	const ptyId = usePanePtyId(paneId);
	return usePtyActivityStore((s) => computePtyDotStatus(ptyId, s.activities));
}

export interface PaneSubagents {
	/** How many Subagents the pane's Agent is running. */
	count: number;
	/** The Agent itself is done and the pane is Working for them alone. */
	held: boolean;
	/** The tooltip's line about them; "" when there are none. */
	tooltip: string;
	/** **Forget running subagents**. */
	forget: () => void;
}

/** The **Subagent count** of one pane, drawn on its status icon. */
export function usePaneSubagents(paneId: string): PaneSubagents {
	const ptyId = usePanePtyId(paneId);
	const status = usePaneStatus(paneId);
	const count = usePtyActivityStore((s) => s.subagentCounts[ptyId]?.count ?? 0);
	const stopHeld = usePtyActivityStore(
		(s) => s.subagentCounts[ptyId]?.held ?? false,
	);
	// A held Agent can ask a question or fail meanwhile: that shows instead.
	const held = stopHeld && status === "amber";
	return {
		count,
		held,
		tooltip: subagentTooltip(dotStatusLabel(status), { count, held }),
		forget: () => usePtyActivityStore.getState().forgetSubagents(ptyId),
	};
}
