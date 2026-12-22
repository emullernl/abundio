import { useCallback, useState } from "react";
import { isBusyPty } from "../lib/busyPty";
import { checkClose, mergedActivities } from "../lib/hostPtyStatus";
import type { WorkspaceCloseCheck } from "../lib/ipc";
import { parseTabLayout } from "../lib/paneTree";
import { tabUnreachable } from "../lib/workspaceReach";
import { collectPtyIds, usePtyActivityStore } from "../stores/ptyActivityStore";
import { requestTabCloseWithDirtyCheck } from "../stores/tabCloseConfirmStore";
import { useWorkspaceStore } from "../stores/workspaceStore";

export interface RunningSignals {
	hasAgent: boolean;
	hasCommand: boolean;
}

export function detectRunningInLayout(
	layoutJson: string,
	agentPtyIds: Set<string>,
	panePtyMap: Record<string, string>,
	isCommandRunning: (ptyId: string) => boolean,
): RunningSignals {
	const layout = parseTabLayout(layoutJson);
	if (!layout) return { hasAgent: false, hasCommand: false };

	const ptyIds = collectPtyIds(layout, panePtyMap);
	let hasAgent = false;
	let hasCommand = false;
	for (const ptyId of ptyIds) {
		if (agentPtyIds.has(ptyId)) hasAgent = true;
		if (isCommandRunning(ptyId)) hasCommand = true;
	}
	return { hasAgent, hasCommand };
}

export function buildCloseTerminalMessage({
	hasAgent,
	hasCommand,
}: RunningSignals): string {
	if (hasAgent && hasCommand) {
		return "An agent and a command are still running in this tab.";
	}
	if (hasAgent) {
		return "An agent is still running in this tab.";
	}
	return "A command is still running in this tab.";
}

/** Whether `tabId` holds a terminal with no status in this Window: on a
 *  Host, a pane never shown here can still run one (ADR-0097). */
export function tabHasUnknownPty(tabId: string): boolean {
	const tab = useWorkspaceStore
		.getState()
		.workspaces.flatMap((w) => w.tabs)
		.find((t) => t.id === tabId);
	const layout = tab ? parseTabLayout(tab.layoutJson) : null;
	if (!layout) return false;
	const { activities, panePtyMap } = usePtyActivityStore.getState();
	return collectPtyIds(layout, panePtyMap).some((id) => !activities[id]);
}

/** `check`: what the Tab's backend says of its terminals, for those this
 *  Window has no status for (ADR-0097). */
export function detectRunningForTab(
	tabId: string,
	check: WorkspaceCloseCheck | null = null,
): RunningSignals {
	const tab = useWorkspaceStore
		.getState()
		.workspaces.flatMap((w) => w.tabs)
		.find((t) => t.id === tabId);
	if (!tab) return { hasAgent: false, hasCommand: false };
	const {
		activities: own,
		agentPtyIds,
		panePtyMap,
	} = usePtyActivityStore.getState();
	// Only the terminals this Window has no entry for are read from the
	// backend: the Window's own agent-mode set below is deliberately looser.
	const fromHost = mergedActivities({}, check);
	const activities = { ...fromHost, ...own };
	const agents = new Set(agentPtyIds);
	for (const [id, entry] of Object.entries(fromHost)) {
		if (!own[id] && entry.detectionMode === "agent") agents.add(id);
	}
	return detectRunningInLayout(
		tab.layoutJson,
		agents,
		panePtyMap,
		// Read off the PTY's status entry, the same field the **Status
		// indicator** reads, so the icon and this confirmation can never
		// disagree about whether a terminal is busy (ADR-0034). Agent-mode PTYs
		// are already covered by the `agentPtyIds` test above, which is
		// deliberately looser — an idle agent still prompts.
		(ptyId) => {
			const entry = activities[ptyId];
			return entry?.detectionMode !== "agent" && isBusyPty(entry);
		},
	);
}

/** Close the Tab; a refusal (its backend went away meanwhile) is logged,
 *  and the Tab stays. */
function closeTabNow(tabId: string): void {
	useWorkspaceStore
		.getState()
		.closeTab(tabId)
		.catch((e) => console.warn("[close] Tab not closed", e));
}

export function useConfirmCloseTerminalTab() {
	const [pending, setPending] = useState<{
		tabId: string;
		signals: RunningSignals;
	} | null>(null);

	const requestClose = useCallback(async (tabId: string) => {
		// Its terminals end on its backend: never while that is out of reach
		// (the controls say why, ADR-0097).
		if (tabUnreachable(tabId)) return;
		const workspaceId = useWorkspaceStore
			.getState()
			.workspaces.find((w) => w.tabs.some((t) => t.id === tabId))?.id;
		const check =
			workspaceId && tabHasUnknownPty(tabId)
				? await checkClose(workspaceId)
				: null;
		const signals = detectRunningForTab(tabId, check);
		if (!signals.hasAgent && !signals.hasCommand) {
			requestTabCloseWithDirtyCheck(tabId, () => closeTabNow(tabId));
			return;
		}
		setPending({ tabId, signals });
	}, []);

	const dialogProps = pending
		? {
				title: "Close terminal tab?",
				message: buildCloseTerminalMessage(pending.signals),
				confirmLabel: "Close tab",
				confirmVariant: "danger" as const,
				onConfirm: () => {
					const tabId = pending.tabId;
					setPending(null);
					requestTabCloseWithDirtyCheck(tabId, () => closeTabNow(tabId));
				},
				onCancel: () => {
					setPending(null);
				},
			}
		: null;

	return { requestClose, dialogProps };
}
