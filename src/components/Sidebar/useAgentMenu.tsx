import { type ReactNode, useState } from "react";
import { useFrozenWhile } from "../../hooks/useFrozenWhile";
import { usePaneSubagents } from "../../hooks/usePaneStatus";
import {
	type AgentMenuId,
	agentMenuEntries,
	type OrchestratorRole,
	restartProblemText,
} from "../../lib/agentMenu";
import { writeClipboardText } from "../../lib/clipboard";
import { restartOrchestrator } from "../../lib/orchestratorSession";
import { switchToPane } from "../../lib/paneLocation";
import { restartAgentPane } from "../../lib/paneRestart";
import { usePaneUnreachable } from "../../lib/workspaceReach";
import { useAgentSignalsStore } from "../../stores/agentSignalsStore";
import { requestPaneClose } from "../../stores/paneCloseConfirmStore";
import { useWindowUiStore } from "../../stores/windowUiStore";
import { ConfirmDialog } from "../ConfirmDialog";
import { NameAgentDialog } from "../Terminal/NameAgentDialog";
import {
	type ContextMenuItem,
	PaneContextMenu,
} from "../Terminal/PaneContextMenu";

/** Open in Fleet Console: the console comes up with this Agent as the
 *  **Focused tile** (and in Spotlight, if one was on). */
function openInFleetConsole(paneId: string): void {
	const ui = useWindowUiStore.getState();
	ui.setFleetConsoleOpen(true);
	ui.setFocusedTile(paneId);
	if (ui.spotlightTileId) ui.setSpotlight(paneId);
}

/**
 * The **Agent menu** for one Agent, with the dialogs its entries open: the
 * Agents list's right-click menu, and the Orchestrator graph's (which puts
 * its own entries first, `extra`). `open(x, y)` shows it; render `element`.
 */
export function useAgentMenu({
	paneId,
	handle,
	label,
	extra = [],
	orchestrator,
}: {
	paneId: string;
	handle: string | undefined;
	/** How dialogs name the Agent: "Reviewer (api · Tab 1)". */
	label: string;
	extra?: ContextMenuItem[];
	/** Set for the Agents list's rows of the Orchestrator workspace. */
	orchestrator?: OrchestratorRole;
}): { open: (x: number, y: number) => void; element: ReactNode } {
	const flag = useAgentSignalsStore((s) => s.flags[paneId]);
	const subagents = usePaneSubagents(paneId);
	const closeOff = usePaneUnreachable(paneId);
	const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
	const offerForget = useFrozenWhile(subagents.count > 0, menuAt !== null);
	const [naming, setNaming] = useState(false);
	const [confirmRestart, setConfirmRestart] = useState(false);
	const [restartProblem, setRestartProblem] = useState<string | null>(null);

	const act: Record<AgentMenuId, () => void> = {
		"switch-to": () => switchToPane(paneId),
		"open-in-fleet": () => openInFleetConsole(paneId),
		"open-orchestrator": () =>
			useWindowUiStore.getState().setOrchestratorViewOpen(true),
		rename: () => setNaming(true),
		"copy-handle": () => {
			if (handle) writeClipboardText(handle).catch(() => {});
		},
		"clear-flag": () => useAgentSignalsStore.getState().clearFlag(paneId),
		"forget-subagents": subagents.forget,
		restart: () => setConfirmRestart(true),
		close: () => requestPaneClose(paneId, label),
	};
	const base: ContextMenuItem[] = agentMenuEntries({
		handle,
		flagged: !!flag,
		subagents: offerForget,
		closeOff,
		orchestrator,
	}).map((e) =>
		"separator" in e
			? { separator: true }
			: { label: e.label, disabled: e.disabled, onClick: act[e.id] },
	);
	const items: ContextMenuItem[] =
		extra.length > 0 ? [...extra, { separator: true }, ...base] : base;

	const element = (
		<>
			{menuAt && (
				<PaneContextMenu
					x={menuAt.x}
					y={menuAt.y}
					items={items}
					onClose={() => setMenuAt(null)}
				/>
			)}
			{naming && (
				<NameAgentDialog
					paneId={paneId}
					current={handle}
					onClose={() => setNaming(false)}
				/>
			)}
			{confirmRestart && (
				<ConfirmDialog
					title="Restart agent?"
					message={`Stop ${label} and start it again, resuming its session where it can.`}
					confirmLabel="Restart agent"
					confirmVariant="danger"
					onConfirm={() => {
						setConfirmRestart(false);
						// Never by a typed line: it has its own start (ADR-0057).
						if (orchestrator === "self") {
							restartOrchestrator().catch((e) =>
								setRestartProblem(e instanceof Error ? e.message : String(e)),
							);
							return;
						}
						void restartAgentPane(paneId).then((result) => {
							const problem = restartProblemText(result, label);
							if (problem) setRestartProblem(problem);
						});
					}}
					onCancel={() => setConfirmRestart(false)}
				/>
			)}
			{restartProblem && (
				<ConfirmDialog
					title="Agent not restarted"
					message={restartProblem}
					confirmLabel="OK"
					hideCancel
					onConfirm={() => setRestartProblem(null)}
					onCancel={() => setRestartProblem(null)}
				/>
			)}
		</>
	);
	return { open: (x, y) => setMenuAt({ x, y }), element };
}
